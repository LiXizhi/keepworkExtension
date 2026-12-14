//! The NPL reader is part of the existing MCP router, not a second server.
//! Only the native desktop can change its lifetime. The browser can probe it
//! and request a battery/status frame for an already connected NTXB.
use super::{authorize, json_response, AppState};
use axum::{
    extract::Request,
    http::{header, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::watch;

#[cfg(all(windows, not(any(target_vendor = "win7", feature = "win7-compat"))))]
mod windows;
#[cfg(all(windows, not(any(target_vendor = "win7", feature = "win7-compat"))))]
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

const NAME: &str = "bumi-mcp-npl-ble-bridge";
const SUPPORTED: bool = cfg!(all(
    windows,
    not(any(target_vendor = "win7", feature = "win7-compat"))
));
pub(super) const PATH: &str = "/npl/webparacraft/local-api/bumi-reading";
pub(super) const ADMIN: &str = "/admin/bumi-npl-ble-bridge";

pub(super) struct Bridge {
    running: watch::Sender<bool>,
    #[cfg(all(windows, not(any(target_vendor = "win7", feature = "win7-compat"))))]
    slot: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Bridge {
    pub(super) fn new() -> Self {
        Self {
            running: watch::channel(SUPPORTED).0,
            #[cfg(all(windows, not(any(target_vendor = "win7", feature = "win7-compat"))))]
            slot: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }
}

fn single<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut values = headers.get_all(key).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn local_host(headers: &HeaderMap, port: u16) -> bool {
    single(headers, "host").is_some_and(|host| {
        host == format!("127.0.0.1:{port}") || (port == 80 && host == "127.0.0.1")
    })
}

pub(super) fn classroom(headers: &HeaderMap) -> bool {
    let Some(origin) = single(headers, "origin") else {
        return false;
    };
    if matches!(
        origin,
        "http://127.0.0.1:8088" | "http://127.0.0.1:8090" | "https://keepwork.com"
    ) {
        return true;
    }
    origin
        .strip_prefix("https://")
        .and_then(|s| s.strip_suffix(".keepwork.com"))
        .is_some_and(|sub| {
            sub.split('.').all(|label| {
                !label.is_empty()
                    && label.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                    })
            })
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    running: bool,
}

pub(super) async fn admin(state: &AppState, req: Request) -> Response {
    let headers = req.headers();
    if !local_host(headers, state.port)
        || req.uri().query().is_some()
        || headers.contains_key(header::ORIGIN)
        || headers.contains_key("sec-fetch-site")
        || single(headers, "x-keepwork-desktop") != Some("1")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let bridge = &state.bumi_bridge;
    if req.method() == Method::POST {
        let Ok(body) = axum::body::to_bytes(req.into_body(), 128).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let Ok(command) = serde_json::from_slice::<Switch>(&body) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if command.running && !SUPPORTED {
            return StatusCode::NOT_IMPLEMENTED.into_response();
        }
        // A stop invalidates in-flight readers even if a start follows immediately.
        bridge.running.send_if_modified(|old| {
            let changed = *old != command.running;
            *old = command.running;
            changed
        });
    }
    json_response(
        StatusCode::OK,
        &json!({
            "name":NAME, "running":*bridge.running.borrow(), "supported":SUPPORTED,
            "url":format!("http://127.0.0.1:{}{PATH}",state.port), "port":state.port,
        }),
    )
}

pub(super) async fn read(state: &AppState, headers: &HeaderMap) -> Response {
    if !local_host(headers, state.port) || !classroom(headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(denied) = authorize(state, headers, &Default::default()) {
        return denied;
    }
    if !SUPPORTED {
        return StatusCode::NOT_IMPLEMENTED.into_response();
    }
    let bridge = &state.bumi_bridge;
    let running = bridge.running.subscribe();
    if !*running.borrow() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "bumi-mcp-npl-ble-bridge/stopped",
        )
            .into_response();
    }
    let kind = single(headers, "x-bumi-reading");
    if kind == Some("health") && !headers.contains_key("x-bumi-device") {
        return "bumi-mcp-npl-ble-bridge/1".into_response();
    }
    #[cfg(all(windows, not(any(target_vendor = "win7", feature = "win7-compat"))))]
    {
        let Some(name) = single(headers, "x-bumi-device").filter(|s| valid_name(s)) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let query = match kind {
            Some("battery") => Query::Battery,
            Some("status") => Query::Status,
            _ => return StatusCode::BAD_REQUEST.into_response(),
        };
        match windows::read(name.to_owned(), query, running, bridge.slot.clone()).await {
            Ok(frame) => frame
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
                .into_response(),
            Err(status) => status.into_response(),
        }
    }
    #[cfg(not(all(windows, not(any(target_vendor = "win7", feature = "win7-compat")))))]
    StatusCode::NOT_IMPLEMENTED.into_response()
}

#[cfg(all(windows, not(any(target_vendor = "win7", feature = "win7-compat"))))]
fn valid_name(name: &str) -> bool {
    name.strip_prefix("NTXB").is_some_and(|suffix| {
        (1..=60).contains(&suffix.len())
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

#[cfg(all(windows, not(any(target_vendor = "win7", feature = "win7-compat"))))]
#[derive(Clone, Copy)]
enum Query {
    Battery,
    Status,
}

#[cfg(all(windows, not(any(target_vendor = "win7", feature = "win7-compat"))))]
impl Query {
    fn request(self) -> [u8; 5] {
        let opcode = match self {
            Self::Battery => 0x22,
            Self::Status => 0x31,
        };
        [0x55, 0xaa, 5, opcode, 5]
    }

    fn accepts(self, frame: &[u8]) -> bool {
        let n = frame.len();
        (6..=255).contains(&n)
            && frame[..2] == [0x55, 0xaa]
            && frame[2] as usize == n
            && frame[n - 1] as usize == n
            && match self {
                Self::Battery => frame[3] == 0x26 && frame[4] <= 100,
                Self::Status => frame[3] == 0x51 && n == 6,
            }
    }
}

pub(super) const WIFI: &str = "/npl/webparacraft/local-api/bumi-wifi";

// Wi-Fi is a separate control surface. Never forward a device IP, arbitrary
// desktop operation, credentials or a browser-selected host/port.
pub(super) async fn wifi(state: &AppState, req: Request) -> Response {
    let headers = req.headers();
    if !local_host(headers, state.port)
        || !classroom(headers)
        || req.uri().query().is_some()
        || headers.contains_key("x-bumi-device")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(denied) = authorize(state, headers, &Default::default()) {
        return denied;
    }
    if !SUPPORTED {
        return StatusCode::NOT_IMPLEMENTED.into_response();
    }
    let vision = match single(headers, "x-bumi-reading") {
        Some("health") => return "bumi-mcp-npl-wifi-bridge/1".into_response(),
        Some(kind @ ("wifi" | "vision"))
            if single(headers, "content-type") == Some("application/json") =>
        {
            kind == "vision"
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let origin = json!(single(headers, "origin"));
    let limit = if vision { 16 * 1024 } else { 512 };
    let Ok(body) = axum::body::to_bytes(req.into_body(), limit).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Ok(serde_json::Value::Object(mut data)) = serde_json::from_slice(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let op = data.get("op").and_then(|v| v.as_str());
    if vision {
        if op != Some("vision")
            || data.len() != 3
            || !data
                .get("session")
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.len() == 36)
            || !data
                .get("prompt")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 2000)
        {
            return StatusCode::BAD_REQUEST.into_response();
        }
    } else if op == Some("remote") {
        if data.keys().any(|k| !matches!(k.as_str(), "op" | "session"))
            || data.get("session").is_some_and(|v| !v.is_string())
        {
            return StatusCode::BAD_REQUEST.into_response();
        }
    } else if !matches!(
        data.get("op").and_then(|v| v.as_str()),
        Some("connect" | "ping" | "disconnect" | "write")
    ) || data
        .keys()
        .any(|k| !matches!(k.as_str(), "op" | "session" | "sequence" | "hex"))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if state.token.is_empty() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    data.insert("origin".into(), origin);
    let key = format!("bumi-mcp-npl-wifi-bridge:{}", state.token);
    let payload = serde_json::Value::Object(data).to_string();
    let deadline = std::time::Duration::from_secs(if vision { 45 } else { 5 });
    match super::bumi::exchange(18091, &key, &payload, deadline).await {
        Ok(result) if vision => {
            // Never relay frame data, private error details or credentials to the classroom.
            let mut reply = json!({"status": result["status"].as_str().unwrap_or("failed")});
            if reply["status"] == "vision" {
                reply["text"] = json!(result["text"].as_str());
            }
            let mut response = json_response(StatusCode::OK, &reply);
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            response
        }
        Ok(result) => json_response(StatusCode::OK, &result),
        Err(response) => *response,
    }
}
