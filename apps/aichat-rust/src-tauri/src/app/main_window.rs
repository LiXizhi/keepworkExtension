//! Main document lifecycle, connection recovery and local source navigation.

use super::native_startup;
use super::sender::verify_main_sender;
use super::state::{AppCore, DesktopStatus};
use crate::dev_server::DevServer;
use crate::page_connection::{Phase, Presentation, LOAD_TIMEOUT_SECONDS};
use crate::pet::PetController;
use crate::security::{self, ENTRY};
use crate::terminal::TerminalSessionManager;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{webview::PageLoadEvent, AppHandle, Manager, WebviewWindow};

#[cfg(target_os = "macos")]
pub(super) fn size_webview_with_appkit(window: &WebviewWindow) -> tauri::Result<()> {
    extern "C" {
        fn keepwork_fit_main_webview_to_content(native: *mut std::ffi::c_void);
    }
    // Tauri's child WebView autoresizing converts queued physical resize events
    // with the live screen scale, which may have changed since the event was sent.
    // AppKit sizes the view in points from its current parent bounds.
    window.as_ref().set_auto_resize(false)?;
    window.with_webview(|view| unsafe { keepwork_fit_main_webview_to_content(view.inner()) })
}

// Protect both editable WebViews if AppKit supplies the Home function character
// without a device identity that the native event tap can verify.
#[cfg(windows)]
pub(super) const HOME_TEXT_GUARD: &str = concat!(include_str!("home_text_guard.js"), "\n", include_str!("reply_key_guard.js"));
#[cfg(not(windows))]
pub(super) const HOME_TEXT_GUARD: &str = include_str!("home_text_guard.js");

pub(super) fn handle_main_page_load(
    event: PageLoadEvent,
    terminals: &TerminalSessionManager,
    pet: &PetController,
) -> bool {
    if event != PageLoadEvent::Started {
        return false;
    }
    terminals.close_all();
    pet.reset_state();
    true
}

pub(super) fn main_window_voice_visible(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|main| {
        main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(true)
    })
}

#[cfg(windows)]
pub(super) fn main_window_is_foreground(main: &WebviewWindow) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    main.hwnd()
        .is_ok_and(|hwnd| unsafe { GetForegroundWindow() == hwnd.0 })
}

#[cfg(not(windows))]
pub(super) fn main_window_is_foreground(main: &WebviewWindow) -> bool {
    main.is_focused().unwrap_or(false)
}

pub(super) fn main_window_voice_foreground(app: &AppHandle) -> bool {
    main_window_voice_visible(app)
        && app
            .get_webview_window("main")
            .is_some_and(|main| main_window_is_foreground(&main))
}

pub(super) fn sync_main_window_voice_state(app: &AppHandle, core: &AppCore) -> bool {
    let focused = app
        .get_webview_window("main")
        .is_some_and(|main| main_window_is_foreground(&main));
    sync_main_window_voice_state_focused(app, core, focused)
}

fn sync_main_window_voice_state_focused(app: &AppHandle, core: &AppCore, focused: bool) -> bool {
    let visible = main_window_voice_visible(app);
    let changed = visible != core.remote_voice.main_window_visible();
    core.remote_voice.sync_main_window_state(visible, focused && core.pet.snapshot()["iframePetInput"] != true);
    if !visible && changed {
        super::pet_host::stop_legacy_media_on_main_hidden(app, core);
    }
    visible
}

pub fn show_main_window(app: &AppHandle, core: &AppCore) {
    present_main_window(app, core, false);
}

fn present_main_window(app: &AppHandle, core: &AppCore, remote_home: bool) {
    core.pet_camera_view.lock().unwrap().take();
    core.pet_approval_return.lock().unwrap().take();
    #[cfg(target_os = "macos")]
    core.remote_home_return_to_main
        .store(false, Ordering::Relaxed);
    core.page_connection.lock().unwrap().set_foreground(true);
    core.pet_visibility.present();
    super::remote_phone_view::sync(app);
    sync_window_presentation_inner(app, true, remote_home);
}

#[cfg(target_os = "macos")]
pub(super) fn handle_dock_reopen(app: &AppHandle, event: &tauri::RunEvent) {
    // AppKit counts the pet and settings as visible windows. Every explicit
    // Dock reopen should bring the retained chat window to the front.
    if matches!(event, tauri::RunEvent::Reopen { .. }) {
        let handle = app.clone();
        let _ = run_on_window_thread(app, move || {
            let core = handle.state::<Arc<AppCore>>();
            if !core.quitting.load(Ordering::Relaxed) {
                show_main_window(&handle, &core);
            }
        });
    }
}

pub(super) fn hide_main_window(app: &AppHandle, core: &AppCore) {
    core.pet_approval_return.lock().unwrap().take();
    core.page_connection.lock().unwrap().set_foreground(false);
    sync_window_presentation(app, false);
}

pub(super) enum DismissAction {
    Close,
    Minimize,
    RemoteHome,
}

pub(super) fn dismiss_main_window(app: &AppHandle, core: &Arc<AppCore>, action: DismissAction) {
    if core.quitting.load(Ordering::Relaxed) {
        return;
    }
    super::screenshot::close_screenshot_presentation(app);
    // A user may still close or minimize AIChat while signing in.
    let show_pet = core.settings().pet_visible && super::pet_host::pet_available(core);
    if !show_pet {
        sync_main_window_voice_state(app, core);
        match action {
            DismissAction::Minimize => return, // Already minimized by the OS.
            DismissAction::RemoteHome => {
                if let Some(main) = app.get_webview_window("main") {
                    #[cfg(target_os = "macos")]
                    if main
                        .ns_window()
                        .is_ok_and(|window| unsafe { keepwork_begin_remote_main_minimize(window) })
                    {
                        return;
                    }
                    let _ = main.minimize();
                }
                return;
            }
            DismissAction::Close => {}
        }
    }
    hide_main_window(app, core);
    if show_pet {
        super::pet_host::ensure_pet_window(app, core, true);
    }
}

/// Runs on the UI thread so consecutive Home taps see the previous transition.
pub(super) fn toggle_remote_home(app: &AppHandle) {
    let core = app.state::<Arc<AppCore>>();
    if core.quitting.load(Ordering::Relaxed) {
        return;
    }
    let Some(main) = app.get_webview_window("main") else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        // AppKit's flags can lag a remote minimize. If a separate close made
        // the window hidden in the meantime, Home starts a new foreground intent.
        let foreground = core.page_connection.lock().unwrap().wants_foreground();
        if queue_restore_after_remote_minimize(&main, foreground) {
            if !foreground {
                show_main_window(app, &core);
            }
            return;
        }
    }
    let visible = main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(false);
    // Hiding or minimizing chat can bring a fullscreen or maximized app forward.
    // Complete the chat toggle before routing Home to the external app's pet overlay.
    #[cfg(target_os = "macos")]
    if core.remote_home_return_to_main.swap(false, Ordering::Relaxed) && !visible {
        present_main_window(app, &core, true);
        return;
    }
    #[cfg(target_os = "macos")]
    if super::pet_home_overlay::handle_home(app, &core, &main) {
        return;
    }
    // Native visibility can lag a queued presentation change on Windows.
    #[cfg(windows)]
    let visible = if core.settings().pet_visible {
        core.page_connection.lock().unwrap().wants_foreground()
    } else {
        visible
    };
    crate::remote_voice::trace_home("toggle", format_args!("to_main={}", !visible));
    if visible {
        #[cfg(target_os = "macos")]
        core.remote_home_return_to_main
            .store(true, Ordering::Relaxed);
        dismiss_main_window(app, &core, DismissAction::RemoteHome);
    } else {
        present_main_window(app, &core, true);
    }
}

fn main_did_minimize(app: &AppHandle) {
    let core = app.state::<Arc<AppCore>>();
    // Native minimization can bypass the remote Home presentation intent.
    sync_main_window_voice_state(app, &core);
    if core.page_connection.lock().unwrap().presentation() != Presentation::Hidden {
        dismiss_main_window(app, &core, DismissAction::Minimize);
    }
}

#[cfg(windows)]
fn observe_main_activation_windows(main: &WebviewWindow) {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, WA_INACTIVE, WM_ACTIVATE, WM_NCDESTROY,
    };

    const SUBCLASS_ID: usize = 0x4b574647;

    unsafe extern "system" fn proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        ref_data: usize,
    ) -> LRESULT {
        let result = DefSubclassProc(hwnd, message, wparam, lparam);
        match message {
            WM_ACTIVATE => {
                if ref_data != 0 {
                    let app = &*(ref_data as *const AppHandle);
                    let active = (wparam & 0xffff) != WA_INACTIVE as usize
                        && GetForegroundWindow() == hwnd;
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let core = app.state::<Arc<AppCore>>();
                        sync_main_window_voice_state_focused(app, &core, active);
                    }));
                }
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(proc), SUBCLASS_ID);
                if ref_data != 0 {
                    drop(Box::from_raw(ref_data as *mut AppHandle));
                }
            }
            _ => {}
        }
        result
    }

    if let Ok(hwnd) = main.hwnd() {
        let context = Box::into_raw(Box::new(main.app_handle().clone())) as usize;
        if unsafe { SetWindowSubclass(hwnd.0, Some(proc), SUBCLASS_ID, context) } == 0 {
            unsafe { drop(Box::from_raw(context as *mut AppHandle)) };
        }
    }
}

fn observe_main_focus(main: &WebviewWindow) {
    #[cfg(windows)]
    observe_main_activation_windows(main);
    let window = main.clone();
    main.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Resized(_)) {
            let app = window.app_handle();
            let core = app.state::<Arc<AppCore>>();
            sync_main_window_voice_state(app, &core);
        }
        let tauri::WindowEvent::Focused(focused) = *event else {
            return;
        };
        let app = window.app_handle();
        let core = app.state::<Arc<AppCore>>();
        #[cfg(windows)]
        sync_main_window_voice_state(app, &core);
        #[cfg(not(windows))]
        sync_main_window_voice_state_focused(app, &core, focused);
        let window = window.clone();
        tauri::async_runtime::spawn(async move {
            let app = window.app_handle().clone();
            let _ = run_on_window_thread(&app, move || {
                let app = window.app_handle();
                let core = app.state::<Arc<AppCore>>();
                sync_main_window_voice_state(app, &core);
                // Hiding a focused pet lets the OS activate main. That focus
                // belongs to the hide, not to a return to the chat.
                if focused && core.pet_hide_handoff.swap(false, Ordering::Relaxed) {
                    return;
                }
                if core.quitting.load(Ordering::Relaxed)
                    || window.is_focused().ok() != Some(focused)
                    || !window.is_visible().unwrap_or(false)
                    || window.is_minimized().unwrap_or(true)
                {
                    return;
                }
                if !focused {
                    // A temporary hide must outlive a switch to another window.
                    return;
                }
                if !core.page_connection.lock().unwrap().wants_foreground() {
                    // A native restore can bypass show_main_window.
                    show_main_window(app, &core);
                } else {
                    // Restore a temporarily hidden pet while keeping chat focused.
                    core.pet_visibility.present();
                    super::pet_host::sync_pet_visibility(app, &core);
                }
            });
        });
    });
}

#[cfg(target_os = "macos")]
extern "C" {
    fn keepwork_begin_remote_main_minimize(window: *mut std::ffi::c_void) -> bool;
    fn keepwork_queue_restore_after_remote_minimize(
        window: *mut std::ffi::c_void,
        toggle: bool,
    ) -> bool;
}

#[cfg(target_os = "macos")]
fn queue_restore_after_remote_minimize(main: &WebviewWindow, toggle: bool) -> bool {
    main.ns_window()
        .is_ok_and(|window| unsafe { keepwork_queue_restore_after_remote_minimize(window, toggle) })
}

#[cfg(target_os = "macos")]
pub(super) fn observe_main_minimize(main: &WebviewWindow) -> Result<(), String> {
    use std::ffi::c_void;

    extern "C" {
        fn keepwork_observe_main_minimize(
            window: *mut c_void,
            context: *mut c_void,
            notify: extern "C" fn(*mut c_void, bool),
            release: extern "C" fn(*mut c_void),
        );
    }
    extern "C" fn notify(context: *mut c_void, restore: bool) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            let app = &*context.cast::<AppHandle>();
            let core = app.state::<Arc<AppCore>>();
            if restore
                && !core.quitting.load(Ordering::Relaxed)
                && core.page_connection.lock().unwrap().wants_foreground()
            {
                show_main_window(app, &core);
            } else {
                main_did_minimize(app);
            }
        }));
    }
    extern "C" fn release(context: *mut c_void) {
        unsafe { drop(Box::from_raw(context.cast::<AppHandle>())) };
    }

    let native = main.ns_window().map_err(|error| error.to_string())?;
    observe_main_focus(main);
    // Called on the setup thread. The NSWindow owns the observer and its context.
    let context = Box::into_raw(Box::new(main.app_handle().clone()));
    unsafe { keepwork_observe_main_minimize(native, context.cast(), notify, release) };
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn observe_main_minimize(main: &WebviewWindow) -> Result<(), String> {
    let window = main.clone();
    #[cfg(windows)]
    crate::remote_voice::home_windows::set_main_window(main.hwnd().map_err(|e| e.to_string())?.0);
    observe_main_focus(main);
    // Tao reports both Win32 WM_SIZE and GTK iconification via Resized.
    main.on_window_event(move |event| {
        #[cfg(windows)]
        if matches!(event, tauri::WindowEvent::Destroyed) {
            crate::remote_voice::home_windows::set_main_window(std::ptr::null_mut());
        }
        if !matches!(event, tauri::WindowEvent::Resized(_))
            || !window.is_minimized().unwrap_or(false)
        {
            return;
        }
        // Let the native resize callback finish before creating a WebView2
        // window. A restore can overtake the queued notification.
        let window = window.clone();
        tauri::async_runtime::spawn(async move {
            let app = window.app_handle().clone();
            let _ = app.run_on_main_thread(move || {
                // A hidden main window can retain its minimized state.
                if window.is_visible().unwrap_or(false) && window.is_minimized().unwrap_or(false) {
                    main_did_minimize(window.app_handle());
                }
            });
        });
    });
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn run_on_window_thread<F: FnOnce() + Send + 'static>(
    _app: &AppHandle,
    action: F,
) -> tauri::Result<()> {
    use std::ffi::c_void;

    extern "C" {
        fn keepwork_run_window_action(context: *mut c_void, invoke: extern "C" fn(*mut c_void));
    }
    extern "C" fn invoke<F: FnOnce()>(context: *mut c_void) {
        let action = unsafe { Box::from_raw(context.cast::<F>()) };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action));
    }
    // The AppKit queue invokes the action exactly once, releasing this box.
    unsafe { keepwork_run_window_action(Box::into_raw(Box::new(action)).cast(), invoke::<F>) };
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn run_on_window_thread<F: FnOnce() + Send + 'static>(
    app: &AppHandle,
    action: F,
) -> tauri::Result<()> {
    app.run_on_main_thread(action)
}

/// Called on the window thread for a user-initiated remote button press.
/// Background BLE and raw input do not grant foreground activation rights.
#[cfg(windows)]
pub(super) fn activate_remote_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    };
    unsafe {
        if GetForegroundWindow() == hwnd {
            return true;
        }
        SetForegroundWindow(hwnd);
        if GetForegroundWindow() == hwnd {
            return true;
        }
        let foreground = GetForegroundWindow();
        let foreground_thread = if foreground.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, std::ptr::null_mut())
        };
        let current_thread = GetCurrentThreadId();
        let attached = foreground_thread != 0
            && current_thread != foreground_thread
            && AttachThreadInput(current_thread, foreground_thread, 1) != 0;
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if GetForegroundWindow() == hwnd {
            SetActiveWindow(hwnd);
        }
        if attached {
            AttachThreadInput(current_thread, foreground_thread, 0);
        }
        GetForegroundWindow() == hwnd
    }
}

fn focus_presented_main(window: &WebviewWindow, remote_home: bool) -> bool {
    #[cfg(windows)]
    if remote_home {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SWP_SHOWWINDOW,
        };
        if let Ok(hwnd) = window.hwnd() {
            if activate_remote_window(hwnd.0) {
                return true;
            }
            // Home still surfaces the main window when activation was denied.
            unsafe {
                let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
                SetWindowPos(hwnd.0, HWND_TOPMOST, 0, 0, 0, 0, flags);
                SetWindowPos(hwnd.0, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
            }
            return false;
        }
    }
    let _ = remote_home;
    window.set_focus().is_ok()
}

/// Always read the latest visibility intent on the UI thread. Ready, timeout,
/// single-instance wake and close may have been queued in a different order.
pub(super) fn sync_window_presentation(app: &AppHandle, focus: bool) {
    sync_window_presentation_inner(app, focus, false);
}

fn sync_window_presentation_inner(app: &AppHandle, focus: bool, remote_home: bool) {
    let handle = app.clone();
    let _ = run_on_window_thread(app, move || {
        let core = handle.state::<Arc<AppCore>>();
        if core.quitting.load(Ordering::Relaxed) {
            sync_main_window_voice_state(&handle, &core);
            return;
        }
        let (foreground, presentation, failed) = {
            let connection = core.page_connection.lock().unwrap();
            (
                connection.wants_foreground(),
                connection.presentation(),
                connection.snapshot("").phase == Phase::Unavailable,
            )
        };
        let main = handle.get_webview_window("main");
        #[cfg(target_os = "macos")]
        if foreground
            && focus
            && main
                .as_ref()
                .is_some_and(|window| queue_restore_after_remote_minimize(window, false))
        {
            return;
        }
        if foreground {
            #[cfg(target_os = "macos")]
            if let Some(pet) = handle.get_webview_window("pet") {
                super::pet_home_overlay::finish(&pet, &core);
            }
        }
        match presentation {
            Presentation::Hidden => {
                // Normal initialization stays off screen. Preserve the user's
                // foreground intent separately so readiness may reveal it once.
                if let Some(window) = main {
                    let _ = window.hide();
                }
            }
            Presentation::Startup => {
                // Only a failed attempt exposes recovery controls, in the same
                // main window. Retrying returns to hidden preparation.
                if let Some(window) = main.as_ref() {
                    let _ = window.set_theme(Some(core.theme.current().native()));
                }
                if let Err(error) = native_startup::update(&handle, failed) {
                    eprintln!("[desktop] Cannot update native startup: {error}");
                }
                if let Some(window) = main {
                    let was_visible = window.is_visible().unwrap_or(false);
                    if focus || !was_visible {
                        let _ = window.unminimize();
                    }
                    let _ = window.show();
                    if focus || !was_visible {
                        focus_presented_main(&window, remote_home);
                    }
                }
            }
            Presentation::Main => {
                if let Some(window) = main {
                    let was_visible = window.is_visible().unwrap_or(false);
                    // Remove loading UI before revealing the fully prepared
                    // document, including a cold launch from a hidden window.
                    if let Err(error) = native_startup::remove(&handle) {
                        eprintln!("[desktop] Cannot remove native startup: {error}");
                        return;
                    }
                    // Restore first: ordering a miniaturized NSWindow front can
                    // synchronously re-enter Tao's redraw handler from the Dock.
                    if focus || !was_visible {
                        let _ = window.unminimize();
                    }
                    if window.show().is_ok()
                        && (focus || !was_visible)
                        && focus_presented_main(&window, remote_home)
                    {
                        if let Some(webview) = handle.get_webview("main") {
                            let _ = webview.set_focus();
                        }
                    }
                }
            }
        }
        if remote_home {
            let main = handle.get_webview_window("main");
            let visible = main.as_ref().is_some_and(|window| window.is_visible().unwrap_or(false));
            let focused = main.as_ref().is_some_and(main_window_is_foreground);
            crate::remote_voice::trace_home(
                "presentation",
                format_args!("target={presentation:?} visible={visible} focused={focused}"),
            );
        }
        sync_main_window_voice_state(&handle, &core);
        super::pet_host::sync_pet_visibility(&handle, &core);
    });
}

pub(super) fn current_entry_url(core: &Arc<AppCore>) -> String {
    core.entry_url
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| ENTRY.to_string())
}

pub(super) fn reload_main_window(app: &AppHandle, core: &Arc<AppCore>) {
    let ready = core.page_connection.lock().unwrap().snapshot("").phase == Phase::Ready;
    let target = if ready {
        if let Some(window) = app.get_webview_window("main") {
            if let Ok(url) = window.url() {
                // Same-origin documents outside the chat entry retain their
                // historical explicit-refresh behavior, without recovery IPC.
                if !security::trusted_page(url.as_str(), core.current_dev_url().as_deref()) {
                    let _ = window.reload();
                    return;
                }
                Some(url.to_string())
            } else {
                None
            }
        } else {
            None
        }
    } else {
        let connection = core.page_connection.lock().unwrap();
        (!connection.target().is_empty()).then(|| connection.target().to_string())
    }
    .unwrap_or_else(|| current_entry_url(core));
    start_page_connection(app, core, &target, false);
}

fn navigate_main_window(app: &AppHandle, core: &Arc<AppCore>, url: &str) {
    start_page_connection(app, core, url, false);
}

fn show_connection_failure(app: &AppHandle, core: &AppCore, generation: u64, reason: &str) {
    if core.quitting.load(Ordering::Relaxed) {
        return;
    }
    let shell = {
        let mut connection = core.page_connection.lock().unwrap();
        if !connection.fail(generation, reason) {
            return;
        }
        connection.shell_url.clone()
    };
    if let (Some(window), Some(shell)) = (app.get_webview_window("main"), shell) {
        let _ = window.navigate(shell);
    }
    sync_window_presentation(app, false);
}

fn start_page_connection(app: &AppHandle, core: &Arc<AppCore>, target: &str, automatic: bool) {
    if core.quitting.load(Ordering::Relaxed) {
        return;
    }
    if app.get_webview_window("main").is_none() {
        return;
    }
    let Some(generation) = core
        .page_connection
        .lock()
        .unwrap()
        .begin(target, automatic)
    else {
        return;
    };
    sync_window_presentation(app, false);
    navigate_page_connection(app, core, target, generation);
}

pub(super) fn navigate_page_connection(
    app: &AppHandle,
    core: &Arc<AppCore>,
    target: &str,
    generation: u64,
) {
    if core.quitting.load(Ordering::Relaxed) {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    // The URL is always chosen by the host; recovery IPC cannot supply a URL.
    let url = target
        .parse::<tauri::Url>()
        .ok()
        .filter(|_| security::trusted_page(target, core.current_dev_url().as_deref()));
    let Some(url) = url else {
        show_connection_failure(
            app,
            core,
            generation,
            "配置的页面地址不可用，请检查入口设置或重新选择本地源码目录。",
        );
        return;
    };
    // Startup waits for the first daemon attempt off the UI thread. A menu
    // navigation during that wait may already have superseded this ticket.
    if core.page_connection.lock().unwrap().attempt(&url) != Some(generation) {
        return;
    }
    if window.navigate(url).is_err() {
        show_connection_failure(
            app,
            core,
            generation,
            "无法打开页面，请检查网络连接或页面服务后重试。",
        );
        return;
    }
    let app = app.clone();
    let core = Arc::clone(core);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(LOAD_TIMEOUT_SECONDS)).await;
        let dispatcher = app.clone();
        let _ = dispatcher.run_on_main_thread(move || {
            show_connection_failure(
                &app,
                &core,
                generation,
                "页面未在 20 秒内就绪，请检查网络连接或页面服务后重试。",
            );
        });
    });
}

fn verify_connection_token(
    window: &WebviewWindow,
    core: &AppCore,
    token: &str,
    shell_only: bool,
) -> Result<tauri::Url, String> {
    verify_main_sender(window, core)?;
    let url = window.url().map_err(|_| "无法确认页面地址")?;
    let connection = core.page_connection.lock().unwrap();
    if connection.token != token || (shell_only && !connection.is_shell(&url)) {
        return Err("Unauthorized connection page".to_string());
    }
    Ok(url)
}

#[tauri::command]
pub(super) fn desktop_page_connection_status(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    token: String,
) -> Result<DesktopStatus, String> {
    verify_connection_token(&window, &state, &token, true)?;
    Ok(state.status_snapshot())
}

#[tauri::command]
pub(super) fn desktop_retry_page_connection(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    token: String,
    automatic: bool,
) -> Result<(), String> {
    verify_connection_token(&window, &state, &token, true)?;
    let target = {
        let connection = state.page_connection.lock().unwrap();
        connection.target().to_string()
    };
    let target = if target.is_empty() {
        current_entry_url(&state)
    } else {
        target
    };
    start_page_connection(&app, &state, &target, automatic);
    Ok(())
}

#[tauri::command]
pub(super) fn desktop_page_connection_attempt(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    token: String,
    url: String,
) -> Result<Option<u64>, String> {
    let actual = verify_connection_token(&window, &state, &token, false)?;
    if actual.as_str() != url {
        return Ok(None);
    }
    Ok(state.page_connection.lock().unwrap().attempt(&actual))
}

#[tauri::command]
pub(super) fn desktop_main_document_ready(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    token: String,
    url: String,
    generation: u64,
) -> Result<bool, String> {
    let actual = verify_connection_token(&window, &state, &token, false)?;
    if actual.as_str() != url {
        return Ok(false);
    }
    let ready = state
        .page_connection
        .lock()
        .unwrap()
        .document_ready(generation, &actual);
    if ready {
        sync_window_presentation(&app, false);
    }
    Ok(ready)
}

/// 按比例步进缩放（Tauri 2.12 无 zoom 读取接口，用 `AppCore::zoom` 记账）。
pub(super) fn step_zoom(app: &AppHandle, core: &Arc<AppCore>, factor: f64) -> Result<(), String> {
    let Some(win) = app.get_webview_window("main") else {
        return Ok(());
    };
    let mut guard = core
        .zoom
        .lock()
        .map_err(|_| "Zoom state is unavailable".to_string())?;
    let next = (*guard * factor).clamp(0.5, 3.0);
    *guard = next;
    win.set_zoom(next).map_err(|e| e.to_string())
}

pub(super) fn reset_zoom(app: &AppHandle, core: &Arc<AppCore>) -> Result<(), String> {
    if let Ok(mut guard) = core.zoom.lock() {
        *guard = 1.0;
    }
    if let Some(win) = app.get_webview_window("main") {
        win.set_zoom(1.0).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 启动本地 AIChat 源码服务器（需要目录内存在 `AIChat.html`）。取消选择不改状态。
pub(super) fn start_local_source(app: &AppHandle, core: &Arc<AppCore>) -> Result<(), String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    let picked = app.dialog().file().blocking_pick_folder();
    let Some(folder) = picked else {
        return Ok(());
    };
    let src_dir = folder.into_path().map_err(|e| e.to_string())?;
    if !src_dir.join("AIChat.html").is_file() {
        app.dialog()
            .message(format!(
                "所选文件夹不包含 AIChat.html：{}",
                src_dir.display()
            ))
            .title("无法使用本地源码服务器")
            .kind(MessageDialogKind::Warning)
            .blocking_show();
        return Err(format!(
            "Missing AIChat entry file: {}",
            src_dir.join("AIChat.html").display()
        ));
    }
    let url = {
        let mut guard = core
            .dev_server
            .lock()
            .map_err(|_| "Local source server lock poisoned")?;
        DevServer::select_source(
            &mut guard,
            &src_dir,
            "AIChat.html",
            &core.profile_dir.join("source-ports.json"),
        )?
    };
    if let Ok(mut entry) = core.entry_url.lock() {
        *entry = url.clone();
    }
    core.local_source_enabled.store(true, Ordering::Relaxed);
    #[cfg(target_os = "macos")]
    super::host_menu::refresh_mac_help(app);
    navigate_main_window(app, core, &url);
    Ok(())
}

/// 切回线上入口：关闭本地 dev server 并重新加载主窗口。
pub(super) fn use_published_site(app: &AppHandle, core: &Arc<AppCore>) {
    if let Ok(mut guard) = core.dev_server.lock() {
        if let Some(mut previous) = guard.take() {
            previous.stop();
        }
    }
    if let Ok(mut entry) = core.entry_url.lock() {
        *entry = ENTRY.to_string();
    }
    core.local_source_enabled.store(false, Ordering::Relaxed);
    #[cfg(target_os = "macos")]
    super::host_menu::refresh_mac_help(app);
    navigate_main_window(app, core, ENTRY);
}

#[cfg(test)]
mod main_page_lifecycle_tests {
    use super::*;
    use crate::files::NativeFiles;
    use serde_json::json;
    use std::fs;
    use uuid::Uuid;

    #[tokio::test]
    async fn only_replacing_the_main_document_invalidates_pet_commands_and_terminals() {
        let root = std::env::temp_dir().join(format!("aichat-page-load-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let files = NativeFiles::new(root.join("grants.json"));
        let terminals = TerminalSessionManager::new(root.join("workspaces"));
        let pet = PetController::new(root.join("pet-prefs.json"));
        let online = json!({
            "version": 1, "context": "old-page", "target": "chat",
            "title": "语音会话", "ready": true, "canCall": true,
            "draft": "保留草稿", "voice": { "active": true, "state": "listening" }
        });
        pet.update_raw_state(online);
        let before = pet.snapshot();
        let session = terminals
            .handle(
                "desktop:main",
                &files,
                "create",
                &json!({ "workspace": "voice-test" }),
            )
            .unwrap();
        let id = session["id"].as_str().unwrap();
        let (command, receiver) = pet
            .begin_command("mute", &json!({ "context": "old-page" }))
            .unwrap();

        // Page completion may follow a valid snapshot/command from the new
        // document; it must not disconnect voice or destroy a live terminal.
        assert!(!handle_main_page_load(
            PageLoadEvent::Finished,
            &terminals,
            &pet
        ));
        assert_eq!(pet.snapshot(), before);
        assert!(terminals
            .handle("desktop:main", &files, "output", &json!({ "id": id }))
            .is_ok());
        assert!(pet.resolve_command(&json!({ "requestId": command["requestId"], "ok": true })));
        pet.wait_for_command(
            command["requestId"].as_str().unwrap(),
            receiver,
            Duration::from_secs(1),
        )
        .await
        .unwrap();

        let (old_command, old_receiver) = pet
            .begin_command("mute", &json!({ "context": "old-page" }))
            .unwrap();
        assert!(handle_main_page_load(
            PageLoadEvent::Started,
            &terminals,
            &pet
        ));
        let offline = pet.snapshot();
        assert_eq!(offline["ready"], false);
        assert_ne!(offline["context"], before["context"]);
        assert_eq!(offline["draft"], "");
        assert_ne!(offline["voice"]["active"], true);
        assert!(terminals
            .handle("desktop:main", &files, "output", &json!({ "id": id }))
            .is_err());
        assert!(pet
            .wait_for_command(
                old_command["requestId"].as_str().unwrap(),
                old_receiver,
                Duration::from_secs(1)
            )
            .await
            .is_err());
        assert!(!pet.resolve_command(&json!({ "requestId": old_command["requestId"], "ok": true })));
        assert!(pet
            .begin_command("call", &json!({ "context": "old-page" }))
            .is_err());

        // Existing Bridge v1 pages restore the pet without any new handshake
        // or server capability. A subsequent Finished must preserve that state.
        pet.update_raw_state(
            json!({ "version": 1, "context": "new-page", "ready": true, "canCall": true }),
        );
        assert!(!handle_main_page_load(
            PageLoadEvent::Finished,
            &terminals,
            &pet
        ));
        assert_eq!(pet.snapshot()["ready"], true);
        assert!(pet
            .begin_command("dictation", &json!({ "context": "new-page" }))
            .is_ok());
        assert!(pet
            .begin_command("call", &json!({ "context": "new-page" }))
            .is_ok());

        terminals.close_all();
        fs::remove_dir_all(root).unwrap();
    }
}
