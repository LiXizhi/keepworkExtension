//! Explicit DingTalk brain relocation. Binding IDs are durable references, not
//! recomputed on a move: inbox, scheduled targets, receipts and cursors stay put.
use super::lifecycle::halt_runtime;
use super::policy::{knowledge_directory_checked, read_rules_raw, sha256_hex, valid_root};
use super::refresh::atomic_json;
use super::service::{Binding, Inner};
use super::*;
use std::collections::BTreeSet;
use std::fs;

const CHANNEL: &str = "dingtalk";
const PENDING: &str = "dingtalk-brain.pending.json";
const CHANGED: &str = "钉钉绑定或第二大脑已变更，请刷新后重新确认。";

fn source<'a>(inner: &'a Inner, from: &str) -> Vec<&'a Binding> {
    let mut rows: Vec<_> = inner
        .runs
        .values()
        .map(|r| &r.binding)
        .filter(|b| b.channel == CHANNEL && b.root == from)
        .collect();
    rows.sort_by_key(|b| &b.id);
    rows
}

fn conflict(inner: &Inner, owner: &str, agent: &str, to: &str) -> Value {
    let Some(from) = inner.channel_paths.get(CHANNEL) else {
        return Value::Null;
    };
    if inner.closed || to.is_empty() || to == from {
        return Value::Null;
    }
    let rows = source(inner, from);
    // Never offer another login's private source directory to this persona.
    if !rows.is_empty()
        && !rows.iter().any(|b| {
            b.agent_owner.as_deref() == Some(owner) && b.agent_id.as_deref() == Some(agent)
        })
    {
        return Value::Null;
    }
    let restricted = rows.iter().any(|b| {
        b.agent_owner.as_deref() != Some(owner)
            || b.agent_id.as_deref() != Some(agent)
            || !b.peers.is_empty()
    });
    let existing = inner
        .runs
        .values()
        .any(|r| r.binding.channel == CHANNEL && r.binding.root == to);
    let reason = if restricted {
        "旧目录有其他分身或共享账号，请先由原使用者处理。"
    } else if existing {
        "目标大脑已有钉钉配置，不能覆盖。切换后请核对已有配置。"
    } else if rows.is_empty() {
        "原目录没有可迁移的钉钉配置，可以直接切换。"
    } else {
        ""
    };
    let snapshot = rows.iter().map(|b| b.to_json()).collect::<Vec<_>>();
    let revision = sha256_hex(&[json!([owner, agent, from, to, snapshot, existing])
        .to_string()
        .as_bytes()]);
    json!({"version":1, "fromRoot":from, "toRoot":to, "revision":revision,
        "count":rows.len(), "enabledCount":rows.iter().filter(|b| b.enabled).count(),
        "canMigrate":reason.is_empty(), "canFresh":!restricted, "reason":reason})
}

impl MessagingService {
    pub(crate) fn dingtalk_brain_conflict(&self, owner: &str, agent: &str, to: &str) -> Value {
        conflict(&self.lock(), owner, agent, to)
    }

    pub(crate) async fn change_dingtalk_brain(
        self: &Arc<Self>,
        owner: &str,
        agent: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let mode = input["mode"].as_str().unwrap_or("");
        if !matches!(mode, "migrate" | "fresh") {
            return Err(MessageError::bad("请选择迁移或切换"));
        }
        let gate = self
            .start_gate
            .try_lock()
            .map_err(|_| MessageError::bad("正在连接消息账号，请稍后重试"))?;
        if self.presence.owner_client(owner).is_none() {
            return Err(MessageError::bad("需要登录 AIChat"));
        }
        let (count, restart) = {
            // Keep the same lock order as persona upsert; recheck both paths and
            // every affected owner/switch under the commit lock.
            let personas = self.personas.lock();
            let row = self
                .personas
                .require(&personas, owner, agent)
                .map_err(|_| MessageError::bad(CHANGED))?;
            let to = valid_root(row["root"].as_str().unwrap_or(""))?;
            let mut inner = self.lock();
            self.apply_brain_change(&mut inner, owner, agent, &to, input)?
        };
        drop(gate);
        self.bump_events();
        self.personas.bump(owner);
        // Own the restart sequence even if the requesting tab closes. A newer
        // Stop/Save advances generation and wins over any pending restart.
        let service = Arc::clone(self);
        let enabled = restart.len();
        let listening = tokio::spawn(async move {
            for (id, generation) in &restart {
                let _ = service.restart_migrated(id, *generation).await;
            }
            let inner = service.lock();
            restart
                .iter()
                .filter(|(id, _)| inner.runs.get(id).is_some_and(|r| r.status == "listening"))
                .count()
        })
        .await
        .unwrap_or(0);
        Ok(
            json!({"mode":mode,"count":count,"enabledCount":enabled,"listeningCount":listening,
            "warning":if listening < enabled {"配置已迁移，部分企业尚未恢复监听。请在连接设置中核对授权和监听状态。"}else{""}}),
        )
    }

    fn apply_brain_change(
        &self,
        inner: &mut Inner,
        owner: &str,
        agent: &str,
        to: &str,
        input: &Value,
    ) -> Result<(usize, Vec<(String, u64)>), MessageError> {
        let plan = conflict(inner, owner, agent, to);
        if inner.closed
            || inner.switching.contains(CHANNEL)
            || plan.is_null()
            || ["fromRoot", "toRoot", "revision"]
                .iter()
                .any(|k| input[*k] != plan[*k])
        {
            return Err(MessageError::bad(CHANGED));
        }
        let migrate = input["mode"] == "migrate";
        if plan[if migrate { "canMigrate" } else { "canFresh" }] != true {
            return Err(MessageError::bad(
                plan["reason"].as_str().unwrap_or(CHANGED),
            ));
        }
        let from = &inner.channel_paths[CHANNEL];
        let rows = source(inner, from);
        let ids: Vec<_> = rows.iter().map(|b| b.id.clone()).collect();
        for b in &rows {
            let r = &inner.runs[&b.id];
            if r.starting
                || !r.active.is_empty()
                || r.queues.values().any(|q| !q.is_empty())
                || inner
                    .inbox
                    .get(&b.id)
                    .is_some_and(|i| i.messages.iter().any(|m| m["state"] == "sending"))
            {
                return Err(MessageError::bad("钉钉正在处理消息，请稍后重试。"));
            }
        }
        let rules = if migrate {
            prepare_rules(&rows, from, to, agent)?
        } else {
            Vec::new()
        };
        let before = json!({
            "bindings": inner.runs.values().map(|r|r.binding.to_json()).collect::<Vec<_>>(),
            "roots": inner.channel_paths
        });
        let mut after = before.clone();
        for b in after["bindings"].as_array_mut().unwrap() {
            if b["channel"] == CHANNEL && b["root"] == *from {
                if migrate {
                    b["root"] = json!(to);
                } else {
                    b["enabled"] = json!(false);
                }
            }
        }
        after["roots"][CHANNEL] = json!(to);
        commit(&self.home, &before, &after, &rules)?;
        // Nothing fallible after the disk commit. Do not stop any live account
        // until all checks and both persisted snapshots have succeeded.
        let mut restart = Vec::new();
        for id in &ids {
            let run = inner.runs.get_mut(id).unwrap();
            if run.owns_identity {
                inner.identities.remove(&run.identity);
            }
            run.identity.clear();
            run.owns_identity = false;
            halt_runtime(run);
            if migrate {
                run.binding.root = to.to_owned();
                if run.binding.enabled {
                    run.status = "reconnecting".into();
                    restart.push((id.clone(), run.generation));
                }
            } else {
                run.binding.enabled = false;
            }
        }
        inner.channel_paths.insert(CHANNEL.into(), to.into());
        Ok((ids.len(), restart))
    }
}

struct Rule {
    relative: String,
    path: PathBuf,
    text: String,
    create: bool,
}

fn io_error(_: std::io::Error) -> MessageError {
    MessageError::bad("无法读写钉钉配置，请检查目录权限和磁盘空间。")
}

// Check every component including dangling links. A valid binding directory
// comes only from the daemon's three layouts, never from the HTTP body.
fn checked_path(root: &str, relative: &str) -> Result<PathBuf, MessageError> {
    let mut path = PathBuf::from(root);
    for part in relative.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(['\\', ':']) {
            return Err(MessageError::bad("钉钉规则路径无效"));
        }
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(m) => {
                #[cfg(windows)]
                let linked = std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0;
                #[cfg(not(windows))]
                let linked = m.file_type().is_symlink();
                if linked {
                    return Err(MessageError::bad("钉钉规则目录或文件不能是链接。"));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error(e)),
        }
    }
    Ok(path)
}

fn prepare_rules(
    rows: &[&Binding],
    from: &str,
    to: &str,
    agent: &str,
) -> Result<Vec<Rule>, MessageError> {
    let moved = !Path::new(from).try_exists().map_err(io_error)?;
    if !moved && valid_root(from)? != from {
        return Err(MessageError::bad(CHANGED));
    }
    let mut dirs = BTreeSet::new();
    for b in rows {
        let dir = b.rules_dir.as_deref().unwrap_or(RULE_DIR);
        if !(dir == RULE_DIR
            || dir == format!("{RULE_DIR}/agents/{agent}")
            || dir == format!("{RULE_DIR}/bindings/{}", b.id))
            || !dirs.insert(dir)
        {
            return Err(MessageError::bad("钉钉企业规则目录异常，请核对后重试。"));
        }
    }
    let mut rules = Vec::new();
    for dir in dirs {
        // A renamed folder already contains its rules. Never synthesize
        // defaults or combine half a pair from each directory.
        let origin = if moved { to } else { from };
        let mut pair = Vec::new();
        for name in ["config.json", "SKILL.md"] {
            let relative = format!("{dir}/{name}");
            let source = checked_path(origin, &relative)?;
            let path = checked_path(to, &relative)?;
            let create = !path.try_exists().map_err(io_error)?;
            if !source.is_file() || (!create && !path.is_file()) {
                return Err(MessageError::bad(
                    "未找到完整的企业规则，请先恢复原目录或将原规则随大脑一起移动。",
                ));
            }
            pair.push((relative, source, path, create));
        }
        let (config, prompt) = read_rules_raw(origin, Some(dir))?;
        if prompt.trim().is_empty() {
            return Err(MessageError::bad("钉钉回复规则不能为空"));
        }
        for dir in config["knowledge"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            knowledge_directory_checked(to, dir).map_err(|_| {
                MessageError::bad("新大脑缺少已授权知识目录或目录不安全，请先核对公开范围。")
            })?;
            checked_path(to, &dir.replace('\\', "/"))?;
        }
        for (relative, source, path, create) in pair {
            let text = fs::read_to_string(&source).map_err(io_error)?;
            if !create
                && (fs::metadata(&path).map_err(io_error)?.len() != text.len() as u64
                    || fs::read_to_string(&path).map_err(io_error)? != text)
            {
                return Err(MessageError::bad(
                    "目标大脑已有不同的钉钉规则，未覆盖任何文件。请先核对两个目录。",
                ));
            }
            rules.push(Rule {
                relative,
                path,
                text,
                create,
            });
        }
    }
    Ok(rules)
}

fn write_state(home: &Path, state: &Value) -> Result<(), MessageError> {
    for (file, field) in [
        ("bindings.json", "bindings"),
        ("channel-roots.json", "roots"),
    ] {
        atomic_json(&home.join(file), &state[field])
            .map_err(|_| MessageError::bad("钉钉绑定保存失败，请检查本机助手目录权限。"))?;
    }
    Ok(())
}

// Restore interrupted changes before normal startup reads or rewrites either
// state file. A pending journal contains only local service state, never paths
// to delete. An interrupted copy is safe to retry (identical files accepted).
pub(super) fn recover(home: &Path) -> Result<(), MessageError> {
    let journal = home.join(PENDING);
    if !journal.try_exists().map_err(io_error)? {
        return Ok(());
    }
    let before: Value = serde_json::from_slice(&fs::read(&journal).map_err(io_error)?)
        .map_err(|_| MessageError::bad("钉钉迁移备份无法读取"))?;
    if !before["bindings"].is_array() || !before["roots"].is_object() {
        return Err(MessageError::bad("钉钉迁移备份不完整"));
    }
    write_state(home, &before)?;
    fs::remove_file(journal).map_err(io_error)
}

fn commit(home: &Path, before: &Value, after: &Value, rules: &[Rule]) -> Result<(), MessageError> {
    let journal = home.join(PENDING);
    if journal.try_exists().map_err(io_error)? {
        return Err(MessageError::bad("请重启本机助手恢复上次迁移。"));
    }
    let backup = home.join(format!("dingtalk-backup-{}.json", uuid::Uuid::new_v4()));
    let saved_rules: serde_json::Map<_, _> = rules
        .iter()
        .map(|r| (r.relative.clone(), json!(r.text)))
        .collect();
    atomic_json(&backup, &json!({"state":before,"rules":saved_rules}))
        .map_err(|_| MessageError::bad("备份钉钉配置失败，未迁移。"))?;
    let mut created = Vec::new();
    let result = (|| {
        for rule in rules.iter().filter(|r| r.create) {
            fs::create_dir_all(rule.path.parent().unwrap()).map_err(io_error)?;
            let mut options = fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&rule.path).map_err(io_error)?;
            created.push(rule);
            file.write_all(rule.text.as_bytes()).map_err(io_error)?;
            file.sync_all().map_err(io_error)?;
        }
        // Recheck the files we will activate after writing. Do not accept
        // edits to a previously identical target during a multi-company move.
        for rule in rules {
            let to = after["roots"][CHANNEL]
                .as_str()
                .ok_or_else(|| MessageError::bad(CHANGED))?;
            let path = checked_path(to, &rule.relative)?;
            if path != rule.path
                || fs::metadata(&path).map_err(io_error)?.len() != rule.text.len() as u64
                || fs::read_to_string(path).map_err(io_error)? != rule.text
            {
                return Err(MessageError::bad(CHANGED));
            }
        }
        atomic_json(&journal, before).map_err(|_| MessageError::bad("无法创建钉钉迁移恢复记录"))?;
        write_state(home, after)?;
        fs::remove_file(&journal).map_err(io_error)
    })();
    if result.is_err() {
        for rule in created {
            if fs::read(&rule.path).is_ok_and(|data| rule.text.as_bytes().starts_with(&data)) {
                let _ = fs::remove_file(&rule.path);
            }
        }
        recover(home)?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::policy::default_config;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("kp-brain-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn renamed_brain_reuses_scoped_rules_and_rechecks_public_directories() {
        let temp = Temp::new();
        let old = temp.0.join("old");
        let new = temp.0.join("new");
        let scoped = format!("{RULE_DIR}/agents/agent");
        let binding = Binding {
            rules_dir: Some(scoped.clone()),
            ..Default::default()
        };
        fs::create_dir_all(old.join(&scoped)).unwrap();
        let from = valid_root(old.to_str().unwrap()).unwrap();
        let mut config = default_config();
        config["knowledge"] = json!(["public"]);
        fs::write(old.join(&scoped).join("config.json"), config.to_string()).unwrap();
        fs::write(old.join(&scoped).join("SKILL.md"), "private rules").unwrap();
        fs::rename(&old, &new).unwrap();
        let to = valid_root(new.to_str().unwrap()).unwrap();
        let prepare = || prepare_rules(&[&binding], &from, &to, "agent");
        assert!(prepare().is_err());
        fs::create_dir(new.join("public")).unwrap();
        let rules = prepare().unwrap();
        assert_eq!(rules.len(), 2);
        assert!(rules.iter().all(|r| !r.create));
        assert!(prepare_rules(&[&binding], &from, &to, "someone-else").is_err());
        fs::create_dir_all(old.join(&scoped)).unwrap();
        fs::write(old.join(&scoped).join("config.json"), config.to_string()).unwrap();
        fs::write(old.join(&scoped).join("SKILL.md"), "different").unwrap();
        assert!(prepare().is_err());
        assert_eq!(
            fs::read_to_string(new.join(scoped).join("SKILL.md")).unwrap(),
            "private rules"
        );
    }

    #[test]
    fn partial_copy_never_overwrites_a_concurrent_edit_and_journal_recovers_both_files() {
        let temp = Temp::new();
        let dir = &temp.0;
        let before = json!({"bindings":[{"id":"a","root":"before","enabled":true}],"roots":{"dingtalk":"before","feishu":"other"}});
        let after = json!({"bindings":[{"id":"a","root":"after","enabled":true}],"roots":{"dingtalk":"after","feishu":"other"}});
        write_state(dir, &before).unwrap();
        let first = dir.join("config.json");
        let second = dir.join("SKILL.md");
        fs::write(&second, "concurrent edit").unwrap();
        let rules = ["config.json", "SKILL.md"].map(|name| Rule {
            relative: name.into(),
            path: dir.join(name),
            create: true,
            text: "new".into(),
        });
        assert!(commit(dir, &before, &after, &rules).is_err());
        assert!(!first.exists());
        assert_eq!(fs::read_to_string(second).unwrap(), "concurrent edit");
        let read = |file: &str| {
            serde_json::from_slice::<Value>(&fs::read(dir.join(file)).unwrap()).unwrap()
        };
        assert_eq!(read("bindings.json"), before["bindings"]);
        atomic_json(&dir.join(PENDING), &before).unwrap();
        atomic_json(&dir.join("bindings.json"), &after["bindings"]).unwrap();
        recover(dir).unwrap();
        assert_eq!(read("bindings.json"), before["bindings"]);
        assert_eq!(read("channel-roots.json"), before["roots"]);
        assert!(!dir.join(PENDING).exists());
    }

    #[test]
    fn shared_or_busy_bindings_cannot_be_silently_moved_or_stopped() {
        let temp = Temp::new();
        let service = MessagingService::open(
            temp.0.join("mcp"),
            PersonaStore::open(temp.0.join("personas")),
            Arc::new(PresenceState::new()),
        );
        let mut inner = service.lock();
        inner.channel_paths.insert(CHANNEL.into(), "old".into());
        let binding = Binding {
            id: "a".into(),
            channel: CHANNEL.into(),
            root: "old".into(),
            agent_id: Some("agent".into()),
            agent_owner: Some("owner".into()),
            enabled: true,
            ..Default::default()
        };
        let mut runtime = MessagingService::new_runtime(binding);
        runtime.active.insert("group".into(), "reply".into());
        inner.runs.insert("a".into(), runtime);
        let mut request = conflict(&inner, "owner", "agent", "new");
        assert_eq!(request["canFresh"], true);
        assert!(conflict(&inner, "other", "agent", "new").is_null());
        request["mode"] = json!("fresh");
        assert!(service
            .apply_brain_change(&mut inner, "owner", "agent", "new", &request)
            .is_err());
        let run = inner.runs.get_mut("a").unwrap();
        run.active.clear();
        run.binding
            .peers
            .push(json!({"agentId":"agent","owner":"peer"}));
        assert!(service
            .apply_brain_change(&mut inner, "owner", "agent", "new", &request)
            .is_err());
        let mut restricted = conflict(&inner, "owner", "agent", "new");
        assert_eq!(restricted["canFresh"], false);
        assert_eq!(restricted["canMigrate"], false);
        restricted["mode"] = json!("fresh");
        assert!(service
            .apply_brain_change(&mut inner, "owner", "agent", "new", &restricted)
            .is_err());
        assert_eq!(inner.channel_paths[CHANNEL], "old");
        assert!(inner.runs["a"].binding.enabled);
    }
}
