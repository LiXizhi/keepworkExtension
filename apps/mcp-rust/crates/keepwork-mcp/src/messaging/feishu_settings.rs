//! Persona-owned Feishu account labels and compare-and-save of the existing
//! config.json / SKILL.md pair. The polling transport does not subscribe to a
//! group list, so applying rules never has to start a listener.

use super::dingtalk::subscription_key;
use super::feishu::{feishu_status, parse_feishu_identity};
use super::lifecycle::{binding_owners, halt_runtime};
use super::policy::*;
use super::service::{Binding, Inner};
use super::*;
use std::fs;

#[path = "feishu_group_delivery.rs"]
mod group_delivery;

const CHANGED: &str = "飞书绑定或第二大脑已变更，请刷新后重试。";
const STALE: &str = "飞书规则已变更，请刷新后重新确认。";
const INCOMPLETE: &str = "无法核实完整的飞书规则，已停用代答。请检查文件后重新开启。";

fn account_label(status: &Value, profile: &str) -> Result<Value, MessageError> {
    parse_feishu_identity(status, Some(profile)).map_err(|e| MessageError::bad(e.message))?;
    let user = &status["identities"]["user"];
    let label = |fields: [&str; 2]| {
        fields
            .iter()
            .filter_map(|&key| user[key].as_str())
            .map(str::trim)
            .find(|name| !name.is_empty())
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect::<String>()
    };
    Ok(json!({
        "accountName": label(["userName", "name"]),
        "organization": label(["corpName", "tenantName"])
    }))
}

impl MessagingService {
    // Persona upserts lock personas before messaging. Hold both through a save
    // so a reassignment, root change or Stop can only precede or follow it.
    pub(super) fn with_feishu_binding<T>(
        &self,
        owner: &str,
        agent: &str,
        id: &str,
        action: impl FnOnce(&mut Inner, &Binding, bool) -> Result<T, MessageError>,
    ) -> Result<T, MessageError> {
        self.with_feishu_persona(owner, agent, id, |inner, b, all_groups, _| {
            if b.agent_owner.as_deref() != Some(owner) {
                return Err(MessageError::bad("该飞书账号不属于当前分身或第二大脑。"));
            }
            action(inner, b, all_groups)
        })
    }

    fn with_feishu_persona<T>(
        &self,
        owner: &str,
        agent: &str,
        id: &str,
        action: impl FnOnce(&mut Inner, &Binding, bool, &str) -> Result<T, MessageError>,
    ) -> Result<T, MessageError> {
        let personas = self.personas.lock();
        let row = self
            .personas
            .require(&personas, owner, agent)
            .map_err(|_| MessageError::bad(CHANGED))?;
        let root = valid_root(row["root"].as_str().unwrap_or(""))?;
        let mut inner = self.lock();
        let binding = inner
            .runs
            .get(id)
            .map(|r| &r.binding)
            .filter(|b| {
                !inner.closed
                    && !inner.switching.contains("feishu")
                    && inner
                        .channel_paths
                        .get("feishu")
                        .is_none_or(|path| path == &root)
                    && b.id == id
                    && b.channel == "feishu"
                    && b.root == root
                    && b.agent_id.as_deref() == Some(agent)
                    && regex_is_match(r"^[^\s,:]+:[^\s,:]+$", &b.profile)
            })
            .ok_or_else(|| MessageError::bad("该飞书账号不属于当前分身或第二大脑。"))?
            .clone();
        let all_groups = Self::has_available_agent(&binding, &personas.rows);
        action(
            &mut inner,
            &binding,
            all_groups,
            row["prompt"].as_str().unwrap_or(""),
        )
    }

    // The Feishu listener polls the same account. Only future jobs should
    // resolve a new model client, without replaying receipts or restarting it.
    fn switch_feishu_responder(
        &self,
        owner: &str,
        agent: &str,
        id: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        if !self
            .presence
            .owner_client(owner)
            .is_some_and(|client| !client.token.is_empty())
        {
            return Err(MessageError::bad("需要登录 AIChat"));
        }
        let owners = self.with_feishu_persona(owner, agent, id, |inner, b, _, prompt| {
            let previous = b
                .agent_owner
                .as_deref()
                .ok_or_else(|| MessageError::bad(CHANGED))?;
            if input["confirmed"] != true
                || previous == owner
                || input["confirmedPreviousOwner"] != previous
                || input["profile"] != b.profile
                || input["root"] != b.root
                || input["expectedEnabled"] != b.enabled
                || !Self::peer_present(b, owner, agent)
            {
                return Err(MessageError::bad(CHANGED));
            }
            let dir = checked_feishu_rules_dir(inner, b)?;
            read_rules_raw(&b.root, Some(dir))?;
            let run = inner.runs.get_mut(id).unwrap();
            if run.starting || !run.active.is_empty() || run.queues.values().any(|q| !q.is_empty())
            {
                return Err(MessageError::bad(
                    "飞书正在连接或处理消息，请稍后再切换代答分身。",
                ));
            }
            run.switch_responder(agent, owner, previous);
            run.binding.agent_prompt = Some(prompt.into());
            super::rule_backup::remember(&self.home, &run.binding);
            Ok(self.persist_run_and_notify(inner, id))
        })?;
        self.bump_owners(owners);
        Ok(json!({"switched":true}))
    }

    pub(crate) async fn feishu_settings(
        &self,
        owner: &str,
        agent: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let id = input["binding"].as_str().unwrap_or("");
        match input["action"].as_str() {
            Some("switch-responder") => self.switch_feishu_responder(owner, agent, id, input),
            Some("group-check" | "group-sender") => {
                Box::pin(self.feishu_group_delivery(owner, agent, id, input)).await
            }
            Some("account") => {
                let (root, profile) = self.with_feishu_binding(owner, agent, id, |_, b, _| {
                    Ok((b.root.clone(), b.profile.clone()))
                })?;
                let status = feishu_status(&root, Some(&profile))
                    .await
                    .map_err(|error| MessageError::bad(error.message))?;
                self.with_feishu_binding(owner, agent, id, |_, b, _| {
                    if b.root != root || b.profile != profile {
                        return Err(MessageError::bad(CHANGED));
                    }
                    account_label(&status, &b.profile)
                })
            }
            Some("save") => {
                let mut owners = Vec::new();
                let result = self.with_feishu_binding(owner, agent, id, |inner, b, all_groups| {
                    if input["root"] != b.root || input["profile"] != b.profile {
                        return Err(MessageError::bad(CHANGED));
                    }
                    let result = save_locked(inner, b, input, all_groups);
                    match &result {
                        Ok(view) if view["changed"] == true => {
                            super::rule_backup::remember(&self.home, b);
                            self.bump_events();
                            owners = binding_owners(inner, id);
                        }
                        Err(error) if error.code == Some("FEISHU_RULES_INCOMPLETE") => {
                            // Never run against a partially replaced pair.
                            let run = inner.runs.get_mut(id).unwrap();
                            if run.owns_identity {
                                inner.identities.remove(&run.identity);
                            }
                            run.identity.clear();
                            run.owns_identity = false;
                            run.binding.enabled = false;
                            halt_runtime(run);
                            run.status = "error".into();
                            run.error = INCOMPLETE.into();
                            owners = self.persist_run_and_notify(inner, id);
                        }
                        _ => {}
                    }
                    result
                });
                self.bump_owners(owners);
                result
            }
            _ => Err(MessageError::bad("未知的飞书设置操作。")),
        }
    }
}

pub(super) fn checked_feishu_rules_dir<'a>(
    inner: &Inner,
    b: &'a Binding,
) -> Result<&'a str, MessageError> {
    let root = &b.root;
    let dir = b.rules_dir.as_deref().unwrap_or(RULE_DIR);
    // Only daemon-generated layouts, including unscoped legacy bindings.
    if !(dir == RULE_DIR
        || dir == format!("{RULE_DIR}/feishu")
        || dir
            == format!(
                "{RULE_DIR}/agents/{}/feishu",
                b.agent_id.as_deref().unwrap_or("")
            )
        || dir == format!("{RULE_DIR}/bindings/{}", b.id))
        || inner.runs.values().any(|other| {
            other.binding.id != b.id
                && other.binding.root == *root
                && other.binding.rules_dir.as_deref().unwrap_or(RULE_DIR) == dir
        })
    {
        return Err(MessageError::bad(
            "飞书规则目录无效或由多个账号共用，请先核对绑定。",
        ));
    }
    checked_path(root, &format!("{dir}/config.json"))?;
    checked_path(root, &format!("{dir}/SKILL.md"))?;
    Ok(dir)
}

fn save_locked(
    inner: &mut Inner,
    b: &Binding,
    input: &Value,
    all_groups: bool,
) -> Result<Value, MessageError> {
    let root = &b.root;
    let dir = checked_feishu_rules_dir(inner, b)?;
    let (before, prior_prompt) = read_rules_raw(root, Some(dir))?;
    if input["expected"]["config"] != before || input["expected"]["prompt"] != prior_prompt {
        return Err(MessageError::bad(STALE));
    }
    let draft = &input["config"];
    let config = config_value(draft)?;
    let mut next = before.clone();
    for (key, value) in draft.as_object().unwrap() {
        if !matches!(
            key.as_str(),
            "keywords" | "groups" | "knowledge" | "feishuExcludedDirectories"
        ) && before.get(key) != Some(value)
        {
            return Err(MessageError::bad("只能修改飞书回复规则和公开目录。"));
        }
    }
    next["keywords"] = json!(config.keywords);
    next["groups"] = json!(config.groups);
    next["knowledge"] = json!(config.knowledge);
    if let Some(paths) = &config.feishu_excluded_directories {
        for path in paths {
            checked_path(root, &path.replace('\\', "/"))?;
        }
        next["feishuExcludedDirectories"] = json!(paths);
    } else if before.get("feishuExcludedDirectories").is_some() {
        return Err(MessageError::bad("请更新客户端后再修改飞书排除目录。"));
    }
    let prompt = input["prompt"].as_str().unwrap_or("");
    if prompt.trim().is_empty() || prompt.len() > 32_768 {
        return Err(MessageError::bad(
            "飞书回复规则不能为空，且不能超过 32 KB。",
        ));
    }
    let run = inner.runs.get_mut(&b.id).unwrap();
    let listening = run.status == "listening";
    let changed = next != before || prior_prompt != prompt;
    let refresh = changed && listening && b.enabled;
    if changed {
        if run.starting
            || !run.active.is_empty()
            || run.queues.values().any(|q| !q.is_empty())
            || !matches!(run.status.as_str(), "listening" | "stopped" | "error")
        {
            return Err(MessageError::bad(
                "飞书正在连接或处理消息，请稍后再保存规则。",
            ));
        }
        if listening
            && (!b.enabled || !run.owns_identity || run.identity != format!("feishu:{}", b.profile))
        {
            return Err(MessageError::bad(CHANGED));
        }
        for path in &config.knowledge {
            knowledge_directory_checked(root, path)?;
            checked_path(root, &path.replace('\\', "/"))?;
        }
        let mut changes = Vec::new();
        if next != before {
            let config_file = Path::new(root).join(dir).join("config.json");
            let raw = fs::read_to_string(&config_file).map_err(|_| MessageError::bad(STALE))?;
            let parsed = serde_json::from_str(&raw).map_err(|_| MessageError::bad(STALE))?;
            if normalize_config(&parsed)? != before {
                return Err(MessageError::bad(STALE));
            }
            let text = serde_json::to_string_pretty(&next).unwrap() + "\n";
            if text.len() > 65_536 {
                return Err(MessageError::bad("飞书规则配置不能超过 64 KB。"));
            }
            changes.push((config_file, raw, text));
        }
        if prior_prompt != prompt {
            let prompt_file = Path::new(root).join(dir).join("SKILL.md");
            changes.push((prompt_file, prior_prompt.clone(), prompt.to_owned()));
        }
        commit_rules(&changes, || {
            read_rules_raw(root, Some(dir)).is_ok_and(|(c, p)| c == next && p == prompt)
        })?;
        // Incoming dispatch rereads this pair while holding the same lock.
        // Keep the poll generation, cursor, identity and user's switch intact.
        if refresh {
            run.subscriptions = subscription_key(&config, all_groups);
        }
        run.history.clear();
    }
    Ok(
        json!({"saved": true, "changed": changed, "restored": refresh,
        "listening": listening, "autoReply": b.enabled}),
    )
}

fn commit_rules(
    changes: &[(PathBuf, String, String)],
    verified: impl FnOnce() -> bool,
) -> Result<(), MessageError> {
    let mut written = 0;
    for (path, old, new) in changes {
        if !replace_if_current(path, old, new) {
            break;
        }
        written += 1;
    }
    if written == changes.len() && verified() {
        return Ok(());
    }
    // Restore the original bytes only where our own edit is still present.
    // In particular, never roll back a concurrent editor's version.
    let mut restored = true;
    for (path, old, new) in changes[..written].iter().rev() {
        if !replace_if_current(path, new, old) {
            restored = false;
        }
    }
    if !restored {
        return Err(MessageError {
            status: 500,
            message: INCOMPLETE.into(),
            code: Some("FEISHU_RULES_INCOMPLETE"),
            conflict: None,
        });
    }
    Err(MessageError::bad(
        "飞书规则保存失败，请刷新并检查目录权限和磁盘空间。",
    ))
}

fn replace_if_current(path: &Path, expected: &str, data: &str) -> bool {
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let Ok(mut file) = options.open(&temp) else {
        return false;
    };
    let ready = file.write_all(data.as_bytes()).is_ok() && file.sync_all().is_ok();
    drop(file);
    if ready
        && fs::read_to_string(path).is_ok_and(|text| text == expected)
        && fs::rename(&temp, path).is_ok()
    {
        return true;
    }
    let _ = fs::remove_file(temp);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        home: PathBuf,
        service: Arc<MessagingService>,
        id: String,
    }

    impl Fixture {
        fn new() -> Self {
            let home = std::env::temp_dir().join(format!("kp-feishu-{}", uuid::Uuid::new_v4()));
            let brain = home.join("brain");
            fs::create_dir_all(brain.join("public")).unwrap();
            let service = MessagingService::open(
                home.join("service"),
                PersonaStore::open(home.join("personas")),
                Arc::new(PresenceState::new()),
            );
            for owner in ["owner", "peer"] {
                service
                    .personas
                    .upsert(
                        &service.presence,
                        owner,
                        &json!({"id":"default-persona", "name":owner, "root":brain}),
                    )
                    .unwrap();
            }
            let mut config = default_config();
            config["futureField"] = json!({"mode":"preserved"});
            config["model"] = json!("legacy-model");
            let row = service.http_configure(&json!({
                "channel":"feishu", "profile":"app:user", "root":brain, "config":config, "prompt":"old"
            })).unwrap();
            let id = row["id"].as_str().unwrap().to_owned();
            service
                .bind_agent("owner", "default-persona", &id, false)
                .unwrap();
            Self { home, service, id }
        }

        fn draft(&self) -> Value {
            let row = &self.service.http_config("").unwrap()["bindings"][0];
            json!({
                "action":"save", "binding":self.id, "profile":row["profile"], "root":row["root"],
                "expected":{"config":row["config"], "prompt":row["prompt"]},
                "config":{"version":1, "groups":["group"], "keywords":["helper"], "knowledge":["public"]},
                "prompt":"new"
            })
        }

        fn listen(&self) {
            let mut inner = self.service.lock();
            let run = inner.runs.get_mut(&self.id).unwrap();
            run.status = "listening".into();
            run.binding.enabled = true;
            run.identity = "feishu:app:user".into();
            run.owns_identity = true;
            run.generation = 7;
            run.last_poll_at = Some(42);
            run.subscriptions = subscription_key(&MessageConfig::default(), false);
            inner.identities.insert("feishu:app:user".into());
        }

        async fn save(&self, input: &Value) -> Result<Value, MessageError> {
            self.service
                .feishu_settings("owner", "default-persona", input)
                .await
        }
    }

    #[tokio::test]
    async fn confirmed_feishu_peer_switch_preserves_listener_and_rules() {
        let f = Fixture::new();
        let service = &f.service;
        let agent = "default-persona";
        let origin = "http://127.0.0.1:3002";
        let login = "fixture-login-00000000000000000000";
        let peer = sha256_hex(&[origin.as_bytes(), b"\0", login.as_bytes()]);
        let root = f.draft()["root"].clone();
        service
            .personas
            .upsert(
                &service.presence,
                &peer,
                &json!({"id":agent,"name":"peer","root":root,"prompt":"new persona"}),
            )
            .unwrap();
        let input = json!({"action":"switch-responder","binding":f.id,"profile":"app:user","root":root,
            "confirmed":true,"confirmedPreviousOwner":"owner","expectedEnabled":true});
        f.listen();
        let switch = async |request: Value| service.feishu_settings(&peer, agent, &request).await;
        service
            .presence
            .remember_client(&crate::presence::RememberClientInput {
                session_id: "fixture",
                url: origin,
                token: "fixture",
                base_url: None,
                owner: Some(login),
                origin,
                handler: false,
                brain_root: None,
                default_executor: None,
            })
            .unwrap();
        assert!(switch(input.clone()).await.is_err()); // same root alone is insufficient
        service.bind_agent(&peer, agent, &f.id, true).unwrap();
        assert_eq!(
            service.messaging_options(&peer, agent)["channels"][0]["responder"],
            "peer"
        );
        let before = f.draft();
        for key in [
            "confirmed",
            "confirmedPreviousOwner",
            "profile",
            "root",
            "expectedEnabled",
        ] {
            let mut stale = input.clone();
            stale[key] = Value::Null;
            assert!(switch(stale).await.is_err());
        }
        {
            let mut inner = service.lock();
            let run = inner.runs.get_mut(&f.id).unwrap();
            run.active.insert("chat".into(), "job".into());
            run.history.insert("old".into(), vec![]);
            run.binding.feishu_bot_reply_groups = vec!["chat".into()];
            run.seen.push("old-question".into());
        }
        assert!(switch(input.clone()).await.is_err());
        service.lock().runs.get_mut(&f.id).unwrap().active.clear();
        assert_eq!(switch(input.clone()).await.unwrap()["switched"], true);
        assert!(switch(input).await.is_err());
        assert_eq!(
            service.messaging_options(&peer, agent)["channels"][0]["responder"],
            "current"
        );
        assert_eq!(
            service.messaging_options("owner", agent)["channels"][0]["responder"],
            "peer"
        );
        assert!(f.save(&before).await.is_err());
        assert_eq!(f.draft(), before);
        let inner = service.lock();
        let run = &inner.runs[&f.id];
        assert_eq!(run.binding.agent_prompt.as_deref(), Some("new persona"));
        assert!(run.history.is_empty() && run.binding.enabled);
        assert_eq!(run.status, "listening");
        assert_eq!(run.generation, 7);
        assert_eq!(run.seen, ["old-question"]);
        assert_eq!(run.binding.feishu_bot_reply_groups, ["chat"]);
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.home);
        }
    }

    #[tokio::test]
    async fn saved_rules_survive_restart_and_sync_without_falling_back_to_defaults() {
        let f = Fixture::new();
        f.save(&f.draft()).await.unwrap();
        let b = f.service.lock().runs[&f.id].binding.clone();
        let dir = Path::new(&b.root).join(b.rules_dir.as_ref().unwrap());
        let before = read_rules_raw(&b.root, b.rules_dir.as_deref()).unwrap();
        assert_eq!(before.1, "new");
        fs::remove_dir_all(&dir).unwrap();
        let service = MessagingService::open(
            f.service.home.clone(),
            f.service.personas.clone(),
            f.service.presence.clone(),
        );
        let inner = service.lock();
        let restored = &inner.runs[&f.id].binding;
        assert!(!restored.enabled);
        crate::messaging::rule_backup::ensure(&service.home, &inner, restored).unwrap();
        assert_eq!(
            read_rules_raw(&b.root, b.rules_dir.as_deref()).unwrap(),
            before
        );
        fs::remove_file(dir.join("SKILL.md")).unwrap();
        crate::messaging::rule_backup::ensure(&service.home, &inner, restored).unwrap();
        assert_eq!(
            read_rules_raw(&b.root, b.rules_dir.as_deref()).unwrap(),
            before
        );
    }

    #[test]
    fn never_mix_recovered_rules_with_another_account_or_a_conflicting_file() {
        let f = Fixture::new();
        let inner = f.service.lock();
        let b = &inner.runs[&f.id].binding;
        let dir = Path::new(&b.root).join(b.rules_dir.as_ref().unwrap());
        fs::remove_dir_all(&dir).unwrap();
        let recover =
            |binding| crate::messaging::rule_backup::ensure(&f.service.home, &inner, binding);
        let mut other = b.clone();
        other.profile = "other:user".into();
        assert!(recover(&other).is_err());
        let mut other = b.clone();
        other.agent_owner = Some("peer".into());
        assert!(recover(&other).is_err());
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), "newer").unwrap();
        assert!(recover(b).is_err());
        assert!(!dir.join("config.json").exists());
        assert_eq!(fs::read_to_string(dir.join("SKILL.md")).unwrap(), "newer");
    }

    #[tokio::test]
    async fn missing_legacy_pair_requires_owner_confirmation_and_stays_off() {
        let f = Fixture::new();
        let b = f.service.lock().runs[&f.id].binding.clone();
        let dir = Path::new(&b.root).join(b.rules_dir.as_ref().unwrap());
        crate::messaging::rule_backup::forget(&f.service.home, &b);
        fs::remove_dir_all(&dir).unwrap();
        f.service.start(&f.id).await.unwrap_err();
        let view = f.service.view(&f.id).unwrap();
        assert_eq!(view["rebuildRulesVersion"], 1);
        assert!(!view["error"].as_str().unwrap().contains("escapes"));
        let mut input = json!({"binding":f.id,"profile":b.profile,"root":b.root});
        let repair =
            |owner, input: &Value| f.service.rebuild_rules(owner, "default-persona", input);
        assert!(repair("owner", &input).is_err());
        input["confirm"] = json!(true);
        assert!(repair("peer", &input).is_err());
        assert!(!dir.exists());
        repair("owner", &input).unwrap();
        assert!(repair("owner", &input).is_err());
        let view = f.service.view(&f.id).unwrap();
        assert_eq!(view["status"], "stopped");
        assert_eq!(view["autoReply"], false);
        assert_eq!(
            read_rules_raw(&b.root, b.rules_dir.as_deref()).unwrap(),
            (channel_defaults("feishu"), DEFAULT_PROMPT.to_owned())
        );
    }

    #[test]
    fn account_labels_only_expose_verified_names_for_the_bound_user() {
        let mut status = json!({"appId":"app", "identities":{"user":{
            "openId":"user", "status":"ready", "available":true, "verified":true,
            "userName":" ", "name":" Name ", "tenantName":"Org", "extra":"ignored"
        }}});
        assert_eq!(
            account_label(&status, "app:user").unwrap(),
            json!({"accountName":"Name","organization":"Org"})
        );
        assert!(account_label(&status, "app:other").is_err());
        status["identities"]["user"]["verified"] = json!(false);
        assert!(account_label(&status, "app:user").is_err());
    }

    #[tokio::test]
    async fn internal_group_requires_explicit_verified_bot_and_revocation_clears_both_mentions() {
        let f = Fixture::new();
        f.listen();
        let mut input = f.draft();
        input["group"] = json!("oc_test");
        input["action"] = json!("group-check");
        super::super::cli::LARK_FIXTURE.scope(|args| {
            match (args[0].as_str(), args[1].as_str()) {
                ("auth", "status") => json!({"appId":"app","identities":{
                    "user":{"openId":"user","userName":"本人","verified":true,"available":true,"status":"ready"},
                    "bot":{"openId":"ou_bot","appName":"CLI","verified":true,"available":true,"status":"ready"}
                }}),
                ("im", "chats") => json!({"data":{"chat_id":"oc_test","external":false,"chat_mode":"group","chat_status":"normal"}}),
                ("im", "+chat-list") => json!({"data":{"chats":[{"chat_id":"oc_test"}]}}),
                _ => panic!("unexpected CLI command"),
            }
        }, async {
            let info=f.save(&input).await.unwrap();
            assert_eq!(info["botOpenId"], "ou_bot");
            input["action"]=json!("group-sender");
            input["sender"]=json!("bot");
            input["confirmed"]=json!(true);
            input["expectedBot"]=json!(false);
            input["botName"]=info["botName"].clone();
            input["accountName"]=info["accountName"].clone();
            assert!(f.save(&input).await.is_err());
            input["mentionBotId"]=json!("ou_other");
            assert!(f.save(&input).await.is_err());
            input["mentionBotId"]=info["botOpenId"].clone();
            assert_eq!(f.save(&input).await.unwrap()["mentionsBot"],true);
            let stored=f.service.lock().runs[&f.id].binding.to_json();
            let restored=Binding::from_json(&stored);
            assert_eq!(restored.feishu_bot_mentions["oc_test"].open_id,"ou_bot");
            input["expectedBot"]=json!(true);
            input["sender"]=json!("user");
            assert_eq!(f.save(&input).await.unwrap()["enabled"],false);
            assert!(f.service.lock().runs[&f.id].binding.feishu_bot_mentions.is_empty());
        }).await;
    }

    #[tokio::test]
    async fn only_the_current_owner_can_revoke_one_group_without_restarting_or_calling_cli() {
        let f = Fixture::new();
        f.listen();
        let mut input = f.draft();
        {
            let mut inner = f.service.lock();
            inner
                .runs
                .get_mut(&f.id)
                .unwrap()
                .binding
                .feishu_bot_reply_groups = vec!["oc_a".into(), "oc_b".into()];
        }
        input["action"] = json!("group-sender");
        input["group"] = json!("oc_a");
        input["sender"] = json!("user");
        input["expectedBot"] = json!(true);
        assert!(f.save(&input).await.is_err());
        input["confirmed"] = json!(true);
        assert!(f
            .service
            .feishu_settings("peer", "default-persona", &input)
            .await
            .is_err());
        let mut changed = input.clone();
        changed["profile"] = json!("app:other");
        assert!(f.save(&changed).await.is_err());
        {
            let mut inner = f.service.lock();
            inner
                .runs
                .get_mut(&f.id)
                .unwrap()
                .active
                .insert("oc_a".into(), "sending".into());
        }
        assert!(f.save(&input).await.is_err());
        f.service.lock().runs.get_mut(&f.id).unwrap().active.clear();
        assert_eq!(f.save(&input).await.unwrap()["enabled"], false);
        assert!(f.save(&input).await.is_err());
        let rows: Value =
            serde_json::from_slice(&fs::read(f.service.home.join("bindings.json")).unwrap())
                .unwrap();
        assert_eq!(rows[0]["feishuBotReplyGroups"], json!(["oc_b"]));
        let inner = f.service.lock();
        assert_eq!(inner.runs[&f.id].generation, 7);
        assert!(inner.runs[&f.id].binding.enabled);
    }

    #[tokio::test]
    async fn feishu_exclusions_are_independent_of_legacy_allowlists() {
        let f = Fixture::new();
        let mut input = f.draft();
        input["config"]["knowledge"] = json!([]);
        for invalid in [
            json!(null),
            json!([42]),
            json!(["../secret"]),
            json!(["/outside"]),
        ] {
            input["config"]["feishuExcludedDirectories"] = invalid;
            assert!(f.save(&input).await.is_err());
        }
        input["config"]["feishuExcludedDirectories"] = json!(["public", "public"]);
        f.save(&input).await.unwrap();
        let mut latest = f.draft();
        let saved = &latest["expected"]["config"];
        assert_eq!(saved["knowledge"], json!([]));
        assert_eq!(saved["feishuExcludedDirectories"], json!(["public"]));
        assert!(f.save(&latest).await.is_err());
        latest["config"]["feishuExcludedDirectories"] = json!([]);
        assert!(f.save(&latest).await.is_err());
        latest["config"]["knowledge"] = json!([]);
        f.save(&latest).await.unwrap();
        assert_eq!(
            f.draft()["expected"]["config"]["feishuExcludedDirectories"],
            json!([])
        );
    }

    #[test]
    fn feishu_new_account_defaults_to_exclude_only() {
        let f = Fixture::new();
        let mut inner = f.service.lock();
        let root = inner.runs[&f.id].binding.root.clone();
        for channel in ["feishu", "dingtalk"] {
            let id = f
                .service
                .configure_binding(&mut inner, channel, &root, "other:user")
                .unwrap();
            let b = &inner.runs[&id].binding;
            let (cfg, _) = read_rules(&root, b.rules_dir.as_deref()).unwrap();
            assert!(cfg.knowledge.is_empty());
            assert_eq!(
                cfg.feishu_excluded_directories.is_some(),
                channel == "feishu"
            );
        }
    }

    #[tokio::test]
    async fn save_refreshes_a_running_poll_in_place_and_preserves_legacy_config() {
        let f = Fixture::new();
        f.listen();
        let options = f.service.messaging_options("owner", "default-persona");
        assert_eq!(options["feishuSettingsVersion"], 1);
        assert_eq!(options["feishuGroupDeliveryVersion"], 1);
        assert_eq!(options["feishuPreviewVersion"], 1);
        assert_eq!(options["feishuPublicBrainVersion"], 1);
        assert_eq!(options["dingtalkMultiAccountVersion"], 1);
        let input = f.draft();
        let saved = f.save(&input).await.unwrap();
        assert_eq!(
            saved,
            json!({"saved":true,"changed":true,"restored":true,"listening":true,"autoReply":true})
        );
        let latest = f.draft();
        assert_eq!(latest["expected"]["prompt"], "new");
        assert_eq!(
            latest["expected"]["config"]["futureField"]["mode"],
            "preserved"
        );
        assert_eq!(latest["expected"]["config"]["model"], "legacy-model");
        let events = f.service.subscribe_events();
        assert_eq!(f.save(&latest).await.unwrap()["changed"], false);
        assert!(!events.has_changed().unwrap());
        assert_eq!(f.save(&input).await.unwrap_err().message, STALE);
        let inner = f.service.lock();
        let run = &inner.runs[&f.id];
        assert_eq!(run.generation, 7);
        assert_eq!(run.last_poll_at, Some(42));
        assert_eq!(
            run.subscriptions,
            subscription_key(&config_value(&input["config"]).unwrap(), false)
        );
    }

    #[tokio::test]
    async fn stopped_or_failed_poll_is_never_started_by_save() {
        let f = Fixture::new();
        f.listen();
        let input = f.draft();
        f.service.stop(&f.id);
        let saved = f.save(&input).await.unwrap();
        assert_eq!(saved["restored"], false);
        assert_eq!(saved["autoReply"], false);
        {
            let mut inner = f.service.lock();
            let run = inner.runs.get_mut(&f.id).unwrap();
            assert_eq!(run.status, "stopped");
            assert_eq!(run.generation, 8);
            run.status = "error".into();
            run.error = "permission denied".into();
            run.binding.enabled = true;
        }
        let mut next = f.draft();
        next["prompt"] = json!("edited");
        let saved = f.save(&next).await.unwrap();
        assert_eq!(saved["restored"], false);
        let inner = f.service.lock();
        let run = &inner.runs[&f.id];
        assert_eq!(run.status, "error");
        assert_eq!(run.error, "permission denied");
        assert_eq!(run.generation, 8);
    }

    #[tokio::test]
    async fn a_concurrent_stop_always_wins_over_save() {
        let f = Fixture::new();
        f.listen();
        let input = f.draft();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let (service, id, start) = (f.service.clone(), f.id.clone(), barrier.clone());
        let stop = std::thread::spawn(move || {
            start.wait();
            service.stop(&id);
        });
        barrier.wait();
        assert_eq!(f.save(&input).await.unwrap()["saved"], true);
        stop.join().unwrap();
        let inner = f.service.lock();
        let run = &inner.runs[&f.id];
        assert_eq!(run.generation, 8);
        assert_eq!(run.status, "stopped");
        assert!(!run.binding.enabled && !run.starting && !run.owns_identity);
        assert!(inner.identities.is_empty());
    }

    #[tokio::test]
    async fn legacy_unscoped_rules_are_supported_but_not_if_shared_by_another_binding() {
        let f = Fixture::new();
        let dir = f.home.join("brain").join(RULE_DIR);
        for name in ["config.json", "SKILL.md"] {
            fs::copy(dir.join("feishu").join(name), dir.join(name)).unwrap();
        }
        f.service
            .lock()
            .runs
            .get_mut(&f.id)
            .unwrap()
            .binding
            .rules_dir = None;
        assert_eq!(f.save(&f.draft()).await.unwrap()["changed"], true);
        assert_eq!(fs::read_to_string(dir.join("SKILL.md")).unwrap(), "new");
        assert_eq!(
            fs::read_to_string(dir.join("feishu/SKILL.md")).unwrap(),
            "old"
        );
        let mut input = f.draft();
        input["prompt"] = json!("must not be written");
        {
            let mut inner = f.service.lock();
            let mut other = inner.runs[&f.id].binding.clone();
            other.id = "other".into();
            other.channel = "dingtalk".into();
            inner
                .runs
                .insert(other.id.clone(), MessagingService::new_runtime(other));
        }
        assert!(f.save(&input).await.is_err());
        assert_eq!(fs::read_to_string(dir.join("SKILL.md")).unwrap(), "new");
    }

    #[tokio::test]
    async fn save_rejects_peer_stale_unsafe_or_busy_inputs_without_writing() {
        let f = Fixture::new();
        let input = f.draft();
        f.service
            .bind_agent("peer", "default-persona", &f.id, true)
            .unwrap();
        assert!(f
            .service
            .feishu_settings("peer", "default-persona", &input)
            .await
            .is_err());
        for (field, value) in [
            ("/root", json!("other")),
            ("/profile", json!("app:other")),
            ("/expected/prompt", json!("stale")),
            ("/expected/config", default_config()),
            ("/config/knowledge", json!(["../private"])),
            ("/config/knowledge", json!(["missing"])),
            ("/prompt", json!("界".repeat(11000))),
            ("/prompt", json!(" ")),
        ] {
            let mut bad = input.clone();
            *bad.pointer_mut(field).unwrap() = value;
            assert!(f.save(&bad).await.is_err(), "{field}");
        }
        f.listen();
        f.service
            .lock()
            .runs
            .get_mut(&f.id)
            .unwrap()
            .active
            .insert("conversation".into(), "job".into());
        assert!(f.save(&input).await.is_err());
        assert_eq!(f.draft(), input);
    }

    #[test]
    fn partial_save_restores_previous_bytes_without_overwriting_concurrent_edits() {
        let f = Fixture::new();
        let a = f.home.join("a");
        let b = f.home.join("b");
        fs::write(&a, "old").unwrap();
        fs::write(&b, "other edit").unwrap();
        let changes = vec![
            (a.clone(), "old".into(), "new".into()),
            (b.clone(), "old".into(), "new".into()),
        ];
        assert!(commit_rules(&changes, || true).is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), "old");
        assert_eq!(fs::read_to_string(&b).unwrap(), "other edit");
        let error = commit_rules(&changes[..1], || {
            fs::write(&a, "newer edit").unwrap();
            false
        })
        .unwrap_err();
        assert_eq!(error.message, INCOMPLETE);
        assert_eq!(fs::read_to_string(&a).unwrap(), "newer edit");
    }
}
