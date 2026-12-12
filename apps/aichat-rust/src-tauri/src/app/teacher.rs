//! Trusted main document ↔ classroom shell. The renderer never grants a
//! Bluetooth connection or synthesizes a movement through these commands.
use super::AppCore;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager, WebviewWindow};
#[cfg(windows)]
use {
    crate::remote_voice::{
        buttons::directions::{self, BumiLink},
        teacher_keys as keys,
    },
    std::sync::OnceLock,
    std::time::Duration,
};

#[cfg(windows)]
static STOPS: OnceLock<tokio::sync::mpsc::UnboundedSender<(BumiLink, u64)>> = OnceLock::new();

#[cfg(windows)]
pub(crate) fn dispatch_stop(link: BumiLink, revision: u64) {
    if STOPS
        .get()
        .is_none_or(|sender| sender.send((link, revision)).is_err())
    {
        keys::stop_completed(revision, false);
    }
}

#[cfg(windows)]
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

#[cfg(windows)]
pub(super) fn install(app: &AppHandle) {
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    if STOPS.set(sender).is_err() {
        return;
    }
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
        while !core.quitting.load(std::sync::atomic::Ordering::Relaxed) {
            let connected = directions::live_bumi_link().is_some();
            let ready = connected && directions::owns_background_remote();
            keys::update_robot(
                connected,
                if ready {
                    super::bumi::teacher_gait_ready(&app)
                } else {
                    Some(false)
                },
            );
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
            tokio::time::sleep(Duration::from_millis(if connected || keys::is_active() {
                100
            } else {
                500
            }))
            .await;
        }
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
    #[cfg(windows)]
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
                        #[cfg(feature = "dev-bins")]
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
    #[cfg(not(windows))]
    {
        let _ = operation;
        Err("当前平台不支持课堂桌宠切换".into())
    }
}
