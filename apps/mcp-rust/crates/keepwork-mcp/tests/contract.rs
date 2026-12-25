//! Black-box contract tests for the P0 surface. These assert the exact wire
//! contract the Node daemon exposes so hosts and the browser client cannot tell
//! which engine answered.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use keepwork_mcp::http::{router, AppState};
use keepwork_mcp::identity::Identity;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

fn test_state(require_auth: bool) -> Arc<AppState> {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let persona_dir =
        std::env::temp_dir().join(format!("kp-persona-contract-{}-{}", std::process::id(), n));
    Arc::new(AppState::new_at(
        8099,
        std::env::temp_dir(),
        require_auth,
        "test-token".to_string(),
        Identity::from_env(Some("standalone".to_string()), None),
        persona_dir,
    ))
}

async fn send(
    state: &Arc<AppState>,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = router(Arc::clone(state))
        .oneshot(request)
        .await
        .expect("router");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

/// Returns without draining the body: used for the endless SSE GET stream.
async fn send_headers(
    state: &Arc<AppState>,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Body) {
    let response = router(Arc::clone(state))
        .oneshot(request)
        .await
        .expect("router");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body();
    (status, headers, body)
}

fn get(path: &str) -> Request<Body> {
    Request::builder().uri(path).body(Body::empty()).unwrap()
}

#[tokio::test]
async fn health_reports_identity_and_only_served_capabilities() {
    let state = test_state(false);
    let (status, headers, body) = send(&state, get("/health")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .starts_with("application/json; charset=utf-8"));
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");

    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["name"], "keepwork-mcp");
    assert_eq!(value["version"], "0.1.2");
    assert_eq!(value["hostKind"], "standalone");
    assert_eq!(value["port"], 8099);
    assert_eq!(value["requireAuth"], false);
    assert_eq!(value["runtimeEngine"], "rust");
    assert_eq!(value["runtimeProduct"], "keepwork-mcp-runtime");
    assert!(value.get("workspaceRoot").is_some());
    // P1 advertises the local surface it serves and nothing further.
    assert_eq!(value["fsApi"], "workspace");
    assert!(matches!(
        value["terminalStatus"].as_str(),
        Some("initializing" | "ready" | "unavailable")
    ));
    if let Some(reason) = value.get("terminalReason") {
        let reason = reason.as_str().unwrap();
        assert!(reason.chars().count() <= 512);
        assert!(!reason.contains(state.root.to_str().unwrap()));
        assert!(!reason.contains(&state.token));
    }
    // Judge this response's snapshot: native readiness may change between
    // requests, so a second global capability query would make the test race.
    if value["terminalStatus"] == "ready" {
        assert_eq!(value["terminalApi"], "pty-session-v1");
    } else {
        assert!(value.get("terminalApi").is_none());
        assert_eq!(value["runtimeVariant"], "win7-win8");
        assert_eq!(value["minWindows"], serde_json::json!([6, 1, 7601]));
    }
    assert_eq!(value["personasApi"], "personas-v1");
    assert_eq!(value["agentSessionApi"], "v1");
    assert_eq!(value["agentNativeAccountApi"], "codex-profiles-v1");
    assert_eq!(value["messagingApi"], "messaging-v1");
}

#[tokio::test]
async fn cors_preflight_and_allowed_origins_match_node() {
    let state = test_state(false);
    let preflight = Request::builder()
        .method("OPTIONS")
        .uri("/health")
        .body(Body::empty())
        .unwrap();
    let (status, headers, _) = send(&state, preflight).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        headers[header::ACCESS_CONTROL_ALLOW_METHODS],
        "GET, POST, PATCH, PUT, DELETE, OPTIONS"
    );
    assert_eq!(
        headers[header::ACCESS_CONTROL_EXPOSE_HEADERS],
        "Mcp-Session-Id, MCP-Protocol-Version, Retry-After"
    );

    let with_origin = Request::builder()
        .uri("/health")
        .header(header::ORIGIN, "https://keepwork.com")
        .body(Body::empty())
        .unwrap();
    let (_, headers, _) = send(&state, with_origin).await;
    assert_eq!(
        headers[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://keepwork.com"
    );
    assert_eq!(headers[header::VARY], "Origin");
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_CREDENTIALS], "true");
}

#[tokio::test]
async fn mcp_initialize_lists_only_implemented_tools() {
    let state = test_state(false);
    let init = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"probe","version":"1"}}}"#,
        ))
        .unwrap();
    let (status, headers, body) = send(&state, init).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    let session = headers["mcp-session-id"].to_str().unwrap().to_string();

    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(value["result"]["serverInfo"]["name"], "keepwork-mcp");
    assert_eq!(
        value["result"]["capabilities"]["tools"]["listChanged"],
        true
    );
    assert_eq!(
        value["result"]["capabilities"]["experimental"]["keepwork/events"]["version"],
        1
    );

    let list = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header("mcp-session-id", &session)
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ))
        .unwrap();
    let (status, _, body) = send(&state, list).await;
    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_slice(&body).unwrap();
    let tools = value["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 5);
    assert_eq!(tools[0]["name"], "mcp_status");
    assert_eq!(tools[1]["name"], "run_terminal");
    assert_eq!(
        tools[0]["inputSchema"],
        serde_json::json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "type": "object",
            "properties": {},
        })
    );
    assert_eq!(tools[0]["execution"]["taskSupport"], "forbidden");

    let call = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header("mcp-session-id", &session)
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"mcp_status","arguments":{}}}"#,
        ))
        .unwrap();
    let (status, _, body) = send(&state, call).await;
    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["result"]["isError"], false);
    let text = value["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("# Keepwork local MCP\n\n- name: keepwork-mcp 0.1.2"));
    assert!(text.contains("- port: 8099"));
    assert!(text.ends_with("Tools: run_terminal, grep_files, mcp_status, web_search, fetch_url"));
}

#[tokio::test]
async fn mcp_unknown_tool_is_a_tool_error() {
    let state = test_state(false);
    let init = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#,
        ))
        .unwrap();
    let (_, headers, _) = send(&state, init).await;
    let session = headers["mcp-session-id"].to_str().unwrap().to_string();
    let call = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header("mcp-session-id", &session)
        .body(Body::from(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#))
        .unwrap();
    let (_, _, body) = send(&state, call).await;
    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["result"]["isError"], true);
    assert_eq!(
        value["result"]["content"][0]["text"],
        "MCP error -32602: Tool nope not found"
    );
}

#[tokio::test]
async fn streamed_replies_use_sse_framing() {
    let state = test_state(false);
    let init = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{"experimental":{"keepwork/streamedResponses":{"version":1}}},"clientInfo":{"name":"probe","version":"1"}}}"#,
        ))
        .unwrap();
    let (status, headers, body) = send(&state, init).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache, no-transform");
    assert_eq!(headers["x-accel-buffering"], "no");
    let text = String::from_utf8(body).unwrap();
    assert!(
        text.starts_with("event: message\ndata: {\"result\":{\"protocolVersion\":\"2025-03-26\"")
    );
    assert!(text.ends_with("\n\n"));
}

#[tokio::test]
async fn duplicate_get_stream_is_rejected_and_delete_closes() {
    let state = test_state(false);
    let init = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#,
        ))
        .unwrap();
    let (_, headers, _) = send(&state, init).await;
    let session = headers["mcp-session-id"].to_str().unwrap().to_string();

    let stream = Request::builder()
        .uri("/mcp")
        .header("mcp-session-id", &session)
        .body(Body::empty())
        .unwrap();
    let (status, headers, stream_body) = send_headers(&state, stream).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");

    let duplicate = Request::builder()
        .uri("/mcp")
        .header("mcp-session-id", &session)
        .body(Body::empty())
        .unwrap();
    let (status, _, body) = send(&state, duplicate).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "MCP stream already open"
    );

    // Dropping the first stream immediately releases active_streams so reconnect succeeds.
    drop(stream_body);
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let reconnect = Request::builder()
        .uri("/mcp")
        .header("mcp-session-id", &session)
        .body(Body::empty())
        .unwrap();
    let (status, _, reconnect_body) = send_headers(&state, reconnect).await;
    assert_eq!(status, StatusCode::OK);
    drop(reconnect_body);

    let delete = Request::builder()
        .method("DELETE")
        .uri("/mcp")
        .header("mcp-session-id", &session)
        .body(Body::empty())
        .unwrap();
    let (status, _, _) = send(&state, delete).await;
    assert_eq!(status, StatusCode::OK);

    // Expired/deleted session on POST /mcp returns 400 invalid session so AIChat re-initializes.
    let expired_post = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header("mcp-session-id", &session)
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ))
        .unwrap();
    let (status, _, body) = send(&state, expired_post).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "invalid session"
    );
}

/// Reads one SSE frame and reports how long it took, or `None` on timeout.
async fn next_stream_frame(
    body: &mut Body,
    wait: std::time::Duration,
) -> Option<(String, std::time::Duration)> {
    let started = std::time::Instant::now();
    match tokio::time::timeout(wait, body.frame()).await {
        Ok(Some(Ok(frame))) => {
            let data = frame.into_data().expect("sse data");
            Some((
                String::from_utf8_lossy(&data).to_string(),
                started.elapsed(),
            ))
        }
        Ok(None) => panic!("stream ended before a push"),
        Ok(Some(Err(error))) => panic!("stream failed: {error}"),
        Err(_) => None,
    }
}

#[tokio::test]
async fn persona_changes_are_pushed_to_the_mcp_stream_without_a_poll() {
    let state = test_state(false);
    let init = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#,
        ))
        .unwrap();
    let (_, headers, _) = send(&state, init).await;
    let session = headers["mcp-session-id"].to_str().unwrap().to_string();

    let stream = Request::builder()
        .uri("/mcp")
        .header("mcp-session-id", &session)
        .body(Body::empty())
        .unwrap();
    let (status, _, mut body) = send_headers(&state, stream).await;
    assert_eq!(status, StatusCode::OK);
    // The spawned stream task subscribes when it first runs.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let (status, _, _) = send(
        &state,
        persona(
            "POST",
            "/agents/personas",
            Some(
                r#"{"id":"default-persona","name":"我的分身","avatar":"🧠","prompt":"hi","executor":"auto","model":"","pinned":true,"order":0,"root":""}"#,
            ),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (first, first_latency) = next_stream_frame(&mut body, std::time::Duration::from_secs(2))
        .await
        .expect("creating a persona must reach the stream");
    assert!(
        first.contains("personas_changed"),
        "unexpected frame: {first}"
    );
    assert!(
        first_latency < std::time::Duration::from_millis(400),
        "first push took {first_latency:?}"
    );

    // Drain whatever the same edit coalesced, so the next frame can only come
    // from the change below.
    while next_stream_frame(&mut body, std::time::Duration::from_millis(300))
        .await
        .is_some()
    {}

    let (status, _, _) = send(
        &state,
        persona("POST", "/agents/personas/default-persona/read", Some("{}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Streaming previews ride on this push. Under the old revision poll a reply
    // arrived in one-second chunks instead of flowing.
    let (second, latency) = next_stream_frame(&mut body, std::time::Duration::from_secs(2))
        .await
        .expect("marking read must reach the stream");
    assert!(
        second.contains("personas_changed"),
        "unexpected frame: {second}"
    );
    assert!(
        latency < std::time::Duration::from_millis(400),
        "push took {latency:?}, which matches the old one-second poll"
    );
}

#[tokio::test]
async fn auth_guards_admin_but_not_health() {
    let state = test_state(true);
    let (status, _, body) = send(&state, get("/admin/status")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "unauthorized"
    );

    let authorized = Request::builder()
        .uri("/admin/status")
        .header(header::AUTHORIZATION, "Bearer test-token")
        .body(Body::empty())
        .unwrap();
    let (status, _, body) = send(&state, authorized).await;
    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["requireAuth"], true);
    assert_eq!(value["clients"].as_array().unwrap().len(), 0);

    let (status, _, _) = send(&state, get("/health")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn legacy_screenshot_permission_matches_desktop_and_node_policy() {
    const PATH: &str = "/admin/screenshot-permission";
    let state = test_state(true);
    assert_eq!(send(&state, get(PATH)).await.0, StatusCode::UNAUTHORIZED);
    let request = |method: &str, origin: Option<&str>, body: &'static str| {
        let mut req = Request::builder()
            .uri(PATH)
            .method(method)
            .header(header::AUTHORIZATION, "Bearer test-token")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(value) = origin {
            req = req.header(header::ORIGIN, value);
        }
        req.body(Body::from(body)).unwrap()
    };
    let origin = Some("https://keepwork.com");
    let enable = r#"{"alwaysAllowScreenshots":true}"#;
    let disable = r#"{"alwaysAllowScreenshots":false}"#;
    let mut unauthenticated = request("POST", origin, enable);
    unauthenticated.headers_mut().remove(header::AUTHORIZATION);
    assert_eq!(
        send(&state, unauthenticated).await.0,
        StatusCode::UNAUTHORIZED
    );
    for req in [
        request("GET", None, ""),
        request("POST", origin, enable),
        request("POST", origin, disable),
        request("GET", origin, ""),
    ] {
        let (status, headers, body) = send(&state, req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["alwaysAllowScreenshots"], true);
        assert_eq!(value["pending"], false);
    }
    for forbidden in [None, Some("https://evil.invalid")] {
        let req = request("POST", forbidden, enable);
        assert_eq!(send(&state, req).await.0, StatusCode::FORBIDDEN);
    }
    for invalid in [
        "{}",
        "not json",
        r#"{"alwaysAllowScreenshots":"true"}"#,
        r#"{"alwaysAllowScreenshots":true,"fullAccess":true}"#,
    ] {
        let req = request("POST", origin, invalid);
        assert_eq!(send(&state, req).await.0, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn exists_and_fs_stat_keep_node_shapes() {
    let state = test_state(false);
    let temp = std::env::temp_dir();
    let exists = get(&format!(
        "/exists?path={}",
        temp.to_string_lossy().replace(' ', "%20")
    ));
    let (status, _, body) = send(&state, exists).await;
    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["exists"], true);
    assert_eq!(value["isDirectory"], true);

    let (status, _, body) = send(&state, get("/exists")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "path is required"
    );

    let root = temp.to_string_lossy().replace(' ', "%20");
    let (status, _, body) = send(
        &state,
        get(&format!("/fs/stat?root={root}&path=missing-kp")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let value: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["exists"], false);
    assert_eq!(value["rel"], "missing-kp");

    let (status, _, body) = send(&state, get("/fs/stat?path=x")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "root is required"
    );
}

#[tokio::test]
async fn unknown_routes_answer_like_node() {
    let state = test_state(false);
    let (status, _, body) = send(&state, get("/nope")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "not found"
    );

    let root = std::env::temp_dir().to_string_lossy().replace(' ', "%20");
    let (status, _, body) = send(&state, get(&format!("/fs/list?root={root}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["ok"], true);

    let (status, _, body) = send(&state, get(&format!("/fs/nope?root={root}"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["ok"], false);

    let method = Request::builder()
        .method("POST")
        .uri("/fs/stat")
        .body(Body::empty())
        .unwrap();
    let (status, _, _) = send(&state, method).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}

fn persona(method: &str, path: &str, body: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::ORIGIN, "http://127.0.0.1:64533")
        .header("x-agent-owner", "a".repeat(32));
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    builder
        .body(Body::from(body.unwrap_or("").to_string()))
        .unwrap()
}

#[tokio::test]
async fn dingtalk_preview_negotiates_read_only_identity_without_borrowing_another_scope() {
    let home = std::env::temp_dir().join(format!("kp-ding-preview-{}", uuid::Uuid::new_v4()));
    let state = Arc::new(AppState::new_at(
        8099,
        home.clone(),
        false,
        "fixture-token".into(),
        Identity::from_env(Some("standalone".into()), None),
        home.join("personas-v1"),
    ));
    let route = "/agents/personas/default-persona/dingtalk-preview";
    let (status, _, _) = send(
        &state,
        persona(
            "POST",
            "/agents/personas",
            Some(r#"{"id":"default-persona","name":"小禾","prompt":"你是客服。","root":""}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = send(
        &state,
        persona(
            "GET",
            "/agents/personas/default-persona/messaging-options",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let options: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(options["dingtalkAutoReplyPreviewVersion"], 1);
    assert_eq!(options["dingtalkPreviewWikiVersion"], 1);
    let (status, _, body) = send(&state, persona("POST",route, Some(
        r#"{"binding":"","mode":"rules","name":"草稿名","prompt":"对外称呼：小满。禁止联网。","root":"private","knowledge":["secrets"],"knowledgeMode":"exclude"}"#,
    ))).await;
    assert_eq!(status, StatusCode::OK);
    let rules: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(rules["publicName"], "小满");
    assert_eq!(rules["tools"], serde_json::json!(["datetime"]));
    for (request, name) in [
        (
            r#"{"action":"preview-auto-reply","binding":"","name":"草稿名","question":"你叫什么？"}"#,
            "草稿名",
        ),
        (r#"{"question":"你叫什么名字？"}"#, "小禾"),
    ] {
        let (status, _, body) = send(&state, persona("POST", route, Some(request))).await;
        assert_eq!(status, StatusCode::OK);
        let reply: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["status"], "draft");
        assert_eq!(
            reply["text"],
            format!("【AI 代答】我叫{name}，是这个钉钉账号主人的 AI 分身。")
        );
    }
    let (status, _, _) = send(
        &state,
        persona(
            "POST",
            route,
            Some(r#"{"binding":"not-owned","question":"你叫什么？"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, _, body) = send(
        &state,
        persona("GET", "/agents/personas/default-persona", None),
    )
    .await;
    let detail: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(detail["name"], "小禾");
    assert_eq!(detail["messages"], serde_json::json!([]));
    assert_eq!(detail["channels"], serde_json::json!([]));

    let brain = home.join("brain");
    for (folder, title) in [
        ("public", "活动模型是一种可以在电影方块中表演的演员。"),
        ("private", "活动模型是内部保密甲。"),
    ] {
        std::fs::create_dir_all(brain.join(folder)).unwrap();
        std::fs::write(brain.join(folder).join("guide.md"), title).unwrap();
    }
    let profile = serde_json::json!({"id":"default-persona","name":"小禾","prompt":"你是客服。","root":brain}).to_string();
    for owner in ["a", "b"] {
        let mut request = persona("POST", "/agents/personas", Some(&profile));
        request
            .headers_mut()
            .insert("x-agent-owner", owner.repeat(32).parse().unwrap());
        let (status, _, _) = send(&state, request).await;
        assert_eq!(status, StatusCode::OK);
    }
    let setup = serde_json::json!({
        "channel":"dingtalk","root":brain,"profile":"one:user",
        "config":{"version":1,"groups":[],"knowledge":["public"],"keywords":[]},
        "prompt":"禁止联网。请根据公开资料回答。"
    })
    .to_string();
    let (status, _, body) = send(&state, persona("POST", "/messaging/config", Some(&setup))).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let row: Value = serde_json::from_slice(&body).unwrap();
    let binding = &row["id"];
    let bind = serde_json::json!({"binding":binding}).to_string();
    let (status, _, _) = send(
        &state,
        persona("POST", "/agents/personas/default-persona/bind", Some(&bind)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let before = state.messaging.list_views();
    let request = serde_json::json!({
        "binding":binding,"question":"什么是活动模型？","knowledge":["private"],"knowledgeMode":"exclude","root":home
    }).to_string();
    let mut wrong_owner = persona("POST", route, Some(&request));
    wrong_owner
        .headers_mut()
        .insert("x-agent-owner", "b".repeat(32).parse().unwrap());
    let (status, _, _) = send(&state, wrong_owner).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, body) = send(&state, persona("POST", route, Some(&request))).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let response: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(response["tools"], serde_json::json!(["knowledge"]));
    assert!(
        response["text"].as_str().unwrap().contains("电影方块"),
        "{response}"
    );
    assert!(!response.to_string().contains("内部保密甲"));
    let rules = serde_json::json!({"binding":binding,"mode":"rules"}).to_string();
    let (_, _, body) = send(&state, persona("POST", route, Some(&rules))).await;
    let response: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        response["tools"],
        serde_json::json!(["knowledge", "datetime"])
    );
    assert!(response["rules"].to_string().contains("根据公开资料"));
    assert_eq!(state.messaging.list_views(), before);

    let wiki = "/agents/personas/default-persona/dingtalk-preview-wiki";
    // A non-empty saved allowlist always wins, even over a forged empty one.
    let (status, _, _) = send(&state, persona("POST", wiki, Some(&request))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let notes = brain.join("_wiki/notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(
        notes.join("terms.md"),
        "# 术语\n\n| Live Model (活动模型) | Full bone hierarchy for use as actor |\n敏感词条是 api_key 的示例。",
    )
    .unwrap();
    let empty = serde_json::json!({
        "channel":"dingtalk","root":brain,"profile":"two:user",
        "config":{"version":1,"groups":[],"knowledge":[],"keywords":[]},
        "prompt":"禁止联网。"
    })
    .to_string();
    let (status, _, body) = send(&state, persona("POST", "/messaging/config", Some(&empty))).await;
    assert_eq!(status, StatusCode::OK);
    let row: Value = serde_json::from_slice(&body).unwrap();
    let bind = serde_json::json!({"binding":row["id"]}).to_string();
    let (status, _, _) = send(
        &state,
        persona("POST", "/agents/personas/default-persona/bind", Some(&bind)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let before = state.messaging.list_views();
    let lookup = |question: &str| {
        serde_json::json!({
            "binding":row["id"], "question":question, "knowledge":["private"],
            "root":brain.join("private"), "knowledgeMode":"exclude"
        })
        .to_string()
    };
    let question = lookup("什么是活动模型");
    let mut other = persona("POST", wiki, Some(&question));
    other
        .headers_mut()
        .insert("x-agent-owner", "b".repeat(32).parse().unwrap());
    let (status, _, _) = send(&state, other).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = send(
        &state,
        persona("POST", wiki, Some(r#"{"question":"什么是活动模型"}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for q in [
        "什么是活动模型",
        "请问，活动模型是什么？",
        "介绍一下活动模型",
    ] {
        let (status, _, body) = send(&state, persona("POST", wiki, Some(&lookup(q)))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            serde_json::json!({
                "matched":true,"source":"_wiki/notes/terms.md",
                "text":"Live Model (活动模型)，Full bone hierarchy for use as actor"
            })
        );
    }
    for q in [
        "你是谁",
        "活动模型的最新价格",
        "什么是敏感词条",
        "请介绍活动模型并报价",
    ] {
        let (status, _, body) = send(&state, persona("POST", wiki, Some(&lookup(q)))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            serde_json::json!({"matched":false})
        );
    }
    // Neither a previous client nor the settings chat tool can see the local answer.
    let (status, _, body) = send(&state, persona("POST", route, Some(&question))).await;
    assert_eq!(status, StatusCode::OK);
    let public: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(public["sources"], serde_json::json!([]));
    assert!(!public.to_string().contains("bone hierarchy"));
    assert_eq!(state.messaging.list_views(), before);
    drop(state);
    std::fs::remove_dir_all(home).unwrap();
}

#[tokio::test]
async fn personas_round_trip_without_a_login() {
    let state = test_state(false);
    let (status, _, _) = send(&state, get("/agents/personas")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, body) = send(
        &state,
        Request::builder()
            .uri("/agents/personas")
            .header(header::ORIGIN, "http://127.0.0.1:64533")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["error"],
        "Agent owner key required"
    );

    let (status, _, body) = send(
        &state,
        persona(
            "POST",
            "/agents/personas",
            Some(
                r#"{"id":"default-persona","name":"我的分身","avatar":"🧠","prompt":"hi","executor":"auto","model":"","pinned":true,"order":0,"root":""}"#,
            ),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let created: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(created["name"], "我的分身");
    assert!(created.get("owner").is_none());

    let (status, _, body) = send(&state, persona("GET", "/agents/personas", None)).await;
    assert_eq!(status, StatusCode::OK);
    let listed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(listed["agents"].as_array().unwrap().len(), 1);

    let (status, _, body) = send(
        &state,
        persona(
            "POST",
            "/agents/personas/default-persona/messages",
            Some(r#"{"requestId":"m-bad","text":"hello","contextMode":"nope"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["code"],
        "UNSUPPORTED_FEATURE"
    );

    let (status, _, body) = send(
        &state,
        persona(
            "POST",
            "/agents/personas/default-persona/messages",
            Some(r#"{"requestId":"m1","text":"hello","contextMode":"conversation","ownerComposer":true}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["job"]["state"],
        "queued"
    );

    let mut detail = Value::Null;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let (status, _, body) = send(
            &state,
            persona("GET", "/agents/personas/default-persona", None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        detail = serde_json::from_slice(&body).unwrap();
        if detail["job"]["state"] == "needs-login" {
            break;
        }
    }
    assert_eq!(detail["job"]["state"], "needs-login");
    assert_eq!(detail["messages"].as_array().unwrap().len(), 1);

    let (status, _, _) = send(
        &state,
        persona(
            "POST",
            "/agents/personas/default-persona/messages",
            Some(r#"{"requestId":"m1","text":"hello again","contextMode":"conversation"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = send(
        &state,
        persona("GET", "/agents/personas/default-persona", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let detail: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(detail["messages"].as_array().unwrap().len(), 1);

    let (status, _, body) = send(
        &state,
        persona("POST", "/agents/personas/default-persona/clear", Some("{}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(serde_json::from_slice::<Value>(&body).unwrap()["messages"]
        .as_array()
        .unwrap()
        .is_empty());

    let (status, _, body) = send(&state, persona("GET", "/admin/personas", None)).await;
    assert_eq!(status, StatusCode::OK);
    let admin: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(admin["personas"][0]["name"], "我的分身");

    let (status, _, body) = send(&state, get("/dashboard")).await;
    assert_eq!(status, StatusCode::OK);
    let html = String::from_utf8(body).unwrap();
    assert!(html.contains("分身"));
    assert!(html.contains("view-chat"));

    let (status, headers, mut stream) =
        send_headers(&state, persona("GET", "/agents/personas/events", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    let frame = tokio::time::timeout(std::time::Duration::from_secs(2), stream.frame())
        .await
        .expect("sse timed out")
        .expect("sse frame")
        .expect("sse data")
        .into_data()
        .unwrap();
    assert!(String::from_utf8_lossy(&frame).contains("event: changed"));
}
