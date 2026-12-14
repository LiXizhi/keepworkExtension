//! Non-macOS compile stub for `macos_control`. Keeps Windows / Win7 / Linux
//! builds completely free of Apple frameworks while returning explicit
//! capability-negotiated errors if called.

use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct TccStatus {
    pub screen_recording: bool,
    pub accessibility: bool,
}

#[derive(Debug, Clone)]
pub struct CapturedScreenshot {
    pub jpeg_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub logical_width: u32,
    pub logical_height: u32,
}

pub fn is_supported() -> bool {
    false
}

pub fn tcc_status() -> TccStatus {
    TccStatus {
        screen_recording: false,
        accessibility: false,
    }
}

pub fn check_escape_or_corner() -> Option<&'static str> {
    None
}

pub fn set_control_banner(_visible: bool, _text: &str) {}

pub fn capture_primary_jpeg(
    _max_width: u32,
    _quality: f32,
    _cap: usize,
) -> Result<CapturedScreenshot, String> {
    Err("macOS native screenshot control is unavailable on this platform".into())
}

pub fn list_running_apps() -> Result<Value, String> {
    Err("mac_apps is only supported on macOS".into())
}

pub fn frontmost_app() -> Value {
    json!({ "bundleId": "", "name": "", "pid": 0 })
}

pub fn open_or_focus_app(_query: &str, _allow_launch: bool) -> Result<Value, String> {
    Err("mac_apps is only supported on macOS".into())
}

pub fn quit_app(_query: &str) -> Result<Value, String> {
    Err("mac_apps is only supported on macOS".into())
}

pub fn run_shortcut(_name: &str, _input: Option<&str>) -> Result<Value, String> {
    Err("macOS Shortcuts is only supported on macOS".into())
}

pub fn ax_snapshot(_pid: i32, _max_depth: i32, _max_nodes: i32) -> Result<Value, String> {
    Err("mac_ui (AXUIElement) is only supported on macOS".into())
}

pub fn ax_perform(
    _pid: i32,
    _path_id: &str,
    _action: &str,
    _value: Option<&str>,
) -> Result<Value, String> {
    Err("mac_ui (AXUIElement) is only supported on macOS".into())
}

pub fn input_click(_x: f64, _y: f64, _button: i32, _clicks: i32) -> Result<(), String> {
    Err("macOS computer_use input is only supported on macOS".into())
}

pub fn input_scroll(_x: f64, _y: f64, _dx: i32, _dy: i32) -> Result<(), String> {
    Err("macOS computer_use input is only supported on macOS".into())
}

pub fn input_drag(_x1: f64, _y1: f64, _x2: f64, _y2: f64) -> Result<(), String> {
    Err("macOS computer_use input is only supported on macOS".into())
}

pub fn input_key_chord(_key: &str, _modifiers: &[String]) -> Result<(), String> {
    Err("macOS computer_use input is only supported on macOS".into())
}

pub fn input_paste_text(_text: &str) -> Result<(), String> {
    Err("macOS computer_use input is only supported on macOS".into())
}
