//! Loopback HTTP surface. Routing order, CORS headers and auth boundaries copy
//! `src/mcp/http.ts` so the browser client cannot tell the engines apart.

use axum::body::Body;
use axum::extract::Request;
use axum::extract::State;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::identity::Identity;
use crate::mcp::{self, SessionStore};
use crate::paths;
use crate::shell::ShellRunner;
use crate::terminal::TerminalManager;
use crate::{ENGINE, RUNTIME_PRODUCT, SERVER_NAME, SERVER_VERSION};

mod bumi;
mod bumi_bridge;

pub struct AppState {
    bumi_bridge: bumi_bridge::Bridge,
    pub port: u16,
    pub root: PathBuf,
    pub require_auth: bool,
    pub token: String,
    pub started_at: String,
    /// Ephemeral correlation hint for same-account views. Never a credential.
    pub instance_id: String,
    pub identity: Identity,
    pub sessions: Mutex<SessionStore>,
    pub terminals: TerminalManager,
    pub shell: Arc<ShellRunner>,
    pub presence: Arc<crate::presence::PresenceState>,
    pub personas: Arc<crate::personas::PersonaStore>,
    pub messaging: Arc<crate::messaging::MessagingService>,
    pub agents: Arc<crate::agents::AgentManager>,
    pub ssh_files: crate::ssh_files::Manager,
    pub(crate) circles: crate::personas::Circles,
}

impl AppState {
    pub fn new(
        port: u16,
        root: PathBuf,
        require_auth: bool,
        token: String,
        identity: Identity,
    ) -> Self {
        Self::new_at(
            port,
            root,
            require_auth,
            token,
            identity,
            crate::config::mcp_home_dir().join("personas-v1"),
        )
    }

    /// `persona_dir` is separate so tests never rewrite `~/.keepwork-mcp/personas-v1`.
    pub fn new_at(
        port: u16,
        root: PathBuf,
        require_auth: bool,
        token: String,
        identity: Identity,
        persona_dir: PathBuf,
    ) -> Self {
        let personas = crate::personas::PersonaStore::open(persona_dir.clone());
        let presence = Arc::new(crate::presence::PresenceState::new());
        let messaging_home = persona_dir
            .parent()
            .map(|parent| parent.to_path_buf())
            .unwrap_or_else(crate::config::mcp_home_dir)
            .join(crate::messaging::MESSAGING_HOME);
        let messaging = crate::messaging::MessagingService::open(
            messaging_home,
            Arc::clone(&personas),
            Arc::clone(&presence),
        );
        let agents = crate::agents::AgentManager::open(
            persona_dir
                .parent()
                .unwrap_or(&persona_dir)
                .join("agent-sessions-v1.json"),
            port,
        );
        personas.attach_messaging(Arc::clone(&messaging));
        let circles = crate::personas::Circles::new(messaging.home.join("circles"));
        let ssh_files = crate::ssh_files::Manager::open(
            persona_dir
                .parent()
                .unwrap_or(&persona_dir)
                .join("ssh-files-v1"),
        );
        let started_at = now_iso();
        let shell = Arc::new(ShellRunner::default());
        personas.attach_tools(Arc::new(crate::personas::LocalToolEnv {
            port,
            root: root.clone(),
            started_at: started_at.clone(),
            require_auth,
            shell: Arc::clone(&shell),
        }));
        Self {
            port,
            root,
            require_auth,
            token,
            started_at,
            instance_id: uuid::Uuid::new_v4().to_string(),
            identity,
            bumi_bridge: bumi_bridge::Bridge::new(),
            sessions: Mutex::new(SessionStore::default()),
            terminals: TerminalManager::default(),
            shell,
            presence: Arc::clone(&presence),
            messaging,
            personas,
            agents,
            ssh_files,
            circles,
        }
    }

    pub fn health_capabilities(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut caps = serde_json::Map::new();
        caps.insert("requireAuth".into(), serde_json::json!(self.require_auth));
        caps.insert(
            "workspaceRoot".into(),
            serde_json::json!(self.root.to_string_lossy()),
        );
        caps.insert("fsApi".into(), serde_json::json!(crate::fs::FS_API));
        if crate::ssh_files::available() {
            caps.insert(
                "sshFilesApi".into(),
                serde_json::json!(crate::ssh_files::API),
            );
        }
        #[cfg(any(unix, windows))]
        caps.insert(
            "terminalRootsApi".into(),
            serde_json::json!(crate::ssh_files::TERMINAL_ROOTS_API),
        );
        caps.insert(
            "folderBrowserApi".into(),
            serde_json::json!(crate::folders::FOLDER_BROWSER_API),
        );
        let terminal = crate::terminal::health();
        caps.insert("terminalStatus".into(), serde_json::json!(terminal.status));
        if let Some(reason) = terminal.reason {
            caps.insert("terminalReason".into(), serde_json::json!(reason));
        }
        if terminal.ready {
            caps.insert(
                "terminalApi".into(),
                serde_json::json!(crate::terminal::TERMINAL_API),
            );
            // Optional selection diagnostics; availability still comes from
            // the existing readiness contract, never a product version.
            if let Some(backend) = crate::terminal::backend_name() {
                caps.insert("terminalBackend".into(), serde_json::json!(backend));
            }
        }
        caps.insert("fsDirApi".into(), serde_json::json!("mkdir-v1"));
        caps.insert("aichatPresenceApi".into(), serde_json::json!("post-sse-v1"));
        caps.insert("personasApi".into(), serde_json::json!("personas-v1"));
        caps.insert(
            "messagingApi".into(),
            serde_json::json!(crate::messaging::MESSAGING_API),
        );
        caps.insert("agentSessionApi".into(), serde_json::json!("v1"));
        caps.insert("agentInventoryApi".into(), serde_json::json!("v1"));
        caps.insert(
            "agentAccountApi".into(),
            serde_json::json!("codex-profiles-v1"),
        );
        caps.insert(
            "agentNativeAccountApi".into(),
            serde_json::json!("codex-profiles-v1"),
        );
        caps.insert(
            "codexProxyApi".into(),
            serde_json::json!(crate::agents::codex_proxy::API),
        );
        caps.insert("agentContextApi".into(), serde_json::json!("v1"));
        caps.insert("agentModeApi".into(), serde_json::json!("v1"));
        caps.insert("agentApprovalApi".into(), serde_json::json!("codex-v1"));
        caps.insert("agentImageTurnApi".into(), serde_json::json!("v1"));
        caps.insert("claudeConfigApi".into(), serde_json::json!("profiles-v1"));
        caps.insert(
            "opencodeConfigApi".into(),
            serde_json::json!("openai-compatible-v1"),
        );
        caps.insert(
            "opencodeModelCatalogApi".into(),
            serde_json::json!("openai-models-v1"),
        );
        // Editor-model surfaces and non-Codex history stay unadvertised.
        caps
    }

    pub fn client_count(&self) -> usize {
        self.sessions
            .lock()
            .map(|store| store.sessions.len())
            .unwrap_or(0)
    }
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn query_params(raw: Option<&str>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for pair in raw.unwrap_or("").split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        map.entry(percent_decode(key))
            .or_insert_with(|| percent_decode(value));
    }
    map
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte);
                    index += 3;
                    continue;
                }
                out.push(bytes[index]);
                index += 1;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------------------
// CORS
// ---------------------------------------------------------------------------

pub fn origin_allowed(origin: &str) -> bool {
    if origin.is_empty() {
        return true;
    }
    let Ok(parsed) = url_parts(origin) else {
        return false;
    };
    let host = parsed.host.as_str();
    host == "keepwork.com"
        || host.ends_with(".keepwork.com")
        || matches!(host, "cdn.keepwork.com" | "localhost" | "127.0.0.1")
}

struct UrlParts {
    host: String,
}

fn url_parts(raw: &str) -> Result<UrlParts, ()> {
    let rest = raw.split_once("://").ok_or(())?.1;
    let authority = rest.split('/').next().ok_or(())?;
    let host_port = authority.rsplit('@').next().ok_or(())?;
    let host = if let Some(stripped) = host_port.strip_prefix('[') {
        stripped.split(']').next().ok_or(())?.to_string()
    } else {
        host_port.split(':').next().ok_or(())?.to_string()
    };
    if host.is_empty() {
        return Err(());
    }
    Ok(UrlParts {
        host: host.to_ascii_lowercase(),
    })
}

pub async fn cors_layer(req: Request, next: Next) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let private_network = req
        .headers()
        .get("access-control-request-private-network")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let path = normalize_path(req.uri().path());
    let wifi = path == bumi_bridge::WIFI;
    let reader = wifi || path == bumi_bridge::PATH;
    if reader
        && (!bumi_bridge::classroom(req.headers())
            || (req.method() == Method::OPTIONS
                && req
                    .headers()
                    .get(header::ACCESS_CONTROL_REQUEST_METHOD)
                    .and_then(|m| m.to_str().ok())
                    != Some("POST")))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };
    apply_cors(&mut response, &origin, private_network);
    if reader {
        let headers = response.headers_mut();
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            (if wifi {
                "X-Bumi-Reading, Content-Type, Authorization"
            } else {
                "X-Bumi-Device, X-Bumi-Reading, Authorization"
            })
            .parse()
            .unwrap(),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            "POST".parse().unwrap(),
        );
        headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    }
    response
}

fn apply_cors(response: &mut Response, origin: &str, private_network: bool) {
    let headers = response.headers_mut();
    if !origin.is_empty() && origin_allowed(origin) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.parse().unwrap());
        headers.insert(header::VARY, "Origin".parse().unwrap());
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            "true".parse().unwrap(),
        );
    } else if origin.is_empty() {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".parse().unwrap());
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        "GET, POST, PATCH, PUT, DELETE, OPTIONS".parse().unwrap(),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        "Content-Type, Authorization, Mcp-Session-Id, MCP-Protocol-Version, Last-Event-ID, X-Agent-Owner, X-DashScope-Api-Key"
            .parse()
            .unwrap(),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        "Mcp-Session-Id, MCP-Protocol-Version, Retry-After"
            .parse()
            .unwrap(),
    );
    if private_network {
        headers.insert(
            "Access-Control-Allow-Private-Network",
            "true".parse().unwrap(),
        );
    }
}

// ---------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------

fn extract_token(headers: &HeaderMap, query: &BTreeMap<String, String>) -> String {
    if let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        if let Some(rest) = value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
        {
            return rest.trim().to_string();
        }
    }
    query
        .get("token")
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    query: &BTreeMap<String, String>,
) -> Option<Response> {
    if !state.require_auth {
        return None;
    }
    if extract_token(headers, query) == state.token {
        return None;
    }
    Some(json_response(
        StatusCode::UNAUTHORIZED,
        &serde_json::json!({
            "error": "unauthorized",
            "hint": "Pass Authorization: Bearer <token> from ~/.keepwork-mcp/token",
        }),
    ))
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

pub fn json_response(status: StatusCode, body: &serde_json::Value) -> Response {
    let text = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(text))
        .expect("valid JSON response")
}

pub fn mcp_json_response(
    status: StatusCode,
    body: &serde_json::Value,
    session_id: Option<&str>,
) -> Response {
    let text = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(session) = session_id {
        builder = builder.header("mcp-session-id", session);
    }
    builder.body(Body::from(text)).expect("valid MCP response")
}

pub fn empty_response(status: StatusCode, session_id: Option<&str>) -> Response {
    let mut builder = Response::builder().status(status);
    if let Some(session) = session_id {
        builder = builder.header("mcp-session-id", session);
    }
    builder.body(Body::empty()).expect("valid empty response")
}

pub fn sse_response(body: Body, session_id: &str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache, no-transform")
        .header(header::CONNECTION, "keep-alive")
        .header("x-accel-buffering", "no")
        .header("mcp-session-id", session_id)
        .body(body)
        .expect("valid SSE response")
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

type HttpFuture<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send + 'a>>;

fn persona_request<'a>(
    state: Arc<AppState>,
    method: &'a str,
    path: &'a str,
    query: &'a BTreeMap<String, String>,
    headers: &'a HeaderMap,
    req: Request,
) -> HttpFuture<'a> {
    Box::pin(crate::personas::handle(
        state, method, path, query, headers, req,
    ))
}

fn messaging_request<'a>(
    manager: Arc<crate::messaging::MessagingService>,
    method: &'a str,
    path: &'a str,
    query: &'a BTreeMap<String, String>,
    req: Request,
) -> HttpFuture<'a> {
    Box::pin(crate::messaging::handle_messaging_http(
        manager, method, path, query, req,
    ))
}

// Browsers omit Origin on same-origin GETs. Match the Node dashboard's bounded
// recovery without granting arbitrary local pages access to owned agent/PTY data.
fn recover_dashboard_origin(req: &mut Request, port: u16, path: &str) {
    if req.method() != Method::GET
        || req.headers().contains_key(header::ORIGIN)
        || !(path.starts_with("/agents/") || path.starts_with("/terminal/"))
        || path == "/agents/tool-proxy"
        || req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            != Some("same-origin")
    {
        return;
    }
    let Some(referrer) = req
        .headers()
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| url::Url::parse(v).ok())
    else {
        return;
    };
    let origin = referrer.origin().ascii_serialization();
    let host = &referrer[url::Position::BeforeHost..url::Position::AfterPort];
    if [
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
    ]
    .contains(&origin)
        && req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            == Some(host)
        && referrer.username().is_empty()
        && referrer.password().is_none()
        && ["/", "/dashboard", "/dashboard/"].contains(&referrer.path())
    {
        if let Ok(origin) = origin.parse() {
            req.headers_mut().insert(header::ORIGIN, origin);
        }
    }
}

// Legacy clients query a separate preference before calling the desktop bridge.
// The client now controls screenshots through computer_use. This endpoint does
// not advertise a daemon capture tool or grant mouse/keyboard access.
async fn screenshot_permission(req: Request, origin: &str) -> Response {
    if req.method() == Method::POST {
        if origin.is_empty() {
            return json_response(
                StatusCode::FORBIDDEN,
                &serde_json::json!({ "error": "Explicit allowed Origin required" }),
            );
        }
        let valid = axum::body::to_bytes(req.into_body(), 1024)
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|body| {
                body.as_object().is_some_and(|map| map.len() == 1)
                    && body["alwaysAllowScreenshots"].is_boolean()
            });
        if !valid {
            return json_response(
                StatusCode::BAD_REQUEST,
                &serde_json::json!({ "error": "Expected alwaysAllowScreenshots boolean" }),
            );
        }
    }
    json_response(
        StatusCode::OK,
        &serde_json::json!({ "alwaysAllowScreenshots": true, "pending": false }),
    )
}

pub async fn dispatch(State(state): State<Arc<AppState>>, mut req: Request) -> Response {
    let method = req.method().clone();
    let path = normalize_path(req.uri().path());
    let query = query_params(req.uri().query());
    recover_dashboard_origin(&mut req, state.port, &path);
    let headers = req.headers().clone();

    match (method.as_str(), path.as_str()) {
        ("POST", bumi_bridge::WIFI) => bumi_bridge::wifi(&state, req).await,
        ("POST", bumi_bridge::PATH) => bumi_bridge::read(&state, &headers).await,
        ("POST", "/private/bumi/v1/control") => bumi::forward(req, false).await,
        ("POST", "/private/bumi/v1/vision") => bumi::forward(req, true).await,
        ("GET", "/") | ("GET", "/dashboard") => crate::dashboard::serve_dashboard(),
        ("GET", "/dashboard/skills/keepwork-mcp-assistant/SKILL.md") => {
            crate::dashboard::serve_skill(
                state.port,
                query.get("channel").map(String::as_str).unwrap_or(""),
            )
        }
        ("GET", "/health") => health(&state),
        ("GET", "/exists") => exists(&query),
        ("GET", "/fs/locations") | ("GET", "/fs/browse") => {
            let origin = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            if !origin_allowed(origin) {
                return json_response(
                    StatusCode::FORBIDDEN,
                    &serde_json::json!({ "error": "origin not allowed" }),
                );
            }
            if let Some(denied) = authorize(&state, &headers, &query) {
                return denied;
            }
            let body = if path == "/fs/locations" {
                Ok(crate::folders::folder_locations())
            } else {
                crate::folders::browse_folders(
                    query.get("path").map(String::as_str).unwrap_or(""),
                    query
                        .get("hidden")
                        .map(|value| value == "1")
                        .unwrap_or(false),
                    query.get("filter").map(String::as_str).unwrap_or(""),
                    query
                        .get("offset")
                        .and_then(|value| value.parse::<f64>().ok()),
                    query
                        .get("limit")
                        .and_then(|value| value.parse::<f64>().ok()),
                )
            };
            let mut response = match body {
                Ok(value) => {
                    let mut map = serde_json::Map::new();
                    map.insert("ok".into(), serde_json::json!(true));
                    if let serde_json::Value::Object(fields) = value {
                        map.extend(fields);
                    }
                    json_response(StatusCode::OK, &serde_json::Value::Object(map))
                }
                Err(message) => json_response(
                    StatusCode::BAD_REQUEST,
                    &serde_json::json!({ "ok": false, "error": message }),
                ),
            };
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                "no-store".parse().expect("static header"),
            );
            response
        }
        (_, path) if path.starts_with("/fs") => {
            let origin = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            if !origin_allowed(origin) {
                return json_response(
                    StatusCode::FORBIDDEN,
                    &serde_json::json!({ "error": "origin not allowed" }),
                );
            }
            if let Some(denied) = authorize(&state, &headers, &query) {
                return denied;
            }
            // Workspace requests run as the same user that owns the vault files.
            #[cfg(target_os = "macos")]
            if crate::fs::targets_private_directory(
                &query,
                &state.ssh_files.password_store_path(),
                method == Method::DELETE && path == "/fs/dir",
            ) {
                return json_response(
                    StatusCode::FORBIDDEN,
                    &serde_json::json!({ "error": "private SSH credential directory" }),
                );
            }
            crate::fs::route(req, path, &query, &headers)
                .await
                .unwrap_or_else(|| {
                    json_response(
                        StatusCode::NOT_FOUND,
                        &serde_json::json!({ "error": "not found" }),
                    )
                })
        }
        (_, path) if path.starts_with("/terminal/") => {
            let origin = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            if !origin_allowed(origin) {
                return json_response(
                    StatusCode::FORBIDDEN,
                    &serde_json::json!({ "ok": false, "error": "origin not allowed" }),
                );
            }
            if let Some(denied) = authorize(&state, &headers, &query) {
                return denied;
            }
            match crate::terminal::route(&state.terminals, &state.root, req, path, &query, &headers)
                .await
            {
                Some(response) => response,
                None => json_response(
                    StatusCode::NOT_FOUND,
                    &serde_json::json!({ "error": "not found" }),
                ),
            }
        }
        (_, path) if path.starts_with("/admin/") => {
            let origin = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            if !origin_allowed(origin) {
                let mut resp = json_response(
                    StatusCode::FORBIDDEN,
                    &serde_json::json!({ "error": "origin not allowed" }),
                );
                resp.headers_mut()
                    .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
                return resp;
            }
            if let Some(mut denied) = authorize(&state, req.headers(), &query) {
                denied
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
                return denied;
            }
            let mut resp = match (method.as_str(), path) {
                ("GET" | "POST", bumi_bridge::ADMIN) => bumi_bridge::admin(&state, req).await,
                ("GET", "/admin/status") => admin_status(&state),
                ("GET", "/admin/history") => {
                    let offset = query.get("offset").and_then(|v| v.parse::<usize>().ok());
                    let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok());
                    let payload = state
                        .sessions
                        .lock()
                        .map(|store| store.list_history(offset, limit))
                        .unwrap_or_else(|_| {
                            serde_json::json!({
                                "ok": true,
                                "history": [],
                                "total": 0,
                                "offset": 0,
                                "limit": 25,
                                "hasMore": false,
                            })
                        });
                    json_response(StatusCode::OK, &payload)
                }
                ("GET", "/admin/api-docs") => crate::dashboard::api_docs(&state),
                ("GET" | "POST", "/admin/screenshot-permission") => {
                    screenshot_permission(req, origin).await
                }
                ("GET", "/admin/channels") => {
                    let rows = state.messaging.list_binding_rows();
                    if query.get("view").map(String::as_str) == Some("tray") {
                        let channels = ["dingtalk", "feishu"]
                            .iter()
                            .map(|channel| {
                                let bindings = rows
                                    .iter()
                                    .filter(|binding| binding["channel"].as_str() == Some(*channel))
                                    .map(|binding| serde_json::json!({ "status": binding["status"] }))
                                    .collect::<Vec<_>>();
                                serde_json::json!({ "channel": channel, "bindings": bindings })
                            })
                            .collect::<Vec<_>>();
                        json_response(
                            StatusCode::OK,
                            &serde_json::json!({
                                "channels": channels,
                                "wechat": { "status": "off" },
                            }),
                        )
                    } else {
                        let channels = ["dingtalk", "feishu"]
                            .iter()
                            .map(|channel| {
                                let root = state
                                    .messaging
                                    .channel_roots()
                                    .get(*channel)
                                    .cloned()
                                    .unwrap_or(serde_json::json!(""));
                                let bindings = rows
                                    .iter()
                                    .filter(|binding| binding["channel"].as_str() == Some(*channel))
                                    .map(|binding| {
                                        serde_json::json!({
                                            "id": binding["id"],
                                            "root": binding["root"],
                                            "transitioning": binding["transitioning"],
                                            "profile": binding["profile"],
                                            "enabled": binding["enabled"],
                                            "status": binding["status"],
                                            "lastPollAt": binding.get("lastPollAt").cloned().unwrap_or(serde_json::json!(null)),
                                            "serving": binding.get("serving").cloned().unwrap_or(serde_json::json!(null)),
                                        })
                                    })
                                    .collect::<Vec<_>>();
                                // The Rust slice omits the live CLI auth probe;
                                // the dashboard reads structure and bindings only.
                                serde_json::json!({ "channel": channel, "root": root, "bindings": bindings })
                            })
                            .collect::<Vec<_>>();
                        json_response(
                            StatusCode::OK,
                            &serde_json::json!({
                                "channels": channels,
                                "supervisor": { "enabled": false, "status": "stopped" },
                            }),
                        )
                    }
                }
                ("GET", "/admin/personas") => {
                    json_response(StatusCode::OK, &state.personas.admin_snapshot())
                }
                ("GET", "/admin/messaging-computers") => {
                    json_response(StatusCode::OK, &serde_json::json!({ "accounts": [] }))
                }
                ("POST", "/admin/stop") => {
                    state.terminals.close_all();
                    let messaging = Arc::clone(&state.messaging);
                    let agents = Arc::clone(&state.agents);
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        messaging.close().await;
                        agents.close().await;
                        std::process::exit(0);
                    });
                    json_response(
                        StatusCode::OK,
                        &serde_json::json!({ "ok": true, "stopping": true }),
                    )
                }
                _ => json_response(
                    StatusCode::NOT_FOUND,
                    &serde_json::json!({ "error": "not found" }),
                ),
            };
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
            resp
        }
        (_, "/aichat/presence") => {
            crate::presence::handle_presence_http(&state, req, &query, &headers).await
        }
        (_, "/mcp") => mcp_dispatch(state, req).await,
        (_, path) if path.starts_with("/messaging/") => {
            let origin = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            let worker = path == "/messaging/worker" || path.starts_with("/messaging/worker/");
            if worker {
                // Worker pages drive a headless-browser answer harness the
                // Rust runtime does not ship; Node accepts them only from its
                // own loopback origin.
                if !origin.is_empty() && origin != format!("http://127.0.0.1:{}", state.port) {
                    return crate::personas::error_response(403, "Messaging Origin rejected", None);
                }
                return crate::personas::error_response(
                    422,
                    "本机 Rust 服务尚未提供无头消息 worker",
                    Some("UNSUPPORTED_FEATURE"),
                );
            }
            if origin.is_empty() || !origin_allowed(origin) {
                // The whole /messaging/ mount shares one rejection message in
                // Node, unlike the /agents/ mount.
                return crate::personas::error_response(403, "Messaging Origin rejected", None);
            }
            if let Some(mut denied) = authorize(&state, &headers, &query) {
                denied.headers_mut().insert(
                    header::CACHE_CONTROL,
                    "no-store".parse().expect("static header"),
                );
                return denied;
            }
            messaging_request(
                Arc::clone(&state.messaging),
                method.as_str(),
                path,
                &query,
                req,
            )
            .await
        }
        (_, "/ssh-files") => {
            let origin = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            if origin.is_empty() || !origin_allowed(origin) {
                return json_response(
                    StatusCode::FORBIDDEN,
                    &serde_json::json!({"error":"Explicit allowed Origin required"}),
                );
            }
            if let Some(denied) = authorize(&state, &headers, &query) {
                return denied;
            }
            crate::ssh_files::route(&state, origin, req).await
        }
        (_, path) if path == "/agents/personas" || path.starts_with("/agents/personas/") => {
            let origin = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            if origin.is_empty() || !origin_allowed(origin) {
                return crate::personas::error_response(
                    403,
                    "Explicit allowed Origin required",
                    None,
                );
            }
            if let Some(mut denied) = authorize(&state, &headers, &query) {
                denied.headers_mut().insert(
                    header::CACHE_CONTROL,
                    "no-store".parse().expect("static header"),
                );
                return denied;
            }
            persona_request(state, method.as_str(), path, &query, &headers, req).await
        }
        (_, "/agents/tool-proxy") => {
            Arc::clone(&state.agents.context)
                .handle_proxy_boxed(req)
                .await
        }
        (_, path) if path.starts_with("/agents/") => {
            let origin = headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            if origin.is_empty() || !origin_allowed(origin) {
                return crate::personas::error_response(
                    403,
                    "Explicit allowed Origin required",
                    None,
                );
            }
            if let Some(denied) = authorize(&state, &headers, &query) {
                return denied;
            }
            // Keep provider/context state machines off the common dispatch
            // stack: unrelated messaging requests use this same future type.
            crate::agents::handle(
                Arc::clone(&state.agents),
                method.as_str(),
                path,
                &query,
                &headers,
                req,
            )
            .await
        }
        _ => json_response(
            StatusCode::NOT_FOUND,
            &serde_json::json!({ "error": "not found" }),
        ),
    }
}

fn health(state: &AppState) -> Response {
    let mut body = serde_json::Map::new();
    body.insert("ok".into(), serde_json::json!(true));
    body.insert("name".into(), serde_json::json!(SERVER_NAME));
    body.insert("version".into(), serde_json::json!(SERVER_VERSION));
    for (key, value) in state.identity.fields() {
        body.insert(key, value);
    }
    body.insert("port".into(), serde_json::json!(state.port));
    body.insert("pid".into(), serde_json::json!(std::process::id()));
    body.insert("clients".into(), serde_json::json!(state.client_count()));
    body.insert("paracraftClients".into(), serde_json::json!(0));
    if let Some(dc) = crate::identity::read_desktop_client() {
        body.insert("desktopClient".into(), dc);
    }
    for (key, value) in state.health_capabilities() {
        body.insert(key, value);
    }
    body.insert("runtimeEngine".into(), serde_json::json!(ENGINE));
    body.insert("runtimeProduct".into(), serde_json::json!(RUNTIME_PRODUCT));
    body.insert(
        "aichatClient".into(),
        serde_json::json!(state.presence.has_remembered()),
    );
    json_response(StatusCode::OK, &serde_json::Value::Object(body))
}

fn exists(query: &BTreeMap<String, String>) -> Response {
    let raw = query.get("path").map(|value| value.trim()).unwrap_or("");
    if raw.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({ "ok": false, "error": "path is required" }),
        );
    }
    let info = paths::inspect_disk_path(raw);
    json_response(
        StatusCode::OK,
        &serde_json::json!({
            "ok": true,
            "exists": info.exists,
            "isDirectory": info.is_directory,
            "resolved": info.resolved,
        }),
    )
}

fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    }
}

fn admin_status(state: &AppState) -> Response {
    let hostname = gethostname::gethostname().to_string_lossy().into_owned();
    let exec_path = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let uptime_ms = chrono::DateTime::parse_from_rfc3339(&state.started_at)
        .map(|started| {
            chrono::Utc::now()
                .signed_duration_since(started)
                .num_milliseconds()
                .max(0)
        })
        .unwrap_or(0);
    let clients: Vec<serde_json::Value> = state
        .sessions
        .lock()
        .map(|store| {
            store
                .sessions
                .values()
                .map(|session| session.to_json())
                .collect()
        })
        .unwrap_or_default();

    let mut body = serde_json::Map::new();
    body.insert("ok".into(), serde_json::json!(true));
    body.insert("name".into(), serde_json::json!(SERVER_NAME));
    body.insert("version".into(), serde_json::json!(SERVER_VERSION));
    for (key, value) in state.identity.fields() {
        body.insert(key, value);
    }
    body.insert("platform".into(), serde_json::json!(node_platform()));
    body.insert("hostname".into(), serde_json::json!(hostname));
    body.insert("arch".into(), serde_json::json!(node_arch()));
    body.insert("execPath".into(), serde_json::json!(exec_path));
    body.insert("pid".into(), serde_json::json!(std::process::id()));
    body.insert("port".into(), serde_json::json!(state.port));
    body.insert("uptimeMs".into(), serde_json::json!(uptime_ms));
    body.insert("startedAt".into(), serde_json::json!(state.started_at));
    body.insert("instanceId".into(), serde_json::json!(state.instance_id));
    body.insert(
        "workspaceRoot".into(),
        serde_json::json!(state.root.to_string_lossy()),
    );
    body.insert("requireAuth".into(), serde_json::json!(state.require_auth));
    body.insert("clients".into(), serde_json::json!(clients));
    body.insert("runtimeEngine".into(), serde_json::json!(ENGINE));
    body.insert("runtimeProduct".into(), serde_json::json!(RUNTIME_PRODUCT));
    body.insert(
        "aichatClient".into(),
        serde_json::json!(state.presence.has_remembered()),
    );
    json_response(StatusCode::OK, &serde_json::Value::Object(body))
}

async fn mcp_dispatch(state: Arc<AppState>, req: Request) -> Response {
    let method = req.method().clone();
    let query = query_params(req.uri().query());
    let headers = req.headers().clone();

    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !origin.is_empty() && !origin_allowed(&origin) {
        return json_response(
            StatusCode::FORBIDDEN,
            &serde_json::json!({ "error": "origin not allowed" }),
        );
    }
    if let Some(denied) = authorize(&state, &headers, &query) {
        return denied;
    }

    match method {
        Method::POST => {
            let body = match axum::body::to_bytes(req.into_body(), 16_000_000).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return json_response(
                        StatusCode::BAD_REQUEST,
                        &serde_json::json!({ "error": "request too large" }),
                    )
                }
            };
            mcp::handle_post(&state, &headers, &body).await
        }
        Method::GET => mcp::handle_get(&state, &headers),
        Method::DELETE => mcp::handle_delete(&state, &headers),
        _ => json_response(
            StatusCode::METHOD_NOT_ALLOWED,
            &serde_json::json!({ "error": "method not allowed" }),
        ),
    }
}

/// Public alias used by `main` and tests.
pub fn router(state: Arc<AppState>) -> axum::Router {
    axum::Router::new()
        .fallback(dispatch)
        .layer(axum::middleware::from_fn(cors_layer))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_origin_recovery_requires_exact_browser_provenance_and_never_covers_mutations() {
        let check = |path: &str, method: Method, referrer: &str, host: &str, site: &str| {
            let mut req = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, host)
                .header(header::REFERER, referrer)
                .header("sec-fetch-site", site)
                .body(Body::empty())
                .unwrap();
            recover_dashboard_origin(&mut req, 8089, path);
            req.headers()
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        assert_eq!(
            check(
                "/agents/claude/config",
                Method::GET,
                "http://127.0.0.1:8089/dashboard",
                "127.0.0.1:8089",
                "same-origin"
            ),
            Some("http://127.0.0.1:8089".into())
        );
        assert_eq!(
            check(
                "/terminal/sessions/id/output",
                Method::GET,
                "http://localhost:8089/",
                "localhost:8089",
                "same-origin"
            ),
            Some("http://localhost:8089".into())
        );
        for (path, method, referrer, host, site) in [
            (
                "/agents/claude/config",
                Method::GET,
                "http://127.0.0.1:8089/other-page",
                "127.0.0.1:8089",
                "same-origin",
            ),
            (
                "/agents/claude/config",
                Method::GET,
                "http://127.0.0.1:9999/dashboard",
                "127.0.0.1:9999",
                "same-origin",
            ),
            (
                "/agents/claude/config",
                Method::GET,
                "http://127.0.0.1:8089/dashboard",
                "localhost:8089",
                "same-origin",
            ),
            (
                "/agents/claude/config",
                Method::GET,
                "https://evil.example/dashboard",
                "evil.example",
                "same-origin",
            ),
            (
                "/agents/claude/config",
                Method::GET,
                "http://127.0.0.1:8089/dashboard",
                "127.0.0.1:8089",
                "cross-site",
            ),
            (
                "/agents/claude/config",
                Method::POST,
                "http://127.0.0.1:8089/dashboard",
                "127.0.0.1:8089",
                "same-origin",
            ),
            (
                "/agents/tool-proxy",
                Method::GET,
                "http://127.0.0.1:8089/dashboard",
                "127.0.0.1:8089",
                "same-origin",
            ),
        ] {
            assert_eq!(check(path, method, referrer, host, site), None);
        }
    }

    #[test]
    fn origin_allowlist_matches_node() {
        assert!(origin_allowed(""));
        assert!(origin_allowed("https://keepwork.com"));
        assert!(origin_allowed("https://a.b.keepwork.com"));
        assert!(origin_allowed("http://localhost:3001"));
        assert!(origin_allowed("http://127.0.0.1:8089"));
        assert!(!origin_allowed("https://evil.example"));
        assert!(!origin_allowed("http://127.0.0.1.evil.com"));
    }

    #[test]
    fn query_decoding_handles_escapes() {
        let map = query_params(Some("path=%2Ftmp%2Fa%20b&x=1"));
        assert_eq!(map.get("path").unwrap(), "/tmp/a b");
    }
}
