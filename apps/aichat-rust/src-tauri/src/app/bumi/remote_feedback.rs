use super::super::{pet_host, sender};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::oneshot;

pub(in crate::app) const STEP_SENT: &str = "已发送向前点动和停止指令，请查看视频或现场确认实际动作。";

/// Prefer the open pet panel. When there is no visible panel to receive the
/// result, use the desktop notification without activating a control window.
pub(in crate::app) fn step_result(app: &AppHandle, result: Result<(), String>) {
    let message = match result {
        Ok(()) => STEP_SENT.to_owned(),
        Err(reason) => reason.chars().take(180).collect(),
    };
    let receipt = send_to_pet(app, "aichat:bumi-step-result", serde_json::json!(message));
    notify_if_unseen(app, receipt, "小布米 · 行走口令", message);
}

pub(in crate::app) fn pet_route_status(app: &AppHandle, id: &str, message: &str, done: bool) {
    let receipt = send_to_pet(app, "aichat:bumi-route-status",
        serde_json::json!({ "petRouteId": id, "message": message, "done": done }));
    if done {
        notify_if_unseen(app, receipt, "小布米 · 目的地导航", message.to_owned());
    }
}

fn send_to_pet(app: &AppHandle, event: &str, detail: serde_json::Value) -> Option<oneshot::Receiver<bool>> {
    let pet = app.get_webview_window("pet")?;
    if !pet_host::pet_is_active(&pet).unwrap_or(false) {
        return None;
    }
    let url = sender::loaded_page_url(&pet).ok()??;
    if crate::security::assert_sender(pet.label(), "pet", true, url.as_str(), None).is_err() {
        return None;
    }
    let page = serde_json::json!(url.as_str());
    let script = format!("window === window.top && location.href === {page} && !window.dispatchEvent(new CustomEvent('{event}', {{cancelable:true, detail:{detail}}}))");
    let (send, receive) = oneshot::channel();
    let ack = std::sync::Mutex::new(Some(send));
    if pet
        .eval_with_callback(script, move |value| {
            if let Some(send) = ack.lock().unwrap().take() {
                let _ = send.send(value == "true");
            }
        })
        .is_err()
    {
        return None;
    }
    Some(receive)
}

fn notify_if_unseen(app: &AppHandle, receipt: Option<oneshot::Receiver<bool>>, title: &'static str, message: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(receipt) = receipt {
            if matches!(tokio::time::timeout(Duration::from_secs(1), receipt).await, Ok(Ok(true))) { return; }
        }
        let _ = app.notification().builder().title(title).body(message).show();
    });
}
