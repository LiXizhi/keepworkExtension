//! Read-only native Codex discovery and owner-scoped history attachment.
//! A wrapper is deliberately left unloaded until an explicit user turn resumes it.
use super::*;

fn codex_only(backend: &str) -> Result<(), String> {
    if backend != "codex" {
        return Err(
            "UNSUPPORTED_FEATURE: Native history import is only available for Codex in Rust MCP"
                .into(),
        );
    }
    Ok(())
}

const AICHAT_CONTEXT_PREFIX: &str = "<aichat_context revision=\"";
const AICHAT_USER_MARKER: &str = "\n</aichat_context>\n<aichat_user_message>\n";

fn visible_user_text(text: &str) -> &str {
    if !text.starts_with(AICHAT_CONTEXT_PREFIX) {
        return text;
    }
    text.split_once(AICHAT_USER_MARKER)
        .map(|(_, visible)| visible)
        .unwrap_or_default()
}

pub(super) fn scrub_visible_item(item: &Value, budget: &mut usize) -> Value {
    if item["type"] == "userMessage"
        && item["content"].as_array().is_some_and(|parts| {
            parts.iter().any(|part| {
                part["text"]
                    .as_str()
                    .is_some_and(|text| text.starts_with(AICHAT_CONTEXT_PREFIX))
            })
        })
    {
        // The context can exceed the display limit before the user's text begins.
        let mut visible = item.clone();
        if let Some(parts) = visible["content"].as_array_mut() {
            for part in parts {
                if let Some(text) = part["text"]
                    .as_str()
                    .filter(|text| text.starts_with(AICHAT_CONTEXT_PREFIX))
                {
                    part["text"] = json!(visible_user_text(text));
                }
            }
        }
        return scrub(&visible, 0, budget);
    }
    scrub(item, 0, budget)
}

fn title(thread: &Value) -> String {
    let preview = thread["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| thread["preview"].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("Codex");
    let title = if preview.starts_with(AICHAT_CONTEXT_PREFIX) {
        let visible = visible_user_text(preview).trim();
        if visible.is_empty() {
            // A clipped preview can still be recovered when opening its history.
            thread["turns"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|turn| turn["items"].as_array().into_iter().flatten())
                .find(|item| item["type"] == "userMessage")
                .and_then(|item| item["content"].as_array())
                .and_then(|parts| parts.iter().find_map(|part| part["text"].as_str()))
                .map(|text| visible_user_text(text).trim())
                .filter(|text| !text.is_empty())
                .unwrap_or("Codex")
        } else {
            visible
        }
    } else {
        preview
    };
    title.chars().take(160).collect()
}

fn timestamp(thread: &Value) -> i64 {
    thread["updatedAt"]
        .as_i64()
        .and_then(|t| t.checked_mul(1000))
        .unwrap_or(0)
}

// The same GrokX home is exposed under different profile IDs to different
// owners. Check ownership before comparing account IDs. A single owner may
// have copies of the same native thread in several independent homes.
fn claimed_thread<'a>(
    sessions: &'a HashMap<String, Session>,
    owner: &str,
    account: Option<&str>,
    thread_id: &str,
) -> Result<Option<&'a Value>, &'static str> {
    let mut found = None;
    for session in sessions.values() {
        let data = &session.data;
        if data["backend"] != "codex" || data["threadId"] != thread_id {
            continue;
        }
        if data["owner"] != owner {
            return Err("Native session unavailable");
        }
        if data["accountId"].as_str() != account {
            // Preserve the default route's exclusion of managed named chats.
            if account.is_none() && data["accountNative"] != true {
                return Err("Native session unavailable");
            }
            continue;
        }
        if found.is_some()
            || (account.is_some() && (data["accountNative"] != true || data["removed"] == true))
        {
            return Err("Native session unavailable");
        }
        found = Some(data);
    }
    Ok(found)
}

/// Reuse the legacy migration's visible-item normalization, including removal
/// of private AIChat instructions. Invalid history must not become an empty log.
pub(super) fn thread_items(thread: &Value, thread_id: &str) -> Result<Vec<Value>, String> {
    if thread["id"].as_str() != Some(thread_id) || !thread["turns"].is_array() {
        return Err("Native Codex history response is incompatible".into());
    }
    let mut items = std::collections::VecDeque::new();
    for turn in thread["turns"].as_array().unwrap() {
        if !turn.is_object() || turn.get("items").is_some_and(|v| !v.is_array()) {
            return Err("Native Codex history items are invalid".into());
        }
        for item in turn["items"].as_array().into_iter().flatten() {
            if !item.is_object() {
                return Err("Native Codex history item is invalid".into());
            }
            items.push_back(item);
            if items.len() > 2000 {
                items.pop_front();
            }
        }
    }
    let mut budget = 2_000_000;
    Ok(items
        .into_iter()
        .map(|item| {
            let mut item = scrub_visible_item(item, &mut budget);
            super::item_stream::visible_reasoning(&mut item);
            item
        })
        .filter(|item| !item.is_null())
        .collect())
}

impl AgentManager {
    async fn native_harness(
        self: &Arc<Self>,
        owner: &str,
        account: Option<&str>,
    ) -> Result<Arc<Harness>, String> {
        let home = account.map(|id| self.codex_home(owner, id)).transpose()?;
        let cwd = self
            .file
            .parent()
            .ok_or("Invalid agent registry")?
            .join("agent-workspaces/model-discovery");
        std::fs::create_dir_all(&cwd).map_err(|_| "Native Codex history workspace unavailable")?;
        self.harness_for(
            "codex",
            &canonical_root(&cwd.to_string_lossy())?,
            false,
            home.as_deref(),
        )
        .await
    }

    async fn native_thread(
        self: &Arc<Self>,
        owner: &str,
        account: Option<&str>,
        thread_id: &str,
    ) -> Result<Value, String> {
        let result = self
            .native_harness(owner, account)
            .await?
            .call(
                "thread/read",
                json!({"threadId":thread_id,"includeTurns":true}),
                RPC_TIMEOUT,
            )
            .await?;
        Ok(result["thread"].clone())
    }

    pub(super) async fn native_codex_busy(
        &self,
        _owner: &str,
        _account: Option<&str>,
        thread: &Value,
    ) -> bool {
        if thread["status"]["type"] == "active" {
            return true;
        }
        #[cfg(target_os = "macos")]
        if thread["status"]["type"] == "notLoaded" {
            let home = match _account {
                Some(account) => self.codex_home(_owner, account).ok(),
                None => match std::env::var_os("CODEX_HOME").filter(|value| !value.is_empty()) {
                    Some(home) => Some(PathBuf::from(home)),
                    None => crate::config::home_dir().map(|home| home.join(".codex")),
                },
            };
            if let Some(home) = home {
                return super::native_activity::is_running(home, thread).await;
            }
        }
        false
    }

    pub(super) async fn native_catalog(
        self: &Arc<Self>,
        owner: &str,
        backend: &str,
        account: Option<&str>,
        query: &BTreeMap<String, String>,
    ) -> Result<Value, String> {
        codex_only(backend)?;
        let mut params = json!({"limit":100,"sortKey":"updated_at","archived":false,
            "modelProviders":[],"sourceKinds":["cli","vscode","exec","appServer"]});
        if let Some(cursor) = query.get("cursor").filter(|s| !s.is_empty()) {
            if cursor.len() > 8192 || cursor.contains('\0') {
                return Err("Invalid native history cursor".into());
            }
            params["cursor"] = json!(cursor);
        }
        let result = self
            .native_harness(owner, account)
            .await?
            .call("thread/list", params, RPC_TIMEOUT)
            .await?;
        let threads = result["data"]
            .as_array()
            .ok_or("Native Codex history list response is incompatible")?;
        let cursor = match result.get("nextCursor") {
            None | Some(Value::Null) => Value::Null,
            Some(Value::String(s)) => json!(s),
            _ => return Err("Native Codex history cursor response is incompatible".into()),
        };
        let sessions = self.sessions.lock().unwrap();
        let rows = threads
            .iter()
            .filter(|t| t["id"].as_str().is_some_and(|thread_id| {
                valid_id(thread_id) && claimed_thread(&sessions, owner, account, thread_id).is_ok()
            }))
            .take(100)
            .map(|t| {
                let workspace = Path::new(t["cwd"].as_str().unwrap_or(""))
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                json!({"backend":"codex","threadId":t["id"],"title":title(t),
                    "workspace":workspace,"updatedAt":timestamp(t),"busy":t["status"]["type"]=="active"})
            })
            .collect::<Vec<_>>();
        let mut result = json!({"sessions":rows,"nextCursor":cursor});
        if let Some(account) = account {
            result["accountId"] = json!(account);
        }
        Ok(result)
    }

    pub(super) async fn native_session(
        self: &Arc<Self>,
        owner: &str,
        backend: &str,
        account: Option<&str>,
        thread_id: &str,
    ) -> Result<Value, String> {
        codex_only(backend)?;
        if !valid_id(thread_id) {
            return Err("Invalid native thread ID".into());
        }
        // Share the creation gate with ordinary sessions. Check ownership before
        // provider I/O and serialize concurrent claims, including different owners.
        let creation = self.creation.lock().await;
        let existing = {
            let sessions = self.sessions.lock().unwrap();
            match claimed_thread(&sessions, owner, account, thread_id)? {
                Some(data)
                    if data["removed"] != true
                        && (data["native"] == true || data["accountNative"] == true) =>
                {
                    Some(data["id"].as_str().unwrap().to_string())
                }
                Some(_) => return Err("Native session unavailable".into()),
                None => None,
            }
        };
        if let Some(existing) = existing {
            drop(creation);
            return self.read_owned(&existing, owner).await;
        }
        if let Some(error) = &self.load_error {
            return Err(error.clone());
        }
        if self.sessions.lock().unwrap().len() >= MAX_SESSIONS {
            return Err("Agent session limit reached".into());
        }
        let thread = self.native_thread(owner, account, thread_id).await?;
        let items = thread_items(&thread, thread_id)?;
        let external_busy = self.native_codex_busy(owner, account, &thread).await;
        let root = canonical_root(
            thread["cwd"]
                .as_str()
                .ok_or("Native Codex workspace unavailable")?,
        )?;
        let session_id = id();
        // Keep registry identifiers valid even when a provider uses a maximal
        // thread ID. The common native-codex-<uuid> spelling stays unchanged.
        let conversation = if let Some(account) = account {
            let key = Sha256::digest([account.as_bytes(), b"\0", thread_id.as_bytes()].concat());
            format!("native-codex-account-{key:x}")
        } else if thread_id.len() <= 147 {
            format!("native-codex-{thread_id}")
        } else {
            format!("native-codex-{:x}", Sha256::digest(thread_id.as_bytes()))
        };
        let mut data = json!({"id":session_id,"owner":owner,"backend":"codex",
            "conversationId":conversation,"threadId":thread_id,
            "title":title(&thread),"roots":[root],"worktrees":[root],
            "rootNames":[root.file_name().unwrap_or_default().to_string_lossy()],
            "nativeWorkspace":{"version":1,"roots":[root],"complete":false},
            "model":thread["model"],"archived":false,"removed":false,"status":"idle","mode":"ask",
            "externalBusy":external_busy,"cursor":0,"items":items,
            "pending":[],"submissions":{},"updatedAt":if timestamp(&thread)==0 {now()}else{timestamp(&thread)},
            "aichatContext":false});
        if let Some(account) = account {
            data["accountId"] = json!(account);
            data["accountNative"] = json!(true);
        } else {
            data["native"] = json!(true);
        }
        let (events, _) = watch::channel(json!({"cursor":0,"session":snapshot(&data)}));
        {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.insert(
                session_id.clone(),
                Session {
                    data,
                    harness: None,
                    native: json!({}),
                    pending: HashMap::new(),
                    events,
                    viewers: Arc::new(AtomicUsize::new(0)),
                    configuration: Arc::new(AsyncMutex::new(())),
                    context_marker: None,
                    restoring: false,
                    needs_native_history: false,
                },
            );
            if let Err(error) = self.persist_changed(&mut sessions, &session_id) {
                sessions.remove(&session_id);
                return Err(error);
            }
        }
        self.view(&session_id, owner)
    }

    pub(super) async fn refresh_native(
        self: &Arc<Self>,
        session_id: &str,
        owner: &str,
    ) -> Result<Value, String> {
        let gate = self.sessions.lock().unwrap()[session_id]
            .configuration
            .clone();
        let _guard = gate.lock().await;
        let data = self.view(session_id, owner)?;
        if ACTIVE.contains(&data["status"].as_str().unwrap_or("")) {
            return Ok(data);
        }
        let account = data["accountId"].as_str();
        let thread = self
            .native_thread(owner, account, data["threadId"].as_str().unwrap())
            .await?;
        let items = thread_items(&thread, data["threadId"].as_str().unwrap())?;
        let external_busy = self.native_codex_busy(owner, account, &thread).await;
        self.edit(session_id, |s| {
            // An explicit turn may claim the session while this read is pending.
            if !ACTIVE.contains(&s.data["status"].as_str().unwrap_or("")) {
                if s.data["title"]
                    .as_str()
                    .is_some_and(|text| text.starts_with(AICHAT_CONTEXT_PREFIX))
                {
                    s.data["title"] = json!(title(&thread));
                }
                s.data["items"] = json!(items);
                s.data["externalBusy"] = json!(external_busy);
            }
            Ok(())
        })
    }
}
