//! Safe Rust FFI wrappers around `macos_bridge.m` (compiled only on macOS).

use serde_json::{json, Value};
use std::ffi::{c_char, c_int, CStr, CString};
use std::process::Command;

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

extern "C" {
    fn kw_mac_free_str(ptr: *mut c_char);
    fn kw_mac_tcc_status(screen_recording: *mut c_int, accessibility: *mut c_int);
    fn kw_mac_check_escape_or_corner() -> c_int;
    fn kw_mac_capture_primary_jpeg(
        max_width: u32,
        quality: f32,
        out: *mut u8,
        capacity: usize,
        out_len: *mut usize,
        out_w: *mut u32,
        out_h: *mut u32,
        logical_w: *mut u32,
        logical_h: *mut u32,
    ) -> c_int;
    fn kw_mac_list_running_apps_json() -> *mut c_char;
    fn kw_mac_frontmost_app_json() -> *mut c_char;
    fn kw_mac_focus_or_open_app(query_utf8: *const c_char, allow_launch: c_int) -> c_int;
    fn kw_mac_ax_snapshot_json(pid: c_int, max_depth: c_int, max_nodes: c_int) -> *mut c_char;
    fn kw_mac_ax_perform(
        pid: c_int,
        path_id: *const c_char,
        action_utf8: *const c_char,
        value_utf8: *const c_char,
    ) -> c_int;
    fn kw_mac_input_click(x: f64, y: f64, button: c_int, clicks: c_int) -> c_int;
    fn kw_mac_input_scroll(x: f64, y: f64, dx: i32, dy: i32) -> c_int;
    fn kw_mac_input_drag(x1: f64, y1: f64, x2: f64, y2: f64) -> c_int;
    fn kw_mac_input_key_chord(keycode: u16, modifiers: u64) -> c_int;
    fn kw_mac_input_paste_text(utf8: *const c_char) -> c_int;
    fn kw_mac_banner_set(visible: c_int, text_utf8: *const c_char);
}

unsafe fn take_c_json(ptr: *mut c_char) -> Option<Value> {
    if ptr.is_null() {
        return None;
    }
    let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    kw_mac_free_str(ptr);
    serde_json::from_str(&text).ok()
}

pub fn is_supported() -> bool {
    true
}

pub fn tcc_status() -> TccStatus {
    let mut sr: c_int = 0;
    let mut ax: c_int = 0;
    unsafe { kw_mac_tcc_status(&mut sr, &mut ax) };
    TccStatus {
        screen_recording: sr != 0,
        accessibility: ax != 0,
    }
}

pub fn check_escape_or_corner() -> Option<&'static str> {
    match unsafe { kw_mac_check_escape_or_corner() } {
        1 => Some("Mac 端按下了 Esc 急停键"),
        2 => Some("Mac 鼠标移入左上角急停区"),
        _ => None,
    }
}

pub fn set_control_banner(visible: bool, text: &str) {
    if let Ok(cstr) = CString::new(text) {
        unsafe { kw_mac_banner_set(if visible { 1 } else { 0 }, cstr.as_ptr()) };
    }
}

pub fn capture_primary_jpeg(
    max_width: u32,
    quality: f32,
    cap: usize,
) -> Result<CapturedScreenshot, String> {
    let clamped_cap = cap.clamp(16 * 1024, 3 * 1024 * 1024);
    let mut buf = vec![0u8; clamped_cap];
    let mut out_len: usize = 0;
    let mut out_w: u32 = 0;
    let mut out_h: u32 = 0;
    let mut logical_w: u32 = 0;
    let mut logical_h: u32 = 0;
    let rc = unsafe {
        kw_mac_capture_primary_jpeg(
            max_width,
            quality,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out_len,
            &mut out_w,
            &mut out_h,
            &mut logical_w,
            &mut logical_h,
        )
    };
    match rc {
        0 => {
            buf.truncate(out_len);
            Ok(CapturedScreenshot {
                jpeg_bytes: buf,
                width: out_w,
                height: out_h,
                logical_width: logical_w,
                logical_height: logical_h,
            })
        }
        1 => Err("缺少 macOS「屏幕录制」权限，请在系统设置 → 隐私与安全性 → 屏幕录制中允许白饭军团或宿主终端".into()),
        3 => Err("屏幕截图超时".into()),
        5 => Err("截图压缩后仍超出大小上限".into()),
        code => Err(format!("屏幕截图失败（code={code}）")),
    }
}

pub fn list_running_apps() -> Result<Value, String> {
    unsafe { take_c_json(kw_mac_list_running_apps_json()) }
        .ok_or_else(|| "无法读取运行中的应用列表".into())
}

pub fn frontmost_app() -> Value {
    unsafe { take_c_json(kw_mac_frontmost_app_json()) }
        .unwrap_or_else(|| json!({ "bundleId": "", "name": "", "pid": 0 }))
}

pub fn open_or_focus_app(query: &str, allow_launch: bool) -> Result<Value, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 200 || trimmed.contains('\0') {
        return Err("无效的应用名称或 Bundle ID".into());
    }
    let cquery = CString::new(trimmed).map_err(|_| "无效的应用名称".to_string())?;
    let rc = unsafe { kw_mac_focus_or_open_app(cquery.as_ptr(), if allow_launch { 1 } else { 0 }) };
    if rc > 0 {
        return Ok(json!({ "ok": true, "app": trimmed, "pid": rc, "launched": false }));
    }
    if !allow_launch {
        return Err(format!("未找到正在运行的应用：{trimmed}"));
    }
    // Fallback to `/usr/bin/open -a <name>` using argv (never shell-interpolated).
    let output = Command::new("/usr/bin/open")
        .arg("-a")
        .arg(trimmed)
        .output()
        .map_err(|e| format!("无法启动应用 {trimmed}: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("未能打开应用：{trimmed}")
        } else {
            format!("未能打开应用 {trimmed}: {stderr}")
        });
    }
    Ok(json!({ "ok": true, "app": trimmed, "launched": true }))
}

pub fn quit_app(query: &str) -> Result<Value, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 200 || trimmed.contains('\0') {
        return Err("无效的应用名称".into());
    }
    // Pass target app name strictly via AppleScript argv, never string interpolation.
    let script =
        "on run argv\nset targetApp to item 1 of argv\ntell application targetApp to quit\nend run";
    let output = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .arg("--")
        .arg(trimmed)
        .output()
        .map_err(|e| format!("无法退出应用 {trimmed}: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("退出应用 {trimmed} 失败: {stderr}"));
    }
    Ok(json!({ "ok": true, "app": trimmed, "quit": true }))
}

pub fn run_shortcut(name: &str, input: Option<&str>) -> Result<Value, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 200 {
        return Err("快捷指令名称不能为空".into());
    }
    let mut cmd = Command::new("/usr/bin/shortcuts");
    cmd.arg("run").arg(trimmed);
    if let Some(text) = input.filter(|s| !s.is_empty()) {
        // Pipe input cleanly via stdin? shortcuts CLI accepts `--input-path -` only on newer macOS,
        // so pass via a short-lived private temp file or no-input execution.
        let tmp = std::env::temp_dir().join(format!(
            "kw-shortcut-{}-{}.txt",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&tmp, text).map_err(|e| format!("准备快捷指令输入失败: {e}"))?;
        let out = cmd.arg("--input-path").arg(&tmp).output();
        let _ = std::fs::remove_file(&tmp);
        let output = out.map_err(|e| format!("执行快捷指令失败: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "快捷指令执行失败: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        return Ok(json!({
            "ok": true,
            "shortcut": trimmed,
            "stdout": String::from_utf8_lossy(&output.stdout).trim(),
        }));
    }
    let output = cmd.output().map_err(|e| format!("执行快捷指令失败: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "快捷指令执行失败: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(json!({
        "ok": true,
        "shortcut": trimmed,
        "stdout": String::from_utf8_lossy(&output.stdout).trim(),
    }))
}

pub fn ax_snapshot(pid: i32, max_depth: i32, max_nodes: i32) -> Result<Value, String> {
    let status = tcc_status();
    if !status.accessibility {
        return Err("缺少 macOS「辅助功能」权限，请在系统设置 → 隐私与安全性 → 辅助功能中允许白饭军团或宿主终端".into());
    }
    unsafe { take_c_json(kw_mac_ax_snapshot_json(pid, max_depth, max_nodes)) }
        .ok_or_else(|| "无法读取当前活动窗口的辅助功能控件树".into())
}

pub fn ax_perform(
    pid: i32,
    path_id: &str,
    action: &str,
    value: Option<&str>,
) -> Result<Value, String> {
    let cpath = CString::new(path_id).map_err(|_| "无效的控件路径 ID".to_string())?;
    let cact = CString::new(action).map_err(|_| "无效的控件动作".to_string())?;
    let cval = match value {
        Some(v) => Some(CString::new(v).map_err(|_| "输入文本包含非法空字符".to_string())?),
        None => None,
    };
    let rc = unsafe {
        kw_mac_ax_perform(
            pid,
            cpath.as_ptr(),
            cact.as_ptr(),
            cval.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
        )
    };
    match rc {
        0 => Ok(json!({ "ok": true, "pathId": path_id, "action": action })),
        1 => Err("缺少 macOS「辅助功能」权限".into()),
        4 => Err(format!(
            "找不到控件路径 {path_id}，界面可能已变化，请重新获取控件树"
        )),
        5 => Err("安全策略禁止自动读取或写入密码/敏感输入框".into()),
        code => Err(format!("控件动作执行失败（code={code}）")),
    }
}

pub fn input_click(x: f64, y: f64, button: i32, clicks: i32) -> Result<(), String> {
    match unsafe { kw_mac_input_click(x, y, button, clicks) } {
        0 => Ok(()),
        1 => Err("缺少 macOS「辅助功能」权限".into()),
        2 => Err("点击坐标位于左上角急停区，已拒绝".into()),
        code => Err(format!("鼠标点击失败（code={code}）")),
    }
}

pub fn input_scroll(x: f64, y: f64, dx: i32, dy: i32) -> Result<(), String> {
    match unsafe { kw_mac_input_scroll(x, y, dx, dy) } {
        0 => Ok(()),
        1 => Err("缺少 macOS「辅助功能」权限".into()),
        code => Err(format!("鼠标滚轮滚动失败（code={code}）")),
    }
}

pub fn input_drag(x1: f64, y1: f64, x2: f64, y2: f64) -> Result<(), String> {
    match unsafe { kw_mac_input_drag(x1, y1, x2, y2) } {
        0 => Ok(()),
        1 => Err("缺少 macOS「辅助功能」权限".into()),
        2 => Err("拖拽坐标位于左上角急停区，已拒绝".into()),
        code => Err(format!("鼠标拖拽失败（code={code}）")),
    }
}

pub fn mac_keycode_for_name(name: &str) -> Option<u16> {
    match name.trim().to_lowercase().as_str() {
        "a" => Some(0),
        "s" => Some(1),
        "d" => Some(2),
        "f" => Some(3),
        "h" => Some(4),
        "g" => Some(5),
        "z" => Some(6),
        "x" => Some(7),
        "c" => Some(8),
        "v" => Some(9),
        "b" => Some(11),
        "q" => Some(12),
        "w" => Some(13),
        "e" => Some(14),
        "r" => Some(15),
        "y" => Some(16),
        "t" => Some(17),
        "1" => Some(18),
        "2" => Some(19),
        "3" => Some(20),
        "4" => Some(21),
        "6" => Some(22),
        "5" => Some(23),
        "9" => Some(25),
        "7" => Some(26),
        "8" => Some(28),
        "0" => Some(29),
        "o" => Some(31),
        "u" => Some(32),
        "i" => Some(34),
        "p" => Some(35),
        "return" | "enter" => Some(36),
        "l" => Some(37),
        "j" => Some(38),
        "k" => Some(40),
        "n" => Some(45),
        "m" => Some(46),
        "tab" => Some(48),
        "space" => Some(49),
        "backspace" | "delete" => Some(51),
        "escape" | "esc" => Some(53),
        "home" => Some(115),
        "pageup" => Some(116),
        "forwarddelete" => Some(117),
        "end" => Some(119),
        "pagedown" => Some(121),
        "left" => Some(123),
        "right" => Some(124),
        "down" => Some(125),
        "up" => Some(126),
        _ => None,
    }
}

pub fn mac_modifier_mask(modifiers: &[String]) -> u64 {
    // CGEventFlags bitmasks on macOS: Shift=1<<17, Control=1<<18, Option=1<<19, Command=1<<20.
    let mut mask: u64 = 0;
    for m in modifiers {
        match m.trim().to_lowercase().as_str() {
            "shift" => mask |= 1 << 17,
            "ctrl" | "control" => mask |= 1 << 18,
            "alt" | "opt" | "option" => mask |= 1 << 19,
            "cmd" | "command" | "meta" | "super" => mask |= 1 << 20,
            _ => {}
        }
    }
    mask
}

pub fn input_key_chord(key: &str, modifiers: &[String]) -> Result<(), String> {
    let code = mac_keycode_for_name(key).ok_or_else(|| format!("不支持的按键名称：{key}"))?;
    let flags = mac_modifier_mask(modifiers);
    match unsafe { kw_mac_input_key_chord(code, flags) } {
        0 => Ok(()),
        1 => Err("缺少 macOS「辅助功能」权限".into()),
        code => Err(format!("按键组合执行失败（code={code}）")),
    }
}

pub fn input_paste_text(text: &str) -> Result<(), String> {
    if text.len() > 8000 {
        return Err("单次输入文本不能超过 8000 字节".into());
    }
    let cstr = CString::new(text).map_err(|_| "输入文本包含非法空字符".to_string())?;
    match unsafe { kw_mac_input_paste_text(cstr.as_ptr()) } {
        0 => Ok(()),
        1 => Err("缺少 macOS「辅助功能」权限".into()),
        code => Err(format!("剪贴板安全粘贴失败（code={code}）")),
    }
}
