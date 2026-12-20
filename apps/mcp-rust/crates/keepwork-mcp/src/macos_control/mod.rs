//! Native macOS application & desktop control engine with graded remote
//! authorization (`Tier1ReadOnlySafeNav` vs `Tier2WriteSensitive`), in-memory
//! JPEG thumbnail previews, non-activating top control banner, and `Esc` /
//! API emergency stop.

#[cfg(target_os = "macos")]
pub mod native;
#[cfg(not(target_os = "macos"))]
#[path = "unsupported.rs"]
pub mod native;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

pub const MAC_CONTROL_API: &str = "v1";
pub const SCREENSHOT_API: &str = "v1";
const APPROVAL_TTL_SECS: u64 = 60;
const THUMBNAIL_MAX_WIDTH: u32 = 960;
const THUMBNAIL_CAP_BYTES: usize = 250 * 1024;
const FULL_SCREENSHOT_CAP_BYTES: usize = 3 * 1024 * 1024;

/// Risk classification matching the user-approved graded authorization contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    /// Read-only inspection or safe-listed app navigation: allowed inside an
    /// authenticated remote session without per-action approval dialogs.
    Tier1ReadOnlySafeNav,
    /// State-mutating GUI/system actions or sensitive apps: must emit a pending
    /// approval with thumbnail preview for explicit mobile confirmation.
    Tier2WriteSensitive,
}

const DEFAULT_SAFE_APPS: &[&str] = &[
    "safari",
    "com.apple.safari",
    "finder",
    "com.apple.finder",
    "notes",
    "备忘录",
    "com.apple.notes",
    "calendar",
    "日历",
    "com.apple.ical",
    "mail",
    "邮件",
    "com.apple.mail",
    "music",
    "音乐",
    "com.apple.music",
    "preview",
    "预览",
    "com.apple.preview",
    "textedit",
    "文本编辑",
    "com.apple.textedit",
    "calculator",
    "计算器",
    "com.apple.calculator",
    "google chrome",
    "com.google.chrome",
    "visual studio code",
    "com.microsoft.vscode",
    "cursor",
    "com.todesktop.230313mzl4w4u92",
    "wechat",
    "微信",
    "com.tencent.xinwechat",
    "lark",
    "飞书",
    "feishu",
    "com.electron.lark",
    "dingtalk",
    "钉钉",
    "com.alibaba.dingtalkmac",
];

const SENSITIVE_APPS: &[&str] = &[
    "keychain access",
    "钥匙串访问",
    "com.apple.keychainaccess",
    "passwords",
    "密码",
    "com.apple.passwords",
    "1password",
    "com.1password.1password",
    "bitwarden",
    "com.bitwarden.desktop",
    "system settings",
    "系统设置",
    "system preferences",
    "com.apple.systempreferences",
    "terminal",
    "终端",
    "com.apple.terminal",
    "iterm",
    "iterm2",
    "com.googlecode.iterm2",
    "wallet",
    "alipay",
    "支付宝",
];

pub fn is_sensitive_app_name(name_or_bundle: &str) -> bool {
    let lower = name_or_bundle.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    SENSITIVE_APPS
        .iter()
        .any(|item| lower == *item || lower.contains(item))
}

pub fn is_safe_nav_app(name_or_bundle: &str, custom_allowlist: &[String]) -> bool {
    let lower = name_or_bundle.trim().to_lowercase();
    if lower.is_empty() || is_sensitive_app_name(&lower) {
        return false;
    }
    if DEFAULT_SAFE_APPS.iter().any(|item| *item == lower) {
        return true;
    }
    custom_allowlist
        .iter()
        .any(|item| item.trim().to_lowercase() == lower)
}

pub fn classify_action(
    tool: &str,
    action: &str,
    params: &Value,
    frontmost_bundle_or_name: &str,
    custom_allowlist: &[String],
) -> RiskTier {
    let tool = tool.trim();
    let action = action.trim();
    let front_sensitive = is_sensitive_app_name(frontmost_bundle_or_name);

    match (tool, action) {
        ("mac_apps", "status" | "tcc_check" | "list_running_apps" | "list_windows") => {
            RiskTier::Tier1ReadOnlySafeNav
        }
        ("mac_apps", "open_app" | "focus_app") => {
            let target = params
                .get("app")
                .or_else(|| params.get("bundleId"))
                .or_else(|| params.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if is_safe_nav_app(target, custom_allowlist) {
                RiskTier::Tier1ReadOnlySafeNav
            } else {
                RiskTier::Tier2WriteSensitive
            }
        }
        ("mac_ui", "snapshot_tree" | "status") => RiskTier::Tier1ReadOnlySafeNav,
        ("computer_use", "status" | "screenshot") => RiskTier::Tier1ReadOnlySafeNav,
        // All state mutations (click, scroll, drag, type, key, press, set_value, quit_app,
        // run_shortcut, non-allowlisted apps, or any interaction with sensitive foreground apps).
        _ => {
            let _ = front_sensitive;
            RiskTier::Tier2WriteSensitive
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingMacApproval {
    pub id: String,
    pub tool: String,
    pub action: String,
    pub title: String,
    pub detail: String,
    pub params: Value,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub thumbnail_jpeg_base64: Option<String>,
    pub thumbnail_width: Option<u32>,
    pub thumbnail_height: Option<u32>,
    pub logical_width: Option<u32>,
    pub logical_height: Option<u32>,
    pub decisions: Vec<String>,
}

impl PendingMacApproval {
    fn clear_preview(&mut self) {
        self.thumbnail_jpeg_base64 = None;
        self.thumbnail_width = None;
        self.thumbnail_height = None;
        self.logical_width = None;
        self.logical_height = None;
    }
}

const SCREENSHOT_FORBIDDEN: &str = "截图未获授权或授权已变更，请先在 Mac 上明确允许截图后重试";
const CONTROL_STOPPED: &str = "Mac 远程控制已被急停，请在恢复会话后重试";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Epoch {
    stop: u64,
    permission: u64,
}

struct PendingEntry {
    epoch: Epoch,
    approval: PendingMacApproval,
    expires_at: Instant,
}

struct Inner {
    epoch: Epoch,
    stopped: bool,
    stop_reason: Option<String>,
    banner_active: bool,
    pending: BTreeMap<String, PendingEntry>,
    recent_events: VecDeque<Value>,
    safe_app_allowlist: Vec<String>,
}

pub struct MacControlManager {
    config_path: PathBuf,
    inner: Mutex<Inner>,
    events_tx: broadcast::Sender<Value>,
}

impl MacControlManager {
    pub fn new(config_dir: PathBuf) -> Self {
        let (events_tx, _) = broadcast::channel(64);
        Self {
            config_path: config_dir.join("config.json"),
            inner: Mutex::new(Inner {
                epoch: Epoch::default(),
                stopped: false,
                stop_reason: None,
                banner_active: false,
                pending: BTreeMap::new(),
                recent_events: VecDeque::with_capacity(32),
                safe_app_allowlist: Vec::new(),
            }),
            events_tx,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events_tx.subscribe()
    }

    fn emit(&self, mut event: Value) {
        // Events may sit in a receiver queue past revocation. Keep previews only
        // in the checked response and current, authorized status snapshot.
        if let Some(approval) = event.get_mut("approval").and_then(Value::as_object_mut) {
            approval.remove("thumbnailJpegBase64");
        }
        if let Some(result) = event.get_mut("result").and_then(Value::as_object_mut) {
            result.remove("afterScreenshotBase64");
        }
        if let Ok(mut guard) = self.inner.lock() {
            if guard.recent_events.len() >= 32 {
                guard.recent_events.pop_front();
            }
            guard.recent_events.push_back(event.clone());
        }
        let _ = self.events_tx.send(event);
    }

    fn prune_expired(guard: &mut Inner) {
        let now = Instant::now();
        guard.pending.retain(|_, entry| entry.expires_at > now);
    }

    pub fn always_allow_screenshots(&self) -> bool {
        let Ok(raw) = std::fs::read_to_string(&self.config_path) else {
            return false;
        };
        let Ok(json) = serde_json::from_str::<Value>(&raw) else {
            return false;
        };
        json.get("alwaysAllowScreenshots")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn set_always_allow_screenshots(&self, enabled: bool) -> Result<bool, String> {
        // Serialize configuration changes and publication of the new epoch.
        // Release the lock before any native capture or input operation.
        let mut guard = self.inner.lock().unwrap();
        let was_enabled = self.always_allow_screenshots();
        let mut root = std::fs::read_to_string(&self.config_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        root.insert("alwaysAllowScreenshots".into(), json!(enabled));
        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
        }
        let tmp = self.config_path.with_extension("json.tmp");
        let serialized = serde_json::to_string_pretty(&Value::Object(root))
            .map_err(|e| format!("serialize config: {e}"))?;
        std::fs::write(&tmp, serialized).map_err(|e| format!("write config tmp: {e}"))?;
        std::fs::rename(&tmp, &self.config_path).map_err(|e| format!("commit config: {e}"))?;
        if !enabled || !was_enabled {
            guard.epoch.permission = guard.epoch.permission.wrapping_add(1);
            for entry in guard.pending.values_mut() {
                entry.approval.clear_preview();
            }
        }
        Ok(enabled)
    }

    pub fn check_hardware_stop(&self) -> Option<String> {
        if let Some(reason) = native::check_escape_or_corner() {
            self.emergency_stop(reason);
            return Some(reason.to_string());
        }
        None
    }

    pub fn emergency_stop(&self, reason: &str) -> Value {
        let cancelled_ids: Vec<String> = {
            let mut guard = self.inner.lock().unwrap();
            guard.epoch.stop = guard.epoch.stop.wrapping_add(1);
            guard.stopped = true;
            guard.stop_reason = Some(reason.to_string());
            guard.banner_active = false;
            let ids = guard.pending.keys().cloned().collect();
            guard.pending.clear();
            ids
        };
        native::set_control_banner(false, "");
        let payload = json!({
            "type": "emergency_stop",
            "ok": true,
            "stopped": true,
            "reason": reason,
            "cancelledApprovals": cancelled_ids,
            "timestampMs": now_ms(),
        });
        self.emit(payload.clone());
        payload
    }

    pub fn resume_after_stop(&self) -> Value {
        {
            let mut guard = self.inner.lock().unwrap();
            guard.stopped = false;
            guard.stop_reason = None;
        }
        let payload = json!({
            "type": "status_changed",
            "ok": true,
            "stopped": false,
            "timestampMs": now_ms(),
        });
        self.emit(payload.clone());
        payload
    }

    pub fn status_snapshot(&self) -> Value {
        self.status_with_previews(true)
    }

    fn status_with_previews(&self, include_previews: bool) -> Value {
        let _ = self.check_hardware_stop();
        let tcc = native::tcc_status();
        let front = native::frontmost_app();
        let (stopped, stop_reason, pending_list, custom_allow, enabled) = {
            let mut guard = self.inner.lock().unwrap();
            Self::prune_expired(&mut guard);
            let enabled = self.always_allow_screenshots();
            let pending: Vec<_> = guard
                .pending
                .values()
                .map(|entry| {
                    let mut item = entry.approval.clone();
                    if !include_previews || !enabled || entry.epoch != guard.epoch {
                        item.clear_preview();
                    }
                    item
                })
                .collect();
            (
                guard.stopped,
                guard.stop_reason.clone(),
                pending,
                guard.safe_app_allowlist.clone(),
                enabled,
            )
        };
        json!({
            "ok": true,
            "supported": native::is_supported(),
            "apiVersion": MAC_CONTROL_API,
            "platform": std::env::consts::OS,
            "tcc": {
                "screenRecording": tcc.screen_recording,
                "accessibility": tcc.accessibility,
            },
            "frontmostApp": front,
            "stopped": stopped,
            "stopReason": stop_reason,
            "alwaysAllowScreenshots": enabled,
            "pendingApprovals": pending_list,
            "safeAppsDefaultCount": DEFAULT_SAFE_APPS.len(),
            "safeAppsCustom": custom_allow,
        })
    }

    fn require_control(guard: &Inner, epoch: Epoch) -> Result<(), String> {
        if guard.stopped || epoch.stop != guard.epoch.stop {
            return Err(CONTROL_STOPPED.into());
        }
        Ok(())
    }

    fn screenshot_allowed(&self, guard: &Inner, epoch: Epoch) -> bool {
        !guard.stopped && epoch == guard.epoch && self.always_allow_screenshots()
    }

    fn authorized_capture<T>(
        &self,
        epoch: Epoch,
        take: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let check = || {
            let guard = self.inner.lock().unwrap();
            Self::require_control(&guard, epoch)?;
            if !self.screenshot_allowed(&guard, epoch) {
                return Err(SCREENSHOT_FORBIDDEN.to_owned());
            }
            Ok(())
        };
        check()?;
        let image = take()?;
        // A revoke/regrant or stop/resume while capture was running must
        // invalidate the old frame, even if permissions look identical now.
        check()?;
        Ok(image)
    }

    fn thumbnail(&self, epoch: Epoch) -> Option<native::CapturedScreenshot> {
        self.authorized_capture(epoch, || {
            native::capture_primary_jpeg(THUMBNAIL_MAX_WIDTH, 0.58, THUMBNAIL_CAP_BYTES)
        })
        .ok()
    }

    pub fn capture_screenshot(
        &self,
        max_width: u32,
        quality: f32,
        max_bytes: usize,
    ) -> Result<Value, String> {
        let epoch = self.inner.lock().unwrap().epoch;
        self.capture_at(epoch, max_width, quality, max_bytes)
    }

    fn capture_at(
        &self,
        epoch: Epoch,
        max_width: u32,
        quality: f32,
        max_bytes: usize,
    ) -> Result<Value, String> {
        self.authorized_capture(epoch, || {
            if let Some(reason) = self.check_hardware_stop() {
                return Err(format!("已触发 Mac 急停：{reason}"));
            }
            let cap = native::capture_primary_jpeg(max_width, quality, max_bytes)?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&cap.jpeg_bytes);
            Ok(json!({
                "ok": true,
                "mimeType": "image/jpeg",
                "width": cap.width,
                "height": cap.height,
                "logicalWidth": cap.logical_width,
                "logicalHeight": cap.logical_height,
                "bytes": cap.jpeg_bytes.len(),
                "imageBase64": b64,
                "inputSent": false,
                "capturedAtMs": now_ms(),
            }))
        })
    }

    /// Submits a Mac control action: Tier 1 executes immediately; Tier 2 queues
    /// a mobile-confirmable approval carrying a live JPEG thumbnail preview.
    pub fn submit_action(
        &self,
        tool: &str,
        action: &str,
        params: Value,
        force_tier1_bypass: bool,
    ) -> Result<Value, String> {
        let epoch = self.inner.lock().unwrap().epoch;
        self.submit_at(epoch, tool, action, params, force_tier1_bypass)
    }

    fn submit_at(
        &self,
        epoch: Epoch,
        tool: &str,
        action: &str,
        params: Value,
        force_tier1_bypass: bool,
    ) -> Result<Value, String> {
        // Screenshot requests are read-only. They need neither app discovery
        // nor action approval, and both routes use the same capture gate.
        if (tool.trim(), action.trim()) == ("computer_use", "screenshot") {
            return self.execute_verified_action(epoch, tool, action, &params);
        }
        if let Some(reason) = self.check_hardware_stop() {
            return Err(format!("已触发 Mac 急停：{reason}"));
        }
        let custom_allow = {
            let mut guard = self.inner.lock().unwrap();
            Self::prune_expired(&mut guard);
            Self::require_control(&guard, epoch)?;
            guard.safe_app_allowlist.clone()
        };
        let front = native::frontmost_app();
        let front_id = front["bundleId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| front["name"].as_str())
            .unwrap_or("");
        let tier = classify_action(tool, action, &params, front_id, &custom_allow);

        if tier == RiskTier::Tier1ReadOnlySafeNav || force_tier1_bypass {
            return self.execute_verified_action(epoch, tool, action, &params);
        }

        // Tier 2: capture lightweight thumbnail preview (best-effort) and require mobile approval.
        let thumb = self.thumbnail(epoch);
        let id = format!(
            "mac_apr_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let created = now_ms();
        let expires = created + APPROVAL_TTL_SECS * 1000;
        let (title, detail) = summarize_pending(tool, action, &params);

        let mut approval = PendingMacApproval {
            id: id.clone(),
            tool: tool.to_string(),
            action: action.to_string(),
            title,
            detail,
            params,
            created_at_ms: created,
            expires_at_ms: expires,
            thumbnail_jpeg_base64: thumb
                .as_ref()
                .map(|c| base64::engine::general_purpose::STANDARD.encode(&c.jpeg_bytes)),
            thumbnail_width: thumb.as_ref().map(|c| c.width),
            thumbnail_height: thumb.as_ref().map(|c| c.height),
            logical_width: thumb.as_ref().map(|c| c.logical_width),
            logical_height: thumb.as_ref().map(|c| c.logical_height),
            decisions: vec!["accept".into(), "decline".into(), "cancel".into()],
        };

        {
            let mut guard = self.inner.lock().unwrap();
            Self::require_control(&guard, epoch)?;
            if !self.screenshot_allowed(&guard, epoch) {
                approval.clear_preview();
            }
            guard.pending.insert(
                id.clone(),
                PendingEntry {
                    epoch,
                    approval: approval.clone(),
                    expires_at: Instant::now() + Duration::from_secs(APPROVAL_TTL_SECS),
                },
            );
            guard.banner_active = true;
        }
        native::set_control_banner(true, "白饭军团 · 等待手机审批 Mac 操控（按 Esc 急停）");

        let event = json!({
            "type": "approval_requested",
            "approval": approval,
        });
        self.emit(event);

        Ok(json!({
            "ok": true,
            "status": "pending_approval",
            "riskTier": tier,
            "approval": approval,
        }))
    }

    pub fn respond_approval(&self, approval_id: &str, decision: &str) -> Result<Value, String> {
        let entry = {
            let mut guard = self.inner.lock().unwrap();
            Self::prune_expired(&mut guard);
            guard.pending.remove(approval_id)
        };
        let Some(entry) = entry else {
            return Err("审批请求不存在或已过期".into());
        };
        let epoch = entry.epoch;
        let approval = entry.approval;
        if decision != "accept" {
            let payload = json!({
                "type": "approval_resolved",
                "ok": true,
                "approvalId": approval.id,
                "decision": decision,
                "executed": false,
            });
            self.emit(payload.clone());
            self.maybe_hide_banner();
            return Ok(payload);
        }

        if let Some(reason) = self.check_hardware_stop() {
            return Err(format!("审批执行前触发 Mac 急停：{reason}"));
        }
        native::set_control_banner(true, "白饭军团 · 手机远程控制中（按 Esc 立即停止）");
        let exec_result =
            self.execute_verified_action(epoch, &approval.tool, &approval.action, &approval.params);
        // Settle 350ms after GUI input then capture post-action thumbnail if possible.
        std::thread::sleep(Duration::from_millis(350));
        let after_thumb = exec_result.is_ok().then(|| self.thumbnail(epoch)).flatten();
        self.maybe_hide_banner();

        match exec_result {
            Ok(mut result) => {
                if let Some(cap) = after_thumb
                    .filter(|_| self.screenshot_allowed(&self.inner.lock().unwrap(), epoch))
                {
                    if let Some(obj) = result.as_object_mut() {
                        obj.insert(
                            "afterScreenshotBase64".into(),
                            json!(base64::engine::general_purpose::STANDARD.encode(&cap.jpeg_bytes)),
                        );
                        obj.insert("afterWidth".into(), json!(cap.width));
                        obj.insert("afterHeight".into(), json!(cap.height));
                    }
                }
                let payload = json!({
                    "type": "approval_resolved",
                    "ok": true,
                    "approvalId": approval.id,
                    "decision": "accept",
                    "executed": true,
                    "result": result,
                });
                self.emit(payload.clone());
                Ok(payload)
            }
            Err(err) => {
                let payload = json!({
                    "type": "approval_resolved",
                    "ok": false,
                    "approvalId": approval.id,
                    "decision": "accept",
                    "executed": false,
                    "error": err,
                });
                self.emit(payload);
                Err(err)
            }
        }
    }

    fn maybe_hide_banner(&self) {
        let should_hide = {
            let mut guard = self.inner.lock().unwrap();
            Self::prune_expired(&mut guard);
            let empty = guard.pending.is_empty();
            if empty {
                guard.banner_active = false;
            }
            empty
        };
        if should_hide {
            native::set_control_banner(false, "");
        }
    }

    fn execute_verified_action(
        &self,
        epoch: Epoch,
        tool: &str,
        action: &str,
        params: &Value,
    ) -> Result<Value, String> {
        Self::require_control(&self.inner.lock().unwrap(), epoch)?;
        match (tool.trim(), action.trim()) {
            ("mac_apps", "status" | "tcc_check") => Ok(self.status_snapshot()),
            ("mac_apps", "list_running_apps" | "list_windows") => {
                let apps = native::list_running_apps()?;
                Ok(json!({ "ok": true, "apps": apps, "frontmostApp": native::frontmost_app() }))
            }
            ("mac_apps", "open_app") => {
                let target = params
                    .get("app")
                    .or_else(|| params.get("bundleId"))
                    .or_else(|| params.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                native::open_or_focus_app(target, true)
            }
            ("mac_apps", "focus_app") => {
                let target = params
                    .get("app")
                    .or_else(|| params.get("bundleId"))
                    .or_else(|| params.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                native::open_or_focus_app(target, false)
            }
            ("mac_apps", "quit_app") => {
                let target = params
                    .get("app")
                    .or_else(|| params.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                native::quit_app(target)
            }
            ("mac_apps", "run_shortcut") => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let input = params.get("input").and_then(Value::as_str);
                native::run_shortcut(name, input)
            }
            ("mac_ui", "status") => Ok(self.status_snapshot()),
            ("mac_ui", "snapshot_tree") => {
                let pid = params.get("pid").and_then(Value::as_i64).unwrap_or(0) as i32;
                let max_depth = params.get("maxDepth").and_then(Value::as_i64).unwrap_or(5) as i32;
                let max_nodes = params
                    .get("maxNodes")
                    .and_then(Value::as_i64)
                    .unwrap_or(120) as i32;
                let tree = native::ax_snapshot(pid, max_depth, max_nodes)?;
                Ok(json!({ "ok": true, "tree": tree }))
            }
            ("mac_ui", "press_element") => {
                let pid = params.get("pid").and_then(Value::as_i64).unwrap_or(0) as i32;
                let path_id = params.get("id").and_then(Value::as_str).unwrap_or("");
                native::ax_perform(pid, path_id, "press", None)
            }
            ("mac_ui", "set_value") => {
                let pid = params.get("pid").and_then(Value::as_i64).unwrap_or(0) as i32;
                let path_id = params.get("id").and_then(Value::as_str).unwrap_or("");
                let value = params.get("value").and_then(Value::as_str).unwrap_or("");
                native::ax_perform(pid, path_id, "set_value", Some(value))
            }
            ("computer_use", "status") => Ok(self.status_snapshot()),
            ("computer_use", "screenshot") => {
                let max_width = params
                    .get("maxWidth")
                    .and_then(Value::as_u64)
                    .unwrap_or(1440) as u32;
                let quality = params
                    .get("quality")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.72) as f32;
                self.capture_at(epoch, max_width, quality, FULL_SCREENSHOT_CAP_BYTES)
            }
            ("computer_use", "click" | "right_click" | "double_click") => {
                let x = params
                    .get("x")
                    .and_then(Value::as_f64)
                    .ok_or("缺少坐标 x")?;
                let y = params
                    .get("y")
                    .and_then(Value::as_f64)
                    .ok_or("缺少坐标 y")?;
                let button = if action == "right_click"
                    || params.get("button").and_then(Value::as_str) == Some("right")
                {
                    1
                } else {
                    0
                };
                let clicks = if action == "double_click" {
                    2
                } else {
                    params.get("clicks").and_then(Value::as_i64).unwrap_or(1) as i32
                };
                native::input_click(x, y, button, clicks)?;
                Ok(json!({ "ok": true, "inputSent": true, "action": action, "x": x, "y": y }))
            }
            ("computer_use", "scroll") => {
                let x = params.get("x").and_then(Value::as_f64).unwrap_or(400.0);
                let y = params.get("y").and_then(Value::as_f64).unwrap_or(400.0);
                let dx = params.get("dx").and_then(Value::as_i64).unwrap_or(0) as i32;
                let dy = params
                    .get("dy")
                    .or_else(|| params.get("deltaY"))
                    .and_then(Value::as_i64)
                    .unwrap_or(-120) as i32;
                native::input_scroll(x, y, dx, dy)?;
                Ok(json!({ "ok": true, "inputSent": true, "action": "scroll", "dx": dx, "dy": dy }))
            }
            ("computer_use", "drag") => {
                let x1 = params
                    .get("x1")
                    .and_then(Value::as_f64)
                    .ok_or("缺少起点 x1")?;
                let y1 = params
                    .get("y1")
                    .and_then(Value::as_f64)
                    .ok_or("缺少起点 y1")?;
                let x2 = params
                    .get("x2")
                    .and_then(Value::as_f64)
                    .ok_or("缺少终点 x2")?;
                let y2 = params
                    .get("y2")
                    .and_then(Value::as_f64)
                    .ok_or("缺少终点 y2")?;
                native::input_drag(x1, y1, x2, y2)?;
                Ok(json!({ "ok": true, "inputSent": true, "action": "drag" }))
            }
            ("computer_use", "type") => {
                let text = params
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or("缺少输入文本 text")?;
                native::input_paste_text(text)?;
                Ok(
                    json!({ "ok": true, "inputSent": true, "action": "type", "chars": text.chars().count() }),
                )
            }
            ("computer_use", "key") => {
                let key = params
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or("缺少按键名称 key")?;
                let modifiers: Vec<String> = params
                    .get("modifiers")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                native::input_key_chord(key, &modifiers)?;
                Ok(
                    json!({ "ok": true, "inputSent": true, "action": "key", "key": key, "modifiers": modifiers }),
                )
            }
            _ => Err(format!("不支持的 Mac 操控动作：{tool}.{action}")),
        }
    }
}

fn summarize_pending(tool: &str, action: &str, params: &Value) -> (String, String) {
    match (tool, action) {
        ("mac_apps", "quit_app") => {
            let app = params
                .get("app")
                .or_else(|| params.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("未知应用");
            ("退出 Mac 应用".into(), format!("请求退出：{app}"))
        }
        ("mac_apps", "run_shortcut") => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("未知快捷指令");
            ("执行 macOS 快捷指令".into(), format!("快捷指令：{name}"))
        }
        ("mac_apps", "open_app" | "focus_app") => {
            let app = params
                .get("app")
                .or_else(|| params.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("未知应用");
            (
                "打开/切换非常规或敏感应用".into(),
                format!("目标应用：{app}"),
            )
        }
        ("mac_ui", "press_element") => {
            let id = params.get("id").and_then(Value::as_str).unwrap_or("?");
            ("点击 Mac 界面控件".into(), format!("控件路径：{id}"))
        }
        ("mac_ui", "set_value") => {
            let id = params.get("id").and_then(Value::as_str).unwrap_or("?");
            let preview: String = params
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(60)
                .collect();
            (
                "向 Mac 控件写入内容".into(),
                format!("控件 {id} ← \"{preview}\""),
            )
        }
        ("computer_use", "click" | "right_click" | "double_click") => {
            let x = params.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let y = params.get("y").and_then(Value::as_f64).unwrap_or(0.0);
            (
                "点击 Mac 屏幕坐标".into(),
                format!("{action} ({x:.0}, {y:.0})"),
            )
        }
        ("computer_use", "type") => {
            let preview: String = params
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(60)
                .collect();
            ("向 Mac 输入文字".into(), format!("输入内容：\"{preview}\""))
        }
        ("computer_use", "key") => {
            let key = params.get("key").and_then(Value::as_str).unwrap_or("?");
            (
                "触发 Mac 快捷键".into(),
                format!("按键：{key} ({:?})", params.get("modifiers")),
            )
        }
        _ => (
            format!("Mac 远程操控审批 ({tool}.{action})"),
            params.to_string().chars().take(180).collect(),
        ),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Handles `/mac/*` loopback HTTP routes (already Origin & auth verified by `http/mod.rs`).
pub async fn handle_http(
    manager: Arc<MacControlManager>,
    method: &str,
    path: &str,
    body_bytes: Vec<u8>,
) -> Response {
    let json_resp = |status: StatusCode, val: Value| {
        Response::builder()
            .status(status)
            .header("content-type", "application/json; charset=utf-8")
            .header("cache-control", "no-store")
            .body(Body::from(val.to_string()))
            .unwrap()
    };

    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match (method, parts.as_slice()) {
        ("GET", ["mac", "status"]) => json_resp(StatusCode::OK, manager.status_snapshot()),
        ("GET", ["mac", "apps"]) => {
            match manager.submit_action("mac_apps", "list_running_apps", json!({}), false) {
                Ok(v) => json_resp(StatusCode::OK, v),
                Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })),
            }
        }
        ("POST", ["mac", "screenshot"]) => {
            let body: Value = serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));
            let max_width = body.get("maxWidth").and_then(Value::as_u64).unwrap_or(960) as u32;
            let quality = body.get("quality").and_then(Value::as_f64).unwrap_or(0.62) as f32;
            let max_bytes = body
                .get("maxBytes")
                .and_then(Value::as_u64)
                .unwrap_or(300 * 1024) as usize;
            let mgr = Arc::clone(&manager);
            let epoch = mgr.inner.lock().unwrap().epoch;
            match tokio::task::spawn_blocking(move || {
                mgr.capture_at(epoch, max_width, quality, max_bytes)
            })
            .await
            {
                Ok(Ok(v)) => json_resp(StatusCode::OK, v),
                Ok(Err(e)) if e == SCREENSHOT_FORBIDDEN => json_resp(
                    StatusCode::FORBIDDEN,
                    json!({"ok": false, "code":"SCREENSHOT_FORBIDDEN", "error":e}),
                ),
                Ok(Err(e)) => {
                    json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e }))
                }
                Err(e) => json_resp(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "ok": false, "error": e.to_string() }),
                ),
            }
        }
        ("POST", ["mac", "actions"]) => {
            let Ok(body) = serde_json::from_slice::<Value>(&body_bytes) else {
                return json_resp(
                    StatusCode::BAD_REQUEST,
                    json!({ "ok": false, "error": "Invalid JSON body" }),
                );
            };
            let tool = body
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let action = body
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let params = body.get("params").cloned().unwrap_or_else(|| body.clone());
            if tool.is_empty() || action.is_empty() {
                return json_resp(
                    StatusCode::BAD_REQUEST,
                    json!({ "ok": false, "error": "tool and action are required" }),
                );
            }
            let mgr = Arc::clone(&manager);
            let epoch = mgr.inner.lock().unwrap().epoch;
            match tokio::task::spawn_blocking(move || {
                mgr.submit_at(epoch, &tool, &action, params, false)
            })
            .await
            {
                Ok(Ok(v)) => json_resp(StatusCode::OK, v),
                Ok(Err(e)) if e == SCREENSHOT_FORBIDDEN => json_resp(
                    StatusCode::FORBIDDEN,
                    json!({"ok": false, "code":"SCREENSHOT_FORBIDDEN", "error":e}),
                ),
                Ok(Err(e)) => {
                    json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e }))
                }
                Err(e) => json_resp(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "ok": false, "error": e.to_string() }),
                ),
            }
        }
        ("POST", ["mac", "approvals", id, "respond"]) => {
            let Ok(body) = serde_json::from_slice::<Value>(&body_bytes) else {
                return json_resp(
                    StatusCode::BAD_REQUEST,
                    json!({ "ok": false, "error": "Invalid JSON body" }),
                );
            };
            let decision = body
                .get("decision")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !matches!(decision.as_str(), "accept" | "decline" | "cancel") {
                return json_resp(
                    StatusCode::BAD_REQUEST,
                    json!({ "ok": false, "error": "decision must be accept, decline, or cancel" }),
                );
            }
            let approval_id = (*id).to_string();
            let mgr = Arc::clone(&manager);
            match tokio::task::spawn_blocking(move || mgr.respond_approval(&approval_id, &decision))
                .await
            {
                Ok(Ok(v)) => json_resp(StatusCode::OK, v),
                Ok(Err(e)) if e == SCREENSHOT_FORBIDDEN => json_resp(
                    StatusCode::FORBIDDEN,
                    json!({"ok": false, "code":"SCREENSHOT_FORBIDDEN", "error":e}),
                ),
                Ok(Err(e)) => {
                    json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e }))
                }
                Err(e) => json_resp(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "ok": false, "error": e.to_string() }),
                ),
            }
        }
        ("POST", ["mac", "stop"]) => {
            let body: Value = serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));
            let reason = body
                .get("reason")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("用户触发远程急停");
            json_resp(StatusCode::OK, manager.emergency_stop(reason))
        }
        ("POST", ["mac", "resume"]) => json_resp(StatusCode::OK, manager.resume_after_stop()),
        ("GET", ["mac", "events"]) => {
            use futures_util::StreamExt;
            let initial = json!({ "type": "status", "status": manager.status_with_previews(false) })
                .to_string() + "\n";
            let rx = manager.subscribe();
            let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                loop {
                    match rx.recv().await {
                        Ok(val) => {
                            return Some((Ok::<_, std::io::Error>(val.to_string() + "\n"), rx))
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            });
            let combined =
                futures_util::stream::once(async move { Ok::<_, std::io::Error>(initial) })
                    .chain(stream);
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/x-ndjson; charset=utf-8")
                .header("cache-control", "no-store")
                .body(Body::from_stream(combined))
                .unwrap()
        }
        _ => json_resp(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "Unknown /mac endpoint" }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // No native capture, input or system permission dialogs in these tests.
    #[test]
    fn screenshot_permission_is_independent_and_fails_closed() {
        let dir = std::env::temp_dir().join(format!("kw-shot-{}", uuid::Uuid::new_v4()));
        let mgr = MacControlManager::new(dir.clone());
        let epoch = || mgr.inner.lock().unwrap().epoch;
        let denied = || {
            mgr.authorized_capture(epoch(), || -> Result<(), String> {
                panic!("capture must not start without a grant")
            })
        };
        assert_eq!(denied().unwrap_err(), SCREENSHOT_FORBIDDEN);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.json"),
            br#"{"alwaysAllowScreenshots":"true","other":7}"#,
        )
        .unwrap();
        assert!(denied().is_err());
        mgr.set_always_allow_screenshots(true).unwrap();
        assert_eq!(mgr.authorized_capture(epoch(), || Ok(7)), Ok(7));
        let err = mgr.authorized_capture(epoch(), || Err::<(), _>("system refused".to_string()));
        assert_eq!(err.unwrap_err(), "system refused");
        mgr.set_always_allow_screenshots(false).unwrap();
        let reopened = MacControlManager::new(dir.clone());
        assert!(!reopened.always_allow_screenshots());
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(saved["other"], 7);
        assert!(denied().is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn screenshot_revoke_and_regrant_discards_late_frame() {
        let dir = std::env::temp_dir().join(format!("kw-shot-{}", uuid::Uuid::new_v4()));
        let mgr = MacControlManager::new(dir.clone());
        mgr.set_always_allow_screenshots(true).unwrap();
        let epoch = mgr.inner.lock().unwrap().epoch;
        let result = mgr.authorized_capture(epoch, || {
            mgr.set_always_allow_screenshots(false)?;
            mgr.set_always_allow_screenshots(true)?;
            Ok("late")
        });
        assert_eq!(result.unwrap_err(), SCREENSHOT_FORBIDDEN);
        let fresh = mgr.inner.lock().unwrap().epoch;
        assert_eq!(mgr.authorized_capture(fresh, || Ok("fresh")), Ok("fresh"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn events_do_not_replay_old_screenshots() {
        let mgr =
            MacControlManager::new(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut rx = mgr.subscribe();
        mgr.emit(json!({"type":"approval_requested","approval":{"id":"item","thumbnailJpegBase64":"marker"}}));
        mgr.emit(json!({"type":"approval_resolved","result":{"afterScreenshotBase64":"marker","inputSent":true}}));
        let request = rx.try_recv().unwrap();
        assert_eq!(request["approval"]["id"], "item");
        assert!(request["approval"]["thumbnailJpegBase64"].is_null());
        let reply = rx.try_recv().unwrap();
        assert_eq!(reply["result"]["inputSent"], true);
        assert!(reply["result"]["afterScreenshotBase64"].is_null());
        assert!(mgr
            .inner
            .lock()
            .unwrap()
            .recent_events
            .iter()
            .all(|v| !v.to_string().contains("marker")));
    }

    #[tokio::test]
    async fn screenshot_routes_require_permission_even_with_client_flags() {
        let mgr = Arc::new(MacControlManager::new(
            std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()),
        ));
        for path in ["/mac/screenshot", "/mac/actions"] {
            let body = json!({"tool":"computer_use","action":"screenshot","manual":true,"alwaysAllowScreenshots":true});
            let resp = handle_http(mgr.clone(), "POST", path, body.to_string().into_bytes()).await;
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
            let bytes = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["code"], "SCREENSHOT_FORBIDDEN");
            assert!(value["imageBase64"].is_null());
            assert!(!mgr.always_allow_screenshots());
        }
    }

    #[test]
    fn graded_risk_classification_enforces_tier1_vs_tier2() {
        // Read-only & allowlisted navigation stay Tier 1.
        assert_eq!(
            classify_action(
                "mac_apps",
                "list_running_apps",
                &json!({}),
                "com.apple.Safari",
                &[]
            ),
            RiskTier::Tier1ReadOnlySafeNav
        );
        assert_eq!(
            classify_action("mac_apps", "open_app", &json!({ "app": "Safari" }), "", &[]),
            RiskTier::Tier1ReadOnlySafeNav
        );
        assert_eq!(
            classify_action(
                "mac_ui",
                "snapshot_tree",
                &json!({}),
                "com.apple.Notes",
                &[]
            ),
            RiskTier::Tier1ReadOnlySafeNav
        );
        assert_eq!(
            classify_action("computer_use", "screenshot", &json!({}), "", &[]),
            RiskTier::Tier1ReadOnlySafeNav
        );

        // Sensitive apps & mutations ALWAYS escalate to Tier 2.
        assert_eq!(
            classify_action(
                "mac_apps",
                "open_app",
                &json!({ "app": "Terminal" }),
                "",
                &[]
            ),
            RiskTier::Tier2WriteSensitive
        );
        assert_eq!(
            classify_action(
                "mac_apps",
                "open_app",
                &json!({ "app": "1Password" }),
                "",
                &[]
            ),
            RiskTier::Tier2WriteSensitive
        );
        assert_eq!(
            classify_action("mac_apps", "quit_app", &json!({ "app": "Safari" }), "", &[]),
            RiskTier::Tier2WriteSensitive
        );
        assert_eq!(
            classify_action(
                "mac_apps",
                "run_shortcut",
                &json!({ "name": "Daily" }),
                "",
                &[]
            ),
            RiskTier::Tier2WriteSensitive
        );
        assert_eq!(
            classify_action(
                "mac_ui",
                "press_element",
                &json!({ "id": "0.1" }),
                "com.apple.Notes",
                &[]
            ),
            RiskTier::Tier2WriteSensitive
        );
        assert_eq!(
            classify_action(
                "computer_use",
                "click",
                &json!({ "x": 100, "y": 100 }),
                "",
                &[]
            ),
            RiskTier::Tier2WriteSensitive
        );
        assert_eq!(
            classify_action("computer_use", "type", &json!({ "text": "你好" }), "", &[]),
            RiskTier::Tier2WriteSensitive
        );
    }

    #[test]
    fn tier2_approval_queue_and_emergency_stop_work() {
        let dir = std::env::temp_dir().join(format!("kw-mac-ctrl-test-{}", uuid::Uuid::new_v4()));
        let mgr = MacControlManager::new(dir.clone());

        let queued = mgr
            .submit_action(
                "computer_use",
                "click",
                json!({ "x": 200, "y": 300 }),
                false,
            )
            .expect("tier2 queues");
        assert_eq!(queued["status"], "pending_approval");
        let apr_id = queued["approval"]["id"].as_str().unwrap().to_string();

        // Decline removes approval cleanly without executing.
        let declined = mgr.respond_approval(&apr_id, "decline").expect("decline");
        assert_eq!(declined["executed"], false);
        assert!(mgr.respond_approval(&apr_id, "accept").is_err());

        // Emergency stop cancels pending approvals and blocks subsequent actions until resume.
        let queued2 = mgr
            .submit_action("computer_use", "type", json!({ "text": "hi" }), false)
            .expect("tier2 queues again");
        let apr2 = queued2["approval"]["id"].as_str().unwrap().to_string();
        let stopped = mgr.emergency_stop("test esc");
        assert_eq!(stopped["stopped"], true);
        assert_eq!(stopped["cancelledApprovals"], json!([apr2]));
        assert!(mgr
            .submit_action("mac_apps", "list_running_apps", json!({}), false)
            .is_err());

        mgr.resume_after_stop();
        assert_eq!(mgr.status_snapshot()["stopped"], false);

        // Screenshot permission persistence.
        assert!(!mgr.always_allow_screenshots());
        assert!(mgr.set_always_allow_screenshots(true).unwrap());
        assert!(mgr.always_allow_screenshots());
        let _ = std::fs::remove_dir_all(dir);
    }
}
