//! Read-only inbox projection of Lark's rendered content. Resource identifiers
//! come from the verified message, never from a browser-provided URL or text.
use super::{dingtalk_quote::valid_id, feishu::feishu_incoming};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

static IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i)\[(?:image|图片):\s*(img_[a-z0-9_-]+)\]|!\[[^\]\n]*\]\((img_[a-z0-9_-]+)\)|<(?:img|image)\b[^>]*\b(?:key|image_key)="(img_[a-z0-9_-]+)"[^>]*>"#
).unwrap()
});
static CARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?si)^\s*<card(?:\s+title="([^"]*)")?[^>]*>(.*)</card>\s*$"#).unwrap()
});
static NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\b(?:file_name|name)="([^"]+)""#).unwrap());
static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^img_[a-zA-Z0-9_-]{1,500}$").unwrap());

pub(super) fn valid_key(key: &str) -> bool {
    KEY.is_match(key)
}

fn label(value: &Value, id: &str) -> Option<String> {
    let name = value.as_str()?.trim();
    (!name.is_empty() && name != id && !name.chars().any(char::is_control))
        .then(|| name.chars().take(128).collect())
}

fn display(kind: &str, content: &str) -> (String, Vec<String>) {
    let mut keys = vec![];
    let mut text = content.to_string();
    let parsed = || serde_json::from_str::<Value>(content).unwrap_or_default();
    match kind {
        "text" => {}
        "interactive" => {
            if let Some(c) = CARD.captures(content) {
                let title = c.get(1).map_or("", |m| m.as_str());
                text = format!("{}\n\n{}", title, c[2].trim());
            }
            if text.trim().is_empty() {
                text = "[消息卡片]".into();
            }
        }
        "image" | "post" => {
            if kind == "image" {
                let data = parsed();
                if let Some(k) = data["image_key"]
                    .as_str()
                    .or(Some(content.trim()))
                    .filter(|k| valid_key(k))
                {
                    keys.push(k.to_string());
                    text = "[图片]".into();
                }
            }
            text = IMAGE
                .replace_all(&text, |caps: &regex::Captures<'_>| {
                    if let Some(k) = caps
                        .iter()
                        .skip(1)
                        .flatten()
                        .next()
                        .map(|m| m.as_str())
                        .filter(|k| valid_key(k))
                    {
                        if keys.len() < 4 {
                            keys.push(k.to_string());
                        }
                    }
                    "[图片]"
                })
                .into_owned();
            if kind == "image" {
                text = "[图片]".into();
            }
        }
        "file" | "media" | "video" | "folder" => {
            let data = parsed();
            let name = data["file_name"]
                .as_str()
                .or_else(|| NAME.captures(content)?.get(1).map(|m| m.as_str()))
                .unwrap_or("");
            let tag = match kind {
                "file" => "文件",
                "folder" => "文件夹",
                _ => "视频",
            };
            let value = if content.contains("https://") || content.contains("http://") {
                content
            } else {
                name
            };
            text = format!("[{tag}] {value}");
        }
        "sticker" => text = "[表情]".into(),
        "audio" => text = "[语音]".into(),
        "merge_forward" => text = "[合并转发]".into(),
        "share_chat" => text = "[群名片]".into(),
        "share_user" => text = "[个人名片]".into(),
        _ if !content.contains("https://") && !content.contains("http://") => {
            text = "[其他消息]".into()
        }
        _ => {}
    }
    (text.trim().chars().take(16_000).collect(), keys)
}

pub(super) fn inbox_row(row: &Value, chat: &str, mode: &str, user: &str) -> Option<Value> {
    if row["deleted"] == true {
        return None;
    }
    let kind = row["msg_type"]
        .as_str()
        .or_else(|| row["message_type"].as_str())
        .unwrap_or("unknown");
    let (text, keys) = display(kind, row["content"].as_str().unwrap_or(""));
    // Bot notices belong in history but must never be presented to the trigger.
    let mut normalized = row.clone();
    normalized["sender_type"] = Value::Null;
    normalized["senderType"] = Value::Null;
    normalized["sender"] =
        json!({"id":row["sender"].get("id").unwrap_or(&row["sender"]["open_id"])});
    normalized["msg_type"] = json!("text");
    normalized["content"] = json!(text);
    let m = feishu_incoming(&normalized, &json!({"chat_id":chat,"chat_mode":mode}), user)?;
    if !valid_id(&m.id) || !valid_id(&m.sender) || m.sender.starts_with('-') {
        return None;
    }
    let own = m.sender == user;
    let mut item = m.to_row(if own { "out" } else { "in" }, Some("synced"));
    if !own {
        if let Some(name) = label(&row["sender"]["name"], &m.sender)
            .or_else(|| label(&row["sender"]["localized_name"], &m.sender))
        {
            item["senderName"] = json!(name);
        }
    }
    if let Some(name) = label(&row["chat_name"], chat) {
        item["chatName"] = json!(name);
    }
    if let Some(pos) = row["message_position"]
        .as_u64()
        .or_else(|| row["message_position"].as_str()?.parse().ok())
    {
        item["messagePosition"] = json!(pos);
    }
    if kind != "text" {
        item["feishuType"] = json!(kind.chars().take(48).collect::<String>());
        if !keys.is_empty() {
            item["feishuImageKeys"] = json!(keys);
        }
        if let Some(link) = row["message_app_link"]
            .as_str()
            .filter(|s| s.len() <= 2048)
            .and_then(|s| url::Url::parse(s).ok())
        {
            if link.scheme() == "https"
                && matches!(
                    link.host_str(),
                    Some("applink.feishu.cn" | "applink.larksuite.com")
                )
                && link.username().is_empty()
                && link.password().is_none()
                && link.path() == "/client/chat/open"
                && link
                    .query_pairs()
                    .any(|(k, v)| k == "openChatId" && v == chat)
            {
                item["feishuLink"] = json!(link.as_str());
            }
        }
    }
    Some(item)
}
