use tauri::WebviewWindow;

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
