//! Native primary mouse button state for pet dragging.

#[cfg(target_os = "macos")]
#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const std::ffi::c_char) -> *mut std::ffi::c_void;
    fn sel_registerName(name: *const std::ffi::c_char) -> *mut std::ffi::c_void;
    fn objc_msgSend();
}

#[cfg(target_os = "windows")]
#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(vkey: i32) -> i16;
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn primary_button_from_macos_mask(buttons: usize) -> bool {
    buttons & 1 != 0
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn primary_button_from_windows_state(state: i16) -> bool {
    (state as u16) & 0x8000 != 0
}

pub(super) fn primary_button_down() -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe {
            let class = objc_getClass(c"NSEvent".as_ptr());
            let sel = sel_registerName(c"pressedMouseButtons".as_ptr());
            if class.is_null() || sel.is_null() {
                return true;
            }
            let send: unsafe extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void) -> usize =
                std::mem::transmute(objc_msgSend as *const ());
            primary_button_from_macos_mask(send(class, sel))
        }
    }
    #[cfg(target_os = "windows")]
    {
        unsafe { primary_button_from_windows_state(GetAsyncKeyState(0x01)) }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        true
    }
}
