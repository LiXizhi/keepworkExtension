//! Desktop event delivery to the retained main document.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    webview::{PageLoadEvent, PageLoadPayload},
    AppHandle, Emitter, Manager, WebviewWindow,
};

pub(super) fn broadcast_to_main(app: &AppHandle, event_name: &str, payload: &Value) {
    let _ = app.emit(&format!("aichat-desktop:{event_name}"), payload);
    if let Some(main_win) = app.get_webview_window("main") {
        let detail = json!({
            "event": event_name,
            "payload": payload,
        });
        let js = format!(
            "window.dispatchEvent(new CustomEvent('__aichat_desktop_event__', {{ detail: {detail} }}));"
        );
        let _ = main_win.eval(&js);
    }
}

pub(super) const DEVICE_CONNECT_EVENT: &str = "aichat:device-connect";

pub(super) fn request_device_connection(window: &WebviewWindow, event: &str) -> tauri::Result<()> {
    let event = json!(event);
    window.eval(format!(
        "(() => {{
            const connect = () => window.dispatchEvent(new Event({event}));
            if (document.readyState === 'complete') connect();
            else window.addEventListener('load', connect, {{ once: true }});
        }})();",
    ))
}

pub(super) fn device_connection_on_load(
    connect_device: bool,
    trusted: fn(&str, &url::Url) -> bool,
    event: &'static str,
) -> impl Fn(WebviewWindow, PageLoadPayload<'_>) {
    let pending = AtomicBool::new(connect_device);
    move |window, payload| {
        if payload.event() == PageLoadEvent::Finished
            && trusted(window.label(), payload.url())
            && pending.swap(false, Ordering::Relaxed)
        {
            let _ = request_device_connection(&window, event);
        }
    }
}
