use super::super::{sender::verify_main_sender, state::AppCore};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewWindow};
use tokio::sync::oneshot;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::app) enum Action {
    Dance,
    Wave,
    Handshake,
    Cheer,
}

fn menu_script(selection: Option<Action>) -> String {
    let selection = serde_json::json!(selection);
    format!(
        "!window.dispatchEvent(new CustomEvent('__aichat_desktop_event__', {{
            cancelable: true, detail: {{ event: 'bumi-action-menu', payload: {selection} }}
        }}))"
    )
}

pub(super) fn dismiss(app: &AppHandle) {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval(menu_script(None));
    }
}

#[tauri::command]
pub(in crate::app) async fn bumi_simulator_menu(
    window: WebviewWindow,
    selection: Option<Action>,
) -> bool {
    if !window
        .url()
        .is_ok_and(|url| super::simulator::trusted_page(window.label(), &url))
    {
        return false;
    }
    let app = window.app_handle();
    let core = app.state::<Arc<AppCore>>();
    let control = app.state::<Arc<super::Control>>();
    let Some(session_id) = control
        .simulator
        .lock()
        .unwrap()
        .as_ref()
        .map(|session| session.id)
    else {
        return false;
    };
    if !core.pet.owns_bumi_simulator(session_id) {
        return false;
    }
    if selection.is_none() {
        dismiss(app);
        return false;
    }
    if core.membership.access().require().is_err() {
        return false;
    }
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    if !window.is_focused().unwrap_or(false)
        || !main.is_visible().unwrap_or(false)
        || main.is_minimized().unwrap_or(true)
        || verify_main_sender(&main, &core).is_err()
    {
        return false;
    }
    let (reply, result) = oneshot::channel();
    let reply = Mutex::new(Some(reply));
    if main
        .eval_with_callback(menu_script(selection), move |value| {
            if let Some(reply) = reply.lock().unwrap().take() {
                let _ = reply.send(value);
            }
        })
        .is_err()
    {
        return false;
    }
    match tokio::time::timeout(Duration::from_millis(400), result).await {
        Ok(Ok(value)) => value == "true",
        _ => {
            if core.pet.owns_bumi_simulator(session_id) {
                dismiss(app);
            }
            false
        }
    }
}
