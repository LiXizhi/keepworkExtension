use serde::{Deserialize, Serialize};
use tauri::WebviewWindow;

pub(super) const DISPLAY_UNAVAILABLE: &str = "所选显示器已断开或发生变化，请重新选择。";

#[derive(Deserialize, Serialize)]
pub(in crate::app) struct ScreenshotDisplay {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    pub current: bool,
}

#[cfg(target_os = "macos")]
pub(super) fn list(window: &WebviewWindow) -> Result<Vec<ScreenshotDisplay>, String> {
    extern "C" {
        fn keepwork_list_screenshot_displays(
            native: *mut std::ffi::c_void,
            out: *mut u8,
            capacity: usize,
        ) -> usize;
    }
    let native = window.ns_window().map_err(|error| error.to_string())?;
    let mut bytes = vec![0; 64 * 1024];
    let length =
        unsafe { keepwork_list_screenshot_displays(native, bytes.as_mut_ptr(), bytes.len()) };
    if length == 0 || length > bytes.len() {
        return Err("无法读取显示器列表。".into());
    }
    serde_json::from_slice(&bytes[..length]).map_err(|_| "无法读取显示器列表。".into())
}

#[cfg(windows)]
fn monitor_id(monitor: &tauri::Monitor) -> String {
    let origin = monitor.position();
    let size = monitor.size();
    format!(
        "{},{}:{}x{}:{}",
        origin.x,
        origin.y,
        size.width,
        size.height,
        monitor.name().map(String::as_str).unwrap_or_default()
    )
}

#[cfg(windows)]
pub(super) fn list(window: &WebviewWindow) -> Result<Vec<ScreenshotDisplay>, String> {
    let primary = window
        .primary_monitor()
        .map_err(|error| error.to_string())?;
    let current = window
        .current_monitor()
        .map_err(|error| error.to_string())?;
    let primary_id = primary.as_ref().map(monitor_id);
    let current_id = current.as_ref().map(monitor_id);
    Ok(window
        .available_monitors()
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|monitor| {
            let id = monitor_id(&monitor);
            ScreenshotDisplay {
                primary: primary_id.as_ref() == Some(&id),
                current: current_id.as_ref() == Some(&id),
                id,
                // Win32's device path is for routing. The UI supplies a numbered label.
                name: String::new(),
                width: monitor.size().width,
                height: monitor.size().height,
            }
        })
        .collect())
}

#[cfg(windows)]
pub(super) fn windows_monitor(window: &WebviewWindow, id: &str) -> Result<tauri::Monitor, String> {
    window
        .available_monitors()
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|monitor| monitor_id(monitor) == id)
        .ok_or_else(|| DISPLAY_UNAVAILABLE.into())
}

#[cfg(target_os = "macos")]
pub(super) fn mac_display(id: &str) -> Result<u32, String> {
    id.parse::<u32>()
        .ok()
        .filter(|id| *id != 0)
        .ok_or_else(|| DISPLAY_UNAVAILABLE.into())
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn list(_window: &WebviewWindow) -> Result<Vec<ScreenshotDisplay>, String> {
    Err("当前平台不支持原生桌面截图。".into())
}
