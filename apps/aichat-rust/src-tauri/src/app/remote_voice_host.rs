//! Only the local settings window can start/stop native cloud dictation.
use super::events::{device_connection_on_load, request_device_connection, DEVICE_CONNECT_EVENT};
use super::state::AppCore;
use crate::remote_voice::{
    recording_window_changed, recording_window_current, BackRoute, RecordingFocus, RecordingWindow,
    VoiceConfig, VoiceSnapshot,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const PREPARE_COMPOSER: &str = include_str!("remote_voice_composer.js");

enum ComposerOwner {
    #[cfg_attr(windows, allow(dead_code))]
    Document,
    Restored,
    Other,
    // On Windows a focused descendant HWND could belong to either WebView2 controller.
    #[cfg(not(target_os = "macos"))]
    CheckDocument,
    Blocked,
}

#[cfg(target_os = "macos")]
fn composer_owner(view: &tauri::webview::PlatformWebview) -> ComposerOwner {
    extern "C" {
        fn keepwork_voice_prepare_document(owner: *mut std::ffi::c_void) -> i32;
    }
    match unsafe { keepwork_voice_prepare_document(view.inner()) } {
        2 => ComposerOwner::Restored,
        1 => ComposerOwner::Document,
        0 => ComposerOwner::Other,
        _ => ComposerOwner::Blocked,
    }
}

#[cfg(windows)]
fn composer_owner(view: &tauri::webview::PlatformWebview) -> ComposerOwner {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
    use windows::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    let controller = view.controller();
    let mut parent = HWND::default();
    unsafe {
        if controller.ParentWindow(&mut parent).is_err() {
            return ComposerOwner::Blocked;
        }
        let root = GetAncestor(parent.0, GA_ROOT);
        if root.is_null() || GetForegroundWindow() != root {
            return ComposerOwner::Other;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(0, &mut info) == 0 {
            return ComposerOwner::Blocked;
        }
        if info.flags
            & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE)
            != 0
        {
            return ComposerOwner::Other;
        }
        // WebView2 hosts its input HWND in a child thread/process whose per-thread
        // hwndActive need not equal `root`; verify root ancestry of `hwndFocus`.
        let focus_in_root =
            !info.hwndFocus.is_null() && GetAncestor(info.hwndFocus, GA_ROOT) == root;
        if !focus_in_root && info.hwndActive != root {
            return ComposerOwner::Other;
        }
        if info.hwndFocus.is_null() || info.hwndFocus == root || info.hwndFocus == parent.0 {
            // Only empty native chrome: never redirect another child control's focus.
            return if controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
                .is_ok()
            {
                ComposerOwner::Restored
            } else {
                ComposerOwner::Blocked
            };
        }
        ComposerOwner::CheckDocument
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn composer_owner(_view: &tauri::webview::PlatformWebview) -> ComposerOwner {
    ComposerOwner::CheckDocument
}

fn closed_focus_ack() -> tokio::sync::oneshot::Receiver<bool> {
    let (send, receive) = tokio::sync::oneshot::channel();
    drop(send);
    receive
}

/// Preserve another app or native control. Only repair the owner of an already-active main window.
fn prepare_main_composer_current(
    app: &AppHandle,
    bound_to_main: bool,
    mut window: Option<RecordingWindow>,
) -> RecordingFocus {
    if !recording_window_current(&window) {
        return if bound_to_main {
            Ok(Some(closed_focus_ack()))
        } else {
            Ok(None)
        };
    }
    let Some(main) = app.get_webview_window("main") else {
        return if bound_to_main {
            Ok(Some(closed_focus_ack()))
        } else {
            Ok(None)
        };
    };
    if !super::main_window::main_window_is_foreground(&main) {
        return if bound_to_main {
            Ok(Some(closed_focus_ack()))
        } else {
            Ok(None)
        };
    }
    let core = app.state::<Arc<AppCore>>();
    if !main.url().is_ok_and(|url| {
        crate::security::trusted_page(url.as_str(), core.current_dev_url().as_deref())
    }) {
        return Ok(None);
    }
    let bind = include_str!("remote_voice_hold_composer.js");
    let auto_send = bound_to_main && core.remote_voice.auto_send_after_hold();
    let context = core.pet.snapshot()["context"].clone();
    let prepare = format!("(() => {{ const ready = ({PREPARE_COMPOSER}); ({bind})(ready && {auto_send}, {context}); return ready; }})()");
    let (send, receive) = tokio::sync::oneshot::channel();
    let document = main.clone();
    main.with_webview(move |view| {
        if !recording_window_current(&window) {
            let _ = send.send(false);
            return;
        }
        let script = match composer_owner(&view) {
            // The revision-bound capture explicitly requested main-window
            // restoration. Unknown native ownership still fails closed.
            ComposerOwner::Other if bound_to_main => { let _ = send.send(false); return; }
            ComposerOwner::Other => { let _ = send.send(true); return; }
            ComposerOwner::Blocked => { let _ = send.send(false); return; }
            ComposerOwner::Document => prepare.clone(),
            ComposerOwner::Restored => {
                tauri::async_runtime::spawn(async move {
                    // Native first-responder changes reach the WebKit content process asynchronously.
                    // Only recheck ownership; never activate a window or issue a second focus repair.
                    for _ in 0..6 {
                        if send.is_closed() || !recording_window_current(&window) { return; }
                        if !super::main_window::main_window_is_foreground(&document) { let _ = send.send(!bound_to_main); return; }
                        let (reply, state) = tokio::sync::oneshot::channel();
                        let reply = std::sync::Mutex::new(Some(reply));
                        let script = format!("document.hasFocus() ? ({prepare}) : null");
                        if document.eval_with_callback(script, move |result| {
                            if let Some(reply) = reply.lock().unwrap().take() {
                                let _ = reply.send(result);
                            }
                        }).is_err() { break; }
                        let result = tokio::select! {
                            biased;
                            _ = recording_window_changed(&mut window) => return,
                            result = tokio::time::timeout(std::time::Duration::from_millis(150), state) => result,
                        };
                        let Ok(Ok(result)) = result else { break; };
                        match result.as_str() {
                            "true" if recording_window_current(&window) => { let _ = send.send(true); return; }
                            "true" => return,
                            "null" => {
                                tokio::select! {
                                    biased;
                                    _ = recording_window_changed(&mut window) => return,
                                    _ = tokio::time::sleep(std::time::Duration::from_millis(16)) => {},
                                }
                            }
                            _ => break,
                        }
                    }
                    let _ = send.send(false);
                });
                return;
            }
            #[cfg(not(target_os = "macos"))]
            ComposerOwner::CheckDocument => format!("!document.hasFocus() || ({prepare})"),
        };
        if !recording_window_current(&window) {
            let _ = send.send(false);
            return;
        }

        let send = std::sync::Mutex::new(Some(send));
        // A dropped callback also fails closed through the existing per-press acknowledgement.
        let _ = document.eval_with_callback(script, move |result| {
            if let Some(send) = send.lock().unwrap().take() {
                let _ = send.send(result == "true");
            }
        });
    }).map_err(|_| "无法聚焦 AIChat 输入框。".to_owned())?;
    Ok(Some(receive))
}

pub(super) fn prepare_main_composer(app: &AppHandle, window_revision: u64, hold_started: bool) -> RecordingFocus {
    if window_revision == 0 {
        return prepare_main_composer_current(app, false, None);
    }
    let voice = app.state::<Arc<AppCore>>().remote_voice.clone();
    let window = voice.main_window_recording_window(window_revision);
    if window.is_none() {
        return Ok(Some(closed_focus_ack()));
    }
    if hold_started {
        let handle = app.clone();
        let owner = window.clone();
        let _ = super::main_window::run_on_window_thread(app, move || {
            if recording_window_current(&owner) && super::main_window::main_window_voice_foreground(&handle) {
                super::pet_host::reveal_pet_editor_for_main_hold(&handle);
            }
        });
    }
    prepare_main_composer_current(app, true, window)
}

/// The main chat owns its DOM and can acknowledge an ordinary text edit. Other
/// applications and explicit non-composer targets retain current-focus input.
pub(super) fn deliver_main_composer(
    app: &AppHandle,
    generation: u64,
    window_revision: Option<u64>,
    text: &str,
    auto_send: bool,
) -> crate::remote_voice::ComposerDeliveryRequest {
    #[cfg(any(target_os = "macos", windows))]
    {
        let voice = app.state::<Arc<AppCore>>().remote_voice.clone();
        let bound_to_main = window_revision.is_some();
        let window =
            window_revision.and_then(|revision| voice.main_window_recording_window(revision));
        deliver_main_composer_current(
            app,
            text,
            bound_to_main,
            auto_send,
            Arc::new(move || voice.composer_delivery_allowed(generation, window_revision)),
            window,
        )
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (generation, text, auto_send);
        if window_revision.is_some() {
            // A main-window press already focused this composer. An unavailable
            // DOM delivery acknowledgement must not paste into the next window.
            Err("聊天输入框未能确认文字写入，请检查草稿后重试。".into())
        } else {
            Ok(None)
        }
    }
}

#[cfg(all(feature = "dev-bins", target_os = "macos"))]
pub(super) fn deliver_main_composer_smoke(
    app: &AppHandle,
    text: &str,
) -> crate::remote_voice::ComposerDeliveryRequest {
    // The isolated private-profile smoke has no BLE or cloud session. All UI,
    // origin, modifier, edit and acknowledgement checks remain production code.
    deliver_main_composer_current(app, text, false, false, Arc::new(|| true), None)
}

#[cfg(target_os = "macos")]
fn delivery_modifiers_down() -> bool {
    extern "C" {
        fn keepwork_voice_input_modifiers() -> bool;
    }
    unsafe { keepwork_voice_input_modifiers() }
}

#[cfg(target_os = "macos")]
fn delivery_document_owned(view: &tauri::webview::PlatformWebview) -> bool {
    extern "C" {
        fn keepwork_voice_document_has_input(owner: *mut std::ffi::c_void) -> bool;
    }
    unsafe { keepwork_voice_document_has_input(view.inner()) }
}

#[cfg(any(target_os = "macos", windows))]
async fn evaluate_composer_delivery(
    document: &WebviewWindow,
    script: String,
    started: std::time::Instant,
    current: Arc<dyn Fn() -> bool + Send + Sync>,
    mut window: Option<RecordingWindow>,
) -> Result<String, String> {
    use std::time::Duration;
    const UNKNOWN: &str = "未能确认聊天文字输入，请检查草稿后重试。";
    if !current()
        || !recording_window_current(&window)
        || started.elapsed() >= Duration::from_secs(1)
    {
        return Err(UNKNOWN.into());
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    let target = document.clone();
    let callback_window = window.clone();
    let callback_current = current.clone();
    document
        .with_webview(move |view| {
            if !callback_current()
                || !recording_window_current(&callback_window)
                || started.elapsed() >= Duration::from_secs(1)
                || !super::main_window::main_window_is_foreground(&target)
                || delivery_modifiers_down()
                || !delivery_document_owned(&view)
            {
                let _ = send.send(Err(UNKNOWN.to_owned()));
                return;
            }
            let send = std::sync::Mutex::new(Some(send));
            let _ = target.eval_with_callback(script, move |result| {
                if let Some(send) = send.lock().unwrap().take() {
                    let _ = send.send(Ok(result));
                }
            });
        })
        .map_err(|_| UNKNOWN.to_owned())?;
    let budget = Duration::from_secs(1)
        .checked_sub(started.elapsed())
        .ok_or(UNKNOWN)?;
    let result = tokio::select! {
        biased;
        _ = recording_window_changed(&mut window) => return Err(UNKNOWN.into()),
        result = tokio::time::timeout(budget, receive) => result,
    };
    let result = result
        .map_err(|_| UNKNOWN.to_owned())?
        .map_err(|_| UNKNOWN.to_owned())??;
    if current() && recording_window_current(&window) {
        Ok(result)
    } else {
        Err(UNKNOWN.into())
    }
}

#[cfg(any(target_os = "macos", windows))]
fn deliver_main_composer_current(
    app: &AppHandle,
    text: &str,
    bound_to_main: bool,
    auto_send: bool,
    current: Arc<dyn Fn() -> bool + Send + Sync>,
    window: Option<RecordingWindow>,
) -> crate::remote_voice::ComposerDeliveryRequest {
    use crate::remote_voice::ComposerDelivery;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    const UNKNOWN: &str = "未能确认聊天文字输入，请检查草稿后重试。";
    const INSERT: &str = include_str!("remote_voice_insert_composer.js");
    const VERIFY: &str = include_str!("remote_voice_verify_composer.js");
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    if text.is_empty() || text.len() > 64_000 || text.contains('\0') {
        return Err("聊天输入文字无效或超过长度限制。".into());
    }
    if !current() || !recording_window_current(&window) || delivery_modifiers_down() {
        return Err(UNKNOWN.into());
    }
    let Some(main) = app.get_webview_window("main") else {
        return Ok(None);
    };
    if !super::main_window::main_window_is_foreground(&main) {
        return Ok(None);
    }
    let Some(url) = super::sender::loaded_page_url(&main)? else {
        return Err(UNKNOWN.into());
    };
    let core = app.state::<Arc<AppCore>>();
    if !crate::security::trusted_page(url.as_str(), core.current_dev_url().as_deref()) {
        return Ok(None);
    }
    let started = Instant::now();
    let expires = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| UNKNOWN)?
        + Duration::from_secs(1))
    .as_millis();
    let id = format!(
        "{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    );
    let pet_state = core.pet.snapshot();
    let present_on_pet = auto_send && bound_to_main && pet_state["petReplyPresentationVersion"] == 1
        && core.settings().pet_visible && !core.pet_visibility.temporarily_hidden()
        && app.get_webview_window("pet").is_some_and(|pet| super::pet_host::pet_is_active(&pet).unwrap_or(false));
    let request = serde_json::json!({"id":id,"page":url.as_str(),"expires":expires,"text":text,
        "webView2":cfg!(windows), "autoSend":auto_send && bound_to_main, "presentOnPet":present_on_pet, "context":pet_state["context"]});
    let verify = serde_json::json!({"id":id,"page":url.as_str(),"expires":expires});
    let script = format!("({INSERT})({request})");
    let verify_script = format!(
        "(() => {{
            const request = {verify};
            const result = ({VERIFY})(request);
            if (result === 1) {{
                const record = window.__keepworkComposerDeliveryV1.get(request.id);
                if (!record.notified) {{
                    record.notified = true;
                    if (record.submitHold?.()) return 2;
                    record.editor.dispatchEvent(new Event('aichat:remote-composer-input'));
                }}
            }}
            return result;
        }})()"
    );
    let (send, receive) = tokio::sync::oneshot::channel();
    let document = main.clone();
    main.with_webview(move |view| {
        if !current()
            || !recording_window_current(&window)
            || !super::main_window::main_window_is_foreground(&document)
            || delivery_modifiers_down()
        {
            let _ = send.send(Err(UNKNOWN.to_owned()));
            return;
        }
        let restored = match composer_owner(&view) {
            ComposerOwner::Other if !bound_to_main => {
                let _ = send.send(Ok(ComposerDelivery::NotApplicable));
                return;
            }
            ComposerOwner::Other | ComposerOwner::Blocked => {
                let _ = send.send(Err(UNKNOWN.to_owned()));
                return;
            }
            ComposerOwner::Document => false,
            ComposerOwner::Restored => true,
            // Native child focus can resolve to WebView2. The trusted document
            // and its focused, known composer provide the remaining ownership check.
            #[cfg(not(target_os = "macos"))]
            ComposerOwner::CheckDocument => false,
        };
        let mut window = window.clone();
        tauri::async_runtime::spawn(async move {
            let outcome = async {
                // Only focus propagation may wait. An editing script is never replayed.
                if restored {
                    let mut focused = false;
                    for _ in 0..6 {
                        let value = evaluate_composer_delivery(
                            &document,
                            "document.hasFocus()".into(),
                            started,
                            current.clone(),
                            window.clone(),
                        )
                        .await?;
                        if value == "true" {
                            focused = true;
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(16)).await;
                    }
                    if !focused {
                        return Err(UNKNOWN.to_owned());
                    }
                }
                let result = evaluate_composer_delivery(
                    &document,
                    script,
                    started,
                    current.clone(),
                    window.clone(),
                )
                .await?;
                match result.as_str() {
                    "0" if !restored && !bound_to_main => {
                        return Ok(ComposerDelivery::NotApplicable)
                    }
                    "1" => {}
                    _ => return Err("当前聊天输入框拒绝写入，未重试粘贴。".into()),
                }
                // Allow input handlers, microtasks and the next render turn to
                // publish the draft before verifying it and applying optional submission.
                tokio::select! {
                    biased;
                    _ = recording_window_changed(&mut window) => return Err(UNKNOWN.into()),
                    _ = tokio::time::sleep(Duration::from_millis(16)) => {},
                }
                let verified = evaluate_composer_delivery(
                    &document,
                    verify_script,
                    started,
                    current.clone(),
                    window.clone(),
                )
                .await?;
                if !current() || !recording_window_current(&window) {
                    return Err(UNKNOWN.to_owned());
                }
                match verified.as_str() {
                    "1" => Ok(ComposerDelivery::Inserted),
                    "2" => Ok(ComposerDelivery::Submitted),
                    _ => Err(UNKNOWN.to_owned()),
                }
            }
            .await;
            let _ = send.send(outcome);
        });
    })
    .map_err(|_| UNKNOWN.to_owned())?;
    Ok(Some(receive))
}

#[cfg(windows)]
fn delivery_modifiers_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    [0x10, 0x11, 0x12, 0x5B, 0x5C]
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(*key) } < 0)
}

#[cfg(windows)]
fn delivery_document_owned(view: &tauri::webview::PlatformWebview) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    let controller = view.controller();
    let mut parent = HWND::default();
    unsafe {
        if controller.ParentWindow(&mut parent).is_err() {
            return false;
        }
        window_owns_keyboard(GetAncestor(parent.0, GA_ROOT))
    }
}

#[cfg(windows)]
pub(super) fn window_owns_keyboard(root: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        if root.is_null() || GetForegroundWindow() != root {
            return false;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(0, &mut info) == 0 {
            return false;
        }
        if info.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE)
            != 0
        {
            return false;
        }
        // WebView2 hosts its input HWND in a child thread/process whose per-thread
        // hwndActive need not equal `root`; verify root ancestry of `hwndFocus`.
        !info.hwndFocus.is_null() && GetAncestor(info.hwndFocus, GA_ROOT) == root
    }
}

pub(super) fn route_back(
    app: &AppHandle,
    pressed: Instant,
    is_current: impl Fn() -> bool + Clone + Send + 'static,
) -> Result<BackRoute, String> {
    use super::pet_host::{route_remote_back, PetBackDisposition};

    let handle = app.clone();
    let check = is_current.clone();
    let (done, result) = std::sync::mpsc::sync_channel(1);
    // Serialize window actions with Home and discard expired or disconnected input.
    super::main_window::run_on_window_thread(app, move || {
        let routed = if pressed.elapsed() < Duration::from_secs(1) && check() {
            route_remote_back(&handle, pressed)
        } else {
            Ok(PetBackDisposition::Handled)
        };
        let _ = done.send(routed);
    })
    .map_err(|e| e.to_string())?;
    let pet = result
        .recv_timeout(Duration::from_secs(1))
        .map_err(|e| e.to_string())??;
    if pet == PetBackDisposition::Handled {
        return Ok(BackRoute::Pet);
    }
    #[cfg(any(target_os = "macos", windows))]
    if clear_main_composer(app, pressed, is_current)? {
        return Ok(BackRoute::MainComposer);
    }
    // Keep a pending visibility gesture from clearing an unrelated app.
    Ok(if pet == PetBackDisposition::PendingDouble {
        BackRoute::Pet
    } else {
        BackRoute::Native
    })
}

/// Called on the remote worker. A positive result consumes the press.
#[cfg(any(target_os = "macos", windows))]
pub(super) fn clear_main_composer(
    app: &AppHandle,
    pressed: Instant,
    is_current: impl FnOnce() -> bool + Send + 'static,
) -> Result<bool, String> {
    use std::time::{SystemTime, UNIX_EPOCH};
    const SCRIPT: &str = include_str!("remote_voice_clear_composer.js");
    const STALE: &str = "输入目标已改变。";
    const BLOCKED: &str = "无法清空当前聊天输入框。";
    let Some(main) = app.get_webview_window("main") else {
        return Ok(false);
    };
    if !super::main_window::main_window_is_foreground(&main) {
        return Ok(false);
    }
    let Some(url) = super::sender::loaded_page_url(&main)? else {
        return Err(STALE.into());
    };
    let core = app.state::<Arc<AppCore>>();
    if !crate::security::trusted_page(url.as_str(), core.current_dev_url().as_deref()) {
        return Ok(false);
    }
    let remaining = || {
        Duration::from_secs(1)
            .checked_sub(pressed.elapsed())
            .ok_or(STALE)
    };
    let expires = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| STALE)?
        + remaining()?)
    .as_millis();
    let page = serde_json::json!(url.as_str());
    let script = format!("(location.href === {page} && Date.now() <= {expires}) ? ({SCRIPT}) : -1");
    let (send, reply) = std::sync::mpsc::sync_channel(1);
    let document = main.clone();
    main.with_webview(move |view| {
        if !is_current() || pressed.elapsed() >= Duration::from_secs(1) || delivery_modifiers_down()
        {
            let _ = send.send(-1);
            return;
        }
        if !delivery_document_owned(&view) {
            let _ = send.send(0);
            return;
        }
        let _ = document.eval_with_callback(script, move |result| {
            let _ = send.send(result.trim().parse::<i8>().unwrap_or(-1));
        });
    })
    .map_err(|e| e.to_string())?;
    match reply.recv_timeout(remaining()?).map_err(|_| STALE)? {
        1 => Ok(true),
        0 if super::main_window::main_window_is_foreground(&main) => Ok(false),
        _ => Err(BLOCKED.into()),
    }
}

pub(super) fn trusted_voice_settings(label: &str, url: &url::Url) -> bool {
    if label != "remote-voice"
        || url.path() != "/remote-voice.html"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let bundled = (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost"));
    let development = cfg!(debug_assertions)
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port() == Some(1430);
    bundled || development
}
fn verify(window: &WebviewWindow) -> Result<(), String> {
    if window
        .url()
        .is_ok_and(|url| trusted_voice_settings(window.label(), &url))
    {
        Ok(())
    } else {
        Err("遥控器设置只允许本地设置窗口操作。".into())
    }
}

pub(super) fn open_remote_voice_window(
    app: &AppHandle,
    connect_device: bool,
) -> Result<(), String> {
    super::membership::require(app)?;
    let theme = app.state::<Arc<AppCore>>().theme.current();
    if let Some(window) = app.get_webview_window("remote-voice") {
        let _ = window.set_theme(Some(theme.native()));
        let _ = window.set_background_color(Some(theme.background()));
        let _ = window.eval(theme.document_theme_script());
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        if connect_device {
            request_device_connection(&window, DEVICE_CONNECT_EVENT)
                .map_err(|error| error.to_string())?;
        }
        return Ok(());
    }
    build_voice_settings(app, true, connect_device)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// First-use setup is only presented beside a focused main window. A hidden
/// client or another foreground application keeps its focus.
pub(super) fn show_voice_setup_if_focused(app: &AppHandle) -> bool {
    if super::membership::require(app).is_err() {
        return false;
    }
    if app.get_webview_window("remote-voice").is_some() {
        return true;
    }
    if !super::main_window::main_window_voice_foreground(app) {
        return false;
    }
    let core = app.state::<Arc<AppCore>>();
    if !core.remote_voice.should_show_setup() {
        return false;
    }
    build_voice_settings(app, false, false).is_ok()
}

fn voice_settings_inner_size(app: &AppHandle) -> (f64, f64) {
    const TARGET_WIDTH: f64 = 940.0;
    const MIN_WIDTH: f64 = 680.0;
    const TARGET_HEIGHT: f64 = 740.0;
    const MIN_HEIGHT: f64 = 520.0;
    const CHROME_AND_MARGIN: f64 = 96.0;

    let monitor = app
        .get_webview_window("main")
        .and_then(|window| window.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return (TARGET_WIDTH, TARGET_HEIGHT);
    };
    let scale = monitor.scale_factor();
    if !scale.is_finite() || scale <= 0.0 {
        return (TARGET_WIDTH, TARGET_HEIGHT);
    }
    let work = monitor.work_area().size.to_logical::<f64>(scale);
    let width = if work.width.is_finite() && work.width > 0.0 {
        TARGET_WIDTH.min((work.width - CHROME_AND_MARGIN).max(MIN_WIDTH))
    } else {
        TARGET_WIDTH
    };
    let height = if work.height.is_finite() && work.height > 0.0 {
        TARGET_HEIGHT.min((work.height - CHROME_AND_MARGIN).max(MIN_HEIGHT))
    } else {
        TARGET_HEIGHT
    };
    (width, height)
}

fn build_voice_settings(
    app: &AppHandle,
    focus: bool,
    connect_device: bool,
) -> tauri::Result<WebviewWindow> {
    let (width, height) = voice_settings_inner_size(app);
    let core = app.state::<Arc<AppCore>>();
    let theme = core.theme.current();
    let core = Arc::clone(&core);
    let navigation_core = Arc::clone(&core);
    let window = WebviewWindowBuilder::new(
        app,
        "remote-voice",
        WebviewUrl::App("remote-voice.html".into()),
    )
    .focused(focus)
    .title("遥控器语音输入")
    .inner_size(width, height)
    .min_inner_size(680.0, 520.0)
    .theme(Some(theme.native()))
    .background_color(theme.background())
    .initialization_script(&theme.document_theme_script())
    .on_navigation(move |url| {
        let trusted = trusted_voice_settings("remote-voice", url);
        if trusted {
            navigation_core
                .remote_demo
                .stop(&navigation_core.remote_voice);
        }
        trusted
    })
    .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
    .on_page_load(device_connection_on_load(
        connect_device,
        trusted_voice_settings,
        DEVICE_CONNECT_EVENT,
    ))
    .build()?;
    #[cfg(windows)]
    {
        super::startup::install_remote_accelerator_guard(&window);
        super::remote_demo::prepare_window(&window);
    }
    window.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::Focused(false)
                | WindowEvent::CloseRequested { .. }
                | WindowEvent::Destroyed
        ) {
            core.remote_demo.stop(&core.remote_voice);
        }
    });
    Ok(window)
}

#[tauri::command]
pub(super) fn remote_voice_status(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<VoiceSnapshot, String> {
    verify(&window)?;
    state.membership.access().require()?;
    Ok(state.remote_voice.snapshot())
}

#[tauri::command]
pub(super) fn remote_voice_set_demo_mode(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    enabled: bool,
) -> Result<bool, String> {
    verify(&window)?;
    if enabled {
        state.membership.access().require()?;
        state.remote_demo.start(&window, &state, None)
    } else {
        state.remote_demo.stop(&state.remote_voice);
        Ok(false)
    }
}

#[tauri::command]
pub(super) fn remote_voice_enter_demo(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    feedback: tauri::ipc::Channel<super::remote_demo::KeyEdge>,
) -> Result<bool, String> {
    verify(&window)?;
    state.membership.access().require()?;
    state.remote_demo.start(&window, &state, Some(feedback))
}

#[tauri::command]
pub(super) fn remote_voice_start(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    config: VoiceConfig,
) -> Result<VoiceSnapshot, String> {
    verify(&window)?;
    state.membership.access().require()?;
    state.remote_voice.start(config)
}
#[tauri::command]
pub(super) fn remote_voice_stop(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<VoiceSnapshot, String> {
    verify(&window)?;
    Ok(state.remote_voice.stop())
}

#[tauri::command]
pub(super) fn remote_voice_refresh_devices(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<VoiceSnapshot, String> {
    verify(&window)?;
    state.membership.access().require()?;
    state.remote_voice.refresh_devices()
}

#[tauri::command]
pub(super) fn remote_voice_set_auto_start(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    enabled: bool,
) -> Result<VoiceSnapshot, String> {
    verify(&window)?;
    if enabled {
        state.membership.access().require()?;
    }
    state.remote_voice.set_auto_start(enabled)
}

#[tauri::command]
pub(super) fn remote_voice_set_auto_send_after_hold(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    enabled: bool,
) -> Result<VoiceSnapshot, String> {
    verify(&window)?;
    if enabled {
        state.membership.access().require()?;
    }
    #[cfg(windows)]
    return state.remote_voice.set_auto_send_after_hold(enabled);
    #[cfg(not(windows))]
    Err("此设置仅适用于 Windows。".into())
}

#[tauri::command]
pub(super) fn remote_voice_set_windows_key_mode(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    mode: crate::remote_voice::WindowsKeyMode,
) -> Result<VoiceSnapshot, String> {
    verify(&window)?;
    state.membership.access().require()?;
    #[cfg(windows)]
    return state.remote_voice.set_windows_key_mode(mode);
    #[cfg(not(windows))]
    {
        let _ = mode;
        Err("此设置仅适用于 Windows。".into())
    }
}

/// Explicit settings action: bring the chat back without replaying a key or
/// attempting to restore a previously observed application/selection.
#[tauri::command]
pub(super) fn remote_voice_begin_input(
    window: WebviewWindow,
    app: AppHandle,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<(), String> {
    verify(&window)?;
    state.membership.access().require()?;
    state.remote_demo.stop(&state.remote_voice);
    super::main_window::show_main_window(&app, &state);
    if let Some(main) = app.get_webview_window("main") {
        if main.url().is_ok_and(|url| {
            crate::security::trusted_page(url.as_str(), state.current_dev_url().as_deref())
        }) {
            main.eval("document.getElementById('chatInput')?.focus();")
                .map_err(|e| e.to_string())?;
        }
    }
    window.hide().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_exact_local_settings_document_can_manage_voice() {
        for url in [
            "tauri://localhost/remote-voice.html",
            "http://tauri.localhost/remote-voice.html",
        ] {
            assert!(trusted_voice_settings(
                "remote-voice",
                &url.parse().unwrap()
            ));
            assert!(!trusted_voice_settings("main", &url.parse().unwrap()));
            assert!(!trusted_voice_settings("pet", &url.parse().unwrap()));
        }
        for url in [
            "https://keepwork.com/chat",
            "https://cdn.keepwork.com/remote-voice.html",
            "http://127.0.0.1:3001/remote-voice.html",
            "tauri://localhost/updates.html",
            "tauri://localhost/remote-voice.html?token=x",
            "tauri://user@localhost/remote-voice.html",
        ] {
            assert!(
                !trusted_voice_settings("remote-voice", &url.parse().unwrap()),
                "{url}"
            );
        }
    }
}
