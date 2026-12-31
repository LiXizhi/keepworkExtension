//! Binding lifecycle: channel claims, configure/connect/login/start/stop, reconnects and persona wiring.

use super::*;
use super::{cli::*, dingtalk::*, feishu::*, inbox::*, policy::*, service::*};

const DINGTALK_LISTENER_OCCUPIED: &str = "DINGTALK_LISTENER_OCCUPIED";

fn dingtalk_listener_occupied() -> MessageError {
    MessageError {
        code: Some(DINGTALK_LISTENER_OCCUPIED),
        ..MessageError::bad("已有个人消息桥正在监听此身份，或存在个人事件订阅。请确认其他监听已停止，再点击“启动自动回复”。")
    }
}

struct DingStart<'a> {
    owner: &'a str,
    agent: &'a str,
    profile: &'a str,
    previous: Option<&'a str>,
}

#[test]
fn dingtalk_start_requires_stopped_explicit_peer_and_unchanged_owner() {
    let mut run = MessagingService::new_runtime(Binding {
        channel: "dingtalk".into(),
        root: "brain".into(),
        profile: "sz:user".into(),
        agent_owner: Some("old".into()),
        agent_id: Some("default-persona".into()),
        ..Default::default()
    });
    let mut actor = DingStart {
        owner: "new",
        agent: "default-persona",
        profile: "sz:user",
        previous: Some("old"),
    };
    assert!(actor.check(&run, "brain").is_err());
    run.binding
        .peers
        .push(json!({"owner":"new","agentId":"default-persona"}));
    assert!(actor.check(&run, "other").is_err());
    actor.profile = "other:user";
    assert!(actor.check(&run, "brain").is_err());
    actor.profile = "sz:user";
    actor.previous = None;
    assert!(actor.check(&run, "brain").is_err());
    actor.previous = Some("stale");
    assert!(actor.check(&run, "brain").is_err());
    actor.previous = Some("old");
    run.binding.enabled = true;
    assert!(actor.check(&run, "brain").is_err());
    run.binding.enabled = false;
    assert_eq!(run.binding.agent_owner.as_deref(), Some("old"));
    actor.check(&run, "brain").unwrap();
    actor.activate(&mut run, "new profile".into());
    assert_eq!(run.binding.agent_owner.as_deref(), Some("new"));
    assert_eq!(run.binding.agent_prompt.as_deref(), Some("new profile"));
    assert_eq!(
        run.binding.peers,
        [json!({"owner":"old","agentId":"default-persona"})]
    );
}

impl DingStart<'_> {
    fn check(&self, run: &Runtime, root: &str) -> Result<(), MessageError> {
        let binding = &run.binding;
        if binding.channel != "dingtalk"
            || binding.root != root
            || binding.profile != self.profile
            || binding.agent_id.as_deref() != Some(self.agent)
            || binding.agent_owner.is_none()
        {
            return Err(MessageError::bad("钉钉账号不属于此分身"));
        }
        if binding.agent_owner.as_deref() == Some(self.owner) && self.previous.is_none() {
            return Ok(());
        }
        if binding.agent_owner.as_deref() != self.previous
            || self.previous == Some(self.owner)
            || !MessagingService::peer_present(binding, self.owner, self.agent)
            || binding.enabled
            || run.starting
            || run.status != "stopped"
            || !run.active.is_empty()
            || run.queues.values().any(|q| !q.is_empty())
        {
            return Err(MessageError::bad(
                "请先停止原来的钉钉监听，再确认由当前分身代答。",
            ));
        }
        Ok(())
    }

    // Called under the same lock as check(). Keep the previous login linked
    // without reusing its model, profile or follow-up context.
    fn activate(self, run: &mut Runtime, prompt: String) {
        if let Some(previous) = self.previous {
            run.switch_responder(self.agent, self.owner, previous);
        }
        run.binding.agent_prompt = Some(prompt);
    }
}

impl Runtime {
    // Call only after validating the linked peer and expected owner under lock.
    pub(super) fn switch_responder(&mut self, agent: &str, owner: &str, previous: &str) {
        let binding = &mut self.binding;
        binding.peers.retain(|peer| {
            !(peer["agentId"] == agent && (peer["owner"] == owner || peer["owner"] == previous))
        });
        binding
            .peers
            .push(json!({"owner":previous, "agentId":agent}));
        binding.agent_owner = Some(owner.into());
        self.history.clear();
        self.ding_history = Default::default();
    }
}

fn write_binding_rules(
    root: &str,
    directory: &str,
    config: &Value,
    prompt: &str,
    keep_existing: bool,
) -> Result<(), MessageError> {
    let mut relative = PathBuf::new();
    for part in directory.split('/') {
        relative.push(part);
        let dir = Path::new(root).join(&relative);
        if dir.exists() {
            confined(root, &relative.to_string_lossy())?;
        } else {
            std::fs::create_dir(&dir).map_err(|_| MessageError::bad("无法创建消息技能目录"))?;
        }
    }
    let config = serde_json::to_string_pretty(config).unwrap_or_else(|_| "{}".into()) + "\n";
    for (name, data) in [("config.json", config.as_str()), ("SKILL.md", prompt)] {
        let relative = format!("{directory}/{name}");
        let file = Path::new(root).join(&relative);
        if file.exists() {
            confined(root, &relative)?;
            if keep_existing {
                continue;
            }
        }
        write_private_file(&file, data)?;
    }
    Ok(())
}

impl MessagingService {
    pub(crate) fn assert_exists(inner: &Inner, id: &str) -> Result<(), MessageError> {
        if inner.runs.contains_key(id) {
            Ok(())
        } else {
            Err(MessageError::bad("Messaging configuration not found"))
        }
    }

    // -----------------------------------------------------------------------
    // Channel claims
    // -----------------------------------------------------------------------

    /// Per channel the CLI identity occupies exactly one brain directory;
    /// ordinary connects never rebind — only an explicit switch does.
    pub(crate) fn claim_channel(
        &self,
        inner: &mut Inner,
        channel: &str,
        value: &str,
    ) -> Result<String, MessageError> {
        let root = valid_root(value)?;
        if inner.switching.contains(channel) {
            return Err(MessageError::bad(
                "Channel switch in progress; retry after completion",
            ));
        }
        if let Some(occupied) = inner.channel_paths.get(channel) {
            if occupied != &root {
                return Err(MessageError::occupied(channel_conflict(
                    channel, occupied, root,
                )));
            }
            return Ok(root);
        }
        inner
            .channel_paths
            .insert(channel.to_string(), root.clone());
        self.save_channel_roots(inner);
        Ok(root)
    }

    pub(crate) fn save_channel_roots(&self, inner: &Inner) {
        write_json_private(
            &self.home.join("channel-roots.json"),
            &json!(inner.channel_paths),
        );
    }

    pub async fn switch_channel(
        &self,
        channel: &str,
        value: &str,
        expected_root: &str,
    ) -> Result<(), MessageError> {
        if channel != "dingtalk" && channel != "feishu" {
            return Err(MessageError::bad("Unknown channel"));
        }
        let root = valid_root(value)?;
        {
            let mut inner = self.lock();
            let occupied = inner
                .channel_paths
                .get(channel)
                .cloned()
                .unwrap_or_default();
            if occupied.is_empty() || occupied != expected_root {
                return Err(MessageError::occupied(channel_conflict(
                    channel,
                    &occupied,
                    root.clone(),
                )));
            }
            if inner.switching.contains(channel) {
                return Err(MessageError::bad(
                    "Channel switch in progress; retry after completion",
                ));
            }
            if root == occupied {
                return Ok(());
            }
            inner.switching.insert(channel.to_string());
        }
        let result = async {
            let stopping: Vec<String> = {
                let inner = self.lock();
                inner
                    .runs
                    .values()
                    .filter(|run| run.binding.channel == channel)
                    .map(|run| run.binding.id.clone())
                    .collect()
            };
            for id in stopping {
                self.stop(&id);
            }
            {
                let mut inner = self.lock();
                if inner.closed {
                    return Err(MessageError::bad("Service closed"));
                }
                inner
                    .channel_paths
                    .insert(channel.to_string(), root.clone());
                self.save_channel_roots(&inner);
            }
            Ok(())
        }
        .await;
        let mut inner = self.lock();
        inner.switching.remove(channel);
        result
    }

    pub(crate) fn channel_conflict_message(channel: &str, occupied: &str, root: &str) -> String {
        let label = if channel == "feishu" {
            "Feishu"
        } else {
            "DingTalk"
        };
        if occupied == root {
            format!("{label} CLI is already occupied by {occupied}. Stop its current listener before connecting another account.")
        } else {
            format!("{label} CLI is already occupied by {occupied}. Switch to {root}?")
        }
    }

    // -----------------------------------------------------------------------
    // Persona ownership
    // -----------------------------------------------------------------------

    /// Persona brain root for ownership checks. Only called while no messaging
    /// guard is held: the personas lock sits above the messaging lock. The
    /// personas store may itself hold that lock when it calls into messaging,
    /// in which case `agent_root_try` yields `None` and ownership falls back
    /// to the binding's agent fields.
    pub(crate) fn persona_root_of(&self, owner: &str, agent_id: &str) -> Option<String> {
        self.personas
            .agent_root_try(owner, agent_id)
            .and_then(|root| valid_root(&root).ok())
    }

    /// Pure part of Node `hasAgent`: a valid persona root decides by equality;
    /// without one fall back to binding ownership/peers.
    pub(crate) fn has_agent_with(
        binding: &Binding,
        persona_root: Option<&str>,
        owner: &str,
        agent_id: &str,
    ) -> bool {
        if let Some(root) = persona_root {
            return root == binding.root;
        }
        binding.agent_owner.as_deref() == Some(owner)
            && binding.agent_id.as_deref() == Some(agent_id)
            || binding.peers.iter().any(|peer| {
                peer["owner"].as_str() == Some(owner) && peer["agentId"].as_str() == Some(agent_id)
            })
    }

    pub fn assert_agent_binding(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
    ) -> Result<(), MessageError> {
        let persona_root = self.persona_root_of(owner, agent_id);
        let inner = self.lock();
        let run = inner
            .runs
            .get(id)
            .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
        if !Self::has_agent_with(&run.binding, persona_root.as_deref(), owner, agent_id) {
            return Err(MessageError::bad("渠道不属于此分身"));
        }
        Ok(())
    }

    pub(crate) fn peer_present(binding: &Binding, owner: &str, agent_id: &str) -> bool {
        binding.peers.iter().any(|peer| {
            peer["owner"].as_str() == Some(owner) && peer["agentId"].as_str() == Some(agent_id)
        })
    }

    fn binding_rules_dir(
        inner: &Inner,
        root: &str,
        id: &str,
        preferred: String,
        new_channel: Option<&str>,
    ) -> String {
        if inner.runs.values().any(|run| {
            run.binding.root == root
                && run.binding.id != id
                && (run.binding.rules_dir.as_deref().unwrap_or(RULE_DIR) == preferred
                    || new_channel == Some(run.binding.channel.as_str()))
        }) {
            format!("{RULE_DIR}/bindings/{id}")
        } else {
            preferred
        }
    }

    pub fn bind_agent(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        share_root: bool,
    ) -> Result<Value, MessageError> {
        if !regex_is_match(r"^[a-zA-Z0-9_-]{1,160}$", agent_id) {
            return Err(MessageError::bad("Invalid Agent ID"));
        }
        let mut inner = self.lock();
        let run = inner
            .runs
            .get(id)
            .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
        if let (Some(existing_owner), Some(existing_agent)) = (
            &run.binding.agent_owner.clone(),
            &run.binding.agent_id.clone(),
        ) {
            if existing_owner != owner || existing_agent != agent_id {
                if !share_root {
                    return Err(MessageError::bad("该身份已由其他分身使用"));
                }
                let channel = run.binding.channel.clone();
                let root = run.binding.root.clone();
                self.claim_channel(&mut inner, &channel, &root)?;
                let run = inner.runs.get_mut(id).unwrap();
                if !Self::peer_present(&run.binding, owner, agent_id) {
                    run.binding
                        .peers
                        .push(json!({ "owner": owner, "agentId": agent_id }));
                }
                let owners = self.persist_run_and_notify(&mut inner, id);
                drop(inner);
                self.bump_owners(owners);
                return self.view(id);
            }
        }
        // First binding for a persona: create the scoped skill directory.
        if run.binding.agent_id.is_none() {
            let binding_snapshot = run.binding.clone();
            // Keep the full config shape; a 3-field projection would fail the
            // later `read_rules` version check and silently reset to defaults.
            let (config, prompt) = read_rules_raw(
                &binding_snapshot.root,
                binding_snapshot.rules_dir.as_deref(),
            )
            .or_else(|_| rules_defaults(&binding_snapshot.root))?;
            let preferred = format!(
                "{}/agents/{}{}",
                RULE_DIR,
                agent_id,
                if run.binding.channel == "feishu" {
                    "/feishu"
                } else {
                    ""
                }
            );
            let directory =
                Self::binding_rules_dir(&inner, &binding_snapshot.root, id, preferred, None);
            write_binding_rules(&binding_snapshot.root, &directory, &config, &prompt, true)?;
            inner.runs.get_mut(id).unwrap().binding.rules_dir = Some(directory);
        }
        let run = inner.runs.get_mut(id).unwrap();
        run.binding.agent_owner = Some(owner.to_string());
        run.binding.agent_id = Some(agent_id.to_string());
        super::rule_backup::remember(&self.home, &run.binding);
        let owners = self.persist_run_and_notify(&mut inner, id);
        drop(inner);
        self.bump_owners(owners);
        self.view(id)
    }

    /// Persists the run and the binding list and returns the owner hashes to
    /// wake. Callers drop the messaging guard before `bump_owners`, so the
    /// personas lock is never taken under the messaging lock.
    pub(crate) fn persist_run_and_notify(&self, inner: &mut Inner, id: &str) -> Vec<String> {
        if let Some(run) = inner.runs.get(id) {
            self.persist_run(run);
        }
        self.persist_bindings(inner);
        binding_owners(inner, id)
    }

    pub(crate) fn bump_owners(&self, owners: Vec<String>) {
        for owner in owners {
            self.personas.bump(&owner);
        }
    }

    pub fn set_agent_prompt(&self, owner: &str, agent_id: &str, prompt: &str) {
        let mut inner = self.lock();
        let touched: Vec<String> = inner
            .runs
            .values()
            .filter(|run| {
                run.binding.agent_owner.as_deref() == Some(owner)
                    && run.binding.agent_id.as_deref() == Some(agent_id)
            })
            .map(|run| run.binding.id.clone())
            .collect();
        for id in &touched {
            inner.runs.get_mut(id).unwrap().binding.agent_prompt = Some(prompt.to_string());
            if let Some(run) = inner.runs.get(id) {
                self.persist_run(run);
            }
        }
        self.persist_bindings(&inner);
        let mut owners: Vec<String> = touched
            .iter()
            .flat_map(|id| binding_owners(&inner, id))
            .collect();
        owners.sort();
        owners.dedup();
        drop(inner);
        self.bump_owners(owners);
    }

    /// Node `isAgentBusy`: a persona with queued inbound work is busy. Group
    /// work stays Node-only in this slice, so the per-agent work counter is
    /// always empty here and only queued jobs count.
    pub fn is_agent_busy(&self, owner: &str, agent_id: &str) -> bool {
        let inner = self.lock();
        inner.runs.values().any(|run| {
            run.binding.agent_owner.as_deref() == Some(owner)
                && run.binding.agent_id.as_deref() == Some(agent_id)
                && run.queues.values().any(|queue| !queue.is_empty())
        })
    }

    pub fn detach_agent(&self, owner: &str, agent_id: &str) {
        let ids: Vec<String> = {
            let inner = self.lock();
            inner.runs.keys().cloned().collect()
        };
        for id in ids {
            let dropped = {
                let mut inner = self.lock();
                let Some(run) = inner.runs.get_mut(&id) else {
                    continue;
                };
                run.binding.peers.retain(|peer| {
                    !(peer["owner"].as_str() == Some(owner)
                        && peer["agentId"].as_str() == Some(agent_id))
                });
                run.binding.agent_owner.as_deref() == Some(owner)
                    && run.binding.agent_id.as_deref() == Some(agent_id)
            };
            if dropped {
                self.stop(&id);
                let mut inner = self.lock();
                if let Some(run) = inner.runs.get_mut(&id) {
                    super::rule_backup::forget(&self.home, &run.binding);
                    run.binding.agent_owner = None;
                    run.binding.agent_id = None;
                    run.binding.agent_prompt = None;
                }
                inner.inbox.remove(&id);
                self.persist_run_and_notify(&mut inner, &id);
                self.save_inbox(&inner);
            }
        }
    }

    pub fn agent_bindings(&self, owner: &str, agent_id: &str) -> Vec<Value> {
        let persona_root = self.persona_root_of(owner, agent_id);
        let inner = self.lock();
        let mut rows: Vec<Value> = Vec::new();
        for run in inner.runs.values() {
            if !Self::has_agent_with(&run.binding, persona_root.as_deref(), owner, agent_id) {
                continue;
            }
            let mut view = self.binding_status_view(&inner, run);
            if matches!(run.binding.channel.as_str(), "dingtalk" | "feishu") {
                view["inboxMessageActionsVersion"] = json!(1);
            }
            if run.binding.channel == "feishu" {
                view["responder"] = json!(super::inbox::binding_responder(&view, owner, agent_id));
                if agent_id == "default-persona" {
                    view["feishuInboxHistoryVersion"] = json!(1);
                    view["feishuImageVersion"] = json!(1);
                    view["inboxOlderVersion"] = json!(1);
                }
            }
            if run.binding.channel == "dingtalk" {
                view["inboxReadReceiptsVersion"] = json!(1);
                view["inboxMessageAvatarsVersion"] = json!(1);
                if agent_id == "default-persona" {
                    view["inboxCatchupVersion"] = json!(1);
                }
                view["inboxReadVersion"] = json!(1);
                view["inboxReadPositionVersion"] = json!(1);
                view["inboxImageVersion"] = json!(1);
                view["inboxFilePreviewVersion"] = json!(1);
                view["inboxRefreshVersion"] = json!(1);
                view["inboxConversationRefreshVersion"] = json!(1);
                view["inboxOlderVersion"] = json!(1);
            }
            view["unreadScope"] = json!("all");
            view["groups"] = json!([]);
            view["unread"] = json!(inner
                .inbox
                .get(&run.binding.id)
                .map(|box_| box_
                    .messages
                    .iter()
                    .filter(|row| inbox_unread(
                        Some(box_),
                        row["conversation"].as_str().unwrap_or(""),
                        row
                    ))
                    .count())
                .unwrap_or(0));
            rows.push(view);
        }
        rows.sort_by_key(|view| match view["listening"].as_bool() {
            Some(true) => 0,
            Some(_) if view["enabled"].as_bool() == Some(true) => 1,
            _ => 2,
        });
        rows
    }

    pub(crate) fn binding_status_view(&self, inner: &Inner, run: &Runtime) -> Value {
        let mut view = run.binding.to_json();
        view["nicknameErrors"] = json!([]);
        view["transitioning"] = json!(run.starting);
        view["status"] = json!(run.status);
        view["error"] = json!(run.error);
        view["nextRetryAt"] = json!(run.next_retry_at);
        view["needsRepair"] = json!(run.status == "error");
        if run.status == "error" && run.error == super::rule_backup::MISSING {
            view["rebuildRulesVersion"] = json!(1);
        }
        view["accountConnected"] = json!(!run.identity.is_empty());
        view["listening"] = json!(run.status == "listening");
        view["autoReply"] = json!(run.binding.enabled);
        if run.binding.channel == "feishu" {
            run.feishu_live.describe(run, &mut view);
            view["lastPollAt"] = json!(run.last_poll_at);
        }
        let _ = inner;
        view
    }

    // -----------------------------------------------------------------------
    // Lifecycle: configure / connect / login
    // -----------------------------------------------------------------------

    pub(crate) fn configure_binding(
        &self,
        inner: &mut Inner,
        channel: &str,
        root: &str,
        profile: &str,
    ) -> Result<String, MessageError> {
        // Persona connects reuse the brain's saved rules; a valid root without
        // readable rules falls back to the defaults. New bindings never stop an
        // existing run, so the wake list stays empty here — persona flows wake
        // owners through their own save path.
        let (mut config, prompt) = rules_defaults(root).or_else(|error| {
            if !Path::new(root).is_absolute()
                || !std::fs::metadata(root).map(|m| m.is_dir()).unwrap_or(false)
            {
                Err(error)
            } else {
                Ok((default_config(), DEFAULT_PROMPT.to_string()))
            }
        })?;
        // A new Feishu account starts with the same scope as WeChat. Do not
        // reinterpret an existing allowlist or a saved account on reconnect.
        if channel == "feishu"
            && config["knowledge"] == json!([])
            && config.get("feishuExcludedDirectories").is_none()
        {
            config["feishuExcludedDirectories"] = json!([]);
        }
        let prompt = if channel == "dingtalk" && prompt == DEFAULT_PROMPT {
            DING_DEFAULT_PROMPT
        } else {
            &prompt
        };
        let (id, woke) = self.configure(inner, channel, root, profile, config, prompt)?;
        debug_assert!(woke.is_empty());
        let _ = woke;
        Ok(id)
    }

    pub(crate) fn new_runtime(binding: Binding) -> Runtime {
        Runtime {
            binding,
            status: "stopped".into(),
            error: String::new(),
            identity: String::new(),
            owns_identity: false,
            self_id: String::new(),
            since: now_ms(),
            subscriptions: String::new(),
            stop: None,
            generation: 0,
            listener_done: None,
            retrying: false,
            next_retry_at: None,
            starting: false,
            queues: HashMap::new(),
            active: HashMap::new(),
            receipts: Vec::new(),
            seen: Vec::new(),
            last_poll_at: None,
            feishu_live: Default::default(),
            wake: HashMap::new(),
            history: HashMap::new(),
            ding_history: Default::default(),
        }
    }
}

#[path = "lifecycle/auth.rs"]
mod auth;
#[path = "lifecycle/feishu_poll.rs"]
mod feishu_poll;
#[path = "lifecycle/runtime.rs"]
mod runtime;
#[cfg(test)]
pub(in crate::messaging) use feishu_poll::{feishu_in_window, feishu_search_start};
pub(crate) use feishu_poll::{feishu_poll_task, feishu_sweep};
use feishu_poll::{finish_feishu_poll, read_feishu_checkpoint};

pub(crate) fn channel_conflict(channel: &str, occupied: &str, root: String) -> Value {
    let confirmation_required = occupied != root;
    json!({
        "error": MessagingService::channel_conflict_message(channel, occupied, &root),
        "code": "CHANNEL_OCCUPIED",
        "channel": channel,
        "occupiedRoot": occupied,
        "requestedRoot": root,
        "confirmationRequired": confirmation_required,
    })
}

pub(crate) fn select_profile(value: &Value) -> Option<String> {
    let rows = value["profiles"].as_array()?;
    let current: Vec<&Value> = rows
        .iter()
        .filter(|row| row["current"].as_bool() == Some(true))
        .collect();
    if current.len() == 1 {
        return current[0]["id"].as_str().map(str::to_string);
    }
    if rows.len() == 1 {
        return rows[0]["id"].as_str().map(str::to_string);
    }
    None
}

// ---------------------------------------------------------------------------

// Free function so `decide_incoming` can stop a run without borrowing `self`.
pub(crate) fn halt_runtime(run: &mut Runtime) {
    run.feishu_live = Default::default();
    run.generation = run.generation.wrapping_add(1);
    run.retrying = false;
    run.next_retry_at = None;
    if let Some(stop) = run.stop.take() {
        stop.send_replace(true);
        drop(stop);
    }
    for queue in run.queues.values_mut() {
        while let Some(job) = queue.pop_front() {
            if let Some(receipt) = run
                .receipts
                .iter_mut()
                .find(|receipt| receipt["id"].as_str() == Some(job.receipt_id.as_str()))
            {
                receipt["state"] = json!("cancelled");
            }
        }
    }
    run.queues.clear();

    run.active.clear();
    run.status = "stopped".into();
    run.error = String::new();
}

/// Owner hashes attached to a binding: the bound persona owner plus peer
/// owners, deduplicated. The SSE wake list for personas watchers.
pub(crate) fn binding_owners(inner: &Inner, id: &str) -> Vec<String> {
    let mut owners: Vec<String> = Vec::new();
    if let Some(run) = inner.runs.get(id) {
        if let Some(owner) = &run.binding.agent_owner {
            owners.push(owner.clone());
        }
        for peer in &run.binding.peers {
            if let Some(owner) = peer["owner"].as_str() {
                owners.push(owner.to_string());
            }
        }
    }
    owners.sort();
    owners.dedup();
    owners
}
