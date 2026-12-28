//! Explicit, receive-only DingTalk history refresh. Ordinary inbox reads stay local.

use super::dingtalk::{
    ding_automated_text, dingtalk_call_checked, dingtalk_identity_matches, dingtalk_status,
};
use super::policy::now_ms;
use super::service::{Binding, Inner};
use super::*;
use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

const DAY: i64 = 86_400_000;
const OVERLAP: i64 = 600_000;

#[derive(Clone, Serialize, Deserialize)]
struct Checkpoint {
    since: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<Window>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Window {
    start: i64,
    end: i64,
    cursor: String,
    #[serde(default)]
    visited: Vec<String>,
}

pub(super) fn atomic_json(path: &Path, value: &Value) -> Result<(), MessageError> {
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(value.to_string().as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
        return Err(MessageError::bad("钉钉刷新记录保存失败，未跳过补收位置"));
    }
    Ok(())
}

fn checkpoint(path: &Path, seed: i64) -> Result<Checkpoint, MessageError> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let state: Checkpoint = serde_json::from_slice(&bytes)
                .map_err(|_| MessageError::bad("钉钉补收记录无法读取，未跳过历史消息"))?;
            if state.since <= 0
                || state.pending.as_ref().is_some_and(|window| {
                    window.start <= 0
                        || window.end <= window.start
                        || window.end - window.start > DAY
                        || window.cursor.is_empty()
                        || window.cursor.len() > 16_384
                        || window.visited.len() > 10_000
                })
            {
                return Err(MessageError::bad("钉钉补收记录无法读取，未跳过历史消息"));
            }
            Ok(state)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Checkpoint {
            since: (seed / 1000 * 1000).max(1),
            pending: None,
        }),
        Err(_) => Err(MessageError::bad("钉钉补收记录无法读取，未跳过历史消息")),
    }
}

fn wall_time(time: i64) -> Result<String, MessageError> {
    DateTime::<Utc>::from_timestamp_millis(time)
        .map(|time| {
            (time + chrono::Duration::hours(8))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .ok_or_else(|| MessageError::bad("Invalid DingTalk history time"))
}

pub(crate) fn message_time(value: &Value) -> Option<i64> {
    let numeric = value
        .as_i64()
        .or_else(|| value.as_str()?.parse::<i64>().ok());
    let time = if let Some(time) = numeric {
        if time < 1_000_000_000_000 {
            time.checked_mul(1000)?
        } else {
            time
        }
    } else {
        let text = value.as_str()?;
        DateTime::parse_from_rfc3339(text)
            .map(|time| time.timestamp_millis())
            .ok()
            .or_else(|| {
                let wall = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").ok()?;
                FixedOffset::east_opt(8 * 3600)?
                    .from_local_datetime(&wall)
                    .single()
                    .map(|time| time.timestamp_millis())
            })?
    };
    (time > 0).then_some(time)
}

fn history_page(
    value: &Value,
    self_id: &str,
    user_id: &str,
    corp: &str,
) -> Result<(Vec<Value>, String), MessageError> {
    let incomplete = || MessageError::bad("钉钉历史消息读取不完整，保留补收位置");
    let result = &value["result"];
    if value["success"] != true
        || value["partial"].as_bool() == Some(true)
        || value["failures"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    {
        return Err(incomplete());
    }
    let has_more = result["hasMore"].as_bool().ok_or_else(incomplete)?;
    let chats = result["conversationMessagesList"]
        .as_array()
        .ok_or_else(incomplete)?;
    let mut messages = Vec::new();
    for chat in chats {
        if !super::dingtalk::belongs_to_organization(chat, corp) {
            continue;
        }
        let direct = chat["singleChat"].as_bool().ok_or_else(incomplete)?;
        for row in chat["messages"].as_array().ok_or_else(incomplete)? {
            if !super::dingtalk::belongs_to_organization(row, corp) {
                continue;
            }
            let id = row["openMessageId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(incomplete)?;
            let conversation = row["openConversationId"]
                .as_str()
                .or_else(|| chat["openConversationId"].as_str())
                .filter(|id| !id.is_empty())
                .ok_or_else(incomplete)?;
            let sender = row["senderOpenDingTalkId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(incomplete)?;
            let time = message_time(&row["createTime"]).ok_or_else(incomplete)?;
            let text = row["content"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .unwrap_or("[非文本消息]");
            let automated = row["sendType"].as_str().is_some_and(|kind| {
                ["robot", "bot", "app"]
                    .iter()
                    .any(|v| kind.eq_ignore_ascii_case(v))
            }) || text == "[非文本消息]"
                || ding_automated_text(text);
            let mut message = json!({
                "id":id,"conversation":conversation,"sender":sender,"time":time,
                "text":text.chars().take(16_000).collect::<String>(),"kind":if direct {"direct"} else {"group"},
                "direction":if sender == self_id || sender == user_id || row["sender"].as_str() == Some(user_id) {"out"} else {"in"},
                "automated":automated,"state":"synced",
            });
            if message["direction"] == "in" {
                let label =
                    super::dingtalk::ding_display_name(&row["sender"], sender).or_else(|| {
                        if !direct || chat["openConversationId"] != conversation {
                            return None;
                        }
                        super::dingtalk::ding_display_name(&chat["title"], sender)
                    });
                if let Some(name) = label {
                    message["senderName"] = json!(name);
                }
            }
            messages.push(message);
        }
    }
    let next = if has_more {
        match &result["nextCursor"] {
            Value::String(cursor) => cursor.clone(),
            Value::Number(cursor) => cursor.to_string(),
            _ => String::new(),
        }
    } else {
        String::new()
    };
    if has_more && (next.is_empty() || next == "0" || next.len() > 16_384) {
        return Err(incomplete());
    }
    Ok((messages, next))
}

pub(crate) async fn history_self(
    root: &str,
    profile: &str,
    status: &Value,
) -> Result<String, MessageError> {
    if let Some(id) = status["identity"]["open_dingtalk_id"]
        .as_str()
        .or_else(|| status["identity"]["openDingTalkId"].as_str())
        .filter(|id| !id.is_empty())
    {
        return Ok(id.to_string());
    }
    let user = profile.split(':').nth(1).unwrap_or("");
    let args = [
        "chat".into(),
        "+search-msg".into(),
        "--senders".into(),
        user.into(),
        "--limit".into(),
        "1".into(),
        "--no-reactions".into(),
        "--profile".into(),
        profile.into(),
        "--format".into(),
        "json".into(),
    ];
    // Retry one incomplete read during startup, never an error or a different identity.
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
        }
        let value = dingtalk_call_checked(root, &args).await?;
        if let Some(open_id) = resolved_self_id(&value, profile, user)? {
            return Ok(open_id.to_string());
        }
    }
    Err(MessageError::bad("无法核实本人钉钉身份，暂不补收"))
}

fn resolved_self_id<'a>(
    value: &'a Value,
    profile: &str,
    user: &str,
) -> Result<Option<&'a str>, MessageError> {
    if value["success"] == false || value["ok"] == false || value["partial"] == true {
        return Err(MessageError::bad("钉钉身份解析结果不完整"));
    }
    let Some(rows) = value["resolvedFilters"]["senders"]
        .as_array()
        .filter(|r| !r.is_empty())
    else {
        return Ok(None);
    };
    let row = &rows[0];
    if rows.len() != 1
        || (!row["profile"].is_null() && row["profile"] != profile)
        || (!row["selected"]["userId"].is_null() && row["selected"]["userId"] != user)
    {
        return Err(MessageError::bad(
            "无法核实本人钉钉身份，返回的身份与所选企业账号不一致",
        ));
    }
    if row["status"] != "resolved" || row["profile"] != profile || row["selected"]["userId"] != user
    {
        return Ok(None);
    }
    Ok(row["selected"]["openDingTalkId"]
        .as_str()
        .filter(|id| !id.is_empty()))
}

#[test]
fn enterprise_self_resolution_distinguishes_incomplete_and_wrong_identity() {
    let check = |value: &Value| {
        resolved_self_id(value, "corp:user", "user").map(|id| id.map(str::to_owned))
    };
    assert_eq!(check(&json!({})).unwrap(), None);
    let mut value = json!({"resolvedFilters":{"senders":[{"profile":"corp:user","status":"resolved",
        "selected":{"userId":"user","openDingTalkId":"verified"}}]}});
    assert_eq!(check(&value).unwrap().as_deref(), Some("verified"));
    let row = value["resolvedFilters"]["senders"][0].clone();
    assert!(check(&json!({"partial":true,"resolvedFilters":{"senders":[row]}})).is_err());
    assert!(check(&json!({"resolvedFilters":{"senders":[row,row]}})).is_err());
    let mut mismatch = value.clone();
    mismatch["resolvedFilters"]["senders"][0]["selected"]["userId"] = json!("other");
    assert!(check(&mismatch).is_err());
    value["resolvedFilters"]["senders"][0]["profile"] = json!("other:user");
    assert!(check(&value).is_err());
}

fn still_current(inner: &Inner, binding: &Binding, generation: u64) -> bool {
    !inner.closed
        && inner.runs.get(&binding.id).is_some_and(|run| {
            run.generation == generation
                && run.binding.profile == binding.profile
                && run.binding.root == binding.root
                && run.binding.channel == binding.channel
                && run.binding.agent_owner == binding.agent_owner
                && run.binding.agent_id == binding.agent_id
                && run.binding.peers == binding.peers
        })
}

fn merge_history(
    messages: &mut Vec<Value>,
    rows: impl IntoIterator<Item = Value>,
) -> (usize, bool) {
    let mut keys: HashMap<(String, String), usize> = messages
        .iter()
        .enumerate()
        .map(|(index, row)| {
            (
                (
                    row["conversation"].as_str().unwrap_or("").into(),
                    row["id"].as_str().unwrap_or("").into(),
                ),
                index,
            )
        })
        .collect();
    let mut added = 0;
    let mut enriched = false;
    for row in rows {
        if row["direction"] == "out"
            && messages.iter().any(|local| {
                local["direction"] == "out"
                    && local["image"].is_object()
                    && (local["conversation"] == row["conversation"]
                        || local["remoteConversationId"] == row["conversation"])
                    && local["remoteMessageId"] == row["id"]
            })
        {
            continue;
        }
        let key = (
            row["conversation"].as_str().unwrap().into(),
            row["id"].as_str().unwrap().into(),
        );
        if let Some(index) = keys.get(&key) {
            let local = &mut messages[*index];
            if local["direction"] == "in"
                && row["direction"] == "in"
                && local["sender"] == row["sender"]
                && row["senderName"].is_string()
                && local["senderName"] != row["senderName"]
            {
                local["senderName"] = row["senderName"].clone();
                enriched = true;
            }
        } else {
            keys.insert(key, messages.len());
            messages.push(row);
            added += 1;
        }
    }

    messages.sort_by(|a, b| {
        a["time"]
            .as_i64()
            .cmp(&b["time"].as_i64())
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });

    (added, enriched)
}

impl MessagingService {
    fn store_history(
        &self,
        inner: &mut Inner,
        id: &str,
        rows: impl IntoIterator<Item = Value>,
        account_wide: bool,
    ) -> Result<usize, MessageError> {
        let mut box_value = inner
            .inbox
            .get(id)
            .map(|b| b.to_json())
            .unwrap_or_else(|| json!({"messages":[],"paused":[],"read":{}}));
        let messages = box_value["messages"].as_array_mut().unwrap();

        // Only the legacy account refresh may remove preexisting image echoes
        // from other conversations. A focused read may also fill sender labels.
        if account_wide {
            super::image_reply::coalesce_image_echoes(messages);
        }
        let (added, enriched) = merge_history(messages, rows);
        if !account_wide && added == 0 && !enriched {
            return Ok(0);
        }
        let mut snapshot: serde_json::Map<String, Value> = inner
            .inbox
            .iter()
            .map(|(id, b)| (id.clone(), b.to_json()))
            .collect();
        snapshot.insert(id.to_string(), box_value.clone());
        atomic_json(&self.home.join("inbox.json"), &Value::Object(snapshot))?;
        inner.inbox.insert(
            id.to_string(),
            super::service::InboxStore::from_json(&box_value),
        );

        Ok(added)
    }

    /// One persisted page, without admitting any automatic reply or touching read/paused state.
    pub async fn inbox_refresh(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        id: &str,
    ) -> Result<Value, MessageError> {
        self.assert_agent_binding(owner, agent_id, id)?;
        let gate = self
            .refresh_gates
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        let _guard = gate.try_lock_owned().map_err(|_| MessageError {
            status: 409,
            message: "正在刷新钉钉消息，请稍后重试".into(),
            code: None,
            conflict: None,
        })?;
        let (binding, generation) = {
            let inner = self.lock();
            let run = inner
                .runs
                .get(id)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            if inner.closed {
                return Err(MessageError::bad("Service closed"));
            }
            if run.binding.channel != "dingtalk" {
                return Err(MessageError::unsupported(
                    "This channel does not support explicit inbox refresh",
                ));
            }
            (run.binding.clone(), run.generation)
        };
        let status = dingtalk_status(&binding.root, &binding.profile).await?;
        if !dingtalk_identity_matches(&status, &binding.profile) {
            return Err(MessageError::bad(
                "DWS identity does not match configured profile",
            ));
        }
        let self_id = history_self(&binding.root, &binding.profile, &status).await?;
        self.resolve_image_tasks(&binding).await;
        self.assert_agent_binding(owner, agent_id, id)?;
        let path = self.home.join(format!("{id}.refresh-cursor.json"));
        let now = now_ms() / 1000 * 1000;
        let (mut state, window) = {
            let inner = self.lock();
            if !still_current(&inner, &binding, generation) {
                return Err(MessageError::bad("DingTalk refresh cancelled"));
            }
            // Seed and endpoint share one clock sample so slow identity checks
            // cannot turn the first page into an artificial backlog window.
            let mut state = checkpoint(&path, now - DAY + OVERLAP)?;
            if state.pending.is_none() {
                let start = (state.since - OVERLAP).max(1);
                let end = now.min(start.saturating_add(DAY));
                if end <= state.since {
                    return Ok(json!({"status":"current","since":state.since,"imported":0}));
                }
                state.pending = Some(Window {
                    start,
                    end,
                    cursor: "0".into(),
                    visited: Vec::new(),
                });
                atomic_json(&path, &serde_json::to_value(&state).unwrap())?;
            }
            let window = state.pending.clone().unwrap();
            (state, window)
        };
        let value = dingtalk_call_checked(
            &binding.root,
            &[
                "chat".into(),
                "message".into(),
                "list-all".into(),
                "--start".into(),
                wall_time(window.start)?,
                "--end".into(),
                wall_time(window.end)?,
                "--cursor".into(),
                window.cursor.clone(),
                "--limit".into(),
                "100".into(),
                "--profile".into(),
                binding.profile.clone(),
                "--format".into(),
                "json".into(),
            ],
        )
        .await?;
        let (rows, next) = history_page(
            &value,
            &self_id,
            binding.profile.split(':').nth(1).unwrap_or(""),
            binding.listener_slot().1,
        )?;
        if !next.is_empty() && (next == window.cursor || window.visited.contains(&next)) {
            return Err(MessageError::bad("钉钉历史消息分页没有前进"));
        }
        self.assert_agent_binding(owner, agent_id, id)?;
        let owners;
        let imported;
        {
            let mut inner = self.lock();
            if !still_current(&inner, &binding, generation) {
                return Err(MessageError::bad("DingTalk refresh cancelled"));
            }
            let rows = rows.into_iter().filter(|row| {
                row["time"]
                    .as_i64()
                    .is_some_and(|time| time >= window.start && time <= window.end)
            });
            imported = self.store_history(&mut inner, id, rows, true)?;
            if next.is_empty() {
                state = Checkpoint {
                    since: window.end,
                    pending: None,
                };
            } else {
                let mut pending = window.clone();
                pending.visited.push(pending.cursor.clone());
                pending.cursor = next.clone();
                state.pending = Some(pending);
            }
            atomic_json(&path, &serde_json::to_value(&state).unwrap())?;
            owners = binding
                .agent_owner
                .iter()
                .cloned()
                .chain(
                    binding
                        .peers
                        .iter()
                        .filter_map(|peer| peer["owner"].as_str().map(str::to_string)),
                )
                .collect();
        }
        self.bump_events();
        self.bump_owners(owners);
        Ok(
            json!({"status":if !next.is_empty() || window.end < now {"syncing"} else {"current"},"since":state.since,"imported":imported}),
        )
    }
}
// Direct event rows may use the peer's open ID as their local key. Keep this
// key stable for the inbox and verify the server CID before importing rows.
pub(super) fn is_peer_alias(rows: &[Value], conversation: &str) -> bool {
    rows.iter().any(|row| {
        row["conversation"] == conversation
            && row["kind"] == "direct"
            && row["direction"] == "in"
            && row["sender"] == conversation
    })
}

fn invalid_history() -> MessageError {
    MessageError::bad("钉钉会话信息不完整或不匹配，请刷新后重试")
}

pub(super) async fn remote_conversation(
    cwd: &str,
    profile: &str,
    conversation: &str,
    peer_alias: bool,
) -> Result<String, MessageError> {
    use super::dingtalk_quote::valid_id;
    if !valid_id(conversation) || conversation.starts_with('-') {
        return Err(invalid_history());
    }
    if !peer_alias {
        return Ok(conversation.into());
    }
    let result = dingtalk_call_checked(
        cwd,
        &[
            "chat".into(),
            "+conversation-info".into(),
            "--open-dingtalk-id".into(),
            conversation.into(),
            "--profile".into(),
            profile.into(),
            "-f".into(),
            "json".into(),
        ],
    )
    .await?;
    let data = result
        .get("result")
        .or_else(|| result.get("data"))
        .unwrap_or(&result);
    let info = &data["conversationInfo"];
    let corp = profile.split_once(':').ok_or_else(invalid_history)?.0;
    if info["singleChat"] != true
        || [info, data, &result].iter().any(|v| {
            v["success"] == false
                || v["partial"] == true
                || !super::dingtalk::belongs_to_organization(v, corp)
        })
    {
        return Err(invalid_history());
    }
    info["openConversationId"]
        .as_str()
        .filter(|id| valid_id(id) && !id.starts_with('-'))
        .map(str::to_string)
        .ok_or_else(invalid_history)
}

#[derive(PartialEq)]
struct Conversation {
    direct: bool,
    peer_alias: bool,
}

fn scope(
    rows: &[Value],
    profile: &str,
    agent_id: &str,
    groups: &[Value],
    conversation: &str,
) -> Result<Conversation, MessageError> {
    if !super::dingtalk_quote::valid_id(conversation) || conversation.starts_with('-') {
        return Err(invalid_history());
    }
    let mut target = rows
        .iter()
        .rev()
        .filter(|row| row["conversation"] == conversation)
        .map(|row| row["kind"].as_str().unwrap_or(""));
    // A native @mention and group chat events share the same group CID.
    let is_direct = |kind: &str| match kind {
        "direct" => Some(true),
        "group" | "mention" => Some(false),
        _ => None,
    };
    let direct = target
        .next()
        .and_then(is_direct)
        .ok_or_else(|| MessageError::bad("请选择已有会话"))?;
    if target.any(|kind| is_direct(kind) != Some(direct)) {
        return Err(invalid_history());
    }
    if agent_id != "default-persona"
        && (direct
            || !groups.iter().any(|group| {
                group["channel"] == "dingtalk"
                    && group["account"] == profile
                    && group["id"] == conversation
            }))
    {
        return Err(MessageError::bad("群聊未分配给此智能体"));
    }
    Ok(Conversation {
        direct,
        peer_alias: direct && is_peer_alias(rows, conversation),
    })
}

fn conversation_rows(
    value: &Value,
    profile: &str,
    self_id: &str,
    conversation: &str,
    remote: &str,
    target: &Conversation,
) -> Result<Vec<Value>, MessageError> {
    use super::dingtalk::belongs_to_organization;
    use super::dingtalk_quote::valid_id;
    super::dingtalk::validate_message_list(value)?;
    let (corp, user) = profile.split_once(':').ok_or_else(invalid_history)?;
    let rows = value["messages"].as_array().ok_or_else(invalid_history)?;
    if value["success"] == false
        || value["ok"] == false
        || !value["error"].is_null()
        || (value["complete"] != true && value["hasMore"] != true)
        || !belongs_to_organization(value, corp)
        || rows.len() > 50
    {
        return Err(invalid_history());
    }
    let mut messages = Vec::with_capacity(rows.len());
    for row in rows {
        if row["conversationId"] != remote || !belongs_to_organization(row, corp) {
            return Err(invalid_history());
        }
        let id = row["messageId"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or_else(invalid_history)?;
        let sender = row["senderId"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or_else(invalid_history)?;
        let own = sender == self_id || sender == user;
        if target.peer_alias && !own && sender != conversation {
            return Err(invalid_history());
        }
        let time = message_time(&row["createTime"]).ok_or_else(invalid_history)?;
        let text = row["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("[非文本消息]");
        let mut message = json!({
            "id":id,"conversation":conversation,"sender":sender,"time":time,
            "text":text.chars().take(16_000).collect::<String>(),"kind":if target.direct {"direct"} else {"group"},
            "direction":if own {"out"} else {"in"},
            "automated":super::policy::automated_sender(row) || text=="[非文本消息]" || ding_automated_text(text),"state":"synced",
        });
        if !own {
            if let Some(name) = super::dingtalk::ding_display_name(&row["sender"], sender) {
                message["senderName"] = json!(name);
            }
        }
        if remote != conversation {
            message["remoteConversationId"] = json!(remote);
        }
        messages.push(message);
    }
    Ok(messages)
}

// Keep rapid conversation switches from spawning an unbounded number of DWS
// processes. This path never consumes either account-wide history cursor.
static CONVERSATION_READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

impl MessagingService {
    pub(crate) async fn inbox_conversation_refresh(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
    ) -> Result<Value, MessageError> {
        let resolve = || {
            let root = self.persona_root_of(owner, agent_id);
            let groups = self.personas.persona_messaging_groups(owner, agent_id);
            let inner = self.lock();
            let run = inner.runs.get(id).ok_or_else(invalid_history)?;
            let binding = &run.binding;
            if inner.closed || !Self::has_agent_with(binding, root.as_deref(), owner, agent_id) {
                return Err(MessageError::bad("渠道不属于此分身"));
            }
            if binding.channel != "dingtalk" {
                return Err(MessageError::unsupported("此渠道不支持钉钉会话同步"));
            }
            let rows = &inner.inbox.get(id).ok_or_else(invalid_history)?.messages;
            let target = scope(rows, &binding.profile, agent_id, &groups, conversation)?;
            Ok((binding.clone(), run.generation, target))
        };
        let (binding, generation, target) = resolve()?;
        let check = || {
            let (current, epoch, now) = resolve()?;
            if epoch != generation
                || current.profile != binding.profile
                || current.root != binding.root
                || now != target
            {
                return Err(MessageError::bad("渠道已切换，请重新打开此会话"));
            }
            Ok(())
        };
        let _permit = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            CONVERSATION_READS.acquire(),
        )
        .await
        .map_err(|_| MessageError::bad("钉钉会话同步繁忙，请重试"))?
        .map_err(|_| invalid_history())?;
        check()?;
        let status = dingtalk_status(&binding.root, &binding.profile).await?;
        if status["success"] == false
            || !status["error"].is_null()
            || !dingtalk_identity_matches(&status, &binding.profile)
        {
            return Err(MessageError::bad(
                "DWS identity does not match configured profile",
            ));
        }
        let self_id = history_self(&binding.root, &binding.profile, &status).await?;
        if !super::dingtalk_quote::valid_id(&self_id) {
            return Err(invalid_history());
        }
        check()?;
        let remote = remote_conversation(
            &binding.root,
            &binding.profile,
            conversation,
            target.peer_alias,
        )
        .await?;
        check()?;
        let result = dingtalk_call_checked(
            &binding.root,
            &[
                "chat".into(),
                "+chat-messages".into(),
                "--group".into(),
                remote.clone(),
                "--limit".into(),
                "50".into(),
                "--order".into(),
                "desc".into(),
                "--no-reactions".into(),
                "--profile".into(),
                binding.profile.clone(),
                "--format".into(),
                "json".into(),
            ],
        )
        .await?;
        let rows = conversation_rows(
            &result,
            &binding.profile,
            &self_id,
            conversation,
            &remote,
            &target,
        )?;
        check()?;
        let imported = {
            let mut inner = self.lock();
            if !still_current(&inner, &binding, generation) {
                return Err(MessageError::bad("DingTalk refresh cancelled"));
            }
            self.store_history(&mut inner, id, rows, false)?
        };
        if imported > 0 {
            self.bump_events();
            self.bump_owners(
                binding
                    .agent_owner
                    .into_iter()
                    .chain(
                        binding
                            .peers
                            .iter()
                            .filter_map(|peer| peer["owner"].as_str().map(str::to_owned)),
                    )
                    .collect(),
            );
        }
        Ok(
            json!({"status":if result["truncated"]==true {"partial"} else {"current"},"conversation":conversation,"imported":imported}),
        )
    }
}

#[cfg(test)]
mod conversation_tests {
    use super::*;

    fn page() -> Value {
        json!({"contractVersion":"im.message-list.v1","complete":false,"hasMore":true,"stopReason":"single_page","partial":false,
        "messages":[
            {"messageId":"image","senderId":"me","conversationId":"cid","createTime":"2026-12-27 14:44:05","text":"[图片消息](mediaId=@test)"},
            {"messageId":"old","senderId":"peer","conversationId":"cid","createTime":"2026-12-27 13:06:00","text":"existing"}
        ]})
    }

    #[test]
    fn history_enriches_direct_names_without_replacing_existing_messages() {
        let data = json!({"success":true,"result":{"hasMore":false,"conversationMessagesList":[
            {"openConversationId":"cid","singleChat":true,"title":"联系人","messages":[
                {"openMessageId":"old","senderOpenDingTalkId":"peer","sender":"张明","createTime":10,"content":"[文件]"},
                {"openMessageId":"other","senderOpenDingTalkId":"peer","createTime":11},
                {"openMessageId":"own","senderOpenDingTalkId":"me","createTime":12}
            ]}
        ]}});
        let (rows, _) = history_page(&data, "me", "user", "corp").unwrap();
        assert_eq!(rows[0]["senderName"], "张明");
        assert_eq!(rows[1]["senderName"], "联系人");
        assert!(rows[2]["senderName"].is_null());
        let mut stored = vec![
            json!({"conversation":"cid","id":"old","sender":"peer","direction":"in","text":"original","time":10}),
        ];
        assert_eq!(merge_history(&mut stored, rows.clone()), (2, true));
        assert_eq!(stored[0]["text"], "original");
        assert_eq!(stored[0]["senderName"], "张明");
        assert_eq!(merge_history(&mut stored, rows), (0, false));
        assert_eq!(stored.len(), 3);
    }

    #[test]
    fn group_scope_accepts_mentions_but_rejects_unassigned_and_mixed_chats() {
        let mut rows = vec![
            json!({"conversation":"cid","kind":"group"}),
            json!({"conversation":"cid","kind":"mention"}),
        ];
        let groups = [json!({"channel":"dingtalk","account":"corp:user","id":"cid"})];
        assert!(scope(&rows, "corp:user", "a", &groups, "cid").is_ok());
        assert!(scope(&rows, "corp:another", "a", &groups, "cid").is_err());
        assert!(scope(&rows, "corp:user", "default-persona", &groups, "other").is_err());
        rows[1]["kind"] = json!("direct");
        assert!(scope(&rows, "corp:user", "default-persona", &groups, "cid").is_err());
    }

    #[test]
    fn direct_alias_and_outbound_image_survive_repeated_refresh() {
        let mut rows = vec![
            json!({"id":"old","conversation":"peer","sender":"peer","kind":"direct","direction":"in","time":10}),
        ];
        let target = scope(&rows, "corp:user", "default-persona", &[], "peer").unwrap();
        assert!(target.peer_alias);
        let next = conversation_rows(&page(), "corp:user", "me", "peer", "cid", &target).unwrap();
        assert_eq!(merge_history(&mut rows, next.clone()), (1, false));
        assert_eq!(merge_history(&mut rows, next), (0, false));
        assert_eq!(rows[0]["time"], 10);
        assert_eq!(rows[1]["direction"], "out");
        assert_eq!(rows[1]["remoteConversationId"], "cid");
        assert_eq!(rows[1]["conversation"], "peer");
        assert_eq!(rows[1]["state"], "synced");
        assert_eq!(rows[1]["text"], "[图片消息](mediaId=@test)");
    }

    #[test]
    fn reject_unverified_single_page_without_admitting_other_rows() {
        let target = Conversation {
            direct: true,
            peer_alias: true,
        };
        for (pointer, bad) in [
            ("/messages/1/conversationId", json!("other")),
            ("/messages/1/senderId", json!("other")),
            ("/messages/1/messageId", json!("")),
            ("/messages/1/createTime", json!(null)),
            ("/partial", json!(true)),
            ("/hasMore", json!(false)),
        ] {
            let mut result = page();
            *result.pointer_mut(pointer).unwrap() = bad;
            assert!(
                conversation_rows(&result, "corp:user", "me", "peer", "cid", &target).is_err(),
                "{pointer}"
            );
        }
        let mut result = page();
        result["messages"][0]["corpId"] = json!("another");
        assert!(conversation_rows(&result, "corp:user", "me", "peer", "cid", &target).is_err());
    }
}
