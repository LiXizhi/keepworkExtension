//! Native window handles are process-local. An OCR grant needs fresh identity
//! evidence before it can restore the same owner's inbox after a restart.
use super::{util::now_ms, wechat_native, PersonaError};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use tokio::sync::oneshot;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_alerts.rs"]
mod alerts;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_attention.rs"]
mod attention;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_private.rs"]
mod private;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_typing.rs"]
mod typing;

const LEGACY: &str =
    "本机已有网页版微信绑定，请使用原 Keepwork 助手管理或解除后再连接 Windows 微信";
#[path = "wechat_directory.rs"]
mod directory;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_inbox.rs"]
mod inbox;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_local.rs"]
mod local;

const OTHER: &str = "本机微信已绑定其他分身";
const UNKNOWN_SEND: &str = "无法确认微信发送结果，请先查看会话，避免重复发送";
const CHANGED: &str = "微信授权已更改，请重新检查连接";
const PREVIEW_ONLY: &str = "仅可预览会话";

#[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
#[path = "wechat_visual.rs"]
pub(super) mod visual;

type Native = Box<dyn Fn(Value) -> BoxFuture<'static, Result<Value, PersonaError>> + Send + Sync>;

// Keep one module for existing private grant state and public entry points.
// Each file owns a cohesive part of the native WeChat lifecycle.
include!("wechat/authorization.rs");
include!("wechat/snapshots.rs");
include!("wechat/autoreply.rs");
include!("wechat/requests.rs");
include!("wechat/delivery.rs");

#[cfg(test)]
#[path = "wechat_tests.rs"]
mod tests;
