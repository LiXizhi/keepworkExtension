//! Trusted main document ↔ classroom shell. The renderer never grants a
//! Bluetooth connection or synthesizes a movement through these commands.
use super::AppCore;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager, WebviewWindow};
#[cfg(any(target_os = "macos", windows))]
use {
    crate::remote_voice::{buttons::directions, teacher_keys as keys},
    std::time::Duration,
};

#[cfg(any(target_os = "macos", windows))]
fn status(app: &AppHandle, core: &AppCore) -> Value {
    let access = core.membership.access();
    let granted = access == super::membership::Access::Granted;
    let mut info = if granted {
        keys::snapshot()
    } else {
        json!({"active":keys::is_active(),"canDrive":false,"warning":false,"direction":"","menuIndex":null})
    };
    info["access"] = json!(access);
    info["remote"] = json!(granted && core.remote_voice.teacher_ready());
    info["box"] = json!(
        granted
            && super::bumi::box_link::toolbar_connected(&app.state::<Arc<super::bumi::Control>>())
    );
    info["robot"] = json!(granted && directions::live_bumi_link().is_some());
    // No device names, teach library or connection identifiers in the web surface.
    info.as_object_mut().unwrap().remove("teachActions");
    info
}

// Deliver a single physical selection only to the current trusted pet.
// Pet snapshots can be replayed during reload, so they never carry a command.
#[cfg(any(target_os = "macos", windows))]
fn dispatch_shortcut(app: &AppHandle, core: &AppCore, choice: keys::Shortcut) {
    let Some(pet) = app.get_webview_window("pet") else { return };
    if core.membership.access().require().is_err() || core.pet_visibility.temporarily_hidden()
        || !super::pet_host::pet_is_active(&pet).unwrap_or(false)
        || super::sender::verify_pet_sender(&pet, core).is_err() { return; }
    if let keys::MenuAction::Lesson(index) = choice.action {
        let detail = json!({"context":core.pet.snapshot()["context"],
            "index":index, "ticket":choice.ticket});
        let _ = pet.eval(format!("window.dispatchEvent(new CustomEvent('aichat:lesson-shortcut',{{detail:{detail}}}))"));
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let feedback = |note: &str| {
            if choice.current() && super::sender::verify_pet_sender(&pet, &app.state::<Arc<AppCore>>()).is_ok() {
                let detail = json!({"ticket":choice.ticket,"text":note});
                let _ = pet.eval(format!("window.dispatchEvent(new CustomEvent('aichat:menu-feedback',{{detail:{detail}}}))"));
            }
        };
        feedback("正在确认小布米状态…");
        let note = super::bumi::teacher_action(&app, &choice).await.unwrap_or_else(|error| error);
        feedback(&note);
    });
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn accepted(app: &AppHandle, args: &Value, result: &Value) {
    let Some(ticket) = args["lessonTicket"].as_u64() else { return };
    if result["sentRequestId"].is_string() && args["context"] == result["context"] {
        super::bumi::conversation_motion::lesson_greeting(app, ticket);
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn install(app: &AppHandle) {
    let Some(mut receiver) = keys::take_stop_receiver() else {
        return;
    };
    let stop_app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some((link, revision)) = receiver.recv().await {
            super::bumi::teacher_stop(&stop_app, link, revision).await;
        }
    });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let core = app.state::<Arc<AppCore>>();
        let mut previous = Value::Null;
        let mut manual = keys::manual_revision();
        let mut source = None;
        #[cfg(target_os = "macos")]
        let mut retry_after = std::time::Instant::now();
        while !core.quitting.load(std::sync::atomic::Ordering::Relaxed) {
            if manual != keys::manual_revision() {
                manual = keys::manual_revision();
                super::bumi::conversation_motion::manual_override(&app);
            }
            // Share the passive RC003 listener with dictation. A paired
            // classroom remote works even before voice or Bumi is started.
            if core.settings().pet_visible && core.membership.access().require().is_ok() {
                #[cfg(target_os = "macos")]
                let retry = std::time::Instant::now() >= retry_after;
                #[cfg(windows)]
                let retry = true;
                if source.is_none() && retry {
                    source = crate::remote_voice::buttons::classroom_source().ok();
                }
            } else {
                source = None;
            }
            let ready = source.as_ref().is_some_and(|s| s.ready());
            crate::remote_voice::native_input::classroom_listener(ready);
            #[cfg(target_os = "macos")]
            if !ready && source.as_ref().is_some_and(|s| s.stale()) {
                source = None;
                retry_after = std::time::Instant::now() + Duration::from_secs(2);
            }
            // While dictation is running its BLE loop owns cancellation and Back.
            // With voice off only the trusted pet may handle a physical tap.
            if ready && core.remote_voice.active_generation().is_none()
                && source.as_ref().is_some_and(|s| s.back()) {
                let handle = app.clone();
                let context = core.pet.snapshot()["context"].clone();
                let received = std::time::Instant::now();
                let _ = super::main_window::run_on_window_thread(&app, move || {
                    let core = handle.state::<Arc<AppCore>>();
                    if received.elapsed() < Duration::from_secs(1)
                        && core.pet.snapshot()["context"] == context
                        && core.remote_voice.active_generation().is_none() && core.settings().pet_visible
                        && core.membership.access().require().is_ok() {
                        let _ = super::pet_host::route_remote_back(&handle);
                    }
                });
            }
            let connected = directions::live_bumi_link().is_some();
            let visible = core.settings().pet_visible
                && app.get_webview_window("pet").is_some_and(|pet|
                    super::pet_host::pet_is_active(&pet).unwrap_or(false))
                && !core.pet_visibility.temporarily_hidden();
            keys::robot_visible(visible);
            if let Some(tap) = keys::MenuTap::take_reveal() {
                let handle = app.clone();
                let _ = super::main_window::run_on_window_thread(&app, move || {
                    let core = handle.state::<Arc<AppCore>>();
                    if !tap.still_current() || !core.settings().pet_visible
                        || core.membership.access().require().is_err() || keys::menu_open()
                    {
                        return;
                    }
                    super::pet_host::restore_pet_on_remote_key(&handle);
                    if !core.pet_visibility.temporarily_hidden() && handle.get_webview_window("pet")
                        .is_some_and(|pet| super::pet_host::pet_is_active(&pet).unwrap_or(false))
                    {
                        keys::robot_visible(true);
                        tap.dispatch();
                        super::pet_host::broadcast_pet_state(&handle, &core);
                    }
                });
            }
            let gait = connected.then(|| super::bumi::teacher_gait(&app)).flatten();
            keys::update_robot(connected, connected && directions::owns_background_remote(), gait);
            let next = status(&app, &core);
            if previous != next {
                if app
                    .get_webview_window("main")
                    .is_some_and(|main| super::sender::verify_main_sender(&main, &core).is_ok())
                {
                    super::events::broadcast_to_main(&app, "classroom-status", &next);
                }
                super::pet_host::broadcast_pet_state(&app, &core);
                previous = next;
            }
            if let Some(choice) = keys::Shortcut::take() {
                dispatch_shortcut(&app, &core, choice);
            }
            let delay = if connected || keys::is_active() { 100 } else { 500 };
            tokio::select! {
                _ = keys::MENU_CHANGED.notified() => {},
                _ = tokio::time::sleep(Duration::from_millis(delay)) => {},
            }
        }
        crate::remote_voice::native_input::classroom_listener(false);
    });
}

#[tauri::command]
pub(super) async fn desktop_teacher_session(
    app: AppHandle,
    window: WebviewWindow,
    token: String,
    document: String,
    operation: String,
) -> Result<Value, String> {
    let core = app.state::<Arc<AppCore>>();
    super::pet_approval::authenticate(&window, &core, &document, &token)?;
    #[cfg(any(target_os = "macos", windows))]
    {
        match operation.as_str() {
            "status" => return Ok(status(&app, &core)),
            "remote-voice" | "bumi-control" => {
                super::host_menu::execute_host_command(&app, &core, &operation, false).await?;
                return Ok(json!(true));
            }
            "enter" => {}
            _ => return Err("未知课堂操作".into()),
        }
        let context = core.pet.snapshot()["context"].clone();
        // A WebView with the right URL may still be loading, or its script
        // may have failed. Require a live return button for this conversation.
        let Some(pet) = app.get_webview_window("pet") else {
            return Ok(json!(false));
        };
        super::sender::verify_pet_sender(&pet, &core)?;
        let (ack, received) = tokio::sync::oneshot::channel();
        let ack = std::sync::Mutex::new(Some(ack));
        pet.eval_with_callback(format!(
            "!window.dispatchEvent(new CustomEvent('aichat:classroom-ready',{{detail:{context},cancelable:true}}))"
        ), move |result| {
            if let Some(ack) = ack.lock().unwrap().take() {
                let _ = ack.send(result == "true");
            }
        }).map_err(|e| e.to_string())?;
        if !matches!(
            tokio::time::timeout(Duration::from_secs(2), received).await,
            Ok(Ok(true))
        ) {
            return Ok(json!(false));
        }
        let handle = app.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        super::main_window::run_on_window_thread(&app, move || {
            let core = handle.state::<Arc<AppCore>>();
            let result =
                super::pet_approval::authenticate(&window, &core, &document, &token).map(|()| {
                    let state = core.pet.snapshot();
                    if !core.settings().pet_visible
                        || state["context"] != context
                        || state["ready"] != true
                        || state["classroomTeaching"] != true
                        || state["permission"] != Value::Null
                        || state["exitPrompt"] != Value::Null
                        || !window.is_visible().unwrap_or(false)
                    {
                        return false;
                    }
                    super::pet_host::ensure_pet_window_on_ui(
                        &handle,
                        &core,
                        super::pet_host::PetPresentation::NonActivating,
                        #[cfg(all(feature = "dev-bins", windows))]
                        None,
                    );
                    let usable = handle.get_webview_window("pet").is_some_and(|pet| {
                        super::pet_host::pet_is_active(&pet).unwrap_or(false)
                            && super::sender::verify_pet_sender(&pet, &core).is_ok()
                    });
                    if !usable {
                        return false;
                    }
                    super::main_window::hide_main_window(&handle, &core);
                    true
                });
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
        return Ok(json!(rx.await.map_err(|e| e.to_string())??));
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = operation;
        Err("当前平台不支持课堂桌宠切换".into())
    }
}
