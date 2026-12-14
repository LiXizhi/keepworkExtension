//! DingTalk references are metadata on the direct parent, never embedded
//! instructions, flattened forwarded messages, or a thread identifier.
use super::{
    dingtalk::{dingtalk_call_checked, validate_message_list},
    policy::*,
    *,
};

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name)?.as_str().filter(|v| !v.trim().is_empty())
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id != "null"
        && id.len() <= 512
        && !id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == ',' || c == '"')
}

fn reference(value: &Value, conversation: &str, event: bool) -> Option<QuotedMessage> {
    let (cid, mid, sender, body) = if event {
        (
            "conversation_id",
            "message_id",
            "sender_open_dingtalk_id",
            "content",
        )
    } else {
        ("conversationId", "messageId", "senderId", "text")
    };
    if field(value, cid).is_some_and(|id| id != conversation) {
        return None;
    }
    let id = field(value, mid)?;
    let sender = field(value, sender)?;
    let text = field(value, body)?;
    if !valid_id(sender) || !valid_id(id) || text == "null" {
        return None;
    }
    Some(QuotedMessage {
        id: id.into(),
        sender: sender.into(),
        text: text.chars().take(16_000).collect(),
    })
}

pub(super) fn event_quote(event: &Value, conversation: &str) -> Option<QuotedMessage> {
    let raw = &event["quoted_message"];
    if field(raw, "conversation_id")? != conversation {
        return None;
    }
    reference(raw, conversation, true).filter(|q| event["message_id"] != q.id)
}

pub(super) fn history_quote(row: &Value, conversation: &str) -> Option<QuotedMessage> {
    if row["conversationId"] != conversation {
        return None;
    }
    reference(&row["quotedMessage"], conversation, false).filter(|q| row["messageId"] != q.id)
}

// Only a partial native reference warrants a detail lookup. No lookup for
// ordinary group traffic, plain quoted-looking text or forwarded messages.
pub(super) async fn resolve_partial_quote(
    root: &str,
    profile: &str,
    message: &Incoming,
    raw: &Value,
) -> Option<QuotedMessage> {
    if !raw.is_object()
        || field(raw, "conversation_id").is_some_and(|id| id != message.conversation)
    {
        return None;
    }
    let result = dingtalk_call_checked(
        root,
        &[
            "chat".into(),
            "+messages-mget".into(),
            "--msg-ids".into(),
            message.id.clone(),
            "--no-reactions".into(),
            "--no-threads".into(),
            "--profile".into(),
            profile.into(),
            "-f".into(),
            "json".into(),
        ],
    )
    .await
    .ok()?;
    validate_message_list(&result).ok()?;
    if result["complete"] == false || result["messagesComplete"] == false {
        return None;
    }
    let [row] = result["messages"].as_array()?.as_slice() else {
        return None;
    };
    if row["messageId"] != message.id
        || row["senderId"] != message.sender
        || row["text"] != message.text
    {
        return None;
    }
    let q = history_quote(row, &message.conversation)?;
    if field(raw, "message_id").is_some_and(|id| id != q.id)
        || field(raw, "sender_open_dingtalk_id").is_some_and(|sender| sender != q.sender)
        || field(raw, "content").is_some_and(|body| body != q.text)
    {
        return None;
    }
    Some(q)
}

pub(super) fn verify_group_target(message: &Incoming, rows: &[Incoming]) -> bool {
    let Some(row) = rows.iter().find(|row| row.id == message.id) else {
        return false;
    };
    if row.conversation != message.conversation
        || row.sender != message.sender
        || row.text != message.text
    {
        return false;
    }
    if let Some(quote) = &message.quoted {
        if row.quoted.as_ref().is_some_and(|r| r != quote) {
            return false;
        }
        // The parent may predate the bounded history. When present it must
        // agree with the authenticated event, including its author.
        if rows.iter().any(|r| {
            r.id == quote.id
                && (r.conversation != message.conversation
                    || r.sender != quote.sender
                    || r.text != quote.text)
        }) {
            return false;
        }
    }
    true
}

pub(super) fn reply_args(profile: &str, target: &Incoming, key: &str, text: &str) -> Vec<String> {
    // Pin the verified source and the idempotency key. DWS may still perform
    // its own source lookup before returning the send task.
    [
        "chat",
        "message",
        "reply",
        "--group",
        &target.conversation,
        "--ref-msg-id",
        &target.id,
        "--ref-sender",
        &target.sender,
        "--content",
        text,
        "--uuid",
        key,
        "--profile",
        profile,
        "-f",
        "json",
        "--yes",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

pub(super) fn legacy_reply_args(
    profile: &str,
    target: &Incoming,
    key: &str,
    text: &str,
) -> Vec<String> {
    [
        "chat",
        "+messages-reply",
        "--as",
        "user",
        "--group",
        &target.conversation,
        "--message-id",
        &target.id,
        "--ref-sender",
        &target.sender,
        "--content",
        text,
        "--wait-delivery",
        "--idempotency-key",
        key,
        "--profile",
        profile,
        "-f",
        "json",
        "--yes",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[derive(Debug, PartialEq)]
pub(super) enum Delivery {
    Sent,
    Pending(String),
    Unknown,
}

pub(super) fn delivery(
    result: &Value,
    target: &Incoming,
    key: &str,
    expected_task: Option<&str>,
) -> Delivery {
    let mut task = expected_task;
    let mut delivered = false;
    let mut pending = false;
    let mut envelopes = vec![(result, 0)];
    while let Some((receipt, depth)) = envelopes.pop() {
        if depth > 6 || !receipt.is_object() {
            return Delivery::Unknown;
        }
        for name in ["result", "data"] {
            if let Some(child) = receipt.get(name).filter(|value| !value.is_null()) {
                envelopes.push((child, depth + 1));
            }
        }
        if receipt["success"] == false
            || !receipt["error"].is_null()
            || field(receipt, "conversationId").is_some_and(|id| id != target.conversation)
            || field(receipt, "openConversationId").is_some_and(|id| id != target.conversation)
            || field(&receipt["referencedMessage"], "messageId").is_some_and(|id| id != target.id)
            || field(&receipt["referencedMessage"], "senderId")
                .is_some_and(|id| id != target.sender)
            || field(receipt, "idempotencyKey").is_some_and(|k| k != key)
            || field(receipt, "uuid").is_some_and(|k| k != key)
        {
            return Delivery::Unknown;
        }
        if let Some(id) = field(receipt, "openTaskId") {
            if !valid_id(id) || task.is_some_and(|t| t != id) {
                return Delivery::Unknown;
            }
            task = Some(id);
        }
        for name in ["sendStatus", "deliveryStatus"] {
            if let Some(status) = receipt.get(name) {
                match status
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_uppercase()
                    .as_str()
                {
                    "DELIVERED" | "SUCCESS" | "SENT" => delivered = true,
                    "PENDING" | "QUEUED" | "PROCESSING" | "SENDING" => pending = true,
                    _ => return Delivery::Unknown,
                }
            }
        }
    }
    if delivered && !pending {
        return Delivery::Sent;
    }
    if !delivered && (expected_task.is_none() || pending) {
        if let Some(task) = task {
            return Delivery::Pending(task.into());
        }
    }
    Delivery::Unknown
}

// This loop can only query the original task. No response, including a
// timeout or an invalid receipt, can cause another write.
pub(super) async fn confirm_delivery(
    root: &str,
    profile: &str,
    result: &Value,
    target: &Incoming,
    key: &str,
) -> bool {
    let mut state = delivery(result, target, key, None);
    for attempt in 0..4 {
        let Delivery::Pending(task) = state else {
            break;
        };
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        }
        let args = [
            "chat",
            "message",
            "query-send-status",
            "--open-task-id",
            &task,
            "--profile",
            profile,
            "--format",
            "json",
            "--timeout",
            "4",
        ]
        .map(str::to_string);
        let Ok(Ok(status)) =
            tokio::time::timeout(std::time::Duration::from_secs(5), dws_call(&args, root)).await
        else {
            return false;
        };
        state = delivery(&status, target, key, Some(&task));
    }
    state == Delivery::Sent
}
