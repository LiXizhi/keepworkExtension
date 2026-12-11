//! Remember the foreground window for one activation of the pet canvas.
use std::cell::Cell;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
    ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE, WA_INACTIVE, WM_ACTIVATE, WM_MOUSEACTIVATE,
    WM_NCDESTROY,
};

#[derive(Clone, Copy, PartialEq)]
struct WindowIdentity {
    hwnd: HWND,
    process: u32,
    thread: u32,
}

impl WindowIdentity {
    fn visible(hwnd: HWND) -> Option<Self> {
        unsafe {
            if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return None;
            }
            let mut process = 0;
            let thread = GetWindowThreadProcessId(hwnd, &mut process);
            (thread != 0).then_some(Self {
                hwnd,
                process,
                thread,
            })
        }
    }
}

// All reads and writes occur on the thread that owns the single pet window.
thread_local! {
    static PREVIOUS: Cell<Option<WindowIdentity>> = const { Cell::new(None) };
}

pub(super) fn remember_foreground(pet: HWND) {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground != pet {
        PREVIOUS.set(WindowIdentity::visible(foreground));
    }
}

pub(super) fn observe(pet: HWND, app: &tauri::AppHandle) {
    const ID: usize = 0x4b575046;
    unsafe extern "system" fn activation(
        pet: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        app_ptr: usize,
    ) -> LRESULT {
        match message {
            WM_MOUSEACTIVATE => remember_foreground(pet),
            WM_ACTIVATE if wparam & 0xffff == WA_INACTIVE as usize => {
                PREVIOUS.set(None);
                // WebView2 moves focus among child HWNDs while the pet still owns the keyboard.
                // Only deactivating the top-level pet window should collapse its editor.
                let app = &*(app_ptr as *const tauri::AppHandle);
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    super::pet_host::collapse_pet_editor_on_blur(app);
                }));
            }
            WM_ACTIVATE if PREVIOUS.get().is_none() && lparam as HWND != pet => {
                PREVIOUS.set(WindowIdentity::visible(lparam as HWND));
            }
            WM_NCDESTROY => {
                PREVIOUS.set(None);
                RemoveWindowSubclass(pet, Some(activation), ID);
                drop(Box::from_raw(app_ptr as *mut tauri::AppHandle));
            }
            _ => {}
        }
        DefSubclassProc(pet, message, wparam, lparam)
    }
    unsafe {
        let app_ptr = Box::into_raw(Box::new(app.clone()));
        if SetWindowSubclass(pet, Some(activation), ID, app_ptr as usize) == 0 {
            drop(Box::from_raw(app_ptr));
        }
    }
}

/// WebView2 can report the old DOM focus for a few frames after its HWND has activated.
/// Poll the bound editor without replaying the press, moving foreground focus, or opening it again.
pub(super) fn confirm_recording_focus(
    pet: tauri::WebviewWindow,
    hwnd: usize,
    page: &serde_json::Value,
    press: u64,
    context: &serde_json::Value,
    binding: tokio::sync::oneshot::Receiver<bool>,
) -> tokio::sync::oneshot::Receiver<bool> {
    use std::time::Duration;
    use tokio::sync::oneshot;

    let script = format!(r#"(() => {{
        if (window !== window.top || location.href !== {page}) return false;
        const detail = {{press: {press}, context: {context}, ready: false}};
        const unbound = window.dispatchEvent(new CustomEvent('aichat:remote-voice-focus-check',
            {{detail, cancelable: true}}));
        return unbound ? false : detail.ready ? true : null;
    }})()"#);
    let (mut reply, focus) = oneshot::channel();
    tauri::async_runtime::spawn(async move {
        let check = async {
            if binding.await != Ok(true) { return false; }
            loop {
                if unsafe { GetForegroundWindow() } as usize != hwnd { return false; }
                let (send, mut result) = tokio::sync::mpsc::channel(1);
                if pet.eval_with_callback(&script, move |value| { let _ = send.try_send(value); }).is_err() {
                    return false;
                }
                match result.recv().await.as_deref() {
                    Some("true") if super::remote_voice_host::window_owns_keyboard(hwnd as HWND) => return true,
                    Some("true" | "null") => tokio::time::sleep(Duration::from_millis(16)).await,
                    _ => return false,
                }
            }
        };
        tokio::select! {
            _ = reply.closed() => {},
            result = tokio::time::timeout(Duration::from_millis(900), check) => {
                let _ = reply.send(result.unwrap_or(false));
            }
        }
    });
    focus
}

pub(super) fn return_focus(pet: HWND) {
    unsafe {
        if GetForegroundWindow() != pet {
            return;
        }
        if let Some(previous) = PREVIOUS.take() {
            if WindowIdentity::visible(previous.hwnd) == Some(previous)
                && SetForegroundWindow(previous.hwnd) != 0
            {
                return;
            }
        }
        // The old window may have closed. Yield activation to Windows and
        // re-show the collapsed pet canvas without taking the keyboard back.
        if GetForegroundWindow() == pet {
            ShowWindow(pet, SW_HIDE);
            ShowWindow(pet, SW_SHOWNOACTIVATE);
        }
    }
}
