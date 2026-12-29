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
        let b = &run.binding;
        if b.channel != "dingtalk"
            || b.root != root
            || b.profile != self.profile
            || b.agent_id.as_deref() != Some(self.agent)
            || b.agent_owner.is_none()
        {
            return Err(MessageError::bad("钉钉账号不属于此分身"));
        }
        if b.agent_owner.as_deref() == Some(self.owner) && self.previous.is_none() {
            return Ok(());
        }
        if b.agent_owner.as_deref() != self.previous
            || self.previous == Some(self.owner)
            || !MessagingService::peer_present(b, self.owner, self.agent)
            || b.enabled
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
        let b = &mut self.binding;
        b.peers.retain(|peer| {
            !(peer["agentId"] == agent && (peer["owner"] == owner || peer["owner"] == previous))
        });
        b.peers.push(json!({"owner":previous, "agentId":agent}));
        b.agent_owner = Some(owner.into());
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
                if agent_id == "default-persona" {
                    view["inboxCatchupVersion"] = json!(1);
                }
                view["inboxReadVersion"] = json!(1);
                view["inboxImageVersion"] = json!(1);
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

    /// Node `configure`: validate and persist one binding's rules, stopping a
    /// matching run first. Returns the binding id plus the persona owner hashes
    /// to wake when an existing run was stopped. Unlike Node `start`/`profiles`
    /// this never claims the channel path — it only rejects a foreign occupant.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn configure(
        &self,
        inner: &mut Inner,
        channel: &str,
        root_value: &str,
        profile: &str,
        config: Value,
        prompt: &str,
    ) -> Result<(String, Vec<String>), MessageError> {
        if inner.closed {
            return Err(MessageError::bad("Service closed"));
        }
        let root = valid_root(root_value)?;
        // Node checks the occupied path before the channel whitelist.
        if let Some(occupied) = inner.channel_paths.get(channel) {
            if occupied != &root {
                return Err(MessageError::occupied(channel_conflict(
                    channel,
                    occupied,
                    root.clone(),
                )));
            }
        }
        if channel != "dingtalk" && channel != "feishu" {
            return Err(MessageError::bad("Unknown channel"));
        }
        if !regex_is_match(r"^[^\s,:]+:[^\s,:]+$", profile) {
            return Err(MessageError::bad("Select a stable corpId:userId profile"));
        }
        let config = normalize_config(&config)?;
        if prompt.trim().is_empty() || prompt.chars().count() > 32_768 {
            return Err(MessageError::bad("Reply prompt required"));
        }
        for dir in config["knowledge"].as_array().cloned().unwrap_or_default() {
            if let Some(dir) = dir.as_str() {
                knowledge_directory_checked(&root, dir)?;
            }
        }
        let mut id = sha256_hex(&[
            root.as_bytes(),
            b"\0",
            if channel == "feishu" { b"feishu:" } else { b"" },
            profile.as_bytes(),
        ])[..32]
            .to_string();
        // A relocated binding keeps its ID, including inbox, receipts, cursors
        // and scheduled references. Its old path can later be used independently.
        if channel == "dingtalk" {
            if let Some(run) = inner.runs.values().find(|run| {
                run.binding.channel == channel
                    && run.binding.root == root
                    && run.binding.profile == profile
            }) {
                id.clone_from(&run.binding.id);
            } else if inner.runs.contains_key(&id) {
                id = uuid::Uuid::new_v4().simple().to_string();
            }
        }
        // Node stops an existing run before rewriting its rules and commits
        // that stop immediately.
        let woke = match inner.runs.get_mut(&id) {
            Some(existing) => {
                existing.binding.enabled = false;
                let released = if existing.owns_identity {
                    Some(existing.identity.clone())
                } else {
                    None
                };
                existing.identity = String::new();
                existing.owns_identity = false;
                halt_runtime(existing);
                if let Some(identity) = released {
                    inner.identities.remove(&identity);
                }
                self.persist_run_and_notify(inner, &id);
                binding_owners(inner, &id)
            }
            None => Vec::new(),
        };
        let directory = if channel == "feishu" {
            format!("{RULE_DIR}/feishu")
        } else {
            RULE_DIR.to_string()
        };
        let preferred = inner
            .runs
            .get(&id)
            .and_then(|run| run.binding.rules_dir.clone())
            .unwrap_or(directory);
        let new_channel = (!inner.runs.contains_key(&id)).then_some(channel);
        let rules_dir = Self::binding_rules_dir(inner, &root, &id, preferred, new_channel);
        write_binding_rules(&root, &rules_dir, &config, prompt, false)?;
        if !inner.runs.contains_key(&id) {
            let binding = Binding {
                channel: channel.to_string(),
                id: id.clone(),
                root: root.to_string(),
                profile: profile.to_string(),
                feishu_bot_reply_groups: Vec::new(),
                feishu_bot_mentions: Default::default(),
                enabled: false,
                agent_owner: None,
                agent_id: None,
                peers: Vec::new(),
                rules_dir: None,
                agent_prompt: None,
            };
            inner.runs.insert(id.clone(), Self::new_runtime(binding));
        }
        if let Some(run) = inner.runs.get_mut(&id) {
            run.binding.rules_dir = (rules_dir != RULE_DIR).then_some(rules_dir);
            super::rule_backup::remember(&self.home, &run.binding);
            run.history.clear();
            run.ding_history = Default::default();
        }
        self.persist_run_and_notify(inner, &id);
        Ok((id, woke))
    }

    pub(crate) async fn reuse_channel(
        self: &Arc<Self>,
        channel: &str,
        owner: &str,
        agent_id: &str,
        root: &str,
        prompt: &str,
    ) -> Result<Option<Value>, MessageError> {
        let shared = {
            let inner = self.lock();
            let mut matches = inner
                .runs
                .values()
                .filter(|run| {
                    run.binding.channel == channel
                        && run.binding.root == root
                        // A saved but not yet linked enterprise is also a
                        // candidate. Bind the sole choice or require selection.
                        && (channel == "dingtalk" || run.binding.agent_id.is_some())
                })
                .map(|run| run.binding.id.clone());
            let first = matches.next();
            if channel == "dingtalk" && matches.next().is_some() {
                return Err(MessageError::bad(
                    "Multiple DingTalk bindings; select the account in settings",
                ));
            }
            first
        };
        let Some(shared) = shared else {
            return Ok(None);
        };
        self.bind_agent(owner, agent_id, &shared, true)?;
        self.set_agent_prompt(owner, agent_id, prompt);
        if let Err(error) = self.start(&shared).await {
            let inner = self.lock();
            let reconnecting = inner
                .runs
                .get(&shared)
                .map(|run| run.status == "reconnecting")
                .unwrap_or(false);
            drop(inner);
            if !reconnecting {
                return Err(error);
            }
        }
        self.view(&shared).map(Some)
    }

    pub async fn connect_agent(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        root: &str,
        prompt: &str,
    ) -> Result<Value, MessageError> {
        let root = valid_root(root)?;
        {
            let mut inner = self.lock();
            self.claim_channel(&mut inner, "dingtalk", &root)?;
        }
        if let Some(shared) = self
            .reuse_channel("dingtalk", owner, agent_id, &root, prompt)
            .await?
        {
            return Ok(shared);
        }
        let binding_id = {
            let persona_root = self.persona_root_of(owner, agent_id);
            let inner = self.lock();
            let existing = inner
                .runs
                .values()
                .filter(|run| {
                    Self::has_agent_with(&run.binding, persona_root.as_deref(), owner, agent_id)
                        && run.binding.root == root
                        && run.binding.channel == "dingtalk"
                })
                .map(|run| run.binding.id.clone())
                .collect::<Vec<_>>();
            drop(inner);
            if existing.len() > 1 {
                return Err(MessageError::bad(
                    "Multiple DingTalk bindings; select the account in settings",
                ));
            }
            existing.into_iter().next()
        };
        let binding_id = match binding_id {
            Some(existing) => existing,
            None => {
                let profiles = dingtalk_profiles(&root).await?;
                let selected = select_profile(&profiles).ok_or_else(|| {
                    MessageError::bad("Select a current DingTalk CLI account before connecting")
                })?;
                let occupied = {
                    let inner = self.lock();
                    inner.runs.values().any(|run| {
                        run.binding.root == root
                            && run.binding.channel == "dingtalk"
                            && run.binding.profile == selected
                            && run.binding.agent_id.is_some()
                            && (run.binding.agent_owner.as_deref() != Some(owner)
                                || run.binding.agent_id.as_deref() != Some(agent_id))
                    })
                };
                if occupied {
                    if let Some(shared) = self
                        .reuse_channel("dingtalk", owner, agent_id, &root, prompt)
                        .await?
                    {
                        return Ok(shared);
                    }
                }
                let mut inner = self.lock();
                let existing_same = inner
                    .runs
                    .values()
                    .find(|run| {
                        run.binding.root == root
                            && run.binding.profile == selected
                            && run.binding.channel == "dingtalk"
                    })
                    .map(|run| run.binding.id.clone());
                let _ = self.claim_channel(&mut inner, "dingtalk", &root)?;
                let binding_id = if let Some(existing_same) = existing_same {
                    existing_same
                } else {
                    self.configure_binding(&mut inner, "dingtalk", &root, &selected)?
                };
                drop(inner);
                let _ = self.bind_agent(owner, agent_id, &binding_id, true)?;
                binding_id
            }
        };
        self.set_agent_prompt(owner, agent_id, prompt);
        if let Err(error) = self.start(&binding_id).await {
            let inner = self.lock();
            let reconnecting = inner
                .runs
                .get(&binding_id)
                .map(|run| run.status == "reconnecting")
                .unwrap_or(false);
            drop(inner);
            if !reconnecting {
                return Err(error);
            }
        }
        self.view(&binding_id)
    }

    pub async fn connect_feishu_agent(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        root: &str,
        prompt: &str,
    ) -> Result<Value, MessageError> {
        let root = valid_root(root)?;
        {
            let mut inner = self.lock();
            self.claim_channel(&mut inner, "feishu", &root)?;
        }
        if let Some(shared) = self
            .reuse_channel("feishu", owner, agent_id, &root, prompt)
            .await?
        {
            return Ok(shared);
        }
        let binding_id = {
            let existing = {
                let inner = self.lock();
                inner
                    .runs
                    .values()
                    .find(|run| {
                        run.binding.channel == "feishu"
                            && run.binding.agent_owner.as_deref() == Some(owner)
                            && run.binding.agent_id.as_deref() == Some(agent_id)
                            && run.binding.root == root
                    })
                    .map(|run| run.binding.id.clone())
            };
            let binding_id = match existing {
                Some(existing) => existing,
                None => {
                    let (id, _self) = feishu_identity(&root, None).await.map_err(|error| {
                        let mut failure = MessageError::bad(error.message);
                        if failure.message == FEISHU_NOT_CONFIGURED {
                            failure.code = Some("FEISHU_NOT_CONFIGURED");
                        }
                        failure
                    })?;
                    let mut inner = self.lock();
                    let same = inner
                        .runs
                        .values()
                        .find(|run| {
                            run.binding.channel == "feishu"
                                && run.binding.root == root
                                && run.binding.profile == id
                        })
                        .map(|run| run.binding.id.clone());
                    let _ = self.claim_channel(&mut inner, "feishu", &root)?;
                    if let Some(same) = same {
                        same
                    } else {
                        self.configure_binding(&mut inner, "feishu", &root, &id)?
                    }
                }
            };
            let _ = self.bind_agent(owner, agent_id, &binding_id, true)?;
            binding_id
        };
        self.set_agent_prompt(owner, agent_id, prompt);
        if let Err(error) = self.start(&binding_id).await {
            let inner = self.lock();
            let reconnecting = inner
                .runs
                .get(&binding_id)
                .map(|run| run.status == "reconnecting")
                .unwrap_or(false);
            drop(inner);
            if !reconnecting {
                return Err(error);
            }
        }
        self.view(&binding_id)
    }

    /// Additional enterprises are authorized independently of connect_agent:
    /// connecting would reuse a running listener or start the default identity.
    pub(crate) async fn authorize_dingtalk(
        &self,
        owner: &str,
        agent_id: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let _gate = self
            .login_gate
            .try_lock()
            .map_err(|_| MessageError::bad("已有钉钉授权正在进行，请完成后刷新账号列表"))?;
        let target = match input.get("profile") {
            None => None,
            Some(Value::String(id)) if regex_is_match(r"^[^\s,:]+:[^\s,:]+$", id) => {
                Some(id.as_str())
            }
            _ => return Err(MessageError::bad("请选择有效的钉钉账号")),
        };
        let current_root = || {
            let raw = self
                .personas
                .agent_root(owner, agent_id)
                .unwrap_or_default();
            valid_root(&raw)
        };
        let root = current_root()?;
        let verify = || {
            if current_root()? != root {
                return Err(MessageError::bad("第二大脑已切换，请重新打开钉钉设置"));
            }
            let mut inner = self.lock();
            if inner.closed {
                return Err(MessageError::bad("Service closed"));
            }
            if let Some(profile) = target {
                let linked = inner.runs.values().any(|run| {
                    let b = &run.binding;
                    b.root == root
                        && b.channel == "dingtalk"
                        && b.profile == profile
                        && ((b.agent_owner.as_deref() == Some(owner)
                            && b.agent_id.as_deref() == Some(agent_id))
                            || Self::peer_present(b, owner, agent_id))
                });
                if !linked {
                    return Err(MessageError::bad("钉钉账号不属于此分身"));
                }
            }
            self.claim_channel(&mut inner, "dingtalk", &root)?;
            Ok(())
        };
        verify()?;
        let before = dingtalk_profiles(&root).await?;
        verify()?;
        login_dws(&root, target).await?;
        let mut after = dingtalk_profiles(&root).await?;
        verify()?;
        let old_ids: HashSet<_> = before["profiles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["id"].as_str())
            .collect();
        let profiles = after["profiles"]
            .as_array()
            .ok_or_else(|| MessageError::bad("无法确认钉钉授权结果，请刷新账号列表"))?;
        if target.is_some_and(|id| !profiles.iter().any(|row| row["id"] == id)) {
            return Err(MessageError::bad("授权结果与所选钉钉账号不一致"));
        }
        let added: Vec<_> = profiles
            .iter()
            .filter_map(|row| row["id"].as_str())
            .filter(|id| !old_ids.contains(id))
            .collect();
        after["added"] = json!(added);
        Ok(after)
    }

    pub async fn login_agent(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        root: &str,
        prompt: &str,
    ) -> Result<Value, MessageError> {
        let root = valid_root(root)?;
        {
            let mut inner = self.lock();
            self.claim_channel(&mut inner, "dingtalk", &root)?;
        }
        let _gate = self.login_gate.lock().await;
        let profile = {
            let persona_root = self.persona_root_of(owner, agent_id);
            let inner = self.lock();
            let existing = inner
                .runs
                .values()
                .filter(|run| {
                    Self::has_agent_with(&run.binding, persona_root.as_deref(), owner, agent_id)
                        && run.binding.root == root
                        && run.binding.channel == "dingtalk"
                })
                .map(|run| run.binding.profile.clone())
                .collect::<Vec<_>>();
            drop(inner);
            if existing.len() > 1 {
                return Err(MessageError::bad(
                    "Multiple DingTalk bindings; select the account in settings",
                ));
            }
            existing.into_iter().next()
        };
        login_dws(&root, profile.as_deref()).await?;
        self.connect_agent(owner, agent_id, &root, prompt).await
    }

    // -----------------------------------------------------------------------
    // Lifecycle: start / stop / reconnect / listeners
    // -----------------------------------------------------------------------

    pub async fn start(self: &Arc<Self>, id: &str) -> Result<(), MessageError> {
        self.start_generation(id, None, true, None).await
    }

    pub(crate) async fn start_passive(self: &Arc<Self>, id: &str) -> Result<(), MessageError> {
        self.start_generation(id, None, false, None).await
    }

    pub(crate) async fn start_dingtalk_for_persona(
        self: &Arc<Self>,
        owner: &str,
        agent: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let id = input["binding"].as_str().unwrap_or_default();
        let request = DingStart {
            owner,
            agent,
            profile: input["profile"].as_str().unwrap_or_default(),
            previous: input["confirmedPreviousOwner"].as_str(),
        };
        self.start_generation(id, None, true, Some(request)).await?;
        self.view(id)
    }

    pub(super) async fn restart_migrated(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
    ) -> Result<(), MessageError> {
        let binding = self
            .lock()
            .runs
            .get(id)
            .map(|run| run.binding.clone())
            .ok_or_else(|| MessageError::bad("钉钉绑定已失效"))?;
        let actor = DingStart {
            owner: binding.agent_owner.as_deref().unwrap_or_default(),
            agent: binding.agent_id.as_deref().unwrap_or_default(),
            profile: &binding.profile,
            previous: None,
        };
        self.start_generation(id, Some(generation), true, Some(actor))
            .await
    }

    async fn start_generation(
        self: &Arc<Self>,
        id: &str,
        expected: Option<u64>,
        clear_stale_subscriptions: bool,
        responder: Option<DingStart<'_>>,
    ) -> Result<(), MessageError> {
        // A replacement must wait for the previous consumers to be reaped.
        // stop() remains synchronous and can cancel a start waiting for ready.
        let start = self.start_gate.clone().lock_owned().await;
        // Resolve the caller before locking messaging, never from request data.
        let identity = if let Some(ref actor) = responder {
            if self.presence.owner_client(actor.owner).is_none() {
                return Err(MessageError::bad("需要登录 AIChat"));
            }
            let root = self
                .personas
                .agent_root(actor.owner, actor.agent)
                .filter(|root| !root.is_empty())
                .ok_or_else(|| MessageError::bad("请先为第二大脑选择本机目录"))?;
            let prompt = self
                .personas
                .persona_prompt(actor.owner, actor.agent)
                .unwrap_or_default();
            Some((root, prompt))
        } else {
            None
        };
        let (generation, previous) = {
            let mut inner = self.lock();
            if inner.closed {
                return Err(MessageError::bad("Service closed"));
            }
            let (channel, root) = match inner.runs.get(id) {
                Some(run) => {
                    // A queued resume must respect a stop while another account was starting.
                    if (!clear_stale_subscriptions && !run.binding.enabled)
                        || expected.is_some_and(|generation| generation != run.generation)
                    {
                        return Ok(());
                    }
                    if let (Some(actor), Some((root, _))) = (&responder, &identity) {
                        actor.check(run, root)?;
                    }
                    if run.starting || run.status == "listening" {
                        return Ok(());
                    }
                    (run.binding.channel.clone(), run.binding.root.clone())
                }
                None => return Err(MessageError::bad("Messaging configuration not found")),
            };
            let target = &inner.runs[id].binding;
            if let Some(other) = inner
                .runs
                .values()
                .find(|other| {
                    other.binding.id != *id
                        && other.binding.channel == channel
                        && (other.binding.root != root
                            || other.binding.listener_slot() == target.listener_slot())
                        && (other.binding.enabled || other.starting)
                })
                .map(|other| other.binding.root.clone())
            {
                let conflict = channel_conflict(&channel, &other, root.clone());
                if let Some(run) = inner.runs.get_mut(id) {
                    run.starting = false;
                }
                self.persist_bindings(&inner);
                return Err(MessageError::occupied(conflict));
            }
            self.claim_channel(&mut inner, &channel, &root)?;
            let binding = &inner.runs[id].binding;
            let current = binding.rules_dir.as_deref().unwrap_or(RULE_DIR);
            let directory = Self::binding_rules_dir(&inner, &root, id, current.to_string(), None);
            if directory != current {
                let (config, prompt) = read_rules_raw(&root, Some(current))?;
                write_binding_rules(&root, &directory, &config, &prompt, false)?;
                inner.runs.get_mut(id).unwrap().binding.rules_dir = Some(directory);
            }
            let (generation, previous) = if let Some(run) = inner.runs.get_mut(id) {
                if let (Some(actor), Some((_, prompt))) = (responder, identity) {
                    actor.activate(run, prompt);
                }
                run.generation = run.generation.wrapping_add(1);
                run.retrying = false;
                run.next_retry_at = None;
                run.binding.enabled = true;
                run.starting = true;
                run.status = "connecting".into();
                run.error = String::new();
                (run.generation, run.listener_done.take())
            } else {
                unreachable!()
            };
            let slot = inner.runs[id].binding.listener_slot();
            let mut completions: Vec<_> = inner
                .runs
                .values()
                // Only a replacement must wait for old children. A live
                // listener for a different company should never exit here.
                .filter(|run| run.binding.listener_slot() == slot)
                .filter_map(|run| run.listener_done.clone())
                .collect();
            completions.extend(previous);
            self.persist_bindings(&inner);
            (generation, completions)
        };
        // Once connecting is persisted, the helper owns the transition. A page
        // reload or request timeout must not leave starting=true indefinitely.
        // A real Stop still invalidates the generation and signals the children.
        let service = Arc::clone(self);
        let binding = id.to_owned();
        tokio::spawn(async move {
            let _gate = start;
            service
                .finish_start(&binding, generation, clear_stale_subscriptions, previous)
                .await
        })
        .await
        .map_err(|_| MessageError::bad("Listener startup interrupted"))?
    }

    async fn finish_start(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
        clear_stale_subscriptions: bool,
        previous: Vec<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<(), MessageError> {
        for mut done in previous {
            loop {
                let finished = *done.borrow();
                if finished || done.changed().await.is_err() {
                    break;
                }
            }
        }
        self.persist_all_snapshot();
        // Keep the provider startup future out of the HTTP handler's poll frame.
        let result = Box::pin(self.start_run(id, generation, clear_stale_subscriptions)).await;
        let mut inner = self.lock();
        if let Some(run) = inner.runs.get_mut(id) {
            if run.generation != generation {
                run.starting = false;
                return Ok(());
            }
            run.starting = false;
        }
        if let Err(error) = result {
            let closed = inner.closed;
            let occupied = error.code == Some(DINGTALK_LISTENER_OCCUPIED);
            let needs_repair = error.message == FEISHU_MONTH_LIMIT
                || needs_repair_text(&error.message)
                || inner.runs.get(id).is_some_and(|run| {
                    read_rules(&run.binding.root, run.binding.rules_dir.as_deref()).is_err()
                });
            let mut released = None;
            if let Some(run) = inner.runs.get_mut(id) {
                if !run.binding.enabled || closed {
                    return Ok(());
                }
                if run.owns_identity {
                    released = Some(run.identity.clone());
                }
                run.identity = String::new();
                run.owns_identity = false;
                if occupied {
                    // Passive retries cannot clear subscriptions. Leave only this
                    // binding off until the user explicitly starts it again.
                    run.binding.enabled = false;
                    halt_runtime(run);
                } else if needs_repair {
                    run.status = "error".into();
                }
                run.error = error.message.clone();
            }
            if let Some(identity) = released {
                inner.identities.remove(&identity);
            }
            if !occupied && !needs_repair {
                drop(inner);
                self.schedule_reconnect(id);
                return Err(error);
            }
            let owners = self.persist_run_and_notify(&mut inner, id);
            drop(inner);
            self.bump_owners(owners);
            return Err(error);
        }
        let owners = self.persist_run_and_notify(&mut inner, id);
        drop(inner);
        self.bump_owners(owners);
        Ok(())
    }

    pub(crate) fn persist_all_snapshot(&self) {
        let inner = self.lock();
        self.persist_bindings(&inner);
    }

    pub(crate) async fn start_run(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
        clear_stale_subscriptions: bool,
    ) -> Result<(), MessageError> {
        let (binding, rules) = {
            let inner = self.lock();
            Self::assert_exists(&inner, id)?;
            let run = inner.runs.get(id).unwrap();
            if inner.closed || !run.binding.enabled || run.generation != generation {
                return Ok(());
            }
            super::rule_backup::ensure(&self.home, &inner, &run.binding)?;
            let rules = read_rules(&run.binding.root, run.binding.rules_dir.as_deref())?;
            super::rule_backup::remember(&self.home, &run.binding);
            (run.binding.clone(), Some(rules))
        };
        let binding_id = binding.id.clone();
        let all_groups = Self::has_available_agent(&binding, &self.personas.lock().rows);
        if binding.channel == "feishu" {
            let (identity, self_open_id) =
                feishu_identity_checked(&binding.root, &binding.profile).await?;
            {
                let mut inner = self.lock();
                let run = inner.runs.get(&binding_id).unwrap();
                if !run.binding.enabled || inner.closed || run.generation != generation {
                    return Ok(());
                }
                let identity_key = format!("feishu:{identity}");
                if inner.identities.contains(&identity_key) {
                    return Err(MessageError::bad("This account already has a listener"));
                }
                inner.identities.insert(identity_key.clone());
                let run = inner.runs.get_mut(&binding_id).unwrap();
                run.identity = identity_key;
                run.owns_identity = true;
                run.self_id = self_open_id;
                // A restored search cursor can predate this listener. Import that
                // backlog without treating it as a new request for the agent.
                run.since = now_ms();
                run.feishu_live = Default::default();
                if let Some(rules) = &rules {
                    run.subscriptions = subscription_key(&rules.0, all_groups);
                }
                run.status = "connecting".into();
            }
            let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
            let (done_tx, done_rx) = tokio::sync::watch::channel(false);
            {
                let mut inner = self.lock();
                if inner.closed {
                    return Ok(());
                }
                if let Some(run) = inner.runs.get_mut(&binding_id) {
                    if !run.binding.enabled || run.generation != generation {
                        return Ok(());
                    }
                    run.stop = Some(stop_tx);
                    run.listener_done = Some(done_rx);
                }
            }
            let cursor_path = self.home.join(format!("{binding_id}.cursor.json"));
            let mut checkpoint = read_feishu_checkpoint(&cursor_path);
            // Always verify personal reception before starting event hints.
            let first = tokio::select! {
                biased;
                _ = listener_stopped(&mut stop_rx) => None,
                result = feishu_sweep(self, &binding_id, generation, &binding.root, &binding.profile, &mut checkpoint, &cursor_path) => Some(result),
            };
            if !matches!(first, Some(Ok(()))) {
                finish_feishu_poll(self, &binding_id, generation);
                let _ = done_tx.send(true);
                return match first {
                    Some(Err(error)) => Err(MessageError::bad(error)),
                    _ => Ok(()),
                };
            }
            {
                let mut inner = self.lock();
                if inner.closed
                    || inner
                        .runs
                        .get(&binding_id)
                        .is_none_or(|run| !run.binding.enabled || run.generation != generation)
                {
                    let _ = done_tx.send(true);
                    return Ok(());
                }
                if let Some(run) = inner.runs.get_mut(&binding_id) {
                    run.status = "listening".into();
                    run.retrying = false;
                    run.error = String::new();
                }
            }
            let owners = {
                let mut inner = self.lock();
                self.persist_run_and_notify(&mut inner, id)
            };
            self.bump_owners(owners);
            tokio::spawn(feishu_poll_task(
                self.clone(),
                binding_id,
                generation,
                checkpoint,
                cursor_path,
                stop_rx,
                done_tx,
            ));
            return Ok(());
        }

        // DingTalk: verify identity, converge stale remote IM subscription cleanup
        // on explicit connect when no local consumer is running, then spawn the
        // ndjson listener farm (with bounded in-request retries for transient
        // listener startup blips on explicit connect).
        let is_cancelled = || {
            let inner = self.lock();
            inner.closed
                || inner
                    .runs
                    .get(&binding_id)
                    .is_none_or(|run| !run.binding.enabled || run.generation != generation)
        };
        let max_connect_attempts: usize = if clear_stale_subscriptions { 3 } else { 1 };
        let config = rules
            .as_ref()
            .map(|(config, _prompt)| config.clone())
            .unwrap_or_default();
        let program = resolve_dws().map_err(|error| MessageError::bad(error.message.clone()))?;
        let sets = listener_args(&config, all_groups);
        let mut connect_attempt = 0usize;
        let (children, stop_tx, done_tx) = loop {
            if is_cancelled() {
                return Ok(());
            }
            let mut status = dingtalk_status(&binding.root, &binding.profile).await?;
            if !dingtalk_identity_matches(&status, &binding.profile) {
                return Err(MessageError::bad(
                    "DWS identity does not match configured profile",
                ));
            }
            // After reaping our own partially-failed child on a prior attempt,
            // give the local DWS bus one brief settle window to clear that pipe.
            if connect_attempt > 0 && dingtalk_has_local_bus_conflict(&status) {
                tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                if is_cancelled() {
                    return Ok(());
                }
                status = dingtalk_status(&binding.root, &binding.profile).await?;
                if !dingtalk_identity_matches(&status, &binding.profile) {
                    return Err(MessageError::bad(
                        "DWS identity does not match configured profile",
                    ));
                }
            }
            if dingtalk_has_local_bus_conflict(&status) {
                return Err(dingtalk_listener_occupied());
            }
            if clear_stale_subscriptions && dingtalk_has_blocking_subscriptions(&status) {
                const SETTLE_DELAYS_MS: [u64; 3] = [0, 600, 1000];
                for delay_ms in SETTLE_DELAYS_MS {
                    let stale_ids = dingtalk_stale_im_subscription_ids(&status);
                    if stale_ids.is_empty() {
                        break;
                    }
                    for sub_id in &stale_ids {
                        if is_cancelled() {
                            return Ok(());
                        }
                        if let Err(error) =
                            dingtalk_stop_subscription(&binding.root, &binding.profile, sub_id)
                                .await
                        {
                            if needs_repair_text(&error.message)
                                || MessageError::needs_login(&error)
                            {
                                return Err(error);
                            }
                        }
                    }
                    if delay_ms > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    if is_cancelled() {
                        return Ok(());
                    }
                    status = dingtalk_status(&binding.root, &binding.profile).await?;
                    if !dingtalk_identity_matches(&status, &binding.profile) {
                        return Err(MessageError::bad(
                            "DWS identity does not match configured profile",
                        ));
                    }
                    if dingtalk_has_local_bus_conflict(&status)
                        || !dingtalk_has_blocking_subscriptions(&status)
                    {
                        break;
                    }
                }
            }
            if dingtalk_has_local_bus_conflict(&status)
                || dingtalk_has_blocking_subscriptions(&status)
            {
                return Err(dingtalk_listener_occupied());
            }
            // Some DWS versions only expose the organization's user ID.
            // Direct messages also need a verified open ID before the first event.
            let open_id =
                super::refresh::history_self(&binding.root, &binding.profile, &status).await?;
            {
                let mut guard = self.lock();
                let inner: &mut Inner = &mut guard;
                let run = inner.runs.get(&binding_id).unwrap();
                if !run.binding.enabled || inner.closed || run.generation != generation {
                    return Ok(());
                }
                if inner.identities.contains(&binding.profile) {
                    return Err(MessageError::bad("This account already has a listener"));
                }
                self.repair_ding_direct(inner, &binding_id, &open_id);
                let run = inner.runs.get_mut(&binding_id).unwrap();
                inner.identities.insert(binding.profile.clone());
                run.owns_identity = true;
                run.identity = binding.profile.clone();
                run.self_id = open_id;
                run.since = now_ms();
                if let Some(rules) = &rules {
                    run.subscriptions = subscription_key(&rules.0, all_groups);
                }
                run.status = "connecting".into();
            }
            let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
            let (done_tx, done_rx) = tokio::sync::watch::channel(false);
            {
                let mut inner = self.lock();
                if inner.closed {
                    return Ok(());
                }
                let run = inner.runs.get_mut(id).unwrap();
                if run.generation != generation || !run.binding.enabled {
                    return Ok(());
                }
                run.stop = Some(stop_tx.clone());
                run.listener_done = Some(done_rx);
            }
            match start_listener_children(
                &program,
                &sets,
                &binding.profile,
                &binding.root,
                &mut stop_rx,
            )
            .await
            {
                Ok(children) => break (children, stop_tx, done_tx),
                Err(error) => {
                    let _ = done_tx.send(true);
                    let retryable = clear_stale_subscriptions
                        && connect_attempt + 1 < max_connect_attempts
                        && !is_cancelled()
                        && error.message != "Start cancelled"
                        && !needs_repair_text(&error.message)
                        && !MessageError::needs_login(&error);
                    if !retryable {
                        return Err(error);
                    }
                    {
                        let mut guard = self.lock();
                        let inner: &mut Inner = &mut guard;
                        if let Some(run) = inner.runs.get_mut(&binding_id) {
                            if run.generation == generation && run.owns_identity {
                                let owned = std::mem::take(&mut run.identity);
                                run.owns_identity = false;
                                run.stop = None;
                                run.listener_done = None;
                                inner.identities.remove(&owned);
                            }
                        }
                    }
                    connect_attempt += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(
                        800 * connect_attempt as u64,
                    ))
                    .await;
                }
            }
        };
        {
            let outcome = {
                let mut guard = self.lock();
                let inner: &mut Inner = &mut guard;
                match inner.runs.get_mut(&binding_id) {
                    None => Some(()),
                    Some(run) => {
                        if !run.binding.enabled || inner.closed || run.generation != generation {
                            Some(())
                        } else {
                            run.status = "listening".into();
                            run.retrying = false;
                            run.error = String::new();
                            None
                        }
                    }
                }
            };
            if let Some(()) = outcome {
                reap_listener_children(children).await;
                let _ = done_tx.send(true);
                return Ok(());
            }
        }
        let owners = {
            let mut inner = self.lock();
            self.persist_run_and_notify(&mut inner, &binding_id)
        };
        self.bump_owners(owners);
        tokio::spawn(supervise_listeners(
            Arc::clone(self),
            binding_id,
            generation,
            children,
            stop_tx,
            done_tx,
        ));
        Ok(())
    }

    pub fn stop(&self, id: &str) {
        let mut inner = self.lock();
        let Some(run) = inner.runs.get_mut(id) else {
            return;
        };
        run.binding.enabled = false;
        let released = if run.owns_identity {
            Some(run.identity.clone())
        } else {
            None
        };
        run.identity = String::new();
        run.owns_identity = false;
        halt_runtime(run);
        if let Some(identity) = released {
            inner.identities.remove(&identity);
        }
        let owners = self.persist_run_and_notify(&mut inner, id);
        drop(inner);
        self.bump_owners(owners);
    }

    pub async fn disconnected(self: &Arc<Self>, id: &str, error: &str) {
        self.disconnected_generation(id, error, None).await;
    }

    pub(crate) async fn disconnected_generation(
        self: &Arc<Self>,
        id: &str,
        error: &str,
        generation: Option<u64>,
    ) {
        let current_generation = {
            let mut guard = self.lock();
            let inner: &mut Inner = &mut guard;
            if inner.closed {
                return;
            }
            let Some(run) = inner.runs.get_mut(id) else {
                return;
            };
            if !run.binding.enabled || generation.is_some_and(|value| value != run.generation) {
                return;
            }
            if run.owns_identity {
                inner.identities.remove(&run.identity);
            }
            if let Some(stop) = run.stop.take() {
                stop.send_replace(true);
            }
            run.identity = String::new();
            run.owns_identity = false;
            run.error = error.to_string();
            run.generation
        };
        self.schedule_reconnect_generation(id, Some(current_generation));
    }

    /// Shutdown preserves the saved auto-reply preference, while ensuring no
    /// owned DingTalk consumer survives a graceful daemon exit.
    pub async fn close(&self) {
        {
            let mut inner = self.lock();
            inner.closed = true;
            for run in inner.runs.values_mut() {
                halt_runtime(run);
            }
        }
        self.metadata_gate.close();
        let _start = self.start_gate.lock().await;
        let completions: Vec<_> = self
            .lock()
            .runs
            .values()
            .filter_map(|run| run.listener_done.clone())
            .collect();
        for mut done in completions {
            loop {
                let finished = *done.borrow();
                if finished || done.changed().await.is_err() {
                    break;
                }
            }
        }
    }

    pub(crate) fn schedule_reconnect(self: &Arc<Self>, id: &str) {
        self.schedule_reconnect_generation(id, None);
    }

    fn schedule_reconnect_generation(self: &Arc<Self>, id: &str, expected: Option<u64>) {
        let generation = {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            let Some(run) = inner.runs.get_mut(id) else {
                return;
            };
            if !run.binding.enabled
                || run.retrying
                || expected.is_some_and(|generation| generation != run.generation)
            {
                return;
            }
            run.retrying = true;
            run.status = "reconnecting".into();
            run.next_retry_at = Some(now_ms() + RECONNECT_DELAY);
            run.generation
        };
        tokio::spawn(reconnect_task(Arc::clone(self), id.to_string(), generation));
        let mut inner = self.lock();
        let owners = self.persist_run_and_notify(&mut inner, id);
        drop(inner);
        self.bump_owners(owners);
    }
} // end impl MessagingService (Part 7/8)

// ---------------------------------------------------------------------------
// Background tasks: reconnect, Feishu polling, pump
// ---------------------------------------------------------------------------

pub(crate) async fn reconnect_task(service: Arc<MessagingService>, id: String, generation: u64) {
    tokio::time::sleep(std::time::Duration::from_millis(RECONNECT_DELAY as u64)).await;
    {
        let mut inner = service.lock();
        let Some(run) = inner.runs.get_mut(&id) else {
            return;
        };
        if run.generation != generation {
            return;
        }
        run.retrying = false;
        run.next_retry_at = None;
        if !run.binding.enabled {
            return;
        }
    }
    let _ = service
        .start_generation(&id, Some(generation), false, None)
        .await;
}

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

pub(crate) async fn feishu_poll_task(
    service: Arc<MessagingService>,
    binding_id: String,
    generation: u64,
    mut checkpoint: FeishuCheckpoint,
    cursor_path: PathBuf,
    mut stop: tokio::sync::watch::Receiver<bool>,
    done: tokio::sync::watch::Sender<bool>,
) {
    use super::feishu_live as live;
    use std::time::Duration;
    use tokio::time::Instant;
    let (hint_tx, mut hints) = tokio::sync::mpsc::channel(1);
    let (end_events, event_stop) = tokio::sync::watch::channel(false);
    let events = tokio::spawn(live::events(
        service.clone(),
        binding_id.clone(),
        generation,
        hint_tx,
        event_stop,
    ));
    let mut next = Instant::now() + live::poll_delay(checkpoint.window.is_some(), None, now_ms());
    let mut group_cursor = 0;
    let mut group_retry = HashMap::<String, Instant>::new();
    let mut failures = 0u32;
    loop {
        let hint = tokio::select! {
            biased;
            _ = listener_stopped(&mut stop) => break,
            _ = tokio::time::sleep_until(next) => None,
            Some(group) = hints.recv(), if failures == 0 => Some(group),
        };
        if *stop.borrow() {
            break;
        }
        let (root, profile, group) = {
            let inner = service.lock();
            match inner.runs.get(&binding_id) {
                Some(run)
                    if run.generation == generation && run.binding.enabled && !inner.closed =>
                {
                    let group = hint.clone().or_else(|| {
                        if checkpoint.window.is_some() {
                            return None;
                        }
                        live::next_group(&run.binding.feishu_bot_reply_groups, &mut group_cursor)
                    });
                    (run.binding.root.clone(), run.binding.profile.clone(), group)
                }
                _ => break,
            }
        };
        let wake = hint.is_some();
        group_retry.retain(|_, until| *until > Instant::now());
        let group = group.filter(|g| !group_retry.contains_key(g));
        if wake && group.is_none() {
            continue;
        }
        let window_end = checkpoint.window.as_ref().and_then(|w| w["end"].as_i64());
        let work = async {
            let (_, user) = feishu_identity(&root, Some(&profile))
                .await
                .map_err(|e| e.message)?;
            let since = checkpoint.since;
            let search = async {
                if wake {
                    return Ok(());
                }
                feishu_search_page(
                    &service,
                    &binding_id,
                    generation,
                    &root,
                    &profile,
                    &user,
                    &mut checkpoint,
                    &cursor_path,
                )
                .await
            };
            let groups = async {
                if let Some(g) = group {
                    let success = tokio::time::timeout(
                        Duration::from_secs(5),
                        live::group_page(&service, &binding_id, generation, &g, since),
                    )
                    .await
                    .unwrap_or(false);
                    group_retry.insert(
                        g,
                        Instant::now() + Duration::from_secs(if success { 1 } else { 60 }),
                    );
                }
            };
            let (result, ()) = tokio::join!(search, groups);
            result
        };
        let outcome: Result<(), String> = tokio::select! {
            biased;
            _ = listener_stopped(&mut stop) => break,
            result = work => result,
        };
        match outcome {
            Ok(()) => {
                if !wake {
                    next = Instant::now()
                        + live::poll_delay(checkpoint.window.is_some(), window_end, now_ms());
                }
                if failures > 0 {
                    failures = 0;
                    live::backoff(&service, &binding_id, generation, 0);
                }
            }
            Err(message) => {
                if *stop.borrow() {
                    break;
                }
                let retry = if message == FEISHU_MONTH_LIMIT {
                    None
                } else if message == FEISHU_RATE_LIMIT {
                    Some(600u64 << failures.min(2))
                } else if message == "Feishu login required" && failures == 0 {
                    Some(5)
                } else if !needs_repair_text(&message) && failures < 3 {
                    Some([10, 30, 60][failures as usize])
                } else {
                    None
                };
                if let Some(seconds) = retry {
                    failures += 1;
                    next = Instant::now() + Duration::from_secs(seconds);
                    live::backoff(&service, &binding_id, generation, seconds * 1000);
                    continue;
                }
                if message == FEISHU_MONTH_LIMIT || needs_repair_text(&message) {
                    let mut guard = service.lock();
                    let inner: &mut Inner = &mut guard;
                    if inner.closed
                        || inner
                            .runs
                            .get(&binding_id)
                            .is_none_or(|run| run.generation != generation || !run.binding.enabled)
                    {
                        break;
                    }
                    let (identity, owns) = match inner.runs.get(&binding_id) {
                        Some(run) => (run.identity.clone(), run.owns_identity),
                        None => break,
                    };
                    if let Some(run) = inner.runs.get_mut(&binding_id) {
                        run.status = "error".into();
                        run.error = message.clone();
                        run.owns_identity = false;
                        run.identity = String::new();
                    }
                    if owns {
                        inner.identities.remove(&identity);
                    }
                    let owners = service.persist_run_and_notify(&mut guard, &binding_id);
                    drop(guard);
                    service.bump_owners(owners);
                    break;
                }
                {
                    let mut inner = service.lock();
                    if let Some(run) = inner.runs.get_mut(&binding_id) {
                        if run.generation != generation || !run.binding.enabled {
                            break;
                        }
                        run.status = "listening-tick".into();
                    }
                }
                service
                    .disconnected_generation(&binding_id, "Listener disconnected", Some(generation))
                    .await;
                break;
            }
        }
    }
    end_events.send_replace(true);
    let _ = events.await;
    finish_feishu_poll(&service, &binding_id, generation);
    let _ = done.send(true);
}

fn finish_feishu_poll(service: &MessagingService, binding_id: &str, generation: u64) {
    let mut inner = service.lock();
    if let Some(run) = inner.runs.get_mut(binding_id) {
        if run.generation != generation {
            return;
        }
        run.stop = None;
        if run.status == "listening" || run.status == "listening-tick" {
            run.status = "stopped".into();
        }
    }
}

fn read_feishu_checkpoint(cursor_path: &Path) -> FeishuCheckpoint {
    let mut parsed = FeishuCheckpoint {
        since: now_ms(),
        window: None,
    };
    if let Ok(text) = std::fs::read_to_string(cursor_path) {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            if let Some(since) = value["since"].as_i64() {
                parsed.since = since;
            }
            parsed.window = value.get("window").cloned().filter(Value::is_object);
        }
    }
    parsed
}

fn save_feishu_checkpoint(
    service: &MessagingService,
    binding_id: &str,
    generation: u64,
    checkpoint: &FeishuCheckpoint,
    cursor_path: &Path,
) -> Result<(), String> {
    let inner = service.lock();
    if inner.closed
        || inner
            .runs
            .get(binding_id)
            .is_none_or(|run| run.generation != generation || !run.binding.enabled)
    {
        return Err("Cancelled".into());
    }
    write_json_private(
        cursor_path,
        &json!({ "since": checkpoint.since, "window": checkpoint.window }),
    );
    Ok(())
}

// Search indexing can lag behind group history. Preserve the legacy 11/22
// minute recovery windows regardless of how often we check for new messages.
const FEISHU_RECENT_MS: i64 = super::feishu_live::RECENT_MS;

pub(super) fn feishu_search_start(since: i64, end: i64) -> i64 {
    since.max(end.saturating_sub(2 * FEISHU_RECENT_MS))
}

pub(super) fn feishu_in_window(message: &Incoming, start: i64, end: i64) -> bool {
    let cutoff = if message.kind == "mention" && message.mentioned_self {
        start
    } else {
        start.max(end.saturating_sub(FEISHU_RECENT_MS))
    };
    (cutoff..=end).contains(&message.time)
}

/// One full startup sweep. Subsequent reads share verified identity with
/// the optional group history query and never overlap another sweep.
pub(crate) async fn feishu_sweep(
    service: &Arc<MessagingService>,
    binding_id: &str,
    generation: u64,
    root: &str,
    profile: &str,
    checkpoint: &mut FeishuCheckpoint,
    cursor_path: &Path,
) -> Result<(), String> {
    let identity = feishu_identity(root, Some(profile))
        .await
        .map_err(|error| error.message)?;
    feishu_search_page(
        service,
        binding_id,
        generation,
        root,
        profile,
        &identity.1,
        checkpoint,
        cursor_path,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn feishu_search_page(
    service: &Arc<MessagingService>,
    binding_id: &str,
    generation: u64,
    root: &str,
    profile: &str,
    user: &str,
    checkpoint: &mut FeishuCheckpoint,
    cursor_path: &Path,
) -> Result<(), String> {
    let end = now_ms();
    let window = match checkpoint.window.take() {
        Some(window) => window,
        None => {
            let start = feishu_search_start(checkpoint.since, end);
            json!({ "start": start, "end": end, "queryEnd": super::feishu_live::server_end(end), "token": "" })
        }
    };
    checkpoint.window = Some(window.clone());
    save_feishu_checkpoint(service, binding_id, generation, checkpoint, cursor_path)?;
    let start = window["start"].as_i64().unwrap_or(0);
    let end_at = window["end"].as_i64().unwrap_or(end);
    // Older in-flight page tokens must keep the original query bounds.
    let query_end = window["queryEnd"]
        .as_i64()
        .unwrap_or(end_at)
        .clamp(end_at, super::feishu_live::server_end(end_at));
    let mut args = vec![
        "im".to_string(),
        "+messages-search".to_string(),
        "--start".to_string(),
        iso_ms(start),
        "--end".to_string(),
        iso_ms(query_end),
        "--page-size".to_string(),
        "50".to_string(),
        "--no-reactions".to_string(),
        "--as".to_string(),
        "user".to_string(),
        "--profile".to_string(),
        profile.split(':').next().unwrap_or(profile).to_string(),
        "--format".to_string(),
        "json".to_string(),
    ];
    let saved_token = window["token"].as_str().unwrap_or("").to_string();
    if !saved_token.is_empty() {
        args.push("--page-token".into());
        args.push(saved_token.clone());
    }
    let result = lark_call(&args, root)
        .await
        .map_err(|error| error.message)?;
    let data = feishu_page(&result);
    let rows = data["messages"]
        .as_array()
        .cloned()
        .ok_or_else(|| "Unexpected Feishu search response".to_string())?;
    let has_more = data["has_more"].as_bool() == Some(true);
    let token = data["page_token"].as_str().unwrap_or("").to_string();
    if has_more && (token.is_empty() || token == saved_token) {
        return Err("Feishu pagination incomplete".into());
    }
    let mut display_rows = Vec::new();
    for row in &rows {
        let chat_id = row["chat_id"].as_str().unwrap_or("");
        let chat_type = row["chat_type"].as_str().unwrap_or("");
        if chat_id.is_empty() || !matches!(chat_type, "p2p" | "group") {
            continue;
        }
        // Preserve native cards, attachments and rich posts in the inbox.
        // Only the original live adapter below may admit a reply.
        if row["msg_type"] != "text" || automated_sender(row) {
            if let Some(item) = super::feishu_media::inbox_row(row, chat_id, chat_type, user) {
                if item["time"]
                    .as_i64()
                    .is_some_and(|t| (start..=query_end).contains(&t))
                {
                    display_rows.push(item);
                }
            }
        }
        let bot = service
            .lock()
            .runs
            .get(binding_id)
            .and_then(|run| run.binding.feishu_bot_mentions.get(chat_id).cloned());
        let Some(message) = feishu_addressed_message(row, chat_id, chat_type, user, bot.as_ref())
        else {
            continue;
        };
        if message.time > query_end || !feishu_in_window(&message, start, end_at.max(message.time))
        {
            continue;
        }
        service
            .handle_incoming_generation(binding_id, message, false, Some(generation))
            .await;
    }
    if !display_rows.is_empty() {
        let owners = {
            let mut inner = service.lock();
            if inner.closed
                || !inner.runs.get(binding_id).is_some_and(|r| {
                    r.binding.enabled
                        && r.generation == generation
                        && r.self_id == user
                        && r.binding.profile == profile
                })
            {
                return Err("Cancelled".into());
            }
            let count = service
                .store_history(&mut inner, binding_id, display_rows, false)
                .map_err(|e| e.message)?;
            (count > 0).then(|| binding_owners(&inner, binding_id))
        };
        if let Some(owners) = owners {
            service.bump_events();
            service.bump_owners(owners);
        }
    }
    if has_more {
        let Some(window) = checkpoint.window.as_mut() else {
            return Ok(());
        };
        window["token"] = json!(token);
    } else {
        checkpoint.window = None;
    }
    save_feishu_checkpoint(service, binding_id, generation, checkpoint, cursor_path)?;
    let mut inner = service.lock();
    if let Some(run) = inner.runs.get_mut(binding_id) {
        if run.generation == generation && run.binding.enabled {
            run.last_poll_at = Some(end);
        }
    }
    Ok(())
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
