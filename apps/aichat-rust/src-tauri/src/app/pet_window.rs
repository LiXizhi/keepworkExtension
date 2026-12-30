use super::{pet_back_context_matches, AppCore};
use serde_json::Value;
use std::sync::Arc;
use tauri::{Manager, WebviewWindow};
#[cfg(any(target_os = "macos", windows))]
use tauri::{AppHandle, Emitter};

/// Sign-in, pet art and document readiness can arrive in synchronous WebView2
/// callbacks. Post from a worker so Tauri cannot run the builder inline.
#[cfg(windows)]
pub(super) fn queue_visibility_sync(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            super::sync_pet_visibility_on_ui(&app, &app.state::<Arc<AppCore>>());
        });
    });
}

/// WebView2 may process sign-out or visibility changes before build returns.
/// Keep the newly created window hidden if that invalidated the request.
pub(super) fn create_for_presentation(
    core: &AppCore,
    presentation: &super::PetPresentation,
    build: impl FnOnce() -> Option<WebviewWindow>,
) -> Option<WebviewWindow> {
    let was_hidden = core.pet_visibility.temporarily_hidden();
    let window = core.pet_visibility.try_create_window(build)?;
    if core.quitting.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    if !matches!(presentation, super::PetPresentation::Hidden) {
        let hidden_during_build = !was_hidden && core.pet_visibility.temporarily_hidden();
        if hidden_during_build || !super::pet_available(core) || !core.settings().pet_visible {
            return None;
        }
    }
    Some(window)
}

pub(in crate::app) fn pet_is_active(pet: &WebviewWindow) -> tauri::Result<bool> {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn keepwork_pet_is_presented(window: *mut std::ffi::c_void) -> bool;
        }
        Ok(unsafe { keepwork_pet_is_presented(pet.ns_window()?) })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(pet.is_visible()? && !pet.is_minimized()?)
    }
}

#[cfg(windows)]
pub(super) fn foreground_owner() -> usize {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as usize }
}

#[cfg(target_os = "macos")]
pub(super) fn foreground_owner() -> usize {
    extern "C" { fn keepwork_remote_frontmost_pid() -> i32; }
    unsafe { keepwork_remote_frontmost_pid().max(0) as usize }
}

/// Collapse only the foreground conversation. The draft and pet sprite remain available.
#[cfg(any(target_os = "macos", windows))]
pub(in crate::app) fn dismiss_focused_pet_chat(app: &AppHandle) -> bool {
    let core = app.state::<Arc<AppCore>>();
    let Some(pet) = app.get_webview_window("pet") else { return false };
    #[cfg(windows)]
    let Ok(hwnd) = pet.hwnd() else { return false };
    #[cfg(windows)]
    let focused = crate::app::remote_voice_host::window_owns_keyboard(hwnd.0);
    #[cfg(target_os = "macos")]
    let focused = pet.is_focused().unwrap_or(false) && pet_is_active(&pet).unwrap_or(false);
    let snapshot = core.pet.snapshot();
    if snapshot["expanded"] != true
        || !snapshot["permission"].is_null()
        || !snapshot["exitPrompt"].is_null()
        || !snapshot["phoneState"].is_null()
        || !snapshot["remoteDialogue"].is_null()
        || core.remote_voice.dialogue.active()
        || !focused
    {
        return false;
    }
    let collapsed = core.pet.set_expanded(false);
    let _ = app.emit("aichat-desktop:pet-state", &collapsed);
    #[cfg(windows)]
    crate::app::pet_focus_windows::return_focus(hwnd.0);
    #[cfg(target_os = "macos")]
    release_focus(&pet, &snapshot["context"], false);
    true
}

pub(super) fn owns_input(window: &WebviewWindow) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        crate::remote_voice::teacher_keys::is_active()
            || window.hwnd().is_ok_and(|hwnd| unsafe { GetForegroundWindow() == hwnd.0 })
    }
    #[cfg(target_os = "macos")]
    if crate::remote_voice::teacher_keys::is_active() { return true; }
    #[cfg(not(windows))]
    window.is_focused().unwrap_or(false)
}

fn can_release(snapshot: &Value, context: &Value, after_reply: bool) -> bool {
    pet_back_context_matches(snapshot, context)
        && snapshot["expanded"] == false
        && snapshot["phoneState"].is_null()
        && snapshot["remoteDialogue"].is_null()
        && (!after_reply || (snapshot["voice"]["active"] != true
            && snapshot["dictating"] != true
            && !matches!(snapshot["petSpeech"]["state"].as_str(), Some("waiting" | "speaking" | "paused"))))
}

/// Check again on the UI thread. A new editor, call or prompt can supersede a
/// playback completion while the renderer's IPC is queued.
pub(super) fn release_focus(window: &WebviewWindow, context: &Value, after_reply: bool) {
    let core = window.state::<Arc<AppCore>>();
    if !can_release(&core.pet.snapshot(), context, after_reply)
        || core.remote_voice.dialogue.active()
        || core.pet_menu.is_showing()
        || !pet_is_active(window).unwrap_or(false)
    {
        return;
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        use crate::remote_voice::teacher_keys as keys;
        if after_reply && keys::menu_open() {
            return;
        }
        if keys::is_active() {
            keys::dismiss();
            super::broadcast_pet_state(window.app_handle(), &core);
        }
        #[cfg(windows)]
        if let Ok(hwnd) = window.hwnd() {
            crate::app::pet_focus_windows::return_focus(hwnd.0);
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(native) = window.ns_window() {
        extern "C" {
            fn keepwork_pet_release_focus(window: *mut std::ffi::c_void);
        }
        unsafe { keepwork_pet_release_focus(native) };
    }
}

pub(super) async fn request_release(
    window: WebviewWindow,
    context: Value,
    after_reply: bool,
) -> Result<(), String> {
    let (done, result) = tokio::sync::oneshot::channel();
    let app = window.app_handle().clone();
    crate::app::main_window::run_on_window_thread(&app, move || {
        release_focus(&window, &context, after_reply);
        let _ = done.send(());
    })
    .map_err(|error| error.to_string())?;
    result.await.map_err(|_| "桌宠窗口已关闭".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn delayed_playback_cannot_release_a_new_editor_prompt_or_call() {
        let context = json!("lesson");
        let mut snapshot = json!({"context": context, "expanded": false, "petSpeech":{"state":"ended"}});
        assert!(can_release(&snapshot, &context, true));
        assert!(!can_release(&snapshot, &json!("other"), true));
        for (key, value) in [
            ("expanded", json!(true)),
            ("permission", json!({})),
            ("exitPrompt", json!({})),
            ("phoneState", json!("active")),
            ("remoteDialogue", json!({})),
            ("dictating", json!(true)),
            ("voice", json!({"active": true})),
        ] {
            let mut next = snapshot.clone();
            next[key] = value;
            assert!(!can_release(&next, &context, true), "{key}");
        }
        for state in ["waiting", "speaking", "paused"] {
            snapshot["petSpeech"]["state"] = json!(state);
            assert!(!can_release(&snapshot, &context, true));
            assert!(can_release(&snapshot, &context, false));
        }
    }
}

// Windows visibility and hit testing share one native path. Tao's style
// updates otherwise use its cached visibility and can activate the window.
#[cfg(windows)]
pub(super) fn set_pet_pointer_passthrough(window: &WebviewWindow, passthrough: bool) -> tauri::Result<()> {
    use windows_sys::Win32::{
        Foundation::{GetLastError, SetLastError},
        UI::WindowsAndMessaging::{
            GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_EXSTYLE, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYERED, WS_EX_TRANSPARENT,
        },
    };
    let hwnd = window.hwnd()?.0;
    unsafe {
        let styles = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let mask = (WS_EX_TRANSPARENT | WS_EX_LAYERED) as i32;
        let next = if passthrough {
            styles | mask
        } else {
            styles & !mask
        };
        if next != styles {
            SetLastError(0);
            if SetWindowLongW(hwnd, GWL_EXSTYLE, next) == 0 && GetLastError() != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            if SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            ) == 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn set_pet_pointer_passthrough(window: &WebviewWindow, passthrough: bool) -> tauri::Result<()> {
    window.set_ignore_cursor_events(passthrough)
}

pub(super) fn present_pet_window(window: &WebviewWindow, activate: bool) -> tauri::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            SWP_SHOWWINDOW, SW_SHOW,
        };
        let hwnd = window.hwnd()?.0;
        unsafe {
            if activate {
                ShowWindow(hwnd, SW_SHOW);
            } else if SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            ) == 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        if !activate {
            extern "C" {
                fn keepwork_show_pet_without_activation(window: *mut std::ffi::c_void);
            }
            unsafe { keepwork_show_pet_without_activation(window.ns_window()?) };
            return Ok(());
        }
        let _ = activate;
        window.show()
    }
}
