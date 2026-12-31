//! Native launch dispatch and the optional main-document Bridge v1 contract.

use super::events::broadcast_to_main;
use super::main_window::show_main_window;
use super::sender::verify_main_sender;
use super::state::AppCore;
use crate::launch_intents::{LaunchIntent, LaunchUrl};
use std::sync::Arc;
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_notification::NotificationExt;

pub(super) fn accept_launch_action(app: &AppHandle, core: &AppCore, action: LaunchUrl) {
    let ready = {
        let mut intents = core.launch_intents.lock().unwrap();
        intents.offer_action(action);
        intents.is_ready()
    };
    show_main_window(app, core);
    if ready {
        // No external URL or intent data is broadcast. The current trusted
        // document explicitly rereads its own document-bound ticket.
        broadcast_to_main(app, "launch-intent", &serde_json::Value::Null);
    }
}

pub(super) fn trusted_main_document_origin(
    window: &WebviewWindow,
    core: &AppCore,
) -> Result<String, String> {
    verify_main_sender(window, core)?;
    let url = window.url().map_err(|_| "Cannot verify launch document")?;
    if core.page_connection.lock().unwrap().is_shell(&url)
        || !crate::security::trusted_page(url.as_str(), core.current_dev_url().as_deref())
    {
        return Err("This action requires the trusted AIChat main document".to_string());
    }
    Ok(url.origin().ascii_serialization())
}

pub(super) fn listen_for_persona_notification_clicks(
    app: &AppHandle,
) -> tauri_plugin_notification::Result<()> {
    let handle = app.clone();
    app.notification().on_action(move |action| {
        if action.action_id() != "tap" {
            return;
        }
        let Some(target) = action.notification().and_then(|n| n.extra().get("keepworkPersonaThread")) else {
            return;
        };
        let (Some(document), Some(id)) = (target["document"].as_str(), target["id"].as_str()) else {
            return;
        };
        let document = document.to_owned();
        let id = id.to_owned();
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            let core = app.state::<Arc<AppCore>>();
            let Some(window) = app.get_webview_window("main") else {
                return;
            };
            let Ok(origin) = trusted_main_document_origin(&window, &core) else {
                return;
            };
            if core.launch_intents.lock().unwrap().current_document(&document, &origin) {
                show_main_window(&app, &core);
                broadcast_to_main(
                    &app,
                    "persona-notification-click",
                    &serde_json::json!({"document": document, "id": id}),
                );
            }
        });
    })
}

#[tauri::command]
pub(super) fn desktop_show_persona_notification(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    document: String,
    token: String,
    id: String,
    title: String,
    body: String,
) -> Result<(), String> {
    let origin = trusted_main_document_origin(&window, &state)?;
    {
        let mut intents = state.launch_intents.lock().unwrap();
        intents.authenticate(&token)?;
        intents.bind_document(&document, &origin)?;
    }
    if uuid::Uuid::parse_str(&id).is_err() || [&title, &body].iter().any(|text| {
        text.trim().is_empty() || text.chars().count() > 160 || text.chars().any(char::is_control)
    }) {
        return Err("Invalid persona notification".into());
    }
    window
        .app_handle()
        .notification()
        .builder()
        .title(title)
        .body(body)
        .extra("keepworkPersonaThread", serde_json::json!({"id": id, "document": document}))
        .show()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) fn desktop_wechat_connect_click(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    document: String,
    token: String,
    owner: String,
    id: String,
    choice: String,
    challenge: String,
    submit: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    use base64::Engine;
    let origin = trusted_main_document_origin(&window, &state)?;
    let mut intents = state.launch_intents.lock().unwrap();
    intents.authenticate(&token)?;
    intents.bind_document(&document, &origin)?;
    if !cfg!(any(windows,target_os="macos")) || !window.is_focused().unwrap_or(false)
        || owner.len() > 256 || id.len() > 128 || choice.len() > 64 || challenge.len() != 36
        || [&owner, &id, &choice, &challenge].iter().any(|s| s.chars().any(char::is_control))
    {
        return Err("请在桌面端点击微信重新连接".into());
    }
    let account = crate::runtime::sha256_hex(format!("{origin}\0{owner}").as_bytes());
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "系统时间不可用")?.as_millis() as i64;
    let message = if let Some(data) = submit {
        let invalid = || "请核对微信会话和正文".to_string();
        let name = data["recipient"].as_str().filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control)).ok_or_else(invalid)?;
        if cfg!(windows) && data["operation"] == "directory-open-image" {
            let image = data["imageKey"].as_str().filter(|s| s.len() == 44 && !s.chars().any(char::is_control)).ok_or_else(invalid)?;
            format!("wechat-open-image-v1\n{challenge}\n{time}\n{account}\n{id}\n{name}\n{image}")
        } else if cfg!(windows) && data["operation"] == "directory-fetch-images" {
            let row = data["rowKey"].as_str()
                .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
                .ok_or_else(invalid)?;
            let target = match data["imageKeys"].as_array().map(Vec::as_slice) {
                Some([]) => "refresh",
                Some([key]) => key.as_str().filter(|s| s.len() == 44
                    && base64::engine::general_purpose::STANDARD.decode(s).is_ok_and(|v| v.len() == 32))
                    .ok_or_else(invalid)?,
                _ => return Err(invalid()),
            };
            format!("wechat-fetch-images-v1\n{challenge}\n{time}\n{account}\n{id}\n{name}\n{row}\n{target}")
        } else {
            let checked = data["snapshotTime"].as_i64().ok_or_else(invalid)?;
            if let Some(op @ ("read-visual-chat" | "watch-visual-chat")) = data["operation"].as_str() {
                format!("wechat-visual-v1\n{challenge}\n{time}\n{account}\n{id}\n{checked}\n{name}\n{op}")
            } else {
                let text = data["text"].as_str().filter(|s| !s.trim().is_empty() && s.encode_utf16().count()<=12000).ok_or_else(invalid)?;
                format!("wechat-submit-v1\n{challenge}\n{time}\n{account}\n{id}\n{checked}\n{name}\n{text}")
            }
        }
    } else {
        format!("wechat-connect-v1\n{challenge}\n{time}\n{account}\n{id}\n{choice}")
    };
    let key = crate::runtime::wechat_click_key().ok_or("桌面端快捷连接不可用")?;
    let signature = base64::engine::general_purpose::STANDARD.encode(key.sign(message.as_bytes()).as_ref());
    Ok(serde_json::json!({"time":time,"signature":signature}))
}

#[tauri::command]
pub(super) fn desktop_get_launch_intent(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    document: String,
    token: String,
    accept_team_invitation: Option<bool>,
) -> Result<Option<LaunchIntent>, String> {
    let origin = trusted_main_document_origin(&window, &state)?;
    let mut intents = state.launch_intents.lock().unwrap();
    intents.authenticate(&token)?;
    intents.read(&document, &origin, accept_team_invitation == Some(true))
}

#[tauri::command]
pub(super) fn desktop_acknowledge_launch_intent(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    document: String,
    id: String,
    token: String,
) -> Result<bool, String> {
    let origin = trusted_main_document_origin(&window, &state)?;
    let mut intents = state.launch_intents.lock().unwrap();
    intents.authenticate(&token)?;
    intents.acknowledge(&document, &origin, &id)
}
