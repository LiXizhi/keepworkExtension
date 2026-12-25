//! Keep the last validated pair outside the synced brain. Only fill absent files.
//! An existing, malformed or divergent file always wins over local history.
use super::{
    policy::*,
    refresh::atomic_json,
    service::{Binding, Inner},
    *,
};
use std::fs;

pub(super) const MISSING: &str =
    "自动回复规则缺失，未找到可恢复的本机副本。请恢复原规则，或重建后重新设置。";
const UNSAFE: &str = "无法核实自动回复规则的目录，请检查第二大脑位置和访问权限。";
const CONFLICT: &str = "自动回复规则与本机副本不一致，已暂停代答。请恢复完整规则后重试。";
const SAVE_ERROR: &str = "无法恢复自动回复规则，请检查第二大脑的写入权限和可用空间后重试。";

fn snapshot(home: &Path, b: &Binding) -> PathBuf {
    home.join(format!("{}.rules.json", sha256_hex(&[b.id.as_bytes()])))
}

fn scope(b: &Binding) -> Result<Value, MessageError> {
    let dir = b.rules_dir.as_deref().unwrap_or(RULE_DIR);
    let suffix = if b.channel == "feishu" { "/feishu" } else { "" };
    if !matches!(b.channel.as_str(), "feishu" | "dingtalk")
        || b.id.is_empty()
        || !(dir == RULE_DIR
            || dir == format!("{RULE_DIR}{suffix}")
            || dir == format!("{RULE_DIR}/bindings/{}", b.id)
            || b.agent_id.as_ref().is_some_and(|a| {
                !a.is_empty() && !a.contains('/') && dir == format!("{RULE_DIR}/agents/{a}{suffix}")
            }))
        || valid_root(&b.root).ok().as_ref() != Some(&b.root)
    {
        return Err(MessageError::bad(UNSAFE));
    }
    let meta = fs::metadata(&b.root).map_err(|_| MessageError::bad(UNSAFE))?;
    #[cfg(windows)]
    let identity = std::os::windows::fs::MetadataExt::creation_time(&meta);
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    Ok(json!([
        1,
        b.id,
        b.channel,
        b.profile,
        b.agent_owner,
        b.agent_id,
        b.root,
        identity,
        dir
    ]))
}

fn files(b: &Binding) -> Result<[PathBuf; 2], MessageError> {
    let dir = b.rules_dir.as_deref().unwrap_or(RULE_DIR);
    let path = |file: &str| checked_path(&b.root, &format!("{dir}/{file}"));
    Ok([path("config.json")?, path("SKILL.md")?])
}

fn pair(b: &Binding) -> Result<(Value, String), MessageError> {
    read_rules_raw(&b.root, b.rules_dir.as_deref())
}

pub(super) fn remember(home: &Path, b: &Binding) {
    let path = snapshot(home, b);
    let result = (|| {
        let scope = scope(b)?;
        files(b)?;
        let (config, prompt) = pair(b)?;
        let data = json!([scope, config, prompt]);
        let sum = sha256_hex(&[data.to_string().as_bytes()]);
        atomic_json(&path, &json!({"data":data,"sum":sum}))
    })();
    if result.is_err() {
        // Never let a previous (possibly more permissive) save replace this one.
        let _ = fs::remove_file(path);
        eprintln!("Messaging rule backup unavailable.");
    }
}

pub(super) fn forget(home: &Path, b: &Binding) {
    let _ = fs::remove_file(snapshot(home, b));
}

fn install(b: &Binding, config: &Value, prompt: &str) -> Result<(), MessageError> {
    let [config_path, prompt_path] = files(b)?;
    let text = config.to_string();
    if text.len() > 65_536
        || prompt.len() > 32_768
        || prompt.trim().is_empty()
        || normalize_config(config).as_ref().ok() != Some(config)
    {
        return Err(MessageError::bad(CONFLICT));
    }
    for dir in config_value(config)?.knowledge {
        knowledge_directory_checked(&b.root, &dir).map_err(|_| MessageError::bad(UNSAFE))?;
        checked_path(&b.root, &dir.replace('\\', "/"))?;
    }
    let missing = |path: &Path| {
        path.try_exists()
            .map(|v| !v)
            .map_err(|_| MessageError::bad(UNSAFE))
    };
    let need_config = missing(&config_path)?;
    let need_prompt = missing(&prompt_path)?;
    if !need_config && !need_prompt {
        return Err(MessageError::bad(CONFLICT));
    }
    if !need_config
        && !(fs::metadata(&config_path).is_ok_and(|m| m.len() <= 65_536)
            && fs::read(&config_path)
                .ok()
                .and_then(|s| serde_json::from_slice::<Value>(&s).ok())
                .and_then(|v| normalize_config(&v).ok())
                .as_ref()
                == Some(config))
    {
        return Err(MessageError::bad(CONFLICT));
    }
    if !need_prompt
        && !(fs::metadata(&prompt_path).is_ok_and(|m| m.len() <= 32_768)
            && fs::read_to_string(&prompt_path).ok().as_deref() == Some(prompt))
    {
        return Err(MessageError::bad(CONFLICT));
    }
    let parent = config_path.parent().unwrap();
    fs::create_dir_all(parent).map_err(|_| MessageError::bad(SAVE_ERROR))?;
    for (needed, path, data) in [
        (need_config, config_path, text.as_str()),
        (need_prompt, prompt_path, prompt),
    ] {
        if !needed {
            continue;
        }
        files(b)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&path)
            .map_err(|_| MessageError::bad(SAVE_ERROR))?;
        file.write_all(data.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| MessageError::bad(SAVE_ERROR))?;
    }
    files(b)?;
    if !pair(b).is_ok_and(|(c, p)| c == *config && p == prompt) {
        return Err(MessageError::bad(CONFLICT));
    }
    Ok(())
}

fn unique(inner: &Inner, b: &Binding) -> bool {
    !inner.runs.values().any(|r| {
        r.binding.id != b.id
            && r.binding.root == b.root
            && r.binding.rules_dir.as_deref().unwrap_or(RULE_DIR)
                == b.rules_dir.as_deref().unwrap_or(RULE_DIR)
    })
}

pub(super) fn ensure(home: &Path, inner: &Inner, b: &Binding) -> Result<(), MessageError> {
    let paths = files(b)?;
    if paths.iter().all(|p| p.exists()) {
        return Ok(());
    }
    let expected = scope(b)?;
    if !unique(inner, b) {
        return Err(MessageError::bad(UNSAFE));
    }
    let path = snapshot(home, b);
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= 1_048_576 => {}
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && paths.iter().all(|p| matches!(p.try_exists(), Ok(false))) =>
        {
            return Err(MessageError::bad(MISSING))
        }
        _ => return Err(MessageError::bad(CONFLICT)),
    };
    let saved = fs::read(path)
        .ok()
        .and_then(|s| serde_json::from_slice::<Value>(&s).ok())
        .ok_or_else(|| MessageError::bad(CONFLICT))?;
    let data = &saved["data"];
    if data[0] != expected || saved["sum"] != sha256_hex(&[data.to_string().as_bytes()]) {
        return Err(MessageError::bad(CONFLICT));
    }
    install(b, &data[1], data[2].as_str().unwrap_or_default())
}

impl MessagingService {
    pub(crate) fn rebuild_rules(
        &self,
        owner: &str,
        agent: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let id = input["binding"].as_str().unwrap_or("");
        let stale = || MessageError::bad("连接或规则已变化，请刷新后重试。");
        let personas = self.personas.lock();
        let row = self
            .personas
            .require(&personas, owner, agent)
            .map_err(|_| stale())?;
        let mut inner = self.lock();
        let run = inner.runs.get(id).ok_or_else(stale)?;
        let b = &run.binding;
        if input["confirm"] != true
            || input["profile"] != b.profile
            || input["root"] != b.root
            || row["root"] != b.root
            || b.agent_owner.as_deref() != Some(owner)
            || b.agent_id.as_deref() != Some(agent)
            || inner.closed
            || inner.switching.contains(&b.channel)
            || !unique(&inner, b)
            || run.starting
            || run.status != "error"
            || run.error != MISSING
            || run.owns_identity
            || !run.active.is_empty()
            || run.queues.values().any(|q| !q.is_empty())
            || !matches!(snapshot(&self.home, b).try_exists(), Ok(false))
            || !files(b)?
                .iter()
                .all(|p| matches!(p.try_exists(), Ok(false)))
        {
            return Err(stale());
        }
        scope(b)?;
        let mut disabled = b.clone();
        disabled.enabled = false;
        disabled.feishu_bot_reply_groups.clear();
        disabled.feishu_bot_mentions.clear();
        // Commit the stop before creating anything a restarted service could read.
        let rows: Vec<_> = inner
            .runs
            .values()
            .map(|r| {
                if r.binding.id == id {
                    disabled.to_json()
                } else {
                    r.binding.to_json()
                }
            })
            .collect();
        atomic_json(&self.home.join("bindings.json"), &json!(rows))
            .map_err(|_| MessageError::bad(SAVE_ERROR))?;
        let run = inner.runs.get_mut(id).unwrap();
        run.binding = disabled;
        install(
            &run.binding,
            &channel_defaults(&run.binding.channel),
            DEFAULT_PROMPT,
        )?;
        super::lifecycle::halt_runtime(run);
        run.error.clear();
        remember(&self.home, &run.binding);
        let owners = self.persist_run_and_notify(&mut inner, id);
        drop(inner);
        drop(personas);
        self.bump_owners(owners);
        Ok(json!({"ok":true,"autoReply":false}))
    }
}
