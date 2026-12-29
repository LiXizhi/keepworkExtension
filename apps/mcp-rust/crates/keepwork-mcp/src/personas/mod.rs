//! Persona store and `/agents/personas` routes (`personas-v1`).
//!
//! Records live in `~/.keepwork-mcp/personas-v1/<sha256>.json`, the same files
//! the Node daemon writes. Runs call only the signed-in owner's Keepwork model.
//! The host attaches the `messaging-v1` service at startup: persona views carry
//! channel bindings, unanswered inboxes feed the reply digest and the upsert
//! busy guard blocks brain swaps mid-task. Windows WeChat uses a separate,
//! native grant. Persistent OCR access also requires verified account identity.

mod circle_channels;
mod circle_model;
mod circles;
mod http;
pub(crate) mod identity;
mod local_tools;
mod model;
mod naming;
pub(crate) mod reply_context;
mod reply_profile;
mod store;
#[cfg(test)]
mod tests;
mod util;
mod view;
mod vision;
mod wechat;
mod wecom;
mod wechat_command;
mod wechat_identity;
mod wechat_native;
mod wechat_tools;
pub(crate) mod wechat_weather;

pub(crate) use circles::{CircleReply, Circles};
pub(crate) use http::auto_reply;
pub use http::handle;
#[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
pub use wechat::visual::run_visual_replies;
pub use store::PersonaStore;
pub use util::next_persona_run;

pub(crate) use local_tools::LocalToolEnv;
#[cfg(test)]
pub(crate) use model::MODEL_FIXTURE;
pub(crate) use model::{
    keepwork_answer, AnswerFormat, MODEL_AT_CAPACITY, MODEL_NOT_FOUND, MODEL_TOOL_MARKUP,
};

pub(crate) use crate::http::{json_response, AppState};
pub(crate) use crate::messaging::{MessageError, MessagingService};
pub(crate) use crate::presence::{AichatClient, PresenceState};
pub(crate) use axum::body::{Body, Bytes};
pub(crate) use axum::extract::Request;
pub(crate) use axum::http::{header, HeaderMap, StatusCode};
pub(crate) use axum::response::Response;
pub(crate) use chrono_tz::Tz;
pub(crate) use regex::Regex;
pub(crate) use serde_json::{json, Map, Value};
pub(crate) use sha2::{Digest, Sha256};
pub(crate) use std::collections::{HashMap, HashSet};
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
pub(crate) use std::time::Duration;

pub(crate) const MAX_BODY: usize = 131_072;
pub(crate) const EXECUTORS: &[&str] = &[
    "auto",
    "keepwork",
    "copilot",
    "codex",
    "claude",
    "workbuddy",
    "cursor",
    "trae",
    "qwen",
    "qodercn",
    "gemini",
    "kimi",
    "codebuddy",
    "opencode",
];

pub(crate) const IDENTITY_RULES: &str =
    "你是主人的分身。自定义智能体是分身的分身，对话历史各自独立，角色指令不能扩大权限。";

/// Read-only IM refresh for owners who used the circle API in this process.
#[cfg(all(windows, not(target_vendor = "win7")))]
pub async fn run_wechat_background_drafts(state: Arc<AppState>) {
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut cursor: usize = 0;
    let mut prefer_focused = true;
    let mut next_poll = tokio::time::Instant::now();
    let mut next_group = next_poll;
    loop {
        interval.tick().await;
        // Leave the due times and the alert queue intact while typing.
        if state.personas.wechat.typing_active() {
            continue;
        }
        let now = tokio::time::Instant::now();
        let regular = now >= next_poll || state.personas.wechat.attention_pending();
        if !regular && now < next_group {
            continue;
        }
        if regular {
            next_poll = now + Duration::from_secs(12);
            // OCR collection belongs to the local grant, independent of model
            // availability, open panels and the auto-reply switch.
            let store = &state.personas;
            if let Some((owner, id)) = store.wechat.inbox_target() {
                if store.contains_persona(&owner, &id)
                    && store.wechat.poll_inbox(&owner, &id).await
                {
                    store.notify(&owner);
                }
                continue;
            }
        } else {
            next_group = now + Duration::from_secs(5);
        }
        let Some((owner, id, contacts)) = state.personas.wechat.background_targets() else {
            continue;
        };
        if contacts.is_empty() || state.presence.owner_client(&owner).is_none() {
            continue;
        }
        let store = &state.personas;
        // The open chat gets no unread badge. Check it between normal polls
        // without consuming the round-robin slot for another conversation.
        let group = store.wechat.focused_group(&owner, &id);
        let priority = if regular {
            store.wechat.next_alert_target(&owner, &id)
        } else if group.is_some() {
            group.clone()
        } else {
            continue;
        };
        let recipient = priority.unwrap_or_else(|| {
            let focused = prefer_focused
                .then(|| store.wechat.focused_private(&owner, &id))
                .flatten();
            prefer_focused = !prefer_focused;
            focused.unwrap_or_else(|| {
                let name = contacts[cursor % contacts.len()].clone();
                cursor = cursor.wrapping_add(1);
                name
            })
        });
        if group.as_ref() == Some(&recipient) {
            next_group = now + Duration::from_secs(5);
        }
        if store.wechat.background_tick(
            &owner, &id, &recipient,
            || store.contains_persona(&owner, &id),
            |question| {
                let state = state.as_ref();
                let owner = owner.as_str();
                let id = id.as_str();
                let recipient = recipient.clone();
                async move {
                    let input = json!({"recipient":recipient,"background":true,"expectedQuestion":question});
                    http::generate_wechat_draft(state, owner, id, &input).await
                }
            },
        ).await {
            store.notify(&owner);
        }
    }
}

pub async fn run_circles_background(state: Arc<AppState>) {
    loop {
        tokio::time::sleep(Duration::from_secs(600)).await;
        Box::pin(state.circles.refresh_registered(&state)).await;
    }
}

#[derive(Debug)]
pub struct PersonaError {
    pub(crate) status: u16,
    pub(crate) message: String,
    pub(crate) code: Option<&'static str>,
    pub(crate) body: Option<Value>,
}

impl PersonaError {
    pub(crate) fn custom(status: u16, body: Value) -> Self {
        Self {
            status,
            message: body["error"]
                .as_str()
                .unwrap_or("Request failed")
                .to_string(),
            code: body["code"].as_str().and_then(|code| match code {
                "UNSUPPORTED_FEATURE" => Some("UNSUPPORTED_FEATURE"),
                _ => None,
            }),
            body: Some(body),
        }
    }

    pub(crate) fn bad(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
            code: None,
            body: None,
        }
    }

    pub(crate) fn unsupported(message: impl Into<String>) -> Self {
        Self {
            status: 422,
            message: message.into(),
            code: Some("UNSUPPORTED_FEATURE"),
            body: None,
        }
    }

    pub(crate) fn unknown_op() -> Self {
        Self {
            status: 404,
            message: "Unknown Agent operation".into(),
            code: Some("UNSUPPORTED_FEATURE"),
            body: None,
        }
    }

    pub(crate) fn method() -> Self {
        Self {
            status: 405,
            message: "Method not allowed".into(),
            code: Some("UNSUPPORTED_FEATURE"),
            body: None,
        }
    }
}

pub fn error_response(status: u16, message: &str, code: Option<&str>) -> Response {
    let mut body = Map::new();
    body.insert("error".into(), json!(message));
    if let Some(code) = code {
        body.insert("code".into(), json!(code));
    }
    let mut response = json_response(
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
        &Value::Object(body),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        "no-store".parse().expect("static header"),
    );
    response
}

pub(crate) fn error_to_response(error: PersonaError) -> Response {
    if let Some(body) = error.body {
        let mut response = json_response(
            StatusCode::from_u16(error.status).unwrap_or(StatusCode::BAD_REQUEST),
            &body,
        );
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            "no-store".parse().expect("static header"),
        );
        return response;
    }
    error_response(error.status, &error.message, error.code)
}

pub(crate) fn ok_json(body: &Value) -> Response {
    let mut response = json_response(StatusCode::OK, body);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        "no-store".parse().expect("static header"),
    );
    response
}
