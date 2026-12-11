//! Bundled 大肥鱼 multi-expression desktop app icon registry, remote rotation config
//! resolver (`app-icon.json`), and runtime icon switcher (macOS Dock + tray/window icon).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tauri::image::Image;
use tauri::{AppHandle, Manager};

pub const DEFAULT_REMOTE_CONFIG_URL: &str = "https://cdn.keepwork.com/keepwork/baifan/app-icon.json";
pub const MAX_REMOTE_CONFIG_BYTES: usize = 64 * 1024;
pub const MENU_PREFIX: &str = "app-icon:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppIconPreset {
    Default,
    Happy,
    Thinking,
    Sleeping,
    Cake,
    Determined,
}

impl AppIconPreset {
    pub const ALL: &'static [AppIconPreset] = &[
        AppIconPreset::Default,
        AppIconPreset::Happy,
        AppIconPreset::Thinking,
        AppIconPreset::Sleeping,
        AppIconPreset::Cake,
        AppIconPreset::Determined,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Happy => "happy",
            Self::Thinking => "thinking",
            Self::Sleeping => "sleeping",
            Self::Cake => "cake",
            Self::Determined => "determined",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "糖醋大厨（默认）",
            Self::Happy => "开心送花",
            Self::Thinking => "认真搬砖",
            Self::Sleeping => "摸鱼打盹",
            Self::Cake => "干饭吃蛋糕",
            Self::Determined => "加油鼓劲",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Some(Self::Default),
            "happy" => Some(Self::Happy),
            "thinking" => Some(Self::Thinking),
            "sleeping" => Some(Self::Sleeping),
            "cake" => Some(Self::Cake),
            "determined" => Some(Self::Determined),
            _ => None,
        }
    }

    pub fn png_bytes(self) -> &'static [u8] {
        match self {
            Self::Default => include_bytes!("../icons/expressions/default.png"),
            Self::Happy => include_bytes!("../icons/expressions/happy.png"),
            Self::Thinking => include_bytes!("../icons/expressions/thinking.png"),
            Self::Sleeping => include_bytes!("../icons/expressions/sleeping.png"),
            Self::Cake => include_bytes!("../icons/expressions/cake.png"),
            Self::Determined => include_bytes!("../icons/expressions/determined.png"),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppIconScheduleWindow {
    pub id: String,
    pub start_at: String,
    pub end_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAppIconConfig {
    #[serde(default)]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub active_icon: Option<String>,
    #[serde(default)]
    pub campaign: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub schedule: Vec<AppIconScheduleWindow>,
}

impl RemoteAppIconConfig {
    /// Resolves the recommended bundled preset at `now`, honoring active `schedule` windows first
    /// and falling back to `activeIcon`. Unknown future IDs are safely ignored (`None`).
    pub fn resolve_preset(&self, now: DateTime<Utc>) -> Option<AppIconPreset> {
        for window in &self.schedule {
            let Some(preset) = AppIconPreset::from_id(&window.id) else {
                continue;
            };
            let Ok(start) = DateTime::parse_from_rfc3339(window.start_at.trim()) else {
                continue;
            };
            let Ok(end) = DateTime::parse_from_rfc3339(window.end_at.trim()) else {
                continue;
            };
            if now >= start.with_timezone(&Utc) && now <= end.with_timezone(&Utc) {
                return Some(preset);
            }
        }
        self.active_icon
            .as_deref()
            .and_then(AppIconPreset::from_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteFetchOutcome {
    NotModified,
    Updated {
        config: RemoteAppIconConfig,
        etag: Option<String>,
    },
}

pub fn effective_remote_config_url() -> String {
    if let Ok(custom) = std::env::var("AICHAT_APP_ICON_CONFIG_URL") {
        let trimmed = custom.trim();
        if trimmed.starts_with("https://") {
            return trimmed.to_string();
        }
    }
    DEFAULT_REMOTE_CONFIG_URL.to_string()
}

pub fn is_allowed_remote_url(raw: &str, allow_loopback: bool) -> bool {
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") {
        return true;
    }
    if allow_loopback
        && (trimmed.starts_with("http://127.0.0.1:") || trimmed.starts_with("http://localhost:"))
    {
        return true;
    }
    false
}

pub async fn fetch_remote_config(
    url: &str,
    etag: Option<&str>,
    allow_loopback: bool,
) -> Result<RemoteFetchOutcome, String> {
    if !is_allowed_remote_url(url, allow_loopback) {
        return Err("Remote icon config URL must use https://".into());
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.get(url).header("Accept", "application/json");
    if let Some(tag) = etag.filter(|s| !s.is_empty()) {
        req = req.header("If-None-Match", tag);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(RemoteFetchOutcome::NotModified);
    }
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let new_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let body = resp.bytes().await.map_err(|e| e.to_string())?;
    if body.len() > MAX_REMOTE_CONFIG_BYTES {
        return Err("Remote icon config exceeded 64 KiB limit".into());
    }
    let config: RemoteAppIconConfig =
        serde_json::from_slice(&body).map_err(|e| format!("Invalid remote icon JSON: {e}"))?;
    Ok(RemoteFetchOutcome::Updated {
        config,
        etag: new_etag,
    })
}

#[cfg(target_os = "macos")]
extern "C" {
    fn keepwork_set_macos_app_icon(bytes: *const u8, len: usize) -> std::ffi::c_int;
}

/// Applies a bundled 大肥鱼 expression icon at runtime (Dock on macOS, window/tray on all OSes).
pub fn apply_runtime_icon(app: &AppHandle, preset: AppIconPreset) {
    let bytes = preset.png_bytes();
    #[cfg(target_os = "macos")]
    unsafe {
        let _ = keepwork_set_macos_app_icon(bytes.as_ptr(), bytes.len());
    }
    if let Ok(image) = Image::from_bytes(bytes) {
        if let Some(tray) = app.tray_by_id("main-tray") {
            let _ = tray.set_icon(Some(image.clone()));
        }
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.set_icon(image);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn all_bundled_expression_icons_are_valid_pngs_and_unknown_ids_return_none() {
        let png_magic = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        for preset in AppIconPreset::ALL {
            assert_eq!(AppIconPreset::from_id(preset.id()), Some(*preset));
            let bytes = preset.png_bytes();
            assert!(bytes.len() > 1024, "icon {} must be non-empty", preset.id());
            assert!(
                bytes.len() < 128 * 1024,
                "icon {} should remain compact (< 128 KiB), got {}",
                preset.id(),
                bytes.len()
            );
            assert_eq!(&bytes[..8], &png_magic);
        }
        assert_eq!(AppIconPreset::from_id("unknown_future_pose"), None);
        assert_eq!(AppIconPreset::from_id(""), None);
    }

    #[test]
    fn resolves_schedule_window_with_forward_compatible_fallback() {
        let raw = r#"{
            "schemaVersion": 1,
            "activeIcon": "happy",
            "campaign": "2026-12-launch",
            "schedule": [
                {
                    "id": "future_unbundled_2028",
                    "startAt": "2026-12-10T00:00:00Z",
                    "endAt": "2026-12-20T00:00:00Z"
                },
                {
                    "id": "cake",
                    "startAt": "2026-12-10T00:00:00Z",
                    "endAt": "2026-12-20T00:00:00Z"
                }
            ]
        }"#;
        let cfg: RemoteAppIconConfig = serde_json::from_str(raw).unwrap();
        let in_window = DateTime::parse_from_rfc3339("2026-12-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let after_window = DateTime::parse_from_rfc3339("2026-12-25T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(cfg.resolve_preset(in_window), Some(AppIconPreset::Cake));
        assert_eq!(cfg.resolve_preset(after_window), Some(AppIconPreset::Happy));

        let unknown_cfg: RemoteAppIconConfig =
            serde_json::from_str(r#"{"activeIcon":"new_year_2029"}"#).unwrap();
        assert_eq!(unknown_cfg.resolve_preset(in_window), None);
    }

    #[tokio::test]
    async fn fetches_remote_config_with_etag_and_rejects_cleartext_public_urls() {
        assert!(!is_allowed_remote_url("http://cdn.keepwork.com/app-icon.json", false));
        assert!(is_allowed_remote_url("https://cdn.keepwork.com/app-icon.json", false));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.to_ascii_lowercase().contains("if-none-match: \"v1\"") {
                    let _ = socket
                        .write_all(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\n\r\n")
                        .await;
                } else {
                    let body = r#"{"schemaVersion":1,"activeIcon":"thinking","campaign":"week-2"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v1\"\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                }
            }
        });

        let url = format!("http://127.0.0.1:{port}/app-icon.json");
        let first = fetch_remote_config(&url, None, true).await.unwrap();
        match first {
            RemoteFetchOutcome::Updated { config, etag } => {
                assert_eq!(etag.as_deref(), Some("\"v1\""));
                assert_eq!(config.resolve_preset(Utc::now()), Some(AppIconPreset::Thinking));
            }
            _ => panic!("expected Updated outcome"),
        }

        let second = fetch_remote_config(&url, Some("\"v1\""), true).await.unwrap();
        assert_eq!(second, RemoteFetchOutcome::NotModified);
        server.await.unwrap();
    }
}
