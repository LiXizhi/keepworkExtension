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

#[cfg(any(target_os = "macos", windows))]
impl Action {
    fn from_remote_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Dance),
            1 => Some(Self::Wave),
            2 => Some(Self::Handshake),
            3 => Some(Self::Cheer),
            _ => None,
        }
    }
}

fn menu_script(selection: serde_json::Value, source: &str) -> String {
    let source = serde_json::json!(source);
    format!(
        "!window.dispatchEvent(new CustomEvent('__aichat_desktop_event__', {{
            cancelable: true, detail: {{ event: 'bumi-action-menu', payload: {selection}, source: {source} }}
        }}))"
    )
}

#[cfg(any(target_os = "macos", windows))]
fn robot_selection(selection: Option<usize>, actions: &[super::TeachAction]) -> serde_json::Value {
    match selection {
        Some(index) if !actions.is_empty() => serde_json::json!({
            "selection": index,
            "teachActions": actions.iter().map(|action| &action.name).collect::<Vec<_>>(),
        }),
        index => serde_json::json!(index.and_then(Action::from_remote_index)),
    }
}

fn trusted_main(app: &AppHandle, core: &AppCore) -> Option<WebviewWindow> {
    let main = app.get_webview_window("main")?;
    verify_main_sender(&main, core).ok()?;
    Some(main)
}

fn visible(main: &WebviewWindow) -> bool {
    main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(true)
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn present_robot_menu(
    app: &AppHandle,
    selection: Option<usize>,
    actions: Option<Arc<[super::TeachAction]>>,
) {
    let handle = app.clone();
    #[cfg(windows)]
    crate::remote_voice::teacher_keys::menu(
        app,
        selection,
        actions
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|a| a.name.clone())
            .collect(),
    );
    // A hidden or busy chat renderer must never delay remote input or BLE stops.
    let _ = super::super::main_window::run_on_window_thread(app, move || {
        let core = handle.state::<Arc<AppCore>>();
        if let Some(main) = trusted_main(&handle, &core) {
            let selection =
                selection.filter(|_| visible(&main) && core.membership.access().require().is_ok());
            let selection = robot_selection(selection, actions.as_deref().unwrap_or_default());
            let _ = main.eval(menu_script(selection, "robot"));
        }
    });
}

pub(super) fn dismiss(app: &AppHandle) {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval(menu_script(serde_json::Value::Null, "simulator"));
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
    let Some(main) = trusted_main(app, &core) else {
        return false;
    };
    if !window.is_focused().unwrap_or(false) || !visible(&main) {
        return false;
    }
    let (reply, result) = oneshot::channel();
    let reply = Mutex::new(Some(reply));
    let script = menu_script(serde_json::json!(selection), "simulator");
    if main
        .eval_with_callback(script, move |value| {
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

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests {
    use super::*;
    use crate::remote_voice::buttons::directions::Directions;
    use std::time::Instant;

    #[test]
    fn physical_remote_selection_uses_the_chat_menu_actions() {
        let mut state = Directions::for_capture(false, false, true, true);
        for (key, selection) in [
            ("menu", "\"dance\""),
            ("down", "\"wave\""),
            ("down", "\"handshake\""),
            ("down", "\"cheer\""),
            ("down", "\"cheer\""),
            ("ok", "null"),
            ("menu", "\"dance\""),
            ("back", "null"),
            ("menu", "\"dance\""),
            ("menu", "null"),
        ] {
            state.update_at(&[key.into()], Instant::now());
            let script = menu_script(robot_selection(state.menu_index(), &[]), "robot");
            assert!(script.contains(&format!("payload: {selection}, source: \"robot\"")));
            state.update_at(&[], Instant::now());
        }
    }
}
