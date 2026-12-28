//! Feishu side: `lark-cli` identity, conversation, send, groups and event normalization.

use super::*;
use super::{cli::*, policy::*};
use futures_util::{stream, StreamExt};
use std::time::Duration;

pub(crate) async fn feishu_identity(
    root: &str,
    profile: Option<&str>,
) -> Result<(String, String), DwsError> {
    let value = feishu_status(root, profile).await?;
    parse_feishu_identity(&value, profile)
}

pub(super) async fn feishu_status(root: &str, profile: Option<&str>) -> Result<Value, DwsError> {
    let mut args = vec![
        "auth".into(),
        "status".into(),
        "--json".into(),
        "--verify".into(),
    ];
    if let Some(value) = profile {
        args.push("--profile".into());
        args.push(value.split(':').next().unwrap_or("").to_string());
    }
    lark_call(&args, root).await
}

pub(crate) fn parse_feishu_identity(
    value: &Value,
    profile: Option<&str>,
) -> Result<(String, String), DwsError> {
    let user = value
        .pointer("/identities/user")
        .cloned()
        .unwrap_or(Value::Null);
    let open_id = user["openId"].as_str().unwrap_or("");
    let app_id = value["appId"].as_str().unwrap_or("");
    // A failed online check with a still-valid local login is inconclusive.
    // Refuse this operation but let the listener retry verification on backoff.
    if user["status"] == "verify_failed"
        && user["tokenStatus"] == "valid"
        && !open_id.is_empty()
        && !app_id.is_empty()
        && profile.is_some_and(|expected| expected == format!("{app_id}:{open_id}"))
    {
        return Err(DwsError {
            uncertain: false,
            message: "Feishu identity verification temporarily unavailable".into(),
        });
    }
    if user["status"].as_str() != Some("ready")
        || user["available"].as_bool() != Some(true)
        || user["verified"].as_bool() != Some(true)
        || open_id.is_empty()
        || app_id.is_empty()
    {
        return Err(DwsError {
            uncertain: false,
            message: "Feishu login required".into(),
        });
    }
    let id = format!("{app_id}:{open_id}");
    if let Some(profile) = profile {
        if id != profile {
            return Err(DwsError {
                uncertain: false,
                message: "Feishu identity does not match configured profile".into(),
            });
        }
    }
    Ok((id, open_id.to_string()))
}

pub(crate) async fn feishu_identity_checked(
    root: &str,
    profile: &str,
) -> Result<(String, String), MessageError> {
    feishu_identity(root, Some(profile))
        .await
        .map_err(|error| MessageError::bad(error.message))
}

pub(crate) fn feishu_page(value: &Value) -> Value {
    if value.get("data").is_some_and(Value::is_object) {
        value["data"].clone()
    } else {
        value.clone()
    }
}

/// Node-style `result.result || result.data || result` envelope unwrap.
pub(crate) fn unwrap_envelope(value: &Value) -> &Value {
    for key in ["result", "data"] {
        if let Some(inner) = value.get(key) {
            if inner.is_object() || inner.is_array() {
                return inner;
            }
        }
    }
    value
}

pub(crate) fn iso_ms(time: i64) -> String {
    chrono::DateTime::from_timestamp_millis(time)
        .map(|value| value.format("%Y-%m-%dT%H:%M:%S+00:00").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00+00:00".to_string())
}

pub(crate) async fn feishu_conversation(
    root: &str,
    profile: &str,
    target: &Incoming,
) -> Result<Vec<Incoming>, MessageError> {
    let (_identity_id, self_id) = feishu_identity_checked(root, profile).await?;
    let read = |selector: Vec<String>| {
        let mut args = vec!["im".to_string()];
        args.extend(selector);
        args.extend(vec![
            "--order".into(),
            "desc".into(),
            "--page-size".into(),
            "50".into(),
            "--no-reactions".into(),
            "--as".into(),
            "user".into(),
            "--profile".into(),
            profile.split(':').next().unwrap_or("").to_string(),
            "--format".into(),
            "json".into(),
        ]);
        args
    };
    let rows = {
        let result = lark_call(
            &read(vec![
                "+chat-messages-list".into(),
                "--chat-id".into(),
                target.conversation.clone(),
            ]),
            root,
        )
        .await
        .map_err(|error| MessageError::bad(error.message))?;
        let data = feishu_page(&result);
        data["messages"]
            .as_array()
            .cloned()
            .ok_or_else(|| MessageError::bad("Unexpected Feishu conversation response"))?
    };
    let thread = target.thread.clone().or_else(|| {
        rows.iter()
            .filter(|row| {
                row["chat_id"]
                    .as_str()
                    .is_none_or(|id| id == target.conversation)
            })
            .find(|row| row["message_id"].as_str() == Some(target.id.as_str()))
            .and_then(|row| row["thread_id"].as_str().map(str::to_string))
    });
    let replies = if let Some(thread) = thread {
        let more = lark_call(
            &read(vec![
                "+threads-messages-list".into(),
                "--thread".into(),
                thread,
            ]),
            root,
        )
        .await
        .map_err(|error| MessageError::bad(error.message))?;
        let data = feishu_page(&more);
        data["messages"]
            .as_array()
            .cloned()
            .ok_or_else(|| MessageError::bad("Unexpected Feishu thread response"))?
    } else {
        Vec::new()
    };
    Ok(feishu_history(&rows, &replies, target, &self_id))
}

// Both CLI calls request newest first. The display clock can have minute
// precision and message IDs are opaque. A position belongs to its own page,
// so order chat and thread independently before merging at the target.
pub(super) fn feishu_history(
    chat: &[Value],
    replies: &[Value],
    target: &Incoming,
    self_id: &str,
) -> Vec<Incoming> {
    let mut seen = HashSet::new();
    let mut messages = Vec::new();
    for page in [chat, replies] {
        let mut ordered = Vec::new();
        for row in page.iter().rev() {
            if row["deleted"].as_bool() == Some(true)
                || row["chat_id"]
                    .as_str()
                    .is_some_and(|id| id != target.conversation)
            {
                continue;
            }
            let automated = automated_sender(row);
            let pos = row["message_position"]
                .as_u64()
                .or_else(|| row["message_position"].as_str()?.parse::<u64>().ok());
            let row = json!({
                "message_id": row["message_id"].as_str().unwrap_or_default(),
                "sender": { "id": row.pointer("/sender/id").or_else(|| row.pointer("/sender/open_id")).cloned().unwrap_or(Value::Null) },
                "create_time": row["create_time"],
                "msg_type": "text",
                "content": if row["content"].is_string() { row["content"].clone() } else { json!("[非文本消息]") },
                "thread_id": row["thread_id"].clone(),
                "chat_mode": if target.kind == "direct" { "p2p" } else { "group" },
            });
            let normalized =
                feishu_incoming(&row, &json!({ "chat_id": target.conversation }), self_id);
            if let Some(mut message) = normalized {
                message.automated |= automated;
                ordered.push((message, pos));
            }
        }
        ordered.sort_by_key(|(m, _)| m.time);
        for tied in ordered.chunk_by_mut(|a, b| a.0.time == b.0.time) {
            if tied.iter().all(|(_, pos)| pos.is_some()) {
                tied.sort_by_key(|(_, pos)| *pos);
            }
        }
        let anchor = ordered.iter().position(|(m, _)| m.id == target.id);
        for (i, (message, _)) in ordered.into_iter().enumerate() {
            if seen.insert(message.id.clone()) {
                // With no common anchor, an equal-minute human post could
                // be a takeover. Keep it on the later side conservatively.
                let side = anchor.map_or(std::cmp::Ordering::Greater, |j| i.cmp(&j));
                messages.push((message, side));
            }
        }
    }
    messages.sort_by_key(|(m, side)| (m.time, *side));
    messages.into_iter().map(|(m, _)| m).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FeishuSender {
    User,
    Representative,
}

impl FeishuSender {
    pub(super) fn for_auto_reply(binding: &service::Binding, target: &Incoming) -> Self {
        if binding.channel == "feishu"
            && target.kind == "mention"
            && (target.mentioned_self
                || binding
                    .feishu_bot_mentions
                    .contains_key(&target.conversation))
            && !target.automated
            && !target.conversation.is_empty()
            && binding
                .feishu_bot_reply_groups
                .contains(&target.conversation)
        {
            Self::Representative
        } else {
            Self::User
        }
    }

    pub(super) fn identity(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Representative => "bot",
        }
    }

    pub(super) fn signed_text(
        self,
        status: &Value,
        profile: &str,
        text: &str,
    ) -> Result<String, MessageError> {
        parse_feishu_identity(status, Some(profile)).map_err(|e| MessageError::bad(e.message))?;
        if self == Self::User {
            if status["identities"]["user"]["scope"]
                .as_str()
                .is_some_and(|scope| {
                    !scope.trim().is_empty()
                        && !scope
                            .split_whitespace()
                            .any(|s| s == "im:message.send_as_user")
                })
            {
                return Err(MessageError::bad("飞书缺少本人发送权限 im:message.send_as_user。请在应用开通后重新授权，或为该群设置机器人代答。"));
            }
            return Ok(text.to_owned());
        }
        let bot = &status["identities"]["bot"];
        if bot["available"] != true || bot["verified"] != true || bot["status"] != "ready" {
            return Err(MessageError::bad("飞书机器人身份未通过验证，未发送代答。"));
        }
        let name = status["identities"]["user"]["userName"]
            .as_str()
            .unwrap_or_default()
            .trim();
        if name.is_empty()
            || name.chars().count() > 80
            || name.contains(['【', '】', '<', '>'])
            || name.chars().any(char::is_control)
        {
            return Err(MessageError::bad("无法核实飞书本人署名，未发送代答。"));
        }
        let body = text.trim_start_matches("【AI 代答】").trim_start();
        if body.is_empty() {
            return Err(MessageError::bad("代答内容为空。"));
        }
        Ok(format!("【{name} · AI 代答】{body}"))
    }
}

pub(super) const FEISHU_DENIED: &str = "Feishu permission denied (230027)";

// Keep the signed draft local to the delivery path, never in a CLI error/log.
pub(super) struct DeliveryFailure {
    pub error: MessageError,
    pub external_draft: Option<String>,
}

impl From<MessageError> for DeliveryFailure {
    fn from(error: MessageError) -> Self {
        Self { error, external_draft: None }
    }
}

pub(super) async fn feishu_send(
    root: &str,
    profile: &str,
    target: &Incoming,
    id: &str,
    text: &str,
    sender: FeishuSender,
) -> Result<(String, Option<String>), DeliveryFailure> {
    let status = feishu_status(root, Some(profile))
        .await
        .map_err(|e| MessageError::bad(e.message))?;
    let text = sender.signed_text(&status, profile, text)?;
    let parts = feishu_reply_parts(&text);
    let mut remote_id = None;
    for (index, part) in parts.iter().enumerate() {
        let key = format!("{}:{}", id, index);
        let digest = sha256_hex(&[key.as_bytes()])[..48].to_string();
        let args = vec![
            "im".to_string(),
            "+messages-reply".to_string(),
            "--as".into(),
            sender.identity().into(),
            "--profile".into(),
            profile.split(':').next().unwrap_or("").to_string(),
            "--message-id".into(),
            target.id.clone(),
            "--text".into(),
            part.clone(),
            "--idempotency-key".into(),
            digest,
            "--format".into(),
            "json".into(),
        ];
        let receipt = lark_call(&args, root)
            .await
            .and_then(|value| {
                if value["ok"] == false || !value["error"].is_null() {
                    Err(classify_cli_error(&value.to_string(), "", true))
                } else {
                    Ok(value)
                }
            });
        let receipt = match receipt {
            Ok(value) => value,
            Err(error) => {
                // Only explicit rejections of the first part prove nothing was
                // sent. A timeout, parse error or partial delivery is not retryable.
                let rejected = matches!(
                    error.message.as_str(),
                    FEISHU_DENIED
                        | FEISHU_NOT_CONFIGURED
                        | FEISHU_RATE_LIMIT
                        | FEISHU_MONTH_LIMIT
                );
                let mut failure = MessageError::bad(error.message);
                if index > 0 || !rejected {
                    failure.code = Some("DELIVERY_UNKNOWN");
                }
                // 230027 alone also occurs for missing scopes and internal groups.
                // Use the profile already verified above. Never retry a write.
                let external = failure.message == FEISHU_DENIED
                    && target.kind != "direct"
                    && target.conversation.starts_with("oc_")
                    && matches!(
                        tokio::time::timeout(
                            std::time::Duration::from_secs(4),
                            feishu_chat_info(root, profile, &target.conversation)
                        ).await,
                        Ok(Ok(chat)) if chat["external"] == true
                    );
                return Err(DeliveryFailure {
                    error: failure,
                    external_draft: external.then_some(text),
                });
            }
        };
        let confirmed = if sender == FeishuSender::Representative {
            confirmed_bot_reply(&receipt)
        } else {
            receipt["identity"] == "user"
                && receipt["ok"] == true
                && receipt["dry_run"] != true
                && receipt["data"]["message_id"].as_str().is_some_and(|id| {
                    id.starts_with("om_") && id != target.id && super::dingtalk_quote::valid_id(id)
                })
        };
        if !confirmed {
            return Err(MessageError {
                code: Some("DELIVERY_UNKNOWN"),
                ..MessageError::bad("未收到有效的飞书发送回执，请先核对原会话。")
            }.into());
        }
        if parts.len() == 1 {
            remote_id = receipt["data"]["message_id"].as_str().map(str::to_owned);
        }
    }
    Ok((text, remote_id))
}

pub(super) fn confirmed_bot_reply(receipt: &Value) -> bool {
    receipt["identity"] == "bot"
        && receipt["ok"] == true
        && receipt["data"]["message_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
}

pub(super) fn feishu_reply_parts(text: &str) -> Vec<String> {
    let marker = marker_tag(text);
    let body = if marker.is_empty() {
        text
    } else {
        &text.trim_start()[marker.len()..]
    };
    if marker.is_empty() {
        split_reply(body, 6000)
    } else {
        let budget = 6000 - marker.len();
        split_reply(body, budget)
            .into_iter()
            .map(|part| format!("{marker}{part}"))
            .collect::<Vec<_>>()
    }
}

/// Marker tag like `【XX · AI】` / `【AI 代答】` at the start of a reply.
pub(crate) fn marker_tag(text: &str) -> String {
    let trimmed = text.trim_start();
    let end = match trimmed.find('】') {
        Some(end) => end,
        None => return String::new(),
    };
    // The tag ends at the closing bracket plus its byte length.
    let closing = "】".len();
    let full = &trimmed[..end + closing];
    if regex_is_match(r"^【[^【】\r\n]{1,80}\s*·\s*AI(?: 代答)?】$", full) {
        return full.to_string();
    }
    if full == "【AI 代答】" {
        return full.to_string();
    }
    String::new()
}

pub(crate) async fn feishu_groups(
    root: &str,
    profile: &str,
    query: &str,
    metadata_gate: &tokio::sync::Semaphore,
) -> Result<Value, MessageError> {
    if query.chars().count() > 64 {
        return Err(MessageError::bad("飞书群名搜索最多 64 个字符"));
    }
    feishu_identity_checked(root, profile).await?;
    let mut args = vec!["im".to_string()];
    if query.is_empty() {
        args.extend(vec!["+chat-list".into(), "--types".into(), "group".into()]);
    } else {
        args.extend(vec![
            "+chat-search".into(),
            "--query".into(),
            query.to_string(),
            "--disable-search-by-user".into(),
            "--search-types".into(),
            "private,external,public_joined".into(),
            "--chat-modes".into(),
            "group".into(),
        ]);
    }
    args.extend(vec![
        "--page-size".into(),
        "50".into(),
        "--as".into(),
        "user".into(),
        "--profile".into(),
        profile.split(':').next().unwrap_or("").to_string(),
        "--format".into(),
        "json".into(),
    ]);
    let result = lark_call(&args, root)
        .await
        .map_err(|error| MessageError::bad(error.message))?;
    let mut chats = feishu_group_rows(&feishu_page(&result))?;
    fill_missing_group_names(&mut chats, Duration::from_secs(3), |id| async move {
        let _permit = metadata_gate.acquire().await.ok()?;
        feishu_group_name(root, profile, &id).await.ok()
    })
    .await;
    Ok(json!({ "groups": chats }))
}

// A member list can be the actual name of an external chat. Only a blank
// name or the chat's own ID is a placeholder, regardless of punctuation.
fn feishu_chat_name(chat: &Value, id: &str) -> Option<String> {
    if chat.get("chat_id").is_some_and(|actual| actual != id) {
        return None;
    }
    [&chat["name"], &chat["i18n_names"]["zh_cn"]]
        .into_iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|name| !name.is_empty() && *name != id)
        .map(|name| name.chars().take(256).collect())
}

fn feishu_group_rows(data: &Value) -> Result<Vec<Value>, MessageError> {
    let rows = data["chats"]
        .as_array()
        .ok_or_else(|| MessageError::bad("Unexpected Feishu group response"))?;
    Ok(rows
        .iter()
        .filter(|g| g["chat_status"] != "dissolved" && g["chat_mode"] != "p2p")
        .filter_map(|g| {
            let id = g["chat_id"].as_str().filter(|id| !id.trim().is_empty())?;
            let name = feishu_chat_name(g, id).unwrap_or_else(|| id.to_owned());
            let mut row = json!({ "id": id, "name": name });
            if let Some(external) = g["external"].as_bool() {
                row["external"] = json!(external);
            }
            Some(row)
        })
        .take(50)
        .collect())
}

// Best effort only. A slow detail must not delay the whole page indefinitely.
// Poll the futures here (no detached tasks) so a timeout also drops the CLI
// children, while successful results already applied remain in list order.
async fn fill_missing_group_names<F, Fut>(rows: &mut [Value], budget: Duration, read: F)
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    let mut seen = HashSet::new();
    let ids: Vec<_> = rows
        .iter()
        .filter(|row| row["name"] == row["id"])
        .filter_map(|row| row["id"].as_str())
        .filter(|id| seen.insert(*id))
        .take(4)
        .map(str::to_owned)
        .collect();
    let mut details = stream::iter(ids)
        .map(|id| {
            let request = read(id.clone());
            async move { (id, request.await) }
        })
        .buffer_unordered(2);
    let deadline = tokio::time::Instant::now() + budget;
    while let Ok(Some((id, name))) = tokio::time::timeout_at(deadline, details.next()).await {
        if let Some(name) = name {
            for row in rows.iter_mut().filter(|r| r["id"] == id && r["name"] == id) {
                row["name"] = json!(name);
            }
        }
    }
}

pub(crate) async fn feishu_group_name(
    root: &str,
    profile: &str,
    group: &str,
) -> Result<String, MessageError> {
    feishu_group_metadata(root, profile, group).await?.0
        .ok_or_else(|| MessageError::bad("Group name unavailable"))
}

pub(super) async fn feishu_group_metadata(
    root: &str, profile: &str, group: &str,
) -> Result<(Option<String>, bool), MessageError> {
    feishu_identity_checked(root, profile).await?;
    let chat = feishu_chat_info(root, profile, group).await?;
    Ok((feishu_chat_name(&chat, group), chat["external"] == true))
}

async fn feishu_chat_info(root: &str, profile: &str, group: &str) -> Result<Value, MessageError> {
    let result = lark_call(
        &[
            "im".into(),
            "chats".into(),
            "get".into(),
            "--chat-id".into(),
            group.to_string(),
            "--as".into(),
            "user".into(),
            "--profile".into(),
            profile.split(':').next().unwrap_or("").to_string(),
            "--format".into(),
            "json".into(),
        ],
        root,
    )
    .await
    .map_err(|error| MessageError::bad(error.message))?;
    let chat = feishu_page(&result);
    if result["ok"] == false || !result["error"].is_null()
        || chat.get("chat_id").is_some_and(|id| id != group)
        || chat["chat_mode"] == "p2p"
    {
        return Err(MessageError::bad("Group information unavailable"));
    }
    Ok(chat)
}

/// Mirror of Node `feishuSenderName`: resolve a sender's display name through
/// the personal access token, returning an empty string when the directory
/// cannot confirm a name different from the open ID.
pub(crate) async fn feishu_sender_name(
    root: &str,
    profile: &str,
    sender: &str,
) -> Result<String, MessageError> {
    feishu_identity_checked(root, profile).await?;
    let args = vec![
        "contact".to_string(),
        "+search-user".to_string(),
        "--user-ids".into(),
        sender.to_string(),
        "--as".into(),
        "user".into(),
        "--profile".into(),
        profile.split(':').next().unwrap_or("").to_string(),
        "--format".into(),
        "json".into(),
    ];
    let result = lark_call(&args, root)
        .await
        .map_err(|error| MessageError::bad(error.message))?;
    let data = feishu_page(&result);
    let user = data["users"].as_array().and_then(|rows| {
        rows.iter()
            .find(|row| row["open_id"].as_str() == Some(sender))
    });
    let name = user.and_then(|user| user["localized_name"].as_str());
    Ok(match name {
        Some(name) if name.trim() != sender => name.trim().chars().take(256).collect(),
        _ => String::new(),
    })
}

// ---------------------------------------------------------------------------
// DingTalk context / delivery helpers
// ---------------------------------------------------------------------------

pub(super) fn mentions_id(row: &Value, id: &str) -> bool {
    !id.is_empty()
        && row["mentions"].as_array().is_some_and(|mentions| {
            mentions.iter().any(|m| {
                m["id"] == id || m.pointer("/id/open_id").and_then(Value::as_str) == Some(id)
            })
        })
}

// Both the search and the group poll feed the same deduplicated inbox.
// Preserve mentioned_self for the actual human, even for a dual mention.
pub(super) fn feishu_addressed_message(
    row: &Value,
    group: &str,
    mode: &str,
    user: &str,
    bot: Option<&service::FeishuBotMention>,
) -> Option<Incoming> {
    let mut message = feishu_incoming(row, &json!({"chat_id":group,"chat_mode":mode}), user)?;
    if mode == "group"
        && bot.is_some_and(|b| message.time >= b.since && mentions_id(row, &b.open_id))
    {
        message.kind = "mention".into();
    }
    Some(message)
}

/// Feishu search / message rows → Incoming.
pub fn feishu_incoming(row: &Value, chat: &Value, self_id: &str) -> Option<Incoming> {
    let sender = row
        .pointer("/sender/id")
        .or_else(|| row.pointer("/sender/open_id"))
        .and_then(Value::as_str)?;
    let time = parse_message_time_value(row.get("create_time")?)?;
    let msg_type = row["msg_type"]
        .as_str()
        .or_else(|| row["message_type"].as_str())
        .unwrap_or("");
    let content = row["content"].as_str()?;
    if row["deleted"].as_bool() == Some(true)
        || row["message_id"].as_str().is_none()
        || time == 0
        || !(msg_type == "text" || msg_type == "post")
    {
        return None;
    }
    if automated_sender(row) {
        return None;
    }
    let mut content = content.to_string();
    if let Ok(parsed) = serde_json::from_str::<Value>(&content) {
        if let Some(text) = parsed["text"].as_str() {
            content = text.to_string();
        }
    }
    let mentioned_self = mentions_id(row, self_id);
    let chat_mode = chat["chat_mode"]
        .as_str()
        .unwrap_or(row["chat_type"].as_str().unwrap_or(""));
    let kind = if chat_mode == "p2p" {
        "direct"
    } else if mentioned_self {
        "mention"
    } else {
        "group"
    };
    let automated = automated_text(&content);
    Some(Incoming {
        id: row["message_id"].as_str().unwrap_or("").to_string(),
        conversation: chat["chat_id"].as_str().unwrap_or("").to_string(),
        sender: sender.to_string(),
        text: content,
        time,
        kind: kind.to_string(),
        thread: row["thread_id"].as_str().map(str::to_string),
        automated,
        mentioned_self,
        quoted: None,
        recovered: false,
    })
}

#[cfg(test)]
mod group_tests {
    use super::*;

    #[test]
    fn feishu_group_lookups_keep_large_cli_buffers_off_the_worker_stack() {
        // These futures are nested inside the persona HTTP handler. Unboxed
        // pipe read buffers caused stack overflow on Windows debug workers.
        let gate = tokio::sync::Semaphore::new(1);
        let sizes = [
            std::mem::size_of_val(&feishu_groups("", "", "", &gate)),
            std::mem::size_of_val(&feishu_group_name("", "", "oc_group")),
        ];
        assert!(sizes.iter().all(|size| *size < 8192), "{sizes:?}");
    }

    #[tokio::test]
    async fn named_chats_keep_real_names_and_optional_external_flags_without_detail_reads() {
        let mut rows = feishu_group_rows(&json!({"chats":[
            {"chat_id":"oc_a","chat_mode":"group","external":true,"name":"小明、小红",
             "i18n_names":{"zh_cn":"另一名称"}},
            {"chat_id":"oc_b","external":false,"name":" ", "i18n_names":{"zh_cn":" 团队 "}},
            {"chat_id":"oc_c","external":"false","name":"oc_c","i18n_names":{"zh_cn":"产品群"}},
            {"chat_id":"private","chat_mode":"p2p"},
            {"chat_id":"old","chat_status":"dissolved"},
            {"chat_id":""}
        ]}))
        .unwrap();
        fill_missing_group_names(&mut rows, Duration::from_secs(1), |_| async {
            panic!("Named chats must not require a detail lookup")
        })
        .await;
        assert_eq!(
            json!(rows),
            json!([
                {"id":"oc_a","name":"小明、小红","external":true},
                {"id":"oc_b","name":"团队","external":false},
                {"id":"oc_c","name":"产品群"}
            ])
        );
    }

    #[test]
    fn detail_checks_chat_id_and_rejects_placeholder_names() {
        let detail =
            feishu_page(&json!({"data":{"chat_id":"oc_a","i18n_names":{"zh_cn":"研发群"}}}));
        assert_eq!(feishu_chat_name(&detail, "oc_a").as_deref(), Some("研发群"));
        assert_eq!(feishu_chat_name(&detail, "oc_b"), None);
        assert_eq!(
            feishu_chat_name(
                &json!({"name":" oc_a ","i18n_names":{"zh_cn":"oc_a"}}),
                "oc_a"
            ),
            None
        );
    }

    #[tokio::test]
    async fn detail_reads_are_deduplicated_bounded_and_keep_partial_successes_on_timeout() {
        use std::cell::Cell;
        let mut rows = feishu_group_rows(&json!({"chats":[
            {"chat_id":"slow","name":""}, {"chat_id":"found","name":"found","external":true},
            {"chat_id":"found"}, {"chat_id":"denied"}, {"chat_id":"also-found"}, {"chat_id":"over-limit"}
        ]})).unwrap();
        let calls = Cell::new(0);
        let active = Cell::new(0);
        let peak = Cell::new(0);
        let read = |id: String| {
            calls.set(calls.get() + 1);
            active.set(active.get() + 1);
            peak.set(peak.get().max(active.get()));
            let active = &active;
            async move {
                if id == "slow" {
                    std::future::pending::<()>().await;
                }
                active.set(active.get() - 1);
                (id != "denied").then(|| format!("{id} label"))
            }
        };
        tokio::time::timeout(
            Duration::from_secs(1),
            fill_missing_group_names(&mut rows, Duration::from_millis(40), read),
        )
        .await
        .unwrap();
        assert_eq!(calls.get(), 4);
        assert_eq!(peak.get(), 2);
        assert_eq!(rows[0]["name"], "slow");
        assert_eq!(
            rows[1],
            json!({"id":"found","name":"found label","external":true})
        );
        assert_eq!(rows[2]["name"], "found label");
        assert_eq!(rows[3]["name"], "denied");
        assert_eq!(rows[4]["name"], "also-found label");
        assert_eq!(rows[5]["name"], "over-limit");
    }
}
