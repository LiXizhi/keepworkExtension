//! Document-bound screenshot capture and presentation for the native desktop bridge.
use base64::Engine;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, WebviewWindow};

use super::{launch::trusted_main_document_origin, state::AppCore};

const MAX_JPEG: usize = 3 * 1024 * 1024;
#[derive(Default)]
pub(super) struct ScreenshotAccess {
    busy: tokio::sync::Mutex<()>,
    presentation: Mutex<Option<Presentation>>,
}

struct Presentation {
    document: String,
    id: String,
    entered_fullscreen: bool,
    was_always_on_top: bool,
}

impl Presentation {
    fn restore(self, window: &WebviewWindow) {
        if self.entered_fullscreen {
            let _ = window.set_simple_fullscreen(false);
        }
        let _ = window.set_always_on_top(self.was_always_on_top);
    }
}

pub(super) fn close_screenshot_presentation(app: &AppHandle) {
    let (Some(access), Some(window)) = (
        app.try_state::<ScreenshotAccess>(),
        app.get_webview_window("main"),
    ) else {
        return;
    };
    let mut presentation = access.presentation.lock().unwrap();
    if let Some(current) = presentation.take() {
        current.restore(&window);
    }
}

// Old pages may still call the removed permission API. Its response describes
// the current capture policy without restoring any per-origin preference.
fn legacy_permission_status(pending: bool) -> Value {
    json!({"alwaysAllowScreenshots":true,"pending":pending,"screenshotPolicy":"computer-use"})
}

struct Caller {
    app: AppHandle,
    window: WebviewWindow,
    document: String,
    origin: String,
}
impl Caller {
    fn bind(window: WebviewWindow, document: String, token: &str) -> Result<Self, String> {
        let app = window.app_handle().clone();
        let origin = {
            let core = app.state::<Arc<AppCore>>();
            let origin = trusted_main_document_origin(&window, &core)?;
            let mut intents = core.launch_intents.lock().unwrap();
            intents.authenticate(token)?;
            intents.bind_document(&document, &origin)?;
            origin
        };
        Ok(Self {
            app,
            window,
            document,
            origin,
        })
    }
    fn validate(&self) -> Result<(), String> {
        let core = self.app.state::<Arc<AppCore>>();
        if core.quitting.load(std::sync::atomic::Ordering::Acquire)
            || trusted_main_document_origin(&self.window, &core)? != self.origin
            || !core
                .launch_intents
                .lock()
                .unwrap()
                .current_document(&self.document, &self.origin)
        {
            return Err("原截图页面已关闭或重新加载。".into());
        }
        Ok(())
    }
}

#[tauri::command]
pub(super) async fn desktop_present_screenshot_editor(
    window: WebviewWindow,
    document: String,
    token: String,
    id: String,
    active: bool,
) -> Result<bool, String> {
    if !cfg!(any(target_os = "macos", windows))
        || id.len() != 36
        || !id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
    {
        return Ok(false);
    }
    let caller = Caller::bind(window, document, &token)?;
    let app = caller.app.clone();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    super::main_window::run_on_window_thread(&app, move || {
        let _ = sender.send(present_on_window_thread(&caller, id, active));
    })
    .map_err(|error| error.to_string())?;
    receiver.await.map_err(|error| error.to_string())?
}

fn present_on_window_thread(caller: &Caller, id: String, active: bool) -> Result<bool, String> {
    caller.validate()?;
    let access = caller.app.state::<ScreenshotAccess>();
    let mut presentation = access.presentation.lock().unwrap();
    if let Some(current) = presentation.as_ref() {
        if current.document != caller.document || current.id != id {
            return Ok(false);
        }
        if !active {
            presentation.take().unwrap().restore(&caller.window);
        }
        return Ok(true);
    }
    let window = &caller.window;
    if !active || !window.is_focused().unwrap_or(false) {
        return Ok(false);
    }
    let (Some(primary), Some(current)) = (
        window
            .primary_monitor()
            .map_err(|error| error.to_string())?,
        window
            .current_monitor()
            .map_err(|error| error.to_string())?,
    ) else {
        return Ok(false);
    };
    let fullscreen = window.is_fullscreen().map_err(|error| error.to_string())?;
    // Simple fullscreen on macOS uses the window's current display. Preserve
    // the user's Space and geometry if the app is on another display.
    if primary.position() != current.position() && (cfg!(target_os = "macos") || fullscreen) {
        return Ok(false);
    }
    let was_always_on_top = window
        .is_always_on_top()
        .map_err(|error| error.to_string())?;
    window
        .set_always_on_top(true)
        .map_err(|error| error.to_string())?;
    if !fullscreen {
        #[cfg(windows)]
        let result = window.set_fullscreen_on_monitor(primary.position().cast());
        #[cfg(not(windows))]
        let result = window.set_simple_fullscreen(true);
        if let Err(error) = result {
            let _ = window.set_always_on_top(was_always_on_top);
            return Err(error.to_string());
        }
    }
    *presentation = Some(Presentation {
        document: caller.document.clone(),
        id,
        entered_fullscreen: !fullscreen,
        was_always_on_top,
    });
    Ok(true)
}

#[tauri::command]
pub(super) async fn desktop_get_screenshot_permission(
    window: WebviewWindow,
    document: String,
    token: String,
) -> Result<Value, String> {
    let caller = Caller::bind(window, document, &token)?;
    caller.validate()?;
    let access = caller.app.state::<ScreenshotAccess>();
    let busy = access.busy.try_lock().is_err();
    Ok(legacy_permission_status(busy))
}

// Compatibility no-op. The computer_use tool is the screenshot permission.
#[tauri::command]
pub(super) async fn desktop_set_screenshot_permission(
    window: WebviewWindow,
    document: String,
    token: String,
    enabled: bool,
) -> Result<Value, String> {
    let _ = enabled;
    desktop_get_screenshot_permission(window, document, token).await
}

pub(super) struct Shot {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}
impl Shot {
    fn validate(&self) -> Result<(), String> {
        if self.width == 0
            || self.height == 0
            || self.jpeg.len() > MAX_JPEG
            || !self.jpeg.starts_with(&[0xff, 0xd8])
            || !self.jpeg.ends_with(&[0xff, 0xd9])
        {
            return Err("主屏幕截图无效或超过 3 MiB。".into());
        }
        Ok(())
    }

    fn response(self) -> Result<Value, String> {
        self.validate()?;
        let info = json!({"action":"screenshot","inputSent":false,"width":self.width,"height":self.height,
            "capturedAt":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "warning":"Unmasked primary desktop. Coordinates use this image pixel grid."});
        Ok(
            json!({"content":[{"type":"text","text":info.to_string()},{"type":"image","mimeType":"image/jpeg","data":base64::engine::general_purpose::STANDARD.encode(self.jpeg)}]}),
        )
    }
}

pub(super) fn capture_primary_jpeg() -> Result<Vec<u8>, String> {
    let shot = capture()?;
    shot.validate()?;
    Ok(shot.jpeg)
}

#[tauri::command]
pub(super) async fn desktop_capture_screenshot(
    window: WebviewWindow,
    document: String,
    token: String,
    full_access: Option<bool>,
) -> Result<Value, String> {
    let caller = Caller::bind(window, document, &token)?;
    let access = caller.app.state::<ScreenshotAccess>();
    let _active = access
        .busy
        .try_lock()
        .map_err(|_| "已有桌面截图请求正在处理。")?;
    // Accepted for older pages. Screenshot access no longer depends on a
    // conversation's approval mode or a stored per-origin permission file.
    let _ = full_access;
    caller.validate()?;
    let result = tauri::async_runtime::spawn_blocking(|| capture()?.response())
        .await
        .map_err(|_| "无法截取主屏幕。")??;
    caller.validate()?;
    Ok(result)
}

#[cfg(target_os = "macos")]
fn capture() -> Result<Shot, String> {
    extern "C" {
        fn keepwork_capture_primary(
            out: *mut u8,
            capacity: usize,
            length: *mut usize,
            width: *mut u32,
            height: *mut u32,
        ) -> i32;
    }
    let mut jpeg = vec![0; MAX_JPEG];
    let (mut length, mut width, mut height) = (0, 0, 0);
    match unsafe { keepwork_capture_primary(jpeg.as_mut_ptr(),jpeg.len(),&mut length,&mut width,&mut height) } {
        0 if length<=jpeg.len() => { jpeg.truncate(length); Ok(Shot{width,height,jpeg}) }
        1 => Err("请在 macOS 系统设置 → 隐私与安全性 → 屏幕与系统录音中允许 Keepwork 截图，然后重新打开应用。".into()),
        2 => Err("主屏幕截图超过 3 MiB 或尺寸过大。".into()),
        3 => Err("等待 macOS 截屏超时，请重试。".into()),
        _ => Err("macOS 未返回有效的主屏幕截图。请检查屏幕录制权限。".into()),
    }
}
#[cfg(windows)]
#[path = "screenshot_windows.rs"]
mod win;
#[cfg(windows)]
use win::capture;
#[cfg(not(any(windows, target_os = "macos")))]
fn capture() -> Result<Shot, String> {
    Err("当前平台不支持原生桌面截图。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removed_permission_api_reports_tool_policy_without_an_origin_preference() {
        for pending in [false, true] {
            let value = legacy_permission_status(pending);
            assert_eq!(value["alwaysAllowScreenshots"], true);
            assert_eq!(value["pending"], pending);
            assert_eq!(value["screenshotPolicy"], "computer-use");
        }
    }
    #[cfg(all(target_os = "macos", feature = "dev-bins"))]
    #[test]
    fn authored_retina_pixels_return_in_the_native_mcp_image() {
        extern "C" {
            fn keepwork_synthetic_screenshot(
                out: *mut u8,
                capacity: usize,
                length: *mut usize,
            ) -> i32;
        }
        let mut jpeg = vec![0; MAX_JPEG];
        let mut length = 0;
        assert_eq!(
            unsafe { keepwork_synthetic_screenshot(jpeg.as_mut_ptr(), jpeg.len(), &mut length) },
            0
        );
        jpeg.truncate(length);
        let result = Shot {
            width: 16,
            height: 12,
            jpeg,
        }
        .response()
        .unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(result["content"][1]["data"].as_str().unwrap())
            .unwrap();
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .unwrap()
            .into_rgb8();
        assert_eq!(image.dimensions(), (16, 12));
        let [r, g, b] = image.get_pixel(8, 6).0;
        assert!(r > 245 && g < 8 && b < 8, "encoded pixel {r} {g} {b}");
    }
    #[test]
    #[cfg(windows)]
    #[ignore = "captures the interactive Windows desktop in memory"]
    fn windows_primary_capture_returns_decodable_mcp_image_without_input() {
        let result = capture().unwrap().response().unwrap();
        let info: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(info["inputSent"], false);
        let block = &result["content"][1];
        assert_eq!(block["mimeType"], "image/jpeg");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(block["data"].as_str().unwrap())
            .unwrap();
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).unwrap();
        assert_eq!(info["width"], image.width());
        assert_eq!(info["height"], image.height());
    }
    #[test]
    fn image_contract_bounds_and_labels_pixels() {
        let shot = |jpeg| Shot {
            width: 800,
            height: 600,
            jpeg,
        };
        assert!(shot(vec![0; MAX_JPEG + 1]).response().is_err());
        assert!(shot(vec![]).response().is_err());
        let result = shot(vec![0xff, 0xd8, 0xff, 0xd9]).response().unwrap();
        let info: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(info["inputSent"], false);
        assert_eq!(info["width"], 800);
        assert_eq!(result["content"][1]["mimeType"], "image/jpeg");
    }
}
