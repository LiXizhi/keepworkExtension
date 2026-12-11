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

pub(super) fn observe(pet: HWND) {
    const ID: usize = 0x4b575046;
    unsafe extern "system" fn activation(
        pet: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        match message {
            WM_MOUSEACTIVATE => remember_foreground(pet),
            WM_ACTIVATE if wparam & 0xffff == WA_INACTIVE as usize => PREVIOUS.set(None),
            WM_ACTIVATE if PREVIOUS.get().is_none() && lparam as HWND != pet => {
                PREVIOUS.set(WindowIdentity::visible(lparam as HWND));
            }
            WM_NCDESTROY => {
                PREVIOUS.set(None);
                RemoveWindowSubclass(pet, Some(activation), ID);
            }
            _ => {}
        }
        DefSubclassProc(pet, message, wparam, lparam)
    }
    unsafe {
        SetWindowSubclass(pet, Some(activation), ID, 0);
    }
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
