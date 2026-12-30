//! Native pet window, pointer tracking and pet command orchestration.

use super::events::broadcast_to_main;
use super::main_window::{main_window_voice_visible, show_main_window};
use super::pet_audio_host::{
    notify_pet_audio_stopped, send_pet_audio_to_main, stop_pet_audio, watch_pet_audio,
};
use super::platform::open_in_system_browser;
use super::sender::{verify_main_sender, verify_pet_sender};
use super::state::{AppCore, PetBackRoute};
#[path = "pet_monitors.rs"]
mod monitors;
#[path = "pet_pointer.rs"]
mod pet_pointer;
use pet_pointer::primary_button_down;
#[path = "pet_window.rs"]
mod pet_window;
pub(super) use pet_window::pet_is_active;
#[cfg(any(target_os = "macos", windows))]
pub(super) use pet_window::dismiss_focused_pet_chat;
use pet_window::{present_pet_window, set_pet_pointer_passthrough};
use monitors::{initial_pet_work_area, logical_cursor, logical_monitors};
use crate::pet::PetController;
use crate::remote_voice::{
    recording_window_changed, RecordingFeedback, RecordingPhase, RecordingTarget, RecordingWindow,
};
use crate::{pet, pet_audio, pet_canvas, pet_menu};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

pub(super) fn broadcast_pet_state(app: &AppHandle, core: &AppCore) {
    let snap = core.pet.snapshot();
    #[cfg(any(target_os = "macos", windows))]
    {
        crate::remote_voice::teacher_keys::blocked(!snap["permission"].is_null() || !snap["exitPrompt"].is_null());
        sync_reply_keys(app, &snap);
    }
    let _ = app.emit("aichat-desktop:pet-state", &snap);
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn track_bumi_pet(
    app: &AppHandle,
    link: &crate::remote_voice::buttons::directions::BumiLink,
) {
    let pet = Arc::clone(&app.state::<Arc<AppCore>>().pet);
    pet.attach_bumi(link);
    refresh_bumi_pet(app);
    let app = app.clone();
    let link = link.clone();
    tauri::async_runtime::spawn(async move {
        if pet.wait_for_bumi_disconnect(&link).await {
            refresh_bumi_pet(&app);
        }
    });
}

#[cfg(any(target_os = "macos", windows))]
fn refresh_bumi_pet(app: &AppHandle) {
    // Resolve the latest appearance at delivery time, including rapid reconnects.
    let handle = app.clone();
    let _ = super::main_window::run_on_window_thread(app, move || {
        let core = handle.state::<Arc<AppCore>>();
        broadcast_pet_appearance(&handle, &core.pet.snapshot());
    });
}

fn set_pet_appearance(app: &AppHandle, appearance: &str) {
    let core = app.state::<Arc<AppCore>>();
    broadcast_pet_appearance(app, &core.pet.set_appearance(appearance));
}

fn broadcast_pet_appearance(app: &AppHandle, snapshot: &Value) {
    let _ = app.emit("aichat-desktop:pet-state", snapshot);
    broadcast_to_main(
        app,
        "pet-appearance",
        &snapshot["preferences"]["appearance"],
    );
}

fn drag_snapshot(pet: &crate::pet::PetController) -> Value {
    let mut snap = pet.snapshot();
    if let Some(obj) = snap.as_object_mut() {
        obj.insert("dragging".to_string(), json!(pet.is_dragging()));
        obj.insert("dragMoved".to_string(), json!(pet.drag_moved()));
        obj.insert("dragId".to_string(), json!(pet.drag_id()));
        obj.insert(
            "nativeDragTracking".to_string(),
            json!(
                cfg!(any(target_os = "macos", target_os = "windows")) && pet.native_drag_tracking()
            ),
        );
    }
    snap
}

fn reconcile_pet_canvas(window: &WebviewWindow, pet: &PetController) {
    if let Some(area) = pet.pending_canvas() {
        if pet_canvas::sync_pet_canvas(window, area).is_ok() {
            pet.note_canvas(area);
        }
    }
}

fn move_with_global_cursor(app: &AppHandle, pet: &crate::pet::PetController) -> bool {
    let Some((x, y)) = logical_cursor(app) else {
        return false;
    };
    let before = pet.placement();
    let mut monitors = logical_monitors(app);
    if monitors.is_empty() {
        monitors.push(pet.work_area());
    }
    if pet.drag_global(x, y, &monitors).is_some() {
        if let Some(window) = app.get_webview_window("pet") {
            reconcile_pet_canvas(&window, pet);
        }
    }
    before != pet.placement()
}

fn apply_pet_drag(
    app: &AppHandle,
    pet: &crate::pet::PetController,
    args: &Value,
    force_end: bool,
) -> Value {
    // A cross-monitor move can synthesize pointerup without a physical release.
    if force_end && pet.is_global_dragging() && primary_button_down() {
        return drag_snapshot(pet);
    }
    // The controller preserves the click threshold, so even a fast release can
    // commit its final sample without moving a simple click.
    let ending = force_end || !primary_button_down();
    if pet.is_global_dragging() {
        move_with_global_cursor(app, pet);
    } else if !ending {
        let x = args.get("screenX").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let y = args.get("screenY").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        pet.update_drag(x, y);
    }
    if ending {
        pet.end_drag();
        if let Some(window) = app.get_webview_window("pet") {
            let _ = window.set_shadow(false);
        }
    }
    drag_snapshot(pet)
}

fn sync_pet_pointer(window: &WebviewWindow, pet: &PetController, app: &AppHandle) {
    if app
        .try_state::<Arc<AppCore>>()
        .is_some_and(|core| core.pet_menu.is_showing())
    {
        if set_pet_pointer_passthrough(window, false).is_ok() {
            pet.record_pointer_interactive(true);
        }
        return;
    }
    let buttons_available = cfg!(any(target_os = "macos", target_os = "windows"));
    let primary_down = buttons_available && primary_button_down();
    if primary_down && pet.is_global_dragging() && move_with_global_cursor(app, pet) {
        // The renderer may stop animating during a monitor/DPI transition.
        // Native sampling owns the drag, including all frames after that move.
        let _ = app.emit("aichat-desktop:pet-state", &drag_snapshot(pet));
    }
    if buttons_available && !primary_down && pet.is_dragging() {
        // A background renderer may miss the release. Finish the native drag
        // before a later press in another app can inherit its input hold.
        let snap = apply_pet_drag(app, pet, &json!({}), true);
        let _ = app.emit("aichat-desktop:pet-state", &snap);
    }
    // A failed final move remains pending after the button is released.
    // Retry it without requiring another drag or renderer animation frame.
    reconcile_pet_canvas(window, pet);
    #[cfg(target_os = "macos")]
    let cursor = logical_cursor(app);
    #[cfg(not(target_os = "macos"))]
    let cursor = (|| {
        // Windows screen positions are physical pixels. Subtract this window's
        // physical origin before applying its own DPI, not the primary DPI.
        let point = app.cursor_position().ok()?;
        let origin = window.inner_position().ok()?;
        crate::pet::physical_pet_cursor(
            (point.x, point.y),
            (origin.x as f64, origin.y as f64),
            window.scale_factor().ok()?,
            pet.work_area(),
        )
    })();
    let interactive = pet.pointer_interactive(cursor, primary_down);
    if pet.pointer_needs_update(interactive)
        && set_pet_pointer_passthrough(window, !interactive).is_ok()
    {
        pet.record_pointer_interactive(interactive);
    }
}

/// Unlike Electron's forwarded mousemove, a click-through WKWebView cannot
/// restore its own mouse input. Keep hit testing outside the inactive renderer.
fn start_pet_pointer_tracker(app: &AppHandle, window: &WebviewWindow, pet: &Arc<PetController>) {
    let stopped = Arc::new(AtomicBool::new(false));
    let destroyed = Arc::clone(&stopped);
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            destroyed.store(true, Ordering::Relaxed);
        }
    });
    let app = app.clone();
    let window = window.clone();
    let pet = Arc::clone(pet);
    tauri::async_runtime::spawn(async move {
        while !stopped.load(Ordering::Relaxed) {
            let (done, completed) = tokio::sync::oneshot::channel();
            let handle = app.clone();
            let target = window.clone();
            let controller = Arc::clone(&pet);
            if app
                .run_on_main_thread(move || {
                    let visible = target.is_visible().ok();
                    if visible == Some(true) {
                        sync_pet_pointer(&target, &controller, &handle);
                    } else {
                        controller.suspend_pointer_tracking();
                    }
                    let _ = done.send(visible);
                })
                .is_err()
            {
                break;
            }
            // Wait for each main-thread pass, so a busy event loop cannot build
            // an unbounded backlog. Hidden windows do not read the cursor.
            match completed.await {
                Ok(Some(visible)) => {
                    tokio::time::sleep(Duration::from_millis(if visible { 16 } else { 200 })).await
                }
                _ => break,
            }
        }
    });
}

pub(super) fn collapse_pet_editor_on_blur(app: &AppHandle) {
    if let Some(core) = app.try_state::<Arc<AppCore>>() {
        if let Some(mut snapshot) = core.pet.collapse_editor() {
            snapshot["collapsedOnBlur"] = json!(true);
            let _ = app.emit("aichat-desktop:pet-state", &snapshot);
        }
    }
}

fn pet_back_context_matches(snapshot: &Value, context: &Value) -> bool {
    context.is_string()
        && snapshot["context"] == *context
        && snapshot["permission"].is_null()
        && snapshot["exitPrompt"].is_null()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PetBackDisposition {
    Unhandled,
    Handled,
}

/// Each press acts on the current editor, keyboard ownership or visibility.
pub(super) fn route_remote_back(app: &AppHandle) -> Result<PetBackDisposition, String> {
    let core = app.state::<Arc<AppCore>>();
    let enabled = core.settings().pet_visible;
    let snapshot = core.pet.snapshot();
    let collapsed = enabled
        && !core.pet_visibility.temporarily_hidden()
        && !snapshot["expanded"].as_bool().unwrap_or(false)
        && app
            .get_webview_window("pet")
            .map(|pet| pet_is_active(&pet))
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or(false);
    #[cfg(windows)]
    crate::remote_voice::trace_home("tv-route", format_args!("expanded={} empty={} collapsed={collapsed}",
        snapshot["expanded"], snapshot["draft"].as_str().unwrap_or("").is_empty()));
    #[cfg(any(target_os = "macos", windows))]
    {
        use crate::remote_voice::{teacher_keys as keys, buttons::directions};
        if keys::menu_open() {
            directions::clear_teacher_controls();
            keys::menu(None, vec![]);
            return Ok(PetBackDisposition::Handled);
        }
    }
    let focused = collapsed && app.get_webview_window("pet").is_some_and(|pet| pet_window::owns_input(&pet));
    match core.pet_visibility.route_back(enabled, collapsed, focused) {
        PetBackRoute::Unhandled => route_pet_button(app, "aichat:remote-back", false).map(|handled| {
            if handled {
                PetBackDisposition::Handled
            } else {
                PetBackDisposition::Unhandled
            }
        }),
        PetBackRoute::Release => {
            if let Some(pet) = app.get_webview_window("pet") {
                pet_window::release_focus(&pet, &snapshot["context"], false);
            }
            Ok(PetBackDisposition::Handled)
        }
        PetBackRoute::Hide => {
            let context = snapshot["context"].clone();
            temporarily_hide_pet(app, &core, &context, false)?;
            Ok(PetBackDisposition::Handled)
        }
        PetBackRoute::Reveal => {
            restore_pet_on_remote_key(app);
            Ok(PetBackDisposition::Handled)
        }
    }
}

pub(super) fn restore_pet_on_remote_key(app: &AppHandle) {
    let core = app.state::<Arc<AppCore>>();
    if !core.pet_visibility.temporarily_hidden()
        || !core.settings().pet_visible
        || core.quitting.load(Ordering::Relaxed)
    {
        return;
    }
    ensure_pet_window_on_ui(
        app,
        &core,
        PetPresentation::NonActivating,
        #[cfg(all(feature = "dev-bins", windows))]
        None,
    );
}

#[cfg(windows)]
pub(super) fn route_windows_pet_ok(app: &AppHandle, robot_owned: bool, dismiss: bool) -> Result<bool, String> {
    if crate::remote_voice::teacher_keys::owns_robot_keys() { return Ok(true); }
    // A previously queued release does not acquire a new narration claim.
    if !crate::remote_voice::home_windows::chat_is_foreground() || crate::remote_voice::reply_keys_windows::armed() { return Ok(false); }
    // A live Bluetooth connection alone must not veto the ordinary OK route.
    let robot_owned = robot_owned && crate::remote_voice::teacher_keys::menu_open();
    if !robot_owned && dismiss {
        // A release that started as dismiss must not become send after a
        // focus change or reconnect.
        return Ok(dismiss_focused_pet_chat(app));
    }
    route_pet_ok(app, robot_owned)
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn route_pet_ok(app: &AppHandle, robot_owned: bool) -> Result<bool, String> {
    #[cfg(windows)]
    if !crate::remote_voice::home_windows::chat_is_foreground() { return Ok(false); }
    let core = app.state::<Arc<AppCore>>();
    if core.remote_voice.dialogue.active() {
        return Ok(false);
    }
    let snapshot = core.pet.snapshot();
    let foreground = super::main_window::main_window_voice_foreground(app);
    if snapshot["permission"].is_null() && snapshot["exitPrompt"].is_null()
        && !matches!(snapshot["petSpeech"]["state"].as_str(), Some("waiting" | "speaking" | "paused"))
        && (foreground || app.get_webview_window("pet").is_some_and(|pet| pet_is_active(&pet).unwrap_or(false)))
        && route_main_narration_ok(app, &snapshot)
    {
        return Ok(true);
    }
    // Native Enter still belongs to the focused main composer.
    let narration_only = robot_owned || (foreground && snapshot["iframePetInput"] != true);
    route_pet_button(app, "aichat:remote-ok", narration_only)
}

fn route_pet_button(app: &AppHandle, event: &'static str, narration_only: bool) -> Result<bool, String> {
    let core = app.state::<Arc<AppCore>>();
    let Some(pet) = app.get_webview_window("pet") else {
        return Ok(false);
    };
    if !pet_is_active(&pet).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    let Some(url) = super::sender::loaded_page_url(&pet)? else {
        return Ok(true);
    };
    crate::security::assert_sender(
        pet.label(),
        "pet",
        true,
        url.as_str(),
        core.current_dev_url().as_deref(),
    )?;
    let snapshot = core.pet.snapshot();
    if snapshot["permission"].is_null() && snapshot["exitPrompt"].is_null() {
        #[cfg(windows)]
        let tv_make_ms = (event == "aichat:remote-back").then(crate::remote_voice::home_windows::take_tv_make_ms).flatten();
        #[cfg(not(windows))]
        let tv_make_ms: Option<u64> = None;
        let detail = json!({
            "context": snapshot["context"],
            "voiceDraftOnly": true,
            "dismissEditor": cfg!(target_os = "macos") && pet.is_focused().unwrap_or(false),
            "narrationOnly": narration_only,
            "tvMakeMs": tv_make_ms,
        });
        let page = json!(url.as_str());
        pet.eval(format!("if (window === window.top && location.href === {page}) window.dispatchEvent(new CustomEvent('{event}', {{detail:{detail},cancelable:true}}))"))
            .map_err(|e| e.to_string())?;
    }
    Ok(true)
}

#[cfg(any(target_os = "macos", windows))]
fn reply_key_owner_valid(snapshot: &Value, context: &str, owner: &str) -> bool {
    if snapshot["context"] != context || context.is_empty()
        || !snapshot["permission"].is_null() || !snapshot["exitPrompt"].is_null()
        || !snapshot["phoneState"].is_null() || !snapshot["remoteDialogue"].is_null()
        || snapshot["voice"]["active"] == true || snapshot["dictating"] == true {
        return false;
    }
    if let Some(id) = owner.strip_prefix("shared:") {
        return snapshot["petSpeech"]["requestId"] == id
            && matches!(snapshot["petSpeech"]["state"].as_str(), Some("speaking" | "paused"));
    }
    if let Some(sequence) = owner.strip_prefix("local:") {
        return sequence.parse::<u64>().is_ok();
    }
    owner.starts_with("reply:") && snapshot["remoteNarrationToken"] == owner
}

#[cfg(any(target_os = "macos", windows))]
fn main_reply_key_owner(snapshot: &Value) -> Option<(&str, &str)> {
    let context = snapshot["context"].as_str().filter(|ctx| !ctx.is_empty())?;
    let token = snapshot["remoteNarrationToken"].as_str().filter(|token| token.starts_with("reply:"))?;
    if !snapshot["permission"].is_null() || !snapshot["exitPrompt"].is_null()
        || !snapshot["phoneState"].is_null() || !snapshot["remoteDialogue"].is_null()
        || snapshot["voice"]["active"] == true || snapshot["dictating"] == true
        || matches!(snapshot["petSpeech"]["state"].as_str(), Some("waiting" | "speaking" | "paused")) {
        return None;
    }
    Some((context, token))
}

#[cfg(any(target_os = "macos", windows))]
fn install_reply_key_offers(app: &AppHandle) {
    use crate::remote_voice::reply_keys_windows as keys;
    let app = app.clone();
    keys::observe_offers(move || {
        let handle = app.clone();
        let _ = super::main_window::run_on_window_thread(&app, move || publish_reply_key_offers(&handle));
    });
}

#[cfg(any(target_os = "macos", windows))]
fn publish_reply_key_offers(app: &AppHandle) {
    let offer = crate::remote_voice::reply_keys_windows::offer()
        .map(|(context,owner)| json!({"context":context,"owner":owner}));
    let core = app.state::<Arc<AppCore>>();
    for label in ["main", "pet"] {
        let Some(window) = app.get_webview_window(label) else { continue; };
        let verified = if label == "main" { verify_main_sender(&window, &core) } else { verify_pet_sender(&window, &core) };
        if verified.is_ok() {
            let _ = window.eval(format!("if (window === window.top) window.dispatchEvent(new CustomEvent('aichat:narration-key-offer', {{detail:{}}}))", json!(offer)));
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn sync_reply_keys(app: &AppHandle, snapshot: &Value) {
    use crate::remote_voice::reply_keys_windows as keys;
    install_reply_key_offers(app);
    keys::clear_if(|ctx, owner| !reply_key_owner_valid(snapshot, ctx, owner));
    let Some((context, token)) = main_reply_key_owner(snapshot) else {
        keys::clear_main();
        return;
    };
    if keys::main_matches(context, token) { return; }
    let handle = app.clone();
    let _ = super::main_window::run_on_window_thread(app, move || {
        let core = handle.state::<Arc<AppCore>>();
        let current = core.pet.snapshot();
        let Some((context, token)) = main_reply_key_owner(&current) else { return; };
        if keys::main_matches(context, token) || core.remote_voice.dialogue.active() { return; }
        let ctx = context.to_owned();
        let key = token.to_owned();
        keys::arm(true, ctx.clone(), key.clone(), move |robot_stop| {
            let app = handle.clone();
            let ctx = ctx.clone();
            let key = key.clone();
            tauri::async_runtime::spawn(async move {
                let handle = app.clone();
                let _ = super::main_window::run_on_window_thread(&handle, move || {
                    if !keys::can_control_narration(robot_stop) || !keys::main_matches(&ctx, &key) { return; }
                    let core = app.state::<Arc<AppCore>>();
                    let state = core.pet.snapshot();
                    if !core.remote_voice.dialogue.active() && main_reply_key_owner(&state) == Some((&ctx, &key)) {
                        route_main_narration_ok(&app, &state);
                    }
                });
            });
        });
    });
}

#[cfg(any(target_os = "macos", windows))]
async fn set_reply_keys(app: &AppHandle, args: &Value) -> Result<Value, String> {
    use crate::remote_voice::reply_keys_windows as keys;
    let context = args["context"].as_str().ok_or("缺少朗读会话")?.to_owned();
    let owner = args["owner"].as_str().ok_or("缺少朗读标识")?.to_owned();
    let eligible = args["eligible"].as_bool().ok_or("缺少朗读状态")?;
    let (done, result) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    super::main_window::run_on_window_thread(app, move || {
        let outcome = (|| {
            if !eligible {
                keys::clear_if(|ctx, key| ctx == context && key == owner);
                return Ok(false);
            }
            let core = handle.state::<Arc<AppCore>>();
            let Some(pet) = handle.get_webview_window("pet") else { return Ok(false) };
            if !reply_key_owner_valid(&core.pet.snapshot(), &context, &owner)
                || !pet_is_active(&pet).unwrap_or(false) || core.remote_voice.dialogue.active() {
                return Ok(false);
            }
            install_reply_key_offers(&handle);
            let app = handle.clone();
            let ctx = context.clone();
            let key = owner.clone();
            keys::arm(false, context, owner, move |robot_stop| {
                // Recheck the pressed reply and keyboard ownership after WebView IPC.
                let pet = pet.clone();
                let app = app.clone();
                let ctx = ctx.clone();
                let key = key.clone();
                tauri::async_runtime::spawn(async move {
                    let handle = app.clone();
                    let _ = super::main_window::run_on_window_thread(&handle, move || {
                        if !keys::can_control_narration(robot_stop)
                            || !keys::matches(&ctx, &key) || !pet_is_active(&pet).unwrap_or(false)
                            || !reply_key_owner_valid(&app.state::<Arc<AppCore>>().pet.snapshot(), &ctx, &key)
                            || verify_pet_sender(&pet, &app.state::<Arc<AppCore>>()).is_err() { return; }
                        let detail = json!({"context":ctx, "owner":key, "narrationOnly":true});
                        let _ = pet.eval(format!("if (window === window.top) window.dispatchEvent(new CustomEvent('aichat:remote-ok', {{detail:{detail},cancelable:true}}))"));
                    });
                });
            });
            Ok(true)
        })();
        let _ = done.send(outcome);
    }).map_err(|error| error.to_string())?;
    let claimed: Result<bool, String> = result.await.map_err(|_| "桌宠窗口已关闭")?;
    Ok(json!({"ok": claimed? || !eligible}))
}

fn route_main_narration_ok(app: &AppHandle, snapshot: &Value) -> bool {
    let Some(token) = snapshot["remoteNarrationToken"].as_str() else {
        return false;
    };
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    if verify_main_sender(&main, &app.state::<Arc<AppCore>>()).is_err() {
        return false;
    }
    let detail = json!({ "token": token });
    main.eval(format!("if (window === window.top) window.dispatchEvent(new CustomEvent('aichat:remote-narration-ok', {{detail:{detail}}}))")).is_ok()
}

// Local AppKit monitor: a non-pet OK is eligible only in our own key window.
// Other apps, keyboards and unpublished/older documents retain native Return.
#[cfg(target_os = "macos")]
pub(super) fn watch_main_narration_ok(window: &WebviewWindow) -> tauri::Result<()> {
    static HOST: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
    extern "C" fn deliver() -> bool {
        HOST.get().is_some_and(|app| {
            let core = app.state::<Arc<AppCore>>();
            !core.remote_voice.dialogue.active()
                && route_main_narration_ok(app, &core.pet.snapshot())
        })
    }
    extern "C" {
        fn keepwork_watch_main_narration_ok(
            window: *mut std::ffi::c_void,
            handler: extern "C" fn() -> bool,
        );
    }
    let _ = HOST.get_or_init(|| window.app_handle().clone());
    unsafe {
        keepwork_watch_main_narration_ok(window.ns_window()?, deliver);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn watch_pet_ok(window: &WebviewWindow) {
    static HOST: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
    extern "C" fn deliver(device_epoch: u64, robot_owned: bool) {
        if crate::remote_voice::dialogue::pet_ok_current(device_epoch) {
            if let Some(app) = HOST.get() {
                if !robot_owned && !crate::remote_voice::teacher_keys::owns_robot_keys()
                    && !crate::remote_voice::teacher_keys::menu_open() {
                    let _ = route_pet_ok(app, false);
                }
            }
        }
    }
    let _ = HOST.get_or_init(|| window.app_handle().clone());
    let pet = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(native) = pet.ns_window() {
            extern "C" {
                fn keepwork_pet_watch_ok(window: *mut std::ffi::c_void, action: extern "C" fn(u64, bool));
            }
            unsafe {
                keepwork_pet_watch_ok(native, deliver);
            }
        }
    });
}

/// Bind the pet editor once, at the start of the utterance.
/// Other applications keep the ordinary current-focus dictation behavior.
#[cfg(not(windows))]
pub(super) fn focus_pet_for_remote_voice(app: &AppHandle) -> RecordingTarget {
    focus_pet_for_remote_voice_on_window_thread(app, true)
}

#[cfg(windows)]
pub(super) fn focus_pet_for_remote_voice(app: &AppHandle) -> RecordingTarget {
    let handle = app.clone();
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let timeout = std::time::Duration::from_secs(1);
    let pressed = std::time::Instant::now();
    super::main_window::run_on_window_thread(app, move || {
        if pressed.elapsed() < timeout {
            let _ = send.send(focus_pet_for_remote_voice_on_window_thread(&handle, true));
        }
    })
    .map_err(|_| "无法打开桌宠输入框。")?;
    receive
        .recv_timeout(timeout)
        .map_err(|_| "无法打开桌宠输入框。")?
}

/// Bind the quiet single-tap toggle to the window and conversation at key-down.
#[cfg(any(target_os = "macos", windows))]
pub(super) fn prepare_pet_single_tap(app: &AppHandle) -> Option<Box<dyn FnOnce() + Send + Sync>> {
    let core = app.state::<Arc<AppCore>>();
    let generation = core.remote_voice.active_generation()?;
    let pressed = std::time::Instant::now();
    if !core.settings().pet_visible || core.pet_visibility.temporarily_hidden() {
        return None;
    }
    let foreground = pet_window::foreground_owner();
    if foreground == 0 { return None; }
    let before = core.pet.snapshot();
    let context = before["context"].clone();
    let expanded = before["expanded"] == true;
    let app = app.clone();
    Some(Box::new(move || {
        let handle = app.clone();
        let _ = super::main_window::run_on_window_thread(&app, move || {
            let core = handle.state::<Arc<AppCore>>();
            let current = core.pet.snapshot();
            if !core.remote_voice.input_allowed(generation, pressed)
                || pet_window::foreground_owner() != foreground
                || current["context"] != context || current["expanded"] != expanded
                || core.remote_voice.dialogue.active() || !current["phoneState"].is_null()
                || !current["remoteDialogue"].is_null() {
                return;
            }
            if !dismiss_focused_pet_chat(&handle) {
                let _ = focus_pet_for_remote_voice_on_window_thread(&handle, false);
            }
        });
    }))
}

/// Present the editor without moving the keyboard or binding a second dictation target.
pub(super) fn reveal_pet_editor_for_main_hold(app: &AppHandle) {
    let core = app.state::<Arc<AppCore>>();
    if !core.settings().pet_visible || core.pet_visibility.temporarily_hidden()
        || !app.get_webview_window("pet").is_some_and(|pet| pet_is_active(&pet).unwrap_or(false))
    {
        return;
    }
    let snap = core.pet.snapshot();
    if snap["expanded"] == true || !snap["exitPrompt"].is_null() || !snap["permission"].is_null()
        || !snap["phoneState"].is_null() || !snap["remoteDialogue"].is_null() {
        return;
    }
    let _ = app.emit("aichat-desktop:pet-state", core.pet.set_expanded(true));
}

pub(super) fn next_recording_press() -> u64 {
    static NEXT_PRESS: AtomicU64 = AtomicU64::new(1);
    NEXT_PRESS.fetch_add(1, Ordering::Relaxed)
}

fn focus_pet_for_remote_voice_on_window_thread(app: &AppHandle, recording: bool) -> RecordingTarget {
    const UNAVAILABLE: &str = "无法聚焦桌宠输入框，请打开桌宠聊天后重新录音。";
    let Some(pet) = app.get_webview_window("pet") else {
        return Ok(None);
    };
    if !pet_is_active(&pet).map_err(|_| UNAVAILABLE)? {
        return Ok(None);
    }

    let core = app.state::<Arc<AppCore>>();
    if recording && super::main_window::main_window_voice_foreground(app) && core.pet.snapshot()["iframePetInput"] != true {
        super::main_window::sync_main_window_voice_state(app, &core);
        return Err("主窗口已显示，请重新按住语音键使用对话输入框。".into());
    }
    let pet_url = super::sender::loaded_page_url(&pet)
        .ok()
        .flatten()
        .ok_or(UNAVAILABLE)?;
    let local_pet_page = pet_url.path() == "/pet.html"
        && match (pet_url.scheme(), pet_url.host_str()) {
            ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost")) => true,
            ("http", Some("127.0.0.1")) => cfg!(debug_assertions) && pet_url.port() == Some(1430),
            _ => false,
        };
    let preview_url = json!(pet_url.as_str());
    if !local_pet_page {
        return Err(UNAVAILABLE.into());
    }
    crate::security::assert_sender(
        pet.label(),
        "pet",
        true,
        pet_url.as_str(),
        core.current_dev_url().as_deref(),
    )
    .map_err(|_| UNAVAILABLE)?;
    let snap = core.pet.snapshot();
    if !snap["exitPrompt"].is_null()
        || !snap["permission"].is_null()
        || snap["richDraft"] == true
        || snap["dictating"] == true
    {
        return Err("桌宠输入框当前不可编辑，请先完成当前操作再录音。".into());
    }
    #[cfg(any(target_os = "macos", windows))]
    crate::remote_voice::teacher_keys::activate();
    let context = snap["context"].clone();
    let expanded = if snap["expanded"] == true {
        snap
    } else {
        // Opening the panel does not depend on the WebView's keyboard-focus acknowledgement.
        let expanded = core.pet.set_expanded(true);
        let _ = app.emit("aichat-desktop:pet-state", &expanded);
        expanded
    };
    #[cfg(windows)]
    let background = recording && super::main_window::main_window_voice_foreground(app);
    #[cfg(not(windows))]
    let background = false;
    #[cfg(windows)]
    let pet_hwnd = pet.hwnd().map_err(|_| UNAVAILABLE)?.0 as usize;
    #[cfg(windows)]
    if !background {
        super::pet_focus_windows::remember_foreground(pet_hwnd as _);
        if !super::main_window::activate_remote_window(pet_hwnd as _) {
            return Err(UNAVAILABLE.into());
        }
        app.get_webview("pet")
            .ok_or(UNAVAILABLE)?
            .set_focus()
            .map_err(|_| UNAVAILABLE)?;
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let activate_window = core.pet_home_overlay.lock().unwrap().is_none();
        #[cfg(not(target_os = "macos"))]
        let activate_window = true;
        if activate_window {
            pet.set_focus().map_err(|_| UNAVAILABLE)?;
            app.get_webview("pet")
                .ok_or(UNAVAILABLE)?
                .set_focus()
                .map_err(|_| UNAVAILABLE)?;
        }
    }
    if !recording {
        // With no recording ID the renderer only opens and focuses the draft.
        let detail = json!({"snapshot": expanded});
        pet.eval(format!("if (window === window.top && location.href === {preview_url}) window.dispatchEvent(new CustomEvent('aichat:remote-voice-focus', {{detail:{detail},cancelable:true}}))"))
            .map_err(|_| UNAVAILABLE)?;
        return Ok(None);
    }
    let (reply, focused) = tokio::sync::oneshot::channel();
    let reply = std::sync::Mutex::new(Some(reply));
    let press = next_recording_press();
    let remote_ok_draft = cfg!(any(windows, target_os = "macos"));
    #[cfg(any(target_os = "macos", windows))]
    let conversation = core.remote_voice.auto_send_after_hold()
        .then(|| app.try_state::<Arc<super::bumi::Control>>().map(|c| c.inner().clone())).flatten();
    let focus_detail = json!({"press": press, "snapshot": expanded, "background": background, "remoteOkDraft": remote_ok_draft, "autoSendAfterHold": core.remote_voice.auto_send_after_hold()});
    // Bind now so that even the first audio packet reaches this press while the WebView gains focus.
    cancel_pet_speech(app, &core);
    pet.eval_with_callback(
        format!("window === window.top && location.href === {preview_url} && !window.dispatchEvent(new CustomEvent('aichat:remote-voice-focus', {{detail:{focus_detail}, cancelable:true}}))"),
        move |result| {
            if let Some(reply) = reply.lock().unwrap().take() {
                let _ = reply.send(result == "true");
            }
        },
    ).map_err(|_| UNAVAILABLE)?;
    #[cfg(windows)]
    let focused = if background {
        focused
    } else {
        super::pet_focus_windows::confirm_recording_focus(
            pet.clone(), pet_hwnd, &preview_url, press, &context, focused,
        )
    };
    let target = pet.clone();
    let target_url = preview_url.clone();
    Ok(Some(RecordingFeedback {
        focus: Some(focused),
        window_revision: None,
        pet_delivery: Some(Box::new(move |action, text| {
            if !pet_is_active(&target).map_err(|_| UNAVAILABLE)? {
                return Err(UNAVAILABLE.into());
            }
            let detail = json!({"press": press, "context": context, "action": action, "text": text});
            let (ack, result) = tokio::sync::oneshot::channel();
            let ack = std::sync::Mutex::new(Some(ack));
            #[cfg(windows)]
            let arm_ok = remote_ok_draft && action == "insert";
            target.eval_with_callback(format!(
                "window === window.top && location.href === {target_url} && !window.dispatchEvent(new CustomEvent('aichat:remote-voice-edit', {{detail:{detail}, cancelable:true}}))"
            ), move |value| {
                if let Some(ack) = ack.lock().unwrap().take() {
                    let accepted = value == "true";
                    #[cfg(windows)]
                    if accepted && arm_ok {
                        crate::remote_voice::home_windows::set_pet_voice_ok(pet_hwnd as _);
                    }
                    let _ = ack.send(accepted);
                }
            }).map_err(|_| UNAVAILABLE)?;
            Ok(result)
        })),
        notify: Box::new(move |phase| {
            #[cfg(any(target_os = "macos", windows))]
            if let Some(control) = &conversation {
                super::bumi::conversation_motion::recording_phase(control, press, &phase);
            }
            let event = match phase {
                RecordingPhase::AutoSendDraft => "aichat:remote-voice-auto-send",
                RecordingPhase::Preview(text) => {
                    // Only the original local pet page can receive the ephemeral caption.
                    let detail =
                        json!({"press": press, "text": crate::remote_voice::preview_tail(&text)});
                    let _ = pet.eval(format!("if (window === window.top && location.href === {preview_url}) window.dispatchEvent(new CustomEvent('aichat:remote-voice-preview', {{detail:{detail}}}));"));
                    return;
                }
                RecordingPhase::Recording => "aichat:remote-voice-recording",
                RecordingPhase::Transcribing => "aichat:remote-voice-transcribing",
                RecordingPhase::NoAudio => "aichat:remote-voice-no-audio",
                RecordingPhase::End => "aichat:remote-voice-end",
            };
            let _ = pet.eval(format!(
                "window.dispatchEvent(new CustomEvent('{event}', {{detail:{press}}}))"
            ));
        }),
    }))
}

pub fn ensure_pet_window(app: &AppHandle, core: &Arc<AppCore>, show_now: bool) {
    let handle = app.clone();
    let core = Arc::clone(core);
    let _ = super::main_window::run_on_window_thread(app, move || {
        if core.quitting.load(Ordering::Relaxed) {
            return;
        }
        if show_now && !core.settings().pet_visible {
            return;
        }
        if show_now {
            core.pet_visibility.present();
        }
        let presentation = if show_now {
            PetPresentation::Standalone
        } else {
            PetPresentation::Hidden
        };
        ensure_pet_window_on_ui(
            &handle,
            &core,
            presentation,
            #[cfg(all(feature = "dev-bins", windows))]
            None,
        );
    });
}

pub(super) fn pet_available(core: &AppCore) -> bool {
    core.signed_in.load(Ordering::Relaxed) && core.pet.snapshot()["pet"]["artReady"] == true
}

pub(super) fn sync_pet_visibility_from_page(app: &AppHandle, core: &Arc<AppCore>) {
    // WebView2 cannot finish creating a second controller inside a synchronous
    // web-message callback. Dispatch from a worker so Tauri queues the UI work
    // instead of running it inline. Recheck visibility when the task runs.
    #[cfg(windows)]
    if pet_available(core) && app.get_webview_window("pet").is_none() {
        let dispatcher = app.clone();
        let handle = app.clone();
        let core = Arc::clone(core);
        tauri::async_runtime::spawn(async move {
            let _ = dispatcher.run_on_main_thread(move || {
                if !core.quitting.load(Ordering::Relaxed) {
                    sync_pet_visibility(&handle, &core);
                }
            });
        });
        return;
    }
    sync_pet_visibility(app, core);
}

pub(super) fn sync_pet_visibility(app: &AppHandle, core: &Arc<AppCore>) {
    #[cfg(windows)]
    if app.get_webview_window("pet").is_none() {
        if pet_available(core) {
            pet_window::queue_visibility_sync(app);
        }
        return;
    }
    sync_pet_visibility_on_ui(app, core);
}

fn sync_pet_visibility_on_ui(app: &AppHandle, core: &Arc<AppCore>) {
    if core.quitting.load(Ordering::Relaxed) {
        return;
    }
    if !core.settings().pet_visible {
        core.pet_visibility.present();
        if let Some(pet) = app
            .get_webview_window("pet")
            .filter(|pet| pet.is_visible().unwrap_or(false))
        {
            if let Err(error) = dismiss_pet_view(&pet) {
                eprintln!("[desktop] Cannot hide disabled desktop pet: {error}");
            }
        }
        return;
    }
    if !pet_available(core) {
        if let Some(pet) = app.get_webview_window("pet").filter(|w| w.is_visible().unwrap_or(false)) {
            let _ = dismiss_pet_view(&pet);
            if !main_window_voice_visible(app) {
                show_main_window(app, core);
            }
        }
        return;
    }
    if core.pet_visibility.temporarily_hidden() {
        return;
    }
    if !app
        .get_webview_window("pet")
        .is_some_and(|pet| pet.is_visible().unwrap_or(false))
    {
        ensure_pet_window_on_ui(
            app,
            core,
            PetPresentation::NonActivating,
            #[cfg(all(feature = "dev-bins", windows))]
            None,
        );
    }
}

pub(super) enum PetPresentation {
    Hidden,
    Standalone,
    #[cfg_attr(all(feature = "dev-bins", windows), allow(dead_code))]
    NonActivating,
}

pub(super) fn ensure_pet_window_on_ui(
    app: &AppHandle,
    core: &Arc<AppCore>,
    presentation: PetPresentation,
    #[cfg(all(feature = "dev-bins", windows))] smoke_data_directory: Option<std::path::PathBuf>,
) {
    if !matches!(presentation, PetPresentation::Hidden) && !pet_available(core) {
        if !main_window_voice_visible(app) {
            show_main_window(app, core);
        }
        return;
    }
    if let Some(window) = app.get_webview_window("pet").or_else(|| {
        pet_window::create_for_presentation(core, &presentation, || {
            create_pet_window(
                app,
                core,
                #[cfg(all(feature = "dev-bins", windows))]
                smoke_data_directory,
            )
        })
    }) {
        if !matches!(presentation, PetPresentation::Hidden) {
            core.pet_visibility.present();
            #[cfg(target_os = "macos")]
            super::pet_home_overlay::finish(&window, core);
            if let Err(error) =
                present_pet_window(&window, matches!(presentation, PetPresentation::Standalone))
            {
                eprintln!("[desktop] Cannot show desktop pet: {error}");
            } else {
                // Claim the very first control after TV restores the pet,
                // without waiting for the next classroom status refresh.
                #[cfg(any(target_os = "macos", windows))]
                crate::remote_voice::teacher_keys::robot_visible(true);
                let _ = window.eval("window.dispatchEvent(new Event('aichat:pet-shown'))");
            }
            #[cfg(target_os = "macos")]
            watch_pet_ok(&window);
            super::remote_phone_view::sync(app);
            sync_pet_pointer(&window, &core.pet, app);
        }
        broadcast_pet_state(app, core);
    }
}

fn create_pet_window(
    app: &AppHandle,
    core: &Arc<AppCore>,
    #[cfg(all(feature = "dev-bins", windows))] smoke_data_directory: Option<std::path::PathBuf>,
) -> Option<WebviewWindow> {
    // The Windows controller creation pump can deliver another visibility
    // request before "pet" is registered. Never re-enter Wry's context lock.
    #[cfg(windows)]
    let _building = begin_pet_window_build()?;
    let area = initial_pet_work_area(app, &core.pet);
    core.pet.set_work_area(area);

    let builder = WebviewWindowBuilder::new(app, "pet", WebviewUrl::App("pet.html".into()));
    #[cfg(any(target_os = "macos", windows))]
    let builder = builder.on_page_load(|_, payload| {
        if payload.event() == tauri::webview::PageLoadEvent::Started {
            crate::remote_voice::reply_keys_windows::clear_if(|_, _| true);
        }
    });
    #[cfg(all(feature = "dev-bins", windows))]
    let builder = if let Some(directory) = smoke_data_directory {
        let builder = builder.incognito(true).data_directory(directory);
        if std::env::args().any(|arg| arg == "--pet-microphone-permission") {
            builder
        } else {
            builder.initialization_script_for_all_frames(format!(
                "{}\n{}",
                include_str!("voice_arbitration_smoke_pet.js"),
                super::main_window::HOME_TEXT_GUARD
            ))
        }
    } else {
        builder
    };
    if let Ok(builder) = builder
        .title("桌面宠物")
        .initialization_script(super::main_window::HOME_TEXT_GUARD)
        .position(area.x as f64, area.y as f64)
        .inner_size(area.width as f64, area.height as f64)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .accept_first_mouse(true)
        .resizable(false)
        .visible(false)
        .focused(false)
        .build()
    {
        #[cfg(windows)]
        {
            if let Ok(hwnd) = builder.hwnd() {
                super::pet_focus_windows::observe(hwnd.0, app);
            }
        {
            super::startup::install_remote_accelerator_guard(&builder);
            super::microphone_permission_windows::install(&builder);
            if let Ok(hwnd) = builder.hwnd() {
                crate::remote_voice::home_windows::set_pet_window(hwnd.0);
            }
        }
        }
        if pet_canvas::sync_pet_canvas(&builder, area).is_ok() {
            core.pet.note_canvas(area);
        }
        let _ = builder.set_shadow(false);
        let _ = set_pet_pointer_passthrough(&builder, true);
        core.pet.clear_hit_regions();
        core.pet.suspend_pointer_tracking();
        let controller = Arc::clone(&core.pet);
        let audio = Arc::clone(&core.pet_audio);
        let audio_app = app.clone();
        builder.on_window_event(move |event| {
            #[cfg(not(windows))]
            if matches!(event, WindowEvent::Focused(false)) {
                collapse_pet_editor_on_blur(&audio_app);
            }
            if matches!(event, WindowEvent::Focused(false) | WindowEvent::Destroyed) {
                controller.set_pointer_hold(false);
                #[cfg(windows)]
                crate::remote_voice::home_windows::clear_pet_enter_makes();
            }
            if matches!(event, WindowEvent::Destroyed) {
                #[cfg(any(target_os = "macos", windows))]
                crate::remote_voice::reply_keys_windows::clear_if(|_, _| true);
                #[cfg(windows)]
                crate::remote_voice::home_windows::set_pet_window(std::ptr::null_mut());
                #[cfg(any(target_os = "macos", windows))]
                crate::remote_voice::teacher_keys::robot_visible(false);
                super::bumi::robot_camera::stop_pet(&audio_app);
                if let Some(identity) = audio.stop(None) {
                    notify_pet_audio_stopped(&audio_app, identity, "宠物窗口已关闭", false);
                }
            }
        });
        let menu_core = Arc::clone(core);
        builder.on_menu_event(move |window, event| {
            if let Some(action) = pet_menu::action(event.id().as_ref()) {
                if let Err(error) = execute_pet_menu_action(window.app_handle(), &menu_core, action)
                {
                    eprintln!("pet menu failed: {error}");
                }
            }
        });
        super::remote_phone_view::sync(app);
        #[cfg(target_os = "macos")]
        watch_pet_ok(&builder);
        start_pet_pointer_tracker(app, &builder, &core.pet);
        return Some(builder);
    }
    None
}

#[cfg(windows)]
fn begin_pet_window_build() -> Option<std::sync::MutexGuard<'static, ()>> {
    static BUILDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    BUILDING.try_lock().ok()
}

#[cfg(all(test, windows))]
#[test]
fn pet_window_build_skips_reentry_and_releases_for_retry() {
    let first = begin_pet_window_build().unwrap();
    assert!(begin_pet_window_build().is_none());
    drop(first);
    assert!(begin_pet_window_build().is_some());
}

#[tauri::command]
pub(super) fn desktop_publish_pet_state(
    app: AppHandle,
    window: WebviewWindow,
    state_mgr: tauri::State<'_, Arc<AppCore>>,
    state: Option<Value>,
    document: Option<String>,
    handoff: Option<bool>,
) -> Result<bool, String> {
    verify_main_sender(&window, &state_mgr)?;
    let incoming = state.unwrap_or_else(|| json!({}));
    if handoff == Some(true)
        && incoming["draft"].as_str().is_none_or(|draft| {
            draft.trim().is_empty() || draft.chars().count() > crate::pet::MAX_PET_INPUT_CHARS
        })
    {
        return Err("消息为空或超过桌宠输入长度限制。".into());
    }
    let dictation_audio = incoming["petDictationAudioVersion"].as_u64() == Some(pet_audio::VERSION);
    let persona_audio = incoming["target"].as_str() == Some("persona")
        && incoming["petVoiceAudioVersion"].as_u64() == Some(pet_audio::VERSION);
    let supports_audio =
        incoming["ready"].as_bool() == Some(true) && (dictation_audio || persona_audio);
    let previous_phone = state_mgr.pet.active_phone_id();
    let previous_teacher = state_mgr.pet.snapshot();
    let previous_pet_input = previous_teacher["iframePetInput"] == true;
    #[cfg(any(target_os = "macos", windows))]
    let editing = incoming["classroomEditing"] == true;
    let snapshot = state_mgr.pet.update_raw_state(incoming);
    if snapshot["pet"]["artReady"] != previous_teacher["pet"]["artReady"] {
        sync_pet_visibility_from_page(&app, &state_mgr);
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        use crate::remote_voice::teacher_keys as keys;
        super::bumi::conversation_motion::observe(&app, &snapshot);
        if previous_teacher["context"] != snapshot["context"]
            || previous_teacher["classroomTeaching"] == true && snapshot["classroomTeaching"] != true {
            keys::dismiss();
        }
        keys::main_edit(editing);
        // Only a fresh human action in the foreground can reclaim keys after TV.
        // Reply updates, timers and re-publishing the same state do not count.
        let requested = snapshot["classroomTeaching"] == true
            && snapshot["classroomInteractionRequested"].as_u64().unwrap_or_default()
                > previous_teacher["classroomInteractionRequested"].as_u64().unwrap_or_default()
            && super::main_window::main_window_is_foreground(&window);
        if requested || (previous_teacher["phoneState"].is_null() && !snapshot["phoneState"].is_null()) {
            keys::activate();
        }
        sync_reply_keys(&app, &snapshot);
    }
    if previous_pet_input != (snapshot["iframePetInput"] == true) {
        super::main_window::sync_main_window_voice_state(&app, &state_mgr);
    }
    if previous_phone != state_mgr.pet.active_phone_id() {
        super::remote_phone_view::sync(&app);
    }
    let context = snapshot["context"].as_str().unwrap_or("").to_string();
    if let Some(identity) =
        state_mgr
            .pet_audio
            .set_page(&context, supports_audio, document.as_deref())
    {
        notify_pet_audio_stopped(&app, identity, "录音上下文已改变", false);
    }
    if handoff == Some(true) {
        if !state_mgr.settings().pet_visible {
            return Err("请先启用桌面宠物，然后重新发送。".into());
        }
        let pet = app
            .get_webview_window("pet")
            .ok_or("桌面宠物尚未就绪，请重试。")?;
        if !pet_available(&state_mgr) || snapshot["ready"] != true
            || snapshot["busy"] == true
            || snapshot["richDraft"] == true
            || snapshot["dictating"] == true
            || snapshot["draft"]
                .as_str()
                .is_none_or(|draft| draft.trim().is_empty())
        {
            return Err("桌面宠物当前无法接收这条消息。".into());
        }
        ensure_pet_window_on_ui(
            &app,
            &state_mgr,
            PetPresentation::Standalone,
            #[cfg(all(feature = "dev-bins", windows))]
            None,
        );
        pet.eval(format!("window.dispatchEvent(new CustomEvent('aichat:iframe-pet-send', {{detail:{snapshot}}}));"))
            .map_err(|error| error.to_string())?;
    } else {
        broadcast_pet_state(&app, &state_mgr);
    }
    Ok(true)
}

#[tauri::command]
pub(super) async fn desktop_remote_voice_handoff(
    app: AppHandle, window: WebviewWindow, state: tauri::State<'_, Arc<AppCore>>,
    context: String, text: String,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    let snapshot = state.pet.snapshot();
    let pet = app.get_webview_window("pet").ok_or("桌宠当前不可用。")?;
    if !super::main_window::main_window_is_foreground(&window)
        || !state.settings().pet_visible || state.pet_visibility.temporarily_hidden()
        || !pet_is_active(&pet).unwrap_or(false) || text.trim().is_empty()
        || snapshot["context"] != context || snapshot["draft"] != text
        || snapshot["petReplyPresentationVersion"] != 1 || snapshot["ready"] != true
        || snapshot["busy"] == true || snapshot["richDraft"] == true || snapshot["dictating"] == true
    {
        return Err("桌宠或草稿状态已改变，请检查草稿。".into());
    }
    let (ack, result) = tokio::sync::oneshot::channel();
    let ack = std::sync::Mutex::new(Some(ack));
    pet.eval_with_callback(format!("!window.dispatchEvent(new CustomEvent('aichat:remote-voice-main-send', {{detail:{snapshot},cancelable:true}}))"), move |value| {
        if let Some(ack) = ack.lock().unwrap().take() { let _ = ack.send(value == "true"); }
    }).map_err(|error| error.to_string())?;
    match tokio::time::timeout(std::time::Duration::from_secs(2), result).await {
        Ok(Ok(true)) => Ok(true),
        Ok(Ok(false)) => Err("桌宠正在处理其他操作，请检查草稿。".into()),
        _ => Err("未收到桌宠确认，请检查会话。".into()),
    }
}

#[tauri::command]
pub(super) fn desktop_pet_result(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    result: Value,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    if result["ok"].as_bool() == Some(false) {
        if let Some(id) = result["requestId"]
            .as_str()
            .and_then(|request| state.pet_audio.capture_for_request(request))
        {
            stop_pet_audio(&app, &state, Some(&id), "语音输入未能启动", false);
        }
    }
    state.pet.resolve_command(&result);
    if result.get("type").and_then(|v| v.as_str()) == Some("exit-info") {
        state.pet.resolve_exit_info(&result);
        broadcast_pet_state(&app, &state);
    }
    Ok(true)
}

/// Browser-owned capture needs a visible permission UI on Windows as well as
/// macOS. Negotiated pet capture owns its microphone in the visible pet and
/// leaves the main page's presentation unchanged.
async fn prepare_legacy_media_owner<F: std::future::Future<Output = Result<(), String>>>(
    snapshot: &Value,
    name: &str,
    pet_capture: bool,
    window: Option<tokio::sync::watch::Receiver<crate::remote_voice::MainWindowVoiceState>>,
    prepare: impl FnOnce() -> F,
) -> Result<Option<RecordingWindow>, String> {
    if !pet_capture && pet::starts_media_capture(snapshot, name) {
        // Older pages capture in main. Once it is visible, its composer owns
        // microphone input instead of starting a second pet capture.
        if window
            .as_ref()
            .is_some_and(|window| window.borrow().visible)
        {
            return Err("主窗口已显示，请使用对话输入框的语音输入".into());
        }
        prepare().await?;
        // This legacy page captures in main, so the preparation itself reveals
        // main. A later hide must invalidate the page's pending getUserMedia.
        let Some(window) = window else {
            return Ok(None);
        };
        let owner = RecordingWindow::from_receiver(window);
        if !owner.visible() {
            return Err("录音页面已隐藏，请重新使用桌宠语音输入。".into());
        }
        return Ok(Some(owner));
    }
    Ok(None)
}

async fn wait_for_pet_command(
    pet: &PetController,
    request_id: &str,
    receiver: tokio::sync::oneshot::Receiver<Result<Value, String>>,
    mut window: Option<RecordingWindow>,
) -> Result<Value, String> {
    if !window.as_ref().is_none_or(RecordingWindow::current) {
        let error = "录音页面已隐藏，请重新使用桌宠语音输入。".to_string();
        pet.resolve_command(&json!({"requestId": request_id, "ok": false, "error": error}));
        return Err(error);
    }
    let result = tokio::select! {
        biased;
        _ = recording_window_changed(&mut window) => {
            let error = "录音页面已隐藏，请重新使用桌宠语音输入。".to_string();
            pet.resolve_command(&json!({"requestId": request_id, "ok": false, "error": error}));
            Err(error)
        }
        result = pet.wait_for_command(request_id, receiver, Duration::from_secs(15)) => result,
    };
    if !window.as_ref().is_none_or(RecordingWindow::current) {
        let error = "录音页面已隐藏，请重新使用桌宠语音输入。".to_string();
        pet.resolve_command(&json!({"requestId": request_id, "ok": false, "error": error}));
        return Err(error);
    }
    result
}

async fn request_pet_command(
    app: &AppHandle,
    core: &AppCore,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let (mut command, receiver) = core.pet.begin_command(name, args)?;
    if matches!(
        name,
        "stop" | "dictation" | "call" | "record-start" | "voice-start" | "toggle-target"
    ) {
        cancel_pet_speech(app, core);
    }
    let request_id = command["requestId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let snapshot = core.pet.snapshot();
    let context = snapshot["context"].as_str().unwrap_or("");
    if name == "dictation" && snapshot["dictating"].as_bool() == Some(true) {
        if let Some(identity) = core.pet_audio.stop_in_context(context) {
            // The stopped notification already ends recognition. Forwarding the
            // original toggle afterwards could start another recording.
            notify_pet_audio_stopped(app, identity, "语音输入已停止", false);
            let stopped = json!({ "stopped": true });
            core.pet
                .resolve_command(&json!({"requestId":request_id,"ok":true,"data":stopped}));
            return Ok(stopped);
        }
    }
    // An explicit hangup must never prepare a microphone, even if the call
    // ended between the renderer snapshot and command dispatch.
    let media_action = if name == "call" && args["stopOnly"] == true {
        "voice-stop"
    } else {
        name
    };
    let pet_capture =
        pet::uses_pet_audio(&snapshot, media_action) && core.pet_audio.supported(context);
    let capture_id = if pet_capture {
        let (id, replaced) = match core.pet_audio.issue(context, &request_id) {
            Ok(capture) => capture,
            Err(error) => {
                core.pet
                    .resolve_command(&json!({"requestId":request_id,"ok":false,"error":error}));
                return Err(error);
            }
        };
        if let Some(identity) = replaced {
            notify_pet_audio_stopped(app, identity, "新的语音输入已开始", false);
        }
        command["petAudio"] = json!({ "version": pet_audio::VERSION, "id": id });
        watch_pet_audio(app.clone(), Arc::clone(&core.pet_audio), id.clone());
        Some(id)
    } else {
        None
    };
    // Browser-owned capture needs the retained document visible for its permission UI.
    let mut prepare_window = core.remote_voice.subscribe_main_window();
    let cancel_prepare = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::clone(&cancel_prepare);
    let prepared = prepare_legacy_media_owner(
        &snapshot,
        media_action,
        pet_capture,
        Some(prepare_window.clone()),
        || async {
            let handle = app.clone();
            let (done, mut visible) = tokio::sync::oneshot::channel();
            super::main_window::run_on_window_thread(app, move || {
                let core = handle.state::<Arc<AppCore>>();
                if cancelled.load(Ordering::Relaxed) {
                    let _ = done.send(false);
                    return;
                }
                if main_window_voice_visible(&handle) {
                    super::main_window::sync_main_window_voice_state(&handle, &core);
                    let _ = done.send(true);
                    return;
                }
                show_main_window(&handle, &core);
                let presented = main_window_voice_visible(&handle);
                let _ = done.send(presented);
            })
            .map_err(|e| e.to_string())?;
            let presented = tokio::select! {
                biased;
                presented = &mut visible => presented.unwrap_or(false),
                changed = prepare_window.changed() => {
                    if changed.is_err() || !prepare_window.borrow_and_update().visible {
                        return Err("录音页面已隐藏，请重新使用桌宠语音输入。".into());
                    }
                    // show_main_window publishes this state synchronously. Keep
                    // waiting for its native presentation acknowledgement.
                    visible.await.unwrap_or(false)
                }
            };
            if presented {
                Ok(())
            } else {
                Err("无法显示录音页面，请打开 AIChat 主窗口后重试。".into())
            }
        },
    )
    .await;
    let prepared = match prepared {
        Ok(window) => window,
        Err(error) => {
            // A queued native presentation must not outlive this cancelled command.
            cancel_prepare.store(true, Ordering::Relaxed);
            core.pet
                .resolve_command(&json!({ "requestId": request_id, "ok": false, "error": error }));
            return Err(error);
        }
    };
    if let Some(id) = capture_id.as_deref() {
        let delivered = core
            .pet_audio
            .document(id)
            .ok_or_else(|| "录音页面身份不可用".to_string())
            .and_then(|document| send_pet_audio_to_main(app, &document, "pet-command", &command));
        if let Err(error) = delivered {
            stop_pet_audio(app, core, Some(id), "语音输入页面不可用", true);
            core.pet
                .resolve_command(&json!({"requestId":request_id,"ok":false,"error":error}));
            return Err(error);
        }
    } else if name == "send" && snapshot["petStreamingSpeechVersion"] == 1 {
        // Serialize send delivery with native presentation. If a Dock/Home/hide
        // intervened before dispatch, never start speech in a hidden pet.
        let handle = app.clone();
        let command = command.clone();
        let dispatch = app.run_on_main_thread(move || {
            let core = handle.state::<Arc<AppCore>>();
            let id = command["requestId"].as_str().unwrap_or_default();
            let visible = handle
                .get_webview_window("pet")
                .is_some_and(|w| w.is_visible().unwrap_or(false));
            if !visible || !core.pet.owns_speech_request(id) {
                core.pet.resolve_command(
                    &json!({"requestId": id, "ok": false, "error": "桌宠状态已改变，草稿已保留。"}),
                );
                return;
            }
            core.pet.set_expanded(false);
            broadcast_pet_state(&handle, &core);
            broadcast_to_main(&handle, "pet-command", &command);
        });
        if let Err(error) = dispatch {
            core.pet.resolve_command(
                &json!({"requestId": request_id, "ok": false, "error": error.to_string()}),
            );
        }
    } else {
        if name == "send" {
            core.pet.set_expanded(false);
            broadcast_pet_state(app, core);
        }
        broadcast_to_main(app, "pet-command", &command);
    }
    let result = wait_for_pet_command(&core.pet, &request_id, receiver, prepared).await;
    if result.is_err() {
        if let Some(id) = capture_id.as_deref() {
            stop_pet_audio(app, core, Some(id), "语音输入未能启动", false);
        }
    }
    if name == "send" {
        // If acceptance was lost, the page might already be playing speech.
        // Stop only that send's audio, leaving the chat mutation alone.
        if result
            .as_ref()
            .ok()
            .and_then(|ack| ack["requestId"].as_str())
            != Some(request_id.as_str())
        {
            if let Some(cancel) = core.pet.take_speech_cancellation(Some(&request_id)) {
                broadcast_to_main(app, "pet-command", &cancel);
            }
        }
        return result.map(|ack| {
            let mut snapshot = core.pet.snapshot();
            if ack["requestId"].as_str() == Some(request_id.as_str())
                && snapshot["context"] == command["context"]
            {
                snapshot["sentRequestId"] = json!(request_id);
            }
            snapshot
        });
    }
    result
}

fn cancel_pet_speech(app: &AppHandle, core: &AppCore) {
    if let Some(command) = core.pet.take_speech_cancellation(None) {
        broadcast_to_main(app, "pet-command", &command);
    }
}

pub(super) fn dismiss_pet_view(window: &WebviewWindow) -> tauri::Result<()> {
    let held_focus = window.is_focused().unwrap_or(false);
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        crate::remote_voice::reply_keys_windows::clear_if(|_, _| true);
        crate::remote_voice::home_windows::set_pet_voice_ok(std::ptr::null_mut());
        ShowWindow(window.hwnd()?.0, SW_HIDE);
    }
    #[cfg(not(windows))]
    window.hide()?;
    #[cfg(target_os = "macos")]
    crate::remote_voice::reply_keys_windows::clear_if(|_, _| true);
    #[cfg(any(target_os = "macos", windows))]
    crate::remote_voice::teacher_keys::robot_visible(false);
    #[cfg(target_os = "macos")]
    watch_pet_ok(window);
    let app = window.app_handle();
    super::bumi::robot_camera::stop_pet(app);
    // Windows may report stale pet focus after ShowWindow. Only a visible main
    // window can consume the corresponding asynchronous Focused handoff.
    app.state::<Arc<AppCore>>().pet_hide_handoff.store(
        held_focus && main_window_voice_visible(&app),
        Ordering::Relaxed,
    );
    #[cfg(target_os = "macos")]
    super::pet_home_overlay::finish(window, &app.state::<Arc<AppCore>>());
    super::remote_phone_view::sync(app);
    cancel_pet_speech(app, &app.state::<Arc<AppCore>>());
    let _ = window.eval("window.dispatchEvent(new Event('aichat:pet-hidden'))");
    Ok(())
}

pub(super) fn hide_pet_window(app: &AppHandle, core: &AppCore) {
    core.pet_visibility.present();
    core.update_settings(|settings| settings.pet_visible = false);
    if let Some(window) = app.get_webview_window("pet") {
        let _ = dismiss_pet_view(&window);
    }
    finish_pet_hide(app, core);
}

/// Runs on the UI thread, serialized with Home and native window presentation.
pub(super) fn temporarily_hide_pet(
    app: &AppHandle,
    core: &AppCore,
    context: &Value,
    expected_expanded: bool,
) -> Result<(), String> {
    let window = app.get_webview_window("pet").ok_or("桌宠窗口不可用")?;
    let pet = core.pet.snapshot();
    if !pet_is_active(&window).map_err(|e| e.to_string())?
        || !pet_back_context_matches(&pet, context)
        || pet["expanded"] != expected_expanded
    {
        return Err("桌宠状态已改变。".into());
    }
    core.pet_visibility.hide_temporarily();
    if let Err(error) = dismiss_pet_view(&window) {
        core.pet_visibility.present();
        return Err(error.to_string());
    }
    finish_pet_hide(app, core);
    Ok(())
}

pub(super) fn stop_legacy_media_on_main_hidden(app: &AppHandle, core: &AppCore) {
    broadcast_to_main(
        app,
        "pet-command",
        &json!({
            "version": 1, "requestId": uuid::Uuid::new_v4().to_string(),
            "context": core.pet.snapshot()["context"], "action": "hide"
        }),
    );
}

pub(super) fn finish_pet_hide(app: &AppHandle, core: &AppCore) {
    #[cfg(any(target_os = "macos", windows))]
    {
        crate::remote_voice::teacher_keys::robot_visible(false);
        crate::remote_voice::teacher_keys::dismiss();
    }
    stop_pet_audio(app, core, None, "宠物已隐藏", false);
    core.pet.cancel_exit_prompt();
    stop_legacy_media_on_main_hidden(app, core);
    broadcast_pet_state(app, core);
}

fn request_pet_exit(app: &AppHandle, core: &Arc<AppCore>) -> Value {
    let shared = core.mcp_supervisor.snapshot().owner != "desktop";
    let (id, snapshot) = core.pet.begin_exit_prompt(shared);
    broadcast_pet_state(app, core);
    let core = Arc::clone(core);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let context = core.pet.snapshot()["context"].clone();
        let result =
            request_pet_command(&app, &core, "exit-info", &json!({ "context": context })).await;
        if core.pet.snapshot()["exitPrompt"]["id"].as_str() != Some(id.as_str()) {
            return;
        }
        match result {
            Ok(info) => {
                core.pet.resolve_exit_info(&info);
            }
            Err(_) => {
                core.pet.mark_exit_info_unavailable();
            }
        }
        broadcast_pet_state(&app, &core);
    });
    snapshot
}

fn execute_pet_menu_action(
    app: &AppHandle,
    core: &Arc<AppCore>,
    action: pet_menu::Action,
) -> Result<(), String> {
    match action {
        pet_menu::Action::Scale(scale) => {
            core.pet.set_scale(scale);
            broadcast_pet_state(app, core);
        }
        pet_menu::Action::Appearance(appearance) => {
            set_pet_appearance(app, appearance);
        }
        pet_menu::Action::ChooseAppearance => open_in_system_browser(pet_menu::APPEARANCE_URL)?,
        pet_menu::Action::Open => show_main_window(app, core),
        pet_menu::Action::Hide => hide_pet_window(app, core),
        pet_menu::Action::RequestExit => {
            request_pet_exit(app, core);
        }
    }
    Ok(())
}

#[tauri::command]
pub(super) async fn desktop_pet_action(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    name: String,
    args: Value,
) -> Result<Value, String> {
    #[cfg(windows)]
    if name == "reply-narration-enter" {
        if window.label() == "main" {
            verify_main_sender(&window, &state)?;
        } else {
            verify_pet_sender(&window, &state)?;
        }
        let ordinary_key = crate::remote_voice::home_windows::narration_enter_allowed(args["eventMs"].as_u64()).await;
        let hwnd = window.hwnd().map_err(|error| error.to_string())?.0;
        let foreground = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let allowed = ordinary_key && hwnd == foreground && !state.remote_voice.dialogue.active()
            && crate::remote_voice::reply_keys_windows::dispatch(
                args["context"].as_str().unwrap_or(""), args["owner"].as_str().unwrap_or(""));
        return Ok(json!({"ok":allowed}));
    }
    verify_pet_sender(&window, &state)?;
    match name.as_str() {
        "state" => Ok(state.pet.snapshot()),
        "release-reply-focus" => {
            pet_window::request_release(window, args["context"].clone(), true).await?;
            Ok(state.pet.snapshot())
        }
        "open-bumi" => {
            super::host_menu::execute_host_command(&app,&state,"bumi-control",false).await?;
            Ok(state.pet.snapshot())
        }
        #[cfg(any(target_os = "macos", windows))]
        "teacher-stop" => {
            if !crate::remote_voice::teacher_keys::request_stop() {
                return Err("小布米未连接，请现场核对。".into());
            }
            crate::remote_voice::buttons::directions::clear_teacher_controls();
            Ok(state.pet.snapshot())
        }
        #[cfg(any(target_os = "macos", windows))]
        "teacher-interaction" => {
            use crate::remote_voice::teacher_keys as keys;
            if !pet_back_context_matches(&state.pet.snapshot(), &args["context"]) || !pet_is_active(&window).unwrap_or(false) {
                return Err("桌宠状态已改变。".into());
            }
            if let Some(editing)=args["editing"].as_bool(){keys::pet_edit(editing);}
            match args["active"].as_bool(){
                Some(true)=>keys::activate(),
                Some(false)=>keys::dismiss(),
                None=>{}
            }
            broadcast_pet_state(&app, &state);
            Ok(state.pet.snapshot())
        }
        #[cfg(any(target_os = "macos", windows))]
        "reply-narration-keys" => set_reply_keys(&app, &args).await,
        #[cfg(windows)]
        "tv-held" => {
            let held = args["eventMs"].as_u64().is_some_and(crate::remote_voice::home_windows::pet_tv_held);
            Ok(json!({ "held": held }))
        }
        #[cfg(windows)]
        "keyboard-enter" => {
            let allow = match args["eventMs"].as_u64() {
                Some(ms) => crate::remote_voice::home_windows::keyboard_enter_allowed(ms).await,
                None => false,
            };
            Ok(json!({ "allowed": allow }))
        }
        "remote-voice-ok" => {
            #[cfg(windows)]
            {
                let snapshot = state.pet.snapshot();
                let mut pet = std::ptr::null_mut();
                if args["eligible"] == true
                    && pet_back_context_matches(&snapshot, &args["context"])
                    && snapshot["expanded"] == true
                    && pet_is_active(&window).unwrap_or(false)
                {
                    pet = window.hwnd().map_err(|err| err.to_string())?.0;
                }
                crate::remote_voice::home_windows::set_pet_voice_ok(pet);
            }
            Ok(json!({ "ok": true }))
        }
        "toggle-reply-narration" => {
            let snapshot = state.pet.snapshot();
            let token_matches = args["token"].as_str().is_some_and(|token| {
                token.starts_with("reply:") && snapshot["remoteNarrationToken"] == token
            });
            let delivered = token_matches
                && pet_back_context_matches(&snapshot, &args["context"])
                && pet_is_active(&window).unwrap_or(false)
                && route_main_narration_ok(&app, &snapshot);
            Ok(json!({ "ok": delivered }))
        }
        "bumi-route" => {
            let snapshot = state.pet.snapshot();
            if !pet_back_context_matches(&snapshot, &args["context"]) || !pet_is_active(&window).unwrap_or(false) {
                return Err("桌宠对话已切换，请重新发送。".into());
            }
            let forward_step = args["forwardStep"] == true;
            let stop = args["stop"] == true;
            super::bumi::pet_route(&app, args["target"].as_str(), forward_step, args["forwardSteps"].as_u64(), stop, args["context"].as_str()).await?;
            #[cfg(any(target_os = "macos", windows))]
            if forward_step && !stop {
                return Ok(json!({ "ok": true, "stepMessage": super::bumi::remote_feedback::STEP_SENT }));
            }
            Ok(json!({ "ok": true }))
        }
        "hangup" => {
            let snapshot = state.pet.snapshot();
            let id = args["dialogueId"].as_str().ok_or("缺少通话标识。")?;
            if args["context"] == snapshot["context"]
                && snapshot["remoteDialogue"]["id"] == id
                && state.remote_voice.dialogue.exit_matching(Some(id), "pet")
            {
                super::remote_phone_view::sync(&app);
            }
            Ok(state.pet.snapshot())
        }
        "remote-voice-readiness" => Ok(json!({"readiness": state.remote_voice.pet_readiness()})),
        "menu" => {
            let menu = pet_menu::build(&app, &state.pet.preferences(), &state.pet.snapshot())
                .map_err(|error| error.to_string())?;
            let result = state.pet_menu.popup(&window, menu);
            let target = window.clone();
            let handle = app.clone();
            let controller = Arc::clone(&state.pet);
            // The popup may have run a nested native event loop. Restore from
            // the real cursor rather than making the entire canvas clickable.
            let _ = app.run_on_main_thread(move || sync_pet_pointer(&target, &controller, &handle));
            result?;
            Ok(state.pet.snapshot())
        }
        "expand" => {
            let expanded = args
                .get("expanded")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if let Some(context) = args.get("context") {
                if !pet_back_context_matches(&state.pet.snapshot(), context) {
                    return Err("桌宠状态已改变。".into());
                }
            }
            #[cfg(any(target_os = "macos", windows))]
            if expanded {crate::remote_voice::teacher_keys::activate();}
            let snap = state.pet.set_expanded(expanded);
            #[cfg(windows)]
            if !expanded && args.get("context").is_some() {
                crate::remote_voice::trace_home("tv-collapse", format_args!("expanded={}", snap["expanded"]));
            }
            broadcast_pet_state(&app, &state);
            if !expanded && args.get("context").is_some() {
                pet_window::request_release(window, args["context"].clone(), false).await?;
                return Ok(state.pet.snapshot());
            }
            Ok(snap)
        }
        "hide-temporarily" => {
            // Remote Back omits this field and may hide only a collapsed pet.
            let expected_expanded = match args.get("expanded") {
                None => false,
                Some(value) => value.as_bool().ok_or("桌宠面板状态无效。")?,
            };
            let handle = app.clone();
            let (done, result) = tokio::sync::oneshot::channel();
            super::main_window::run_on_window_thread(&app, move || {
                let core = handle.state::<Arc<AppCore>>();
                let _ = done.send(temporarily_hide_pet(
                    &handle,
                    &core,
                    &args["context"],
                    expected_expanded,
                ));
            })
            .map_err(|e| e.to_string())?;
            result.await.map_err(|e| e.to_string())??;
            Ok(state.pet.snapshot())
        }
        "open" => {
            show_main_window(&app, &state);
            Ok(state.pet.snapshot())
        }
        "hit-test" => {
            // Legacy bundled renderers may still send this hint. Native cursor
            // geometry remains authoritative; never enable the entire canvas.
            Ok(json!({ "ok": true }))
        }
        "hit-regions" => {
            if let Some(epoch) = args["epoch"].as_u64() {
                state.pet.update_hit_regions(&args["regions"], epoch);
            }
            Ok(json!({ "ok": true }))
        }
        "pointer-hold" => {
            state.pet.set_pointer_hold(
                args["active"].as_bool() == Some(true)
                    && cfg!(any(target_os = "macos", target_os = "windows"))
                    && primary_button_down(),
            );
            Ok(json!({ "ok": true }))
        }
        "drag-start" => {
            if let Some((x, y)) = logical_cursor(&app) {
                state
                    .pet
                    .begin_global_drag_with_id(x, y, args["dragId"].as_u64());
            } else {
                let x = args.get("screenX").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let y = args.get("screenY").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                state.pet.start_drag(x, y);
                state.pet.set_drag_id(args["dragId"].as_u64());
            }
            Ok(drag_snapshot(&state.pet))
        }
        "drag" => {
            if !state.pet.owns_drag(args["dragId"].as_u64()) {
                return Ok(drag_snapshot(&state.pet));
            }
            let was_dragging = state.pet.is_dragging();
            let snap = apply_pet_drag(&app, &state.pet, &args, false);
            if was_dragging && !state.pet.is_dragging() {
                broadcast_pet_state(&app, &state);
            }
            Ok(snap)
        }
        "drag-end" => {
            if !state.pet.owns_drag(args["dragId"].as_u64()) {
                return Ok(drag_snapshot(&state.pet));
            }
            let snap = apply_pet_drag(&app, &state.pet, &args, true);
            broadcast_pet_state(&app, &state);
            Ok(snap)
        }
        "exit-request" => Ok(request_pet_exit(&app, state.inner())),
        "exit-cancel" => {
            let snap = state.pet.cancel_exit_prompt();
            broadcast_pet_state(&app, &state);
            Ok(snap)
        }
        "exit-confirm" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
            state.pet.verify_exit_confirm(id)?;
            stop_pet_audio(&app, &state, None, "应用正在退出", false);
            state.quitting.store(true, Ordering::Relaxed);
            state.terminals.close_all();
            state.mcp_supervisor.stop();
            state.local_model_supervisor.stop();
            app.exit(0);
            Ok(json!({ "ok": true }))
        }
        "permission-choice" => {
            stop_pet_audio(&app, &state, None, "宠物窗口已隐藏", false);
            let _ = dismiss_pet_view(&window);
            let snap = state.pet.set_permission_prompt(None);
            broadcast_pet_state(&app, &state);
            Ok(snap)
        }
        "input" | "send" | "stop" | "dictation" | "call" | "mute" | "voice-start"
        | "voice-stop" | "record-start" | "record-stop" | "toggle-target" | "pause-speech"
        | "resume-speech" | "cancel-speech" => {
            if let Some(text) = args.get("text").and_then(|v| v.as_str()) {
                if text.chars().count() > crate::pet::MAX_PET_INPUT_CHARS {
                    return Err("输入内容过长，请在桌面主窗口中编辑".to_string());
                }
            }
            if name == "send" && args["iframeHandoff"] == true {
                let snapshot = state.pet.snapshot();
                if !pet_back_context_matches(&snapshot, &args["context"])
                    || args["text"] != snapshot["draft"]
                    || snapshot["ready"] != true
                    || snapshot["busy"] == true
                    || snapshot["richDraft"] == true
                    || snapshot["dictating"] == true
                {
                    return Err("桌宠对话已切换，请重新发送。".into());
                }
                let handle = app.clone();
                let (done, result) = tokio::sync::oneshot::channel();
                super::main_window::run_on_window_thread(&app, move || {
                    let transition = || -> Result<(), String> {
                        let main = handle
                            .get_webview_window("main")
                            .ok_or("AIChat 主窗口已关闭。")?;
                        let pet = handle
                            .get_webview_window("pet")
                            .ok_or("桌面宠物尚未就绪。")?;
                        if !pet.is_visible().map_err(|error| error.to_string())? {
                            return Err("桌面宠物尚未显示，草稿已保留。".into());
                        }
                        main.hide().map_err(|error| error.to_string())?;
                        let core = handle.state::<Arc<AppCore>>();
                        super::main_window::hide_main_window(&handle, &core);
                        Ok(())
                    };
                    let _ = done.send(transition());
                })
                .map_err(|error| error.to_string())?;
                result.await.map_err(|error| error.to_string())??;
            }
            let result = request_pet_command(&app, &state, &name, &args).await?;
            if name == "send" {
                #[cfg(any(target_os = "macos", windows))]
                super::teacher::accepted(&app, &args, &result);
                Ok(result)
            } else {
                Ok(state.pet.snapshot())
            }
        }
        _ => Ok(state.pet.snapshot()),
    }
}

#[cfg(test)]
#[path = "pet_host_tests.rs"]
mod pet_drag_host_tests;
