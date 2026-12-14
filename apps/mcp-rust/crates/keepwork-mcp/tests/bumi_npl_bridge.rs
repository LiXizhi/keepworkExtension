//! Drive the normal MCP router in memory. A health probe never names a robot;
//! these fixtures deliberately never submit a valid BLE read.
use axum::body::Body;
use axum::http::{header, request::Builder, HeaderMap, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use keepwork_mcp::http::{router, AppState};
use keepwork_mcp::identity::Identity;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

const ADMIN: &str = "/admin/bumi-npl-ble-bridge";
const READER: &str = "/npl/webparacraft/local-api/bumi-reading";
const NAME: &str = "bumi-mcp-npl-ble-bridge";
const CLASSROOM: &str = "http://127.0.0.1:8090";
const PORT: u16 = 31231; // Not the default MCP or standalone bridge port.
const SUPPORTED: bool = cfg!(all(
    windows,
    not(any(target_vendor = "win7", feature = "win7-compat"))
));

struct Home(PathBuf);
impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(require_auth: bool) -> (Home, Router) {
    fixture_with_token(require_auth, "fixture-token")
}

fn fixture_with_token(require_auth: bool, token: &str) -> (Home, Router) {
    let root = std::env::temp_dir().join(format!("kp-ble-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let home = Home(root);
    let state = AppState::new_at(
        PORT,
        home.0.clone(),
        require_auth,
        token.into(),
        Identity::from_env(Some("standalone".into()), None),
        home.0.join("personas-v1"),
    );
    (home, router(Arc::new(state)))
}

fn request(method: &str, path: &str) -> Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
}

fn desktop(method: &str) -> Builder {
    request(method, ADMIN)
        .header("X-Keepwork-Desktop", "1")
        .header(header::CONTENT_TYPE, "application/json")
}

fn probe(origin: &str) -> Builder {
    request("POST", READER)
        .header(header::ORIGIN, origin)
        .header("X-Bumi-Reading", "health")
}

async fn send(app: &Router, builder: Builder, body: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    let request = builder.body(Body::from(body.to_owned())).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    (
        parts.status,
        parts.headers,
        body.collect().await.unwrap().to_bytes().to_vec(),
    )
}

async fn assert_info(app: &Router, update: Option<bool>, running: bool) {
    let (method, params) = match update {
        Some(value) => ("POST", json!({"running": value}).to_string()),
        None => ("GET", String::new()),
    };
    let (status, _, bytes) = send(app, desktop(method), &params).await;
    assert_eq!(status, StatusCode::OK);
    let info: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(info["name"], NAME);
    assert_eq!(info["running"], running);
    assert_eq!(info["supported"], SUPPORTED);
    assert_eq!(info["port"], PORT);
    assert_eq!(info["url"], format!("http://127.0.0.1:{PORT}{READER}"));
}

#[tokio::test]
async fn bridge_uses_mcp_port_and_can_stop_without_stopping_mcp() {
    let (_home, app) = fixture(false);
    assert_info(&app, None, SUPPORTED).await;
    if SUPPORTED {
        for running in [false, false, true, true] {
            assert_info(&app, Some(running), running).await;
            assert_info(&app, None, running).await;
            let (status, _, body) = send(&app, probe(CLASSROOM), "").await;
            if running {
                assert_eq!(status, StatusCode::OK);
                assert_eq!(body, b"bumi-mcp-npl-ble-bridge/1");
            } else {
                assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(body, b"bumi-mcp-npl-ble-bridge/stopped");
            }
            let (status, _, body) = send(&app, request("GET", "/health"), "").await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap()["port"],
                PORT
            );
        }
    } else {
        let (status, _, _) = send(&app, desktop("POST"), r#"{"running":true}"#).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        assert_info(&app, None, false).await;
        assert_eq!(
            send(&app, probe(CLASSROOM), "").await.0,
            StatusCode::NOT_IMPLEMENTED
        );
    }
}

#[tokio::test]
async fn classroom_preflight_and_reader_require_an_allowed_origin() {
    let (_home, app) = fixture(false);
    for origin in [
        CLASSROOM,
        "http://127.0.0.1:8088",
        "https://keepwork.com",
        "https://webparacraft.keepwork.com",
    ] {
        let options = request("OPTIONS", READER)
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                "x-bumi-reading, x-bumi-device",
            )
            .header("Access-Control-Request-Private-Network", "true");
        let (status, headers, _) = send(&app, options, "").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], origin);
        assert_eq!(headers["access-control-allow-private-network"], "true");
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_METHODS], "POST");
        let allowed = headers[header::ACCESS_CONTROL_ALLOW_HEADERS]
            .to_str()
            .unwrap()
            .to_ascii_lowercase();
        for name in ["x-bumi-reading", "x-bumi-device"] {
            assert!(allowed.split(',').any(|s| s.trim() == name));
        }
        let (status, headers, _) = send(&app, probe(origin), "").await;
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], origin);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            status,
            if SUPPORTED {
                StatusCode::OK
            } else {
                StatusCode::NOT_IMPLEMENTED
            }
        );
    }
    let rogue_host = Request::builder()
        .method("POST")
        .uri(READER)
        .header(header::HOST, "example.org")
        .header(header::ORIGIN, CLASSROOM)
        .header("X-Bumi-Reading", "health");
    for invalid in [
        rogue_host,
        request("OPTIONS", READER)
            .header(header::ORIGIN, CLASSROOM)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "PUT"),
        probe(CLASSROOM).header(header::ORIGIN, "https://keepwork.com"),
        request("POST", READER).header("X-Bumi-Reading", "health"),
        probe("null"),
        probe("https://keepwork.com.example.org"),
        probe("http://webparacraft.keepwork.com"),
        probe("http://127.0.0.1:54321"),
    ] {
        assert!(send(&app, invalid, "").await.0.is_client_error());
    }
}

#[tokio::test]
async fn only_desktop_can_toggle_and_both_routes_obey_pairing() {
    let (_home, app) = fixture(false);
    let stop = r#"{"running":false}"#;
    for invalid in [
        request("POST", ADMIN).header(header::CONTENT_TYPE, "application/json"),
        desktop("POST").header(header::ORIGIN, CLASSROOM),
        desktop("POST").header("Sec-Fetch-Site", "same-origin"),
        desktop("POST").header("X-Keepwork-Desktop", "1"),
    ] {
        assert!(send(&app, invalid, stop).await.0.is_client_error());
    }
    for invalid in [
        r#"{"running":"false"}"#,
        r#"{"running":false,"port":18090}"#,
    ] {
        assert_eq!(
            send(&app, desktop("POST"), invalid).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_info(&app, None, SUPPORTED).await;

    let (_private_home, private) = fixture(true);
    for (builder, body) in [
        (desktop("GET"), ""),
        (desktop("POST"), stop),
        (probe(CLASSROOM), ""),
    ] {
        assert_eq!(
            send(&private, builder, body).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    let paired = |builder: Builder| builder.header(header::AUTHORIZATION, "Bearer fixture-token");
    assert_eq!(
        send(&private, paired(desktop("GET")), "").await.0,
        StatusCode::OK
    );
    assert_eq!(
        send(&private, paired(desktop("POST")), stop).await.0,
        StatusCode::OK
    );
    let status = send(&private, paired(probe(CLASSROOM)), "").await.0;
    assert_eq!(
        status,
        if SUPPORTED {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::NOT_IMPLEMENTED
        }
    );
}

#[tokio::test]
async fn reader_rejects_arbitrary_commands_and_invalid_device_names() {
    if !SUPPORTED {
        return;
    }
    let (_home, app) = fixture(false);
    for (device, kind) in [
        ("NTXB_test", "drive"),
        ("NTXB_test", "health"),
        ("other", "status"),
        ("NTXB", "battery"),
        ("NTXB/invalid", "status"),
    ] {
        let req = request("POST", READER)
            .header(header::ORIGIN, CLASSROOM)
            .header("X-Bumi-Device", device)
            .header("X-Bumi-Reading", kind);
        assert_eq!(send(&app, req, "").await.0, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn wifi_accepts_local_and_hosted_classrooms_and_honours_auth() {
    let route = "/npl/webparacraft/local-api/bumi-wifi";
    let probe = |origin: &str| {
        request("POST", route)
            .header(header::ORIGIN, origin)
            .header("X-Bumi-Reading", "health")
    };
    let local = "http://127.0.0.1:8090";
    let (_home, app) = fixture(false);
    let hosted = "https://emscripten.keepwork.com";
    let preflight = |origin: &str| {
        request("OPTIONS", route)
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                "content-type,x-bumi-reading",
            )
            .header("Access-Control-Request-Private-Network", "true")
    };
    for origin in [
        local,
        "http://127.0.0.1:8088",
        hosted,
        "https://keepwork.com",
        "https://webparacraft.keepwork.com",
        "https://a.b.keepwork.com",
    ] {
        let (code, headers, _) = send(&app, preflight(origin), "").await;
        assert_eq!(code, StatusCode::NO_CONTENT);
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], origin);
        assert_eq!(headers["access-control-allow-private-network"], "true");
        let allowed = headers[header::ACCESS_CONTROL_ALLOW_HEADERS]
            .to_str()
            .unwrap();
        assert!(allowed.contains("X-Bumi-Reading") && allowed.contains("Content-Type"));
        let (code, headers, body) = send(&app, probe(origin), "").await;
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], origin);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        if SUPPORTED {
            assert_eq!(code, StatusCode::OK);
            assert_eq!(body, b"bumi-mcp-npl-wifi-bridge/1");
        } else {
            assert_eq!(code, StatusCode::NOT_IMPLEMENTED);
        }
    }
    for origin in [
        "https://notkeepwork.com",
        "https://a..keepwork.com",
        "http://emscripten.keepwork.com",
        "https://emscripten.keepwork.com:8443",
        "https://emscripten.keepwork.com.example.org",
        "http://127.0.0.1:8091",
        "null",
    ] {
        assert_eq!(
            send(&app, preflight(origin), "").await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(send(&app, probe(origin), "").await.0, StatusCode::FORBIDDEN);
    }
    if SUPPORTED {
        for (origin, body, expected) in [
            (
                "https://keepwork.com.invalid",
                r#"{"op":"remote"}"#,
                StatusCode::FORBIDDEN,
            ),
            (
                local,
                r#"{"op":"remote","hex":"55aa"}"#,
                StatusCode::BAD_REQUEST,
            ),
            (
                local,
                r#"{"op":"remote","session":42}"#,
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let req = request("POST", route)
                .header(header::ORIGIN, origin)
                .header("X-Bumi-Reading", "wifi")
                .header(header::CONTENT_TYPE, "application/json");
            assert_eq!(send(&app, req, body).await.0, expected);
        }
        let session = "12345678-1234-1234-1234-123456789012";
        let question = |prompt: &str| {
            serde_json::json!({"op":"vision","session":session,"prompt":prompt}).to_string()
        };
        for (origin, kind, body, expected) in [
            (
                "http://emscripten.keepwork.com",
                "vision",
                question("图中有什么"),
                StatusCode::FORBIDDEN,
            ),
            (local, "vision", question("   "), StatusCode::BAD_REQUEST),
            (
                local,
                "vision",
                question(&"字".repeat(2001)),
                StatusCode::BAD_REQUEST,
            ),
            (
                local,
                "vision",
                r#"{"op":"vision","prompt":"test"}"#.into(),
                StatusCode::BAD_REQUEST,
            ),
            (
                local,
                "vision",
                r#"{"op":"connect"}"#.into(),
                StatusCode::BAD_REQUEST,
            ),
            (local, "wifi", question("test"), StatusCode::BAD_REQUEST),
            (
                local,
                "vision",
                serde_json::json!({"op":"vision","session":session,"prompt":"test","url":"x"})
                    .to_string(),
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let req = request("POST", route)
                .header(header::ORIGIN, origin)
                .header("X-Bumi-Reading", kind)
                .header(header::CONTENT_TYPE, "application/json");
            assert_eq!(send(&app, req, &body).await.0, expected);
        }
        let invalid = request("POST", route)
            .header(header::ORIGIN, hosted)
            .header("X-Bumi-Reading", "wifi")
            .header(header::CONTENT_TYPE, "application/json");
        assert_eq!(
            send(&app, invalid, r#"{"op":"connect","ip":"localhost"}"#)
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    let (_secure, secured) = fixture(true);
    assert_eq!(
        send(&secured, probe(hosted), "").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&secured, probe(local), "").await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn remote_and_vision_share_wifi_origins_without_contacting_a_desktop() {
    // An empty internal key stops a valid request before any socket or device I/O.
    let (_home, app) = fixture_with_token(false, "");
    let (_secure, secured) = fixture(true);
    let question = json!({"op":"vision","session":"12345678-1234-1234-1234-123456789012","prompt":"图中有什么"}).to_string();
    for origin in [
        CLASSROOM,
        "https://keepwork.com",
        "https://emscripten.keepwork.com",
        "https://a.b.keepwork.com",
    ] {
        for (kind, body) in [
            ("wifi", r#"{"op":"remote"}"#),
            ("vision", question.as_str()),
        ] {
            let req = || {
                request("POST", "/npl/webparacraft/local-api/bumi-wifi")
                    .header(header::ORIGIN, origin)
                    .header("X-Bumi-Reading", kind)
                    .header(header::CONTENT_TYPE, "application/json")
            };
            let expected = if SUPPORTED {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::NOT_IMPLEMENTED
            };
            assert_eq!(send(&app, req(), body).await.0, expected);
            assert_eq!(
                send(&secured, req(), body).await.0,
                StatusCode::UNAUTHORIZED
            );
        }
    }
}
