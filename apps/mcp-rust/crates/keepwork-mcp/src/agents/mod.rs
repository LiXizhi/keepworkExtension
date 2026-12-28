//! Native CLI sessions. The browser receives normalized snapshots, never a raw
//! RPC tunnel or a choice of executable. Credentials and tool grants stay in RAM.
mod antigravity;
mod approval;
#[cfg(test)]
mod approval_tests;
mod body;
mod claude;
mod claude_profiles;
mod codex_accounts;
pub(crate) mod codex_proxy;
pub mod context;
pub mod discovery;
mod events;
pub mod harness;
mod history;
mod images;
mod item_stream;
mod native;
#[cfg(target_os = "macos")]
mod native_activity;
mod opencode_config;
mod path_identity;
#[cfg(test)]
mod persistence_tests;
mod sessions;
mod trae;
#[cfg(test)]
use persistence_tests::PersistenceStats;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use discovery::{definition, discover, Protocol, BACKENDS, QWEN_WORK_AUTH_UNAVAILABLE};
use harness::{Harness, HarnessEvent};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{watch, Mutex as AsyncMutex};

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_SESSIONS: usize = 1000;
const ACTIVE: &[&str] = &["starting", "running", "waiting", "uncertain"];
const NATIVE_PERSISTENCE_ERROR: &str = "_nativePersistenceError";
const NATIVE_OBSERVED_STATE: &str = "_nativeObservedState";

fn native_persistence_error(error: &str) -> String {
    format!("NATIVE_STATE_PERSIST_FAILED: Native state could not be saved; its result is not durably confirmed. Do not automatically replay this request. {error}")
}

fn native_observation_identity(data: &Value) -> Value {
    // A fixed-order tuple binds every identity field without duplicating private
    // values in unknown metadata that an older server might pass through.
    let mut identity: Vec<_> = [
        "id",
        "owner",
        "backend",
        "threadId",
        "conversationId",
        "turnId",
        "lastRequestId",
        "cursor",
    ]
    .iter()
    .map(|key| &data[*key])
    .collect();
    if let Some(account) = data.get("accountId") {
        identity.push(account);
    }
    json!(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&identity).expect("JSON identity tuple"))
    ))
}

struct Session {
    data: Value,
    harness: Option<Arc<Harness>>,
    native: Value,
    pending: HashMap<String, (Value, Value)>,
    events: watch::Sender<Value>,
    viewers: Arc<AtomicUsize>,
    configuration: Arc<AsyncMutex<()>>,
    context_marker: Option<String>,
    restoring: bool,
    needs_native_history: bool,
}

pub struct AgentManager {
    file: PathBuf,
    claude_profiles: Arc<claude_profiles::ClaudeProfiles>,
    opencode_config: opencode_config::OpenCodeConfig,
    codex_accounts_lock: Mutex<()>,
    port: u16,
    sessions: Mutex<HashMap<String, Session>>,
    harnesses: AsyncMutex<HashMap<String, Arc<Harness>>>,
    catalogs: AsyncMutex<HashMap<String, Value>>,
    creation: AsyncMutex<()>,
    load_error: Option<String>,
    closing: AtomicBool,
    #[cfg(test)]
    persist_calls: AtomicUsize,
    #[cfg(test)]
    persistence_stats: PersistenceStats,
    pub context: Arc<context::ContextManager>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
fn optional_text(input: &Value, key: &str, max: usize) -> Result<Option<String>, String> {
    match input.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.contains('\0') && text.len() <= max => {
            Ok(if text.is_empty() {
                None
            } else {
                Some(text.clone())
            })
        }
        _ => Err(format!("Invalid {key}")),
    }
}
fn valid_record(data: &Value) -> bool {
    data.is_object()
        && data["id"].as_str().is_some_and(valid_id)
        && data["owner"]
            .as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        && data["threadId"].as_str().is_some_and(valid_id)
        && data["conversationId"].as_str().is_some_and(valid_id)
        && data["roots"].as_array().is_some_and(|r| {
            !r.is_empty()
                && r.len() <= 16
                && r.iter()
                    .all(|v| v.as_str().is_some_and(|s| Path::new(s).is_absolute()))
        })
        && data
            .get("backend")
            .is_none_or(|v| v.as_str().is_some_and(valid_id))
        && data.get("accountId").is_none_or(|v| {
            data["backend"] == "codex"
                && data["native"] != true
                && v.as_str().is_some_and(codex_accounts::valid_account_id)
        })
        && (data["accountNative"] != true || data["accountId"].is_string())
        && data.get("approvalMode").is_none_or(|value| {
            value.is_null()
                || approval::selected(
                    Some(value),
                    data["backend"].as_str().unwrap_or("codex"),
                    None,
                )
                .is_ok()
        })
        && data.get("items").is_none_or(Value::is_array)
        && data.get("submissions").is_none_or(|v| {
            v.as_object().is_some_and(|m| {
                m.iter()
                    .all(|(id, r)| valid_id(id) && r.is_object() && r["state"].is_string())
            })
        })
}
fn mode(input: Option<&Value>, fallback: &str) -> Result<String, String> {
    let selected = input.map(|v| v.as_str().unwrap_or("")).unwrap_or(fallback);
    if !["craft", "ask", "plan"].contains(&selected) {
        return Err("Unsupported agent mode".into());
    }
    Ok(selected.to_string())
}
fn canonical_root(value: &str) -> Result<PathBuf, String> {
    let path = Path::new(value);
    if !path.is_absolute() || !path.is_dir() {
        return Err("Existing absolute local folder required".into());
    }
    let canonical =
        std::fs::canonicalize(path).map_err(|_| "Existing absolute local folder required")?;
    Ok(path_identity::normalize(canonical))
}
fn checked_roots(data: &Value) -> Result<Vec<String>, String> {
    let roots = data["roots"]
        .as_array()
        .ok_or("Select 1–16 local workspace folders")?;
    if roots.is_empty() || roots.len() > 16 {
        return Err("Select 1–16 local workspace folders".into());
    }
    let mut result = vec![];
    for value in roots {
        let root = canonical_root(
            value
                .as_str()
                .ok_or("Existing absolute local folder required")?,
        )?
        .to_string_lossy()
        .into_owned();
        if !result.contains(&root) {
            result.push(root);
        }
    }
    Ok(result)
}
fn owner(headers: &HeaderMap) -> Result<String, String> {
    let raw = headers
        .get("x-agent-owner")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !(32..=128).contains(&raw.len())
        || !raw.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err("Agent owner key required".into());
    }
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    Ok(format!(
        "{:x}",
        Sha256::digest([origin.as_bytes(), b"\0", raw.as_bytes()].concat())
    ))
}
fn snapshot(data: &Value) -> Value {
    let mut out = data.clone();
    let obj = out.as_object_mut().expect("session object");
    // Older Rust registries reject native:true combined with accountId. Keep
    // the named attachment marker additive on disk and normalize it on the wire.
    if obj.remove("accountNative") == Some(Value::Bool(true)) {
        obj.insert("native".into(), Value::Bool(true));
    }
    for key in [
        "owner",
        "submissions",
        "worktrees",
        "sandboxPolicy",
        "nativeMetadata",
        "lastRequestId",
        NATIVE_PERSISTENCE_ERROR,
        NATIVE_OBSERVED_STATE,
    ] {
        obj.remove(key);
    }
    if let Some(error) = data[NATIVE_PERSISTENCE_ERROR].as_str() {
        // Keep actual observations in RAM for a safe local commit retry. Old
        // clients still receive an explicit error instead of a false durable
        // completion, without permitting a second run while one is active.
        if !ACTIVE.contains(&data["status"].as_str().unwrap_or("")) {
            obj.insert("status".into(), json!("error"));
        }
        obj.insert("error".into(), json!(error));
    }
    let last = data["lastRequestId"]
        .as_str()
        .and_then(|id| data["submissions"].get(id).map(|v| (id, v)))
        .or_else(|| {
            data["submissions"]
                .as_object()
                .and_then(|m| m.iter().next_back())
                .map(|(k, v)| (k.as_str(), v))
        });
    obj.insert(
        "lastSubmission".into(),
        last.filter(|(_, value)| value.is_object())
            .map(|(key, value)| {
                let mut value = value.clone();
                value["requestId"] = json!(key);
                value
            })
            .unwrap_or(Value::Null),
    );
    scrub(&out, 0, &mut 2_500_000)
}
fn scrub(value: &Value, depth: usize, budget: &mut usize) -> Value {
    if images::is_inline(value) {
        return json!({"type":"image"});
    }
    if depth > 24 || *budget < 16 {
        return Value::Null;
    }
    *budget -= 16;
    match value {
        Value::String(text) => {
            let limit = (*budget).min(131_072);
            let bounded = text.chars().take(limit).collect::<String>();
            *budget = budget.saturating_sub(bounded.len());
            json!(bounded)
        }
        Value::Array(values) => Value::Array(
            values
                .iter()
                .take(2000)
                .map(|v| scrub(v, depth + 1, budget))
                .collect(),
        ),
        Value::Object(values) => Value::Object(
            values
                .iter()
                .filter(|(key, _)| {
                    let k = key.to_ascii_lowercase();
                    !["token", "password", "secret", "authorization", "cookie"]
                        .iter()
                        .any(|s| k.contains(s))
                })
                .take(2000)
                .map(|(key, v)| (key.clone(), scrub(v, depth + 1, budget)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

impl AgentManager {
    pub fn open(file: PathBuf, port: u16) -> Arc<Self> {
        let mut load_error = None;
        let rows = match std::fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice::<Vec<Value>>(&bytes) {
                Ok(rows) => rows,
                Err(_) => {
                    load_error = Some("Agent registry is unreadable; preserve it and repair it before creating sessions".into());
                    vec![]
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(_) => {
                load_error = Some("Agent registry could not be read".into());
                vec![]
            }
        };
        let mut sessions = HashMap::new();
        let mut ids = std::collections::HashSet::new();
        if rows.len() > 10_000
            || rows.iter().any(|row| {
                !valid_record(row) || !ids.insert(row["id"].as_str().unwrap_or("").to_string())
            })
        {
            load_error=Some("Agent registry contains incompatible or duplicate records; original data was preserved and the registry is read-only".into());
        }
        for mut data in rows {
            if !valid_record(&data) || sessions.contains_key(data["id"].as_str().unwrap_or("")) {
                continue;
            }
            if data["backend"].is_null() {
                data["backend"] = json!("codex");
            }
            if !data["worktrees"].is_array() {
                data["worktrees"] = data["roots"].clone();
            }
            if data[NATIVE_PERSISTENCE_ERROR].is_string()
                && data[NATIVE_OBSERVED_STATE]["status"].is_string()
                && data[NATIVE_OBSERVED_STATE]["identity"] == native_observation_identity(&data)
            {
                // A different session can commit this visible storage error
                // without repairing its unavailable history sidecar. Preserve
                // the observation across restart, but never replay the run.
                data["status"] = data[NATIVE_OBSERVED_STATE]["status"].clone();
                data["error"] = data[NATIVE_OBSERVED_STATE]["error"].clone();
            }
            data.as_object_mut().unwrap().remove(NATIVE_OBSERVED_STATE);
            if ACTIVE.contains(&data["status"].as_str().unwrap_or("")) {
                data["status"] = json!("interrupted");
            }
            data["pending"] = json!([]);
            let needs_native_history = data["backend"] == "codex" && !data["items"].is_array();
            if !data["items"].is_array()
                || (data["backend"] == "gemini" && !data["nativeMetadata"]["nativeId"].is_string())
                || (data["backend"] == "trae" && !data["nativeMetadata"]["driver"].is_string())
            {
                let loaded = history::load(
                    &file,
                    data["backend"].as_str().unwrap_or("codex"),
                    data["threadId"].as_str().unwrap_or(""),
                );
                match loaded {
                    Ok(Some(mut thread)) => {
                        if !data["items"].is_array() {
                            data["items"] = json!(thread["turns"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .flat_map(|t| t["items"].as_array().into_iter().flatten().cloned())
                                .collect::<Vec<_>>());
                        }
                        thread["sessionId"] = data["threadId"].clone();
                        data["nativeMetadata"] = thread;
                    }
                    Ok(None) => {
                        if !data["items"].is_array() {
                            data["items"] = json!([]);
                        }
                    }
                    Err(error) => {
                        if !data["items"].is_array() {
                            data["items"] = json!([]);
                        }
                        data["error"] = json!(error);
                    }
                }
            }
            if !data["submissions"].is_object() {
                data["submissions"] = json!({});
            }
            for receipt in data["submissions"].as_object_mut().unwrap().values_mut() {
                if receipt["state"] == "starting" {
                    receipt["state"] = json!("unknown");
                }
            }
            // Old Rust registries used case-preserved Windows paths. Convert
            // only their spelling; load() still verifies the live real path.
            path_identity::normalize_record(&mut data);
            let (events, _) =
                watch::channel(json!({"cursor":data["cursor"],"session":snapshot(&data)}));
            let native = data["nativeMetadata"].clone();
            sessions.insert(
                data["id"].as_str().unwrap().to_string(),
                Session {
                    data,
                    harness: None,
                    native,
                    pending: HashMap::new(),
                    events,
                    viewers: Arc::new(AtomicUsize::new(0)),
                    configuration: Arc::new(AsyncMutex::new(())),
                    context_marker: None,
                    restoring: false,
                    needs_native_history,
                },
            );
        }
        let claude_profiles = Arc::new(claude_profiles::ClaudeProfiles::new(
            file.parent()
                .unwrap_or(Path::new("."))
                .join("claude-profiles-v1.json"),
        ));
        let opencode_config = opencode_config::OpenCodeConfig::new(
            file.parent()
                .unwrap_or(Path::new("."))
                .join("opencode-provider-v1.json"),
        );
        Arc::new(Self {
            file,
            claude_profiles,
            opencode_config,
            codex_accounts_lock: Mutex::new(()),
            port,
            sessions: Mutex::new(sessions),
            harnesses: AsyncMutex::new(HashMap::new()),
            catalogs: AsyncMutex::new(HashMap::new()),
            creation: AsyncMutex::new(()),
            load_error,
            closing: AtomicBool::new(false),
            #[cfg(test)]
            persist_calls: AtomicUsize::new(0),
            #[cfg(test)]
            persistence_stats: PersistenceStats::default(),
            context: Arc::new(context::ContextManager::new()),
        })
    }

    fn persist(&self, sessions: &mut HashMap<String, Session>) -> Result<(), String> {
        self.persist_with_histories(sessions, |_| true)
    }

    fn persist_changed(
        &self,
        sessions: &mut HashMap<String, Session>,
        changed: &str,
    ) -> Result<(), String> {
        self.persist_with_histories(sessions, |id| id == changed)
    }

    /// Registry records and receipts are still synchronously committed on every
    /// update. Only histories belonging to the edited sessions are rewritten;
    /// unrelated transcripts must not amplify each streamed chunk into N fsyncs.
    /// This is explicit mutation scope, not a cache: a failed registry commit
    /// cannot advance a fingerprint and suppress a required retry.
    fn persist_with_histories(
        &self,
        sessions: &mut HashMap<String, Session>,
        save_history: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        let recovering: Vec<_> = sessions
            .iter()
            .filter(|(id, session)| {
                save_history(id) && session.data.get(NATIVE_PERSISTENCE_ERROR).is_some()
            })
            .map(|(id, session)| (id.clone(), session.data.get("cursor").cloned()))
            .collect();
        for (id, _) in &recovering {
            let data = &mut sessions.get_mut(id).unwrap().data;
            data["cursor"] = json!(data["cursor"].as_u64().unwrap_or(0) + 1);
        }
        if let Err(error) = self.write_registry(sessions, save_history) {
            for (id, cursor) in recovering {
                let data = sessions.get_mut(&id).unwrap().data.as_object_mut().unwrap();
                match cursor {
                    Some(value) => {
                        data.insert("cursor".into(), value);
                    }
                    None => {
                        data.remove("cursor");
                    }
                }
            }
            return Err(error);
        }
        for (id, _) in recovering {
            let session = sessions.get_mut(&id).unwrap();
            session
                .data
                .as_object_mut()
                .unwrap()
                .remove(NATIVE_PERSISTENCE_ERROR);
            let result = self.render(&session.data);
            session
                .events
                .send_replace(json!({"cursor":result["cursor"],"session":result}));
        }
        Ok(())
    }

    fn write_registry(
        &self,
        sessions: &HashMap<String, Session>,
        save_history: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        #[cfg(test)]
        self.persist_calls.fetch_add(1, Ordering::Relaxed);
        if let Some(error) = &self.load_error {
            return Err(error.clone());
        }
        let parent = self.file.parent().ok_or("Invalid agent registry")?;
        std::fs::create_dir_all(parent).map_err(|_| "Could not persist agent registry")?;
        let mut rows = Vec::with_capacity(sessions.len());
        for (id, session) in sessions {
            let write_history = save_history(id);
            #[cfg(test)]
            let write_history = write_history
                || self
                    .persistence_stats
                    .legacy_all_histories
                    .load(Ordering::Relaxed);
            if write_history {
                let history_bytes = history::save(&self.file, &session.data, &session.native)?;
                #[cfg(test)]
                if history_bytes > 0 {
                    self.persistence_stats
                        .history_writes
                        .fetch_add(1, Ordering::Relaxed);
                    self.persistence_stats
                        .history_bytes
                        .fetch_add(history_bytes, Ordering::Relaxed);
                }
                #[cfg(not(test))]
                let _ = history_bytes;
            }
            let mut data = session.data.clone();
            if !write_history && data.get(NATIVE_PERSISTENCE_ERROR).is_some() {
                // Do not make an unrelated session depend on a broken history
                // file, or report this observation as fully committed. Legacy
                // readers see the existing error status; Rust retains enough
                // private metadata for a later, local-only commit retry.
                data[NATIVE_OBSERVED_STATE] = json!({
                    "status":data["status"], "error":data["error"],
                    "identity":native_observation_identity(&data),
                });
                let visible = snapshot(&data);
                data["status"] = visible["status"].clone();
                data["error"] = visible["error"].clone();
            } else {
                data.as_object_mut()
                    .unwrap()
                    .remove(NATIVE_PERSISTENCE_ERROR);
                data.as_object_mut().unwrap().remove(NATIVE_OBSERVED_STATE);
            }
            // Node Codex history lives in the CLI. Preserve its unresolved
            // absence across unrelated registry saves and shutdown.
            if session.needs_native_history {
                data.as_object_mut().unwrap().remove("items");
            }
            let mut metadata = serde_json::Map::new();
            for key in [
                "sessionId",
                "models",
                "modes",
                "configOptions",
                "driver",
                "nativeId",
            ] {
                if let Some(value) = session.native.get(key) {
                    metadata.insert(key.into(), value.clone());
                }
            }
            data["nativeMetadata"] = Value::Object(metadata);
            rows.push(data);
        }
        let temporary = self.file.with_extension("json.tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        let mut file = options
            .open(&temporary)
            .map_err(|_| "Could not persist agent registry")?;
        let bytes = serde_json::to_vec(&rows).map_err(|_| "Could not persist agent registry")?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| "Could not persist agent registry")?;
        #[cfg(test)]
        {
            self.persistence_stats
                .registry_writes
                .fetch_add(1, Ordering::Relaxed);
            self.persistence_stats
                .registry_bytes
                .fetch_add(bytes.len(), Ordering::Relaxed);
        }
        std::fs::rename(temporary, &self.file)
            .map_err(|_| "Could not persist agent registry".into())
    }

    fn view(&self, session_id: &str, owner: &str) -> Result<Value, String> {
        let mut sessions = self.sessions.lock().expect("agent sessions");
        let recover = sessions
            .get(session_id)
            .filter(|s| s.data["owner"] == owner && s.data["removed"] != true)
            .ok_or("Agent session not found")?
            .data
            .get(NATIVE_PERSISTENCE_ERROR)
            .is_some();
        if recover {
            // Retry only the local state commit, never the native request.
            // A continuing fault remains visible through the error snapshot.
            let _ = self.persist_changed(&mut sessions, session_id);
        }
        let s = sessions
            .get(session_id)
            .filter(|s| s.data["owner"] == owner && s.data["removed"] != true)
            .ok_or("Agent session not found")?;
        Ok(self.render(&s.data))
    }
    fn render(&self, data: &Value) -> Value {
        let mut view = snapshot(data);
        if data["aichatContext"] == true {
            view["context"] = self.context.snapshot(
                data["owner"].as_str().unwrap_or(""),
                data["conversationId"].as_str().unwrap_or(""),
            );
        }
        view
    }
    fn edit<F>(&self, session_id: &str, edit: F) -> Result<Value, String>
    where
        F: FnOnce(&mut Session) -> Result<(), String>,
    {
        self.edit_state(session_id, None, false, edit)
    }

    fn edit_native<F>(
        &self,
        session_id: &str,
        expected_turn: Option<&str>,
        edit: F,
    ) -> Result<Value, String>
    where
        F: FnOnce(&mut Session) -> Result<(), String>,
    {
        self.edit_state(session_id, expected_turn, true, edit)
    }

    fn edit_state<F>(
        &self,
        session_id: &str,
        expected_turn: Option<&str>,
        observed: bool,
        edit: F,
    ) -> Result<Value, String>
    where
        F: FnOnce(&mut Session) -> Result<(), String>,
    {
        let mut sessions = self.sessions.lock().expect("agent sessions");
        let session = sessions
            .get_mut(session_id)
            .ok_or("Agent session not found")?;
        if expected_turn.is_some_and(|turn| session.data["turnId"] != turn) {
            return Ok(self.render(&session.data));
        }
        let original = session.data.clone();
        if let Err(error) = edit(session) {
            session.data = original;
            return Err(error);
        }
        session.data["updatedAt"] = json!(now());
        session.data["cursor"] = json!(session.data["cursor"].as_u64().unwrap_or(0) + 1);
        if let Some(items) = session.data["items"].as_array_mut() {
            while items.len() > 2000
                || (items.len() > 1
                    && serde_json::to_vec(items).map(|b| b.len()).unwrap_or(0) > 2_000_000)
            {
                items.remove(0);
            }
        }
        let persistence_error = self.persist_changed(&mut sessions, session_id).err();
        if let Some(error) = &persistence_error {
            if !observed {
                sessions.get_mut(session_id).unwrap().data = original;
                return Err(error.clone());
            }
            // An observed native outcome cannot be rolled back into a running
            // process. Retain it for recovery and publish its storage failure.
            sessions.get_mut(session_id).unwrap().data[NATIVE_PERSISTENCE_ERROR] =
                json!(native_persistence_error(error));
        }
        let session = &sessions[session_id];
        let result = self.render(&session.data);
        session
            .events
            .send_replace(json!({"cursor":result["cursor"],"session":result}));
        match persistence_error {
            Some(error) => Err(error),
            None => Ok(result),
        }
    }

    async fn harness_for(
        self: &Arc<Self>,
        backend: &str,
        cwd: &Path,
        metadata_only: bool,
        codex_home: Option<&Path>,
    ) -> Result<Arc<Harness>, String> {
        self.harness_with_provider(backend, cwd, metadata_only, codex_home, None, None)
            .await
    }

    async fn harness_with_provider(
        self: &Arc<Self>,
        backend: &str,
        cwd: &Path,
        metadata_only: bool,
        codex_home: Option<&Path>,
        provider: Option<opencode_config::Launch>,
        opencode_session: Option<&str>,
    ) -> Result<Arc<Harness>, String> {
        if self.closing.load(Ordering::Acquire) {
            return Err("Agent service is stopping".into());
        }
        let key = if let Some(session_id) = opencode_session {
            // OpenCode registers ACP MCP servers process-wide within a directory.
            // AIChat's bridge holds a different capability for each conversation.
            let generation = provider.as_ref().map_or("", |p| p.generation.as_str());
            format!("opencode-session\0{session_id}\0{generation}")
        } else if let Some(provider) = &provider {
            format!(
                "opencode-managed\0{}\0{}",
                provider.generation,
                cwd.display()
            )
        } else if let Some(home) = codex_home {
            // All workspaces for a named account share a process so login and
            // discovery see the same native state. Threads still pass their cwd.
            format!("codex-account\0{}", home.display())
        } else if metadata_only {
            format!("metadata\0{backend}\0{}", cwd.display())
        } else {
            format!("{backend}\0{}", cwd.display())
        };
        let mut harnesses = self.harnesses.lock().await;
        let codex_proxy = (backend == "codex")
            .then(|| codex_proxy::read(&self.codex_proxy_file()))
            .transpose()?;
        let key = if let Some(proxy) = &codex_proxy {
            self.retire_stale_codex(&mut harnesses, proxy);
            if proxy.is_empty() {
                key
            } else {
                format!("codex-proxy\0{proxy}\0{key}")
            }
        } else {
            key
        };
        if let Some(provider) = &provider {
            let current = format!("opencode-managed\0{}\0", provider.generation);
            harnesses.retain(|key, harness| {
                if key.starts_with("opencode-managed\0")
                    && !key.starts_with(&current)
                    && Arc::strong_count(harness) <= 2
                {
                    harness.close();
                    false
                } else {
                    true
                }
            });
        }
        if let Some(harness) = harnesses.get(&key).filter(|h| h.alive()) {
            return Ok(Arc::clone(harness));
        }
        if harnesses.len() >= 32 {
            harnesses.retain(|_, h| h.alive());
            if harnesses.len() >= 32 {
                let mut sessions = self.sessions.lock().unwrap();
                let idle = harnesses
                    .iter()
                    .filter_map(|(key, harness)| {
                        let (id, generation) =
                            key.strip_prefix("opencode-session\0")?.split_once('\0')?;
                        let session = sessions.get(id).filter(|s| {
                            s.harness.as_ref().is_some_and(|h| Arc::ptr_eq(h, harness))
                        });
                        // The map and event task hold two references. A bound
                        // session holds one more. Leave in-flight calls alone.
                        if Arc::strong_count(harness) > 2 + usize::from(session.is_some()) {
                            return None;
                        }
                        if let Some(session) = session {
                            let capabilities = harness.capabilities();
                            if session.restoring
                                || ACTIVE.contains(&session.data["status"].as_str().unwrap_or(""))
                                || (capabilities["agentCapabilities"]["loadSession"] != true
                                    && capabilities["loadSession"] != true)
                                || (!generation.is_empty()
                                    && self
                                        .opencode_config
                                        .launch(session.data["model"].as_str())
                                        .ok()
                                        .flatten()
                                        .is_none_or(|p| p.generation != generation))
                            {
                                return None;
                            }
                        }
                        Some((
                            key.clone(),
                            id.to_string(),
                            session
                                .and_then(|s| s.data["updatedAt"].as_u64())
                                .unwrap_or_default(),
                        ))
                    })
                    .min_by_key(|(_, _, updated)| *updated);
                let Some((idle_key, session_id, _)) = idle else {
                    return Err("Native CLI process limit reached".into());
                };
                let idle_harness = harnesses.remove(&idle_key).unwrap();
                if let Some(session) = sessions.get_mut(&session_id) {
                    if session
                        .harness
                        .as_ref()
                        .is_some_and(|h| Arc::ptr_eq(h, &idle_harness))
                    {
                        session.harness = None;
                    }
                }
                idle_harness.close();
            }
        }
        let harness = if let Some(provider) = provider {
            Harness::start_with_opencode(cwd, &provider).await?
        } else if let Some(proxy) = &codex_proxy {
            Harness::start_with_codex_proxy(cwd, codex_home, proxy).await?
        } else {
            Harness::start_with_claude_profiles(backend, cwd, Arc::clone(&self.claude_profiles))
                .await?
        };
        let mut events = harness.subscribe();
        let weak = Arc::downgrade(self);
        let child = Arc::clone(&harness);
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        child.close();
                        HarnessEvent::Exit {
                            message:
                                "Native CLI event limit exceeded; inspect state before retrying"
                                    .into(),
                        }
                    }
                    Err(_) => break,
                };
                let done = matches!(event, HarnessEvent::Exit { .. });
                if let Some(manager) = weak.upgrade() {
                    manager.on_event(&child, event).await;
                } else {
                    child.close();
                    break;
                }
                if done {
                    break;
                }
            }
        });
        harnesses.insert(key, harness.clone());
        Ok(harness)
    }

    fn codex_proxy_file(&self) -> PathBuf {
        self.file.with_file_name("codex-proxy-v1.json")
    }

    fn retire_stale_codex(&self, harnesses: &mut HashMap<String, Arc<Harness>>, proxy: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        harnesses.retain(|key, harness| {
            let launched_proxy = key
                .strip_prefix("codex-proxy\0")
                .and_then(|scoped| scoped.split_once('\0'))
                .map_or("", |(url, _)| url);
            if harness.backend() != "codex" || launched_proxy == proxy {
                return true;
            }
            let bound = |session: &&mut Session| {
                session
                    .harness
                    .as_ref()
                    .is_some_and(|child| Arc::ptr_eq(child, harness))
            };
            let mut count = 0;
            for session in sessions.values_mut().filter(bound) {
                if session.restoring
                    || session.data["externalBusy"] == true
                    || ACTIVE.contains(&session.data["status"].as_str().unwrap_or(""))
                {
                    return true;
                }
                count += 1;
            }
            // The map and event task own two references. Protect live RPCs too.
            if Arc::strong_count(harness) > 2 + count {
                return true;
            }
            for session in sessions.values_mut().filter(bound) {
                session.harness = None;
            }
            harness.close();
            false
        });
    }

    pub async fn close(&self) {
        self.closing.store(true, Ordering::Release);
        self.context.close();
        for child in self.harnesses.lock().await.values() {
            child.shutdown().await;
        }
        let mut sessions = self.sessions.lock().expect("agent sessions");
        for s in sessions.values_mut() {
            if ACTIVE.contains(&s.data["status"].as_str().unwrap_or("")) {
                s.data["status"] = json!("interrupted");
            }
            s.data["pending"] = json!([]);
            s.pending.clear();
            s.events.send_replace(json!({"closed":true}));
        }
        let _ = self.persist(&mut sessions);
    }

    fn stream(&self, session_id: &str, owner: &str) -> Result<Response, String> {
        self.view(session_id, owner)?;
        let sessions = self.sessions.lock().expect("agent sessions");
        let s = &sessions[session_id];
        if s.viewers.fetch_add(1, Ordering::AcqRel) >= 8 {
            s.viewers.fetch_sub(1, Ordering::AcqRel);
            return Err("Too many session viewers".into());
        }
        struct Viewer(Arc<AtomicUsize>);
        impl Drop for Viewer {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let state = (s.events.subscribe(), true, Viewer(s.viewers.clone()));
        let stream = futures_util::stream::unfold(state, |(mut rx, first, viewer)| async move {
            let value = if first {
                rx.borrow_and_update().clone()
            } else {
                match tokio::time::timeout(Duration::from_secs(20), rx.changed()).await {
                    Ok(Ok(())) => rx.borrow_and_update().clone(),
                    Ok(Err(_)) => return None,
                    Err(_) => {
                        return Some((
                            Ok::<Bytes, std::io::Error>(Bytes::from_static(b"\n")),
                            (rx, false, viewer),
                        ))
                    }
                }
            };
            if value["closed"] == true {
                return None;
            }
            Some((Ok(Bytes::from(format!("{value}\n"))), (rx, false, viewer)))
        });
        Ok(Response::builder()
            .status(200)
            .header(header::CONTENT_TYPE, "application/x-ndjson")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from_stream(stream))
            .unwrap())
    }
}

pub fn handle<'a>(
    manager: Arc<AgentManager>,
    method: &'a str,
    path: &'a str,
    query: &'a BTreeMap<String, String>,
    headers: &'a HeaderMap,
    req: Request,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send + 'a>> {
    Box::pin(async move {
        let mut response = handle_request(manager, method, path, query, headers, req).await;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
        response
    })
}

async fn handle_request(
    manager: Arc<AgentManager>,
    method: &str,
    path: &str,
    query: &BTreeMap<String, String>,
    headers: &HeaderMap,
    req: Request,
) -> Response {
    let owner = match owner(headers) {
        Ok(owner) => owner,
        Err(error) => return error_response(&error),
    };
    if path.starts_with("/agents/contexts/") {
        return manager
            .context
            .clone()
            .handle(&owner, method, path, query, req)
            .await;
    }
    let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
    if let ["agents", "account-sessions", session_id, ..] = parts.as_slice() {
        match manager.view(session_id, &owner) {
            Ok(session) if session["accountId"].is_string() => {}
            Ok(_) => return error_response("Named Codex account session required"),
            Err(error) => return error_response(&error),
        }
    }
    let image_turn = matches!(
        parts.as_slice(),
        [
            "agents",
            "sessions" | "account-sessions",
            _,
            "image-turns" | "approval-image-turns"
        ]
    );
    let input = if ["POST", "PATCH"].contains(&method) {
        if !headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .starts_with("application/json")
        {
            return error_response("JSON required");
        }
        let limit = if image_turn {
            7_000_000
        } else if parts.as_slice() == ["agents", "codex", "proxy"] {
            16_384
        } else {
            2_000_000
        };
        match body::read(req.into_body(), limit).await {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(value) if value.is_object() => value,
                _ => return error_response("JSON object required"),
            },
            Err(_) => return error_response("Request too large"),
        }
    } else {
        json!({})
    };
    let result: Result<Value, String> = match (method, parts.as_slice()) {
        ("GET", ["agents", "codex", "proxy"]) => {
            codex_proxy::read(&manager.codex_proxy_file()).map(|url| codex_proxy::snapshot(&url))
        }
        ("PATCH", ["agents", "codex", "proxy"]) => {
            // Linearize a saved setting with the selection and launch of CLI processes.
            let _harnesses = manager.harnesses.lock().await;
            codex_proxy::save(&manager.codex_proxy_file(), &input)
        }
        ("GET", ["agents", "codex", "accounts"]) => manager.codex_accounts(&owner),
        ("POST", ["agents", "codex", "accounts"]) => manager.create_codex_account(&owner, &input),
        ("POST", ["agents", "codex", "accounts", id, "login"]) => {
            if !input.as_object().is_some_and(|object| object.is_empty()) {
                Err("Unexpected Codex login fields".into())
            } else {
                match codex_accounts::account_id("codex", Some(&json!(id))) {
                    Ok(account) => manager.login_codex(&owner, account).await,
                    Err(error) => Err(error),
                }
            }
        }
        ("GET", ["agents", "claude", "config"]) => {
            manager.claude_profiles.call("read", None, &input)
        }
        ("POST", ["agents", "claude", "config", "profiles"]) => {
            manager.claude_profiles.call("create", None, &input)
        }
        ("POST", ["agents", "claude", "config", "activate"]) => {
            manager.claude_profiles.call("activate", None, &input)
        }
        ("PATCH" | "DELETE", ["agents", "claude", "config", "profiles", id]) if valid_id(id) => {
            manager.claude_profiles.call(
                if method == "PATCH" {
                    "update"
                } else {
                    "delete"
                },
                Some(id),
                &input,
            )
        }
        (_, ["agents", "claude", "config", ..]) => {
            return crate::http::json_response(
                StatusCode::NOT_FOUND,
                &json!({"error":"Unknown Claude configuration operation"}),
            )
        }
        ("GET" | "PATCH" | "DELETE", ["agents", "opencode", "config"]) => {
            manager.opencode_config.call(method, &input)
        }
        ("POST", ["agents", "opencode", "models"]) => {
            return match manager.opencode_config.discover_models(&input).await {
                Ok(value) => crate::http::json_response(StatusCode::OK, &value),
                Err(error) => {
                    // The client offers a key prompt for AUTH_REQUIRED instead of
                    // treating a missing key as an unreachable provider.
                    let (message, code) = match error.strip_prefix("AUTH_REQUIRED:") {
                        Some(message) => (message, Some("AUTH_REQUIRED")),
                        None => (error.as_str(), None),
                    };
                    let mut body = json!({"error":message});
                    if let Some(code) = code {
                        body["code"] = json!(code);
                    }
                    crate::http::json_response(StatusCode::BAD_REQUEST, &body)
                }
            };
        }
        ("GET", ["agents", "backends"]) => manager.backends(&owner, query).await,
        ("GET", ["agents", "accounts"]) => Ok(manager.accounts()),
        ("POST", ["agents", "login"]) => manager.login(&owner, &input).await,
        ("GET", ["agents", "account-native-codex", account]) => {
            manager
                .native_catalog(&owner, "codex", Some(account), query)
                .await
        }
        ("GET", ["agents", "account-native-codex", account, thread_id]) => {
            manager
                .native_session(&owner, "codex", Some(account), thread_id)
                .await
        }
        ("GET", ["agents", "native-codex"]) => {
            manager.native_catalog(&owner, "codex", None, query).await
        }
        ("GET", ["agents", "native-codex", thread_id]) => {
            manager
                .native_session(&owner, "codex", None, thread_id)
                .await
        }
        ("GET", ["agents", "native-sessions", backend]) => {
            manager.native_catalog(&owner, backend, None, query).await
        }
        ("GET", ["agents", "native-sessions", backend, thread_id]) => {
            manager
                .native_session(&owner, backend, None, thread_id)
                .await
        }
        ("GET", ["agents", "sessions"]) => manager.list(&owner, query),
        ("POST", ["agents", "sessions"]) => manager.create(&owner, &input).await,
        ("POST", ["agents", "account-sessions" | "account-approval-sessions"]) => {
            if !input["accountId"]
                .as_str()
                .is_some_and(codex_accounts::valid_account_id)
            {
                Err("Named Codex account ID required".into())
            } else if path
                .trim_end_matches('/')
                .ends_with("/account-approval-sessions")
                && input.get("approvalMode").is_none()
            {
                Err("approvalMode required".into())
            } else {
                manager.create(&owner, &input).await
            }
        }
        ("POST", ["agents", "approval-sessions"]) => {
            if input.get("approvalMode").is_none() {
                Err("approvalMode required".into())
            } else {
                manager.create(&owner, &input).await
            }
        }
        ("GET", ["agents", "sessions" | "account-sessions", session_id]) => {
            manager.read_owned(session_id, &owner).await
        }
        ("PATCH", ["agents", "sessions" | "account-sessions", session_id]) => {
            manager.update(session_id, &owner, &input)
        }
        ("POST", ["agents", "sessions" | "account-sessions", session_id, "turns"]) => {
            manager.turn(session_id, &owner, &input).await
        }
        (
            "POST",
            ["agents", "sessions" | "account-sessions", session_id, "approval-turns" | "approval-image-turns"],
        ) => {
            if input.get("approvalMode").is_none() {
                Err("approvalMode required".into())
            } else if image_turn && !input["images"].is_array() {
                Err("Missing images".into())
            } else {
                manager.turn(session_id, &owner, &input).await
            }
        }
        ("POST", ["agents", "sessions" | "account-sessions", session_id, "image-turns"]) => {
            if !input["images"].is_array() {
                Err("Missing images".into())
            } else {
                manager.turn(session_id, &owner, &input).await
            }
        }
        ("POST", ["agents", "sessions" | "account-sessions", session_id, "interrupt"]) => {
            manager.interrupt(session_id, &owner).await
        }
        ("POST", ["agents", "sessions" | "account-sessions", session_id, "respond"]) => {
            manager.respond(session_id, &owner, &input).await
        }
        ("GET", ["agents", "sessions" | "account-sessions", session_id, "events"]) => {
            return match manager.stream(session_id, &owner) {
                Ok(response) => response,
                Err(error) => error_response(&error),
            }
        }
        _ => Err(
            "UNSUPPORTED_FEATURE: This native CLI operation is not available in Rust MCP".into(),
        ),
    };
    match result {
        Ok(value) => crate::http::json_response(StatusCode::OK, &value),
        Err(error) => error_response(&error),
    }
}

fn error_response(error: &str) -> Response {
    let unsupported = error.contains("UNSUPPORTED_FEATURE") || error.contains("not yet available");
    let unknown = error.starts_with("SUBMISSION_UNKNOWN:");
    let message = error.strip_prefix("SUBMISSION_UNKNOWN:").unwrap_or(error);
    let mut body = json!({"error":message,"acceptanceUnknown":unknown});
    if unsupported {
        body["code"] = json!("UNSUPPORTED_FEATURE");
    }
    crate::http::json_response(
        if unsupported {
            StatusCode::UNPROCESSABLE_ENTITY
        } else {
            StatusCode::BAD_REQUEST
        },
        &body,
    )
}
