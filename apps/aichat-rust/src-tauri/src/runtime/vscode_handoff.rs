//! Transfer from the VS Code Node daemon at startup or on a heartbeat. Never signal a PID
//! supplied by an external listener, or reconnect to send a stop request.
use super::*;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::Request;
use hyper_util::rt::TokioIo;
use tokio::time::timeout;

pub(super) struct Settings {
    root: PathBuf,
    require_auth: bool,
}

impl Settings {
    pub(super) fn apply(&self, cmd: &mut Command) {
        cmd.env("KEEPWORK_MCP_ROOT", &self.root);
        if self.require_auth {
            cmd.env("KEEPWORK_MCP_REQUIRE_AUTH", "1");
        }
    }
}

pub(super) fn eligible(peer: &HealthProbeResult, candidate: &RuntimeManifest) -> bool {
    peer.compatible
        && peer.host_kind == "vscode-extension"
        && peer.pid > 0
        && peer.pid != std::process::id()
        // Older extensions (including 0.1.84) omit runtimeEngine.
        && (peer.runtime_engine.is_empty() || peer.runtime_engine.eq_ignore_ascii_case("node"))
        // Node and Rust ship independently. Versions identify the peer during
        // revalidation, but do not decide which host owns the shared port.
        && candidate.is_rust()
}

async fn request(
    sender: &mut http1::SendRequest<Empty<Bytes>>,
    port: u16,
    path: &str,
    token: Option<&str>,
) -> Option<Value> {
    let mut req = Request::builder()
        .method(if path == "/admin/stop" { "POST" } else { "GET" })
        .uri(path)
        .header("Host", format!("127.0.0.1:{port}"));
    if let Some(token) = token {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let response = sender
        .send_request(req.body(Empty::new()).ok()?)
        .await
        .ok()?;
    if response.status() != 200 {
        return None;
    }
    let bytes = Limited::new(response.into_body(), 1024 * 1024)
        .collect()
        .await
        .ok()?
        .to_bytes();
    serde_json::from_slice(&bytes).ok()
}

pub(super) async fn release(home: &Path, port: u16, peer: &HealthProbeResult) -> Option<Settings> {
    let read_instance = || -> Option<Value> {
        serde_json::from_slice(&fs::read(home.join("instance.json")).ok()?).ok()
    };
    let instance = read_instance()?;
    let matches_instance = |value: &Value| {
        value["name"] == "keepwork-mcp" && value["pid"] == peer.pid && value["port"] == port
    };
    if !matches_instance(&instance) || instance["startedAt"].as_str()?.is_empty() {
        return None;
    }
    let socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .ok()?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(socket)).await.ok()?;
    tokio::spawn(connection);
    let matches_peer = |value: &Value| {
        matches_instance(value)
            && value["ok"] == true
            && value["hostKind"] == peer.host_kind
            && value.get("runtimeVersion").map_or_else(
                || peer.runtime_version.is_empty(),
                |version| version == &peer.runtime_version,
            )
            && value["runtimeCommit"].as_str().unwrap_or_default() == peer.runtime_commit
    };
    let health = request(&mut sender, port, "/health", None).await?;
    if !matches_peer(&health)
        || health["fsApi"] != "workspace"
        || health["runtimeEngine"].as_str().unwrap_or_default() != peer.runtime_engine
    {
        return None;
    }
    let require_auth = health["requireAuth"].as_bool()?;
    let root = PathBuf::from(health["workspaceRoot"].as_str()?);
    if !root.is_absolute() || !root.is_dir() {
        return None;
    }
    let token = if require_auth {
        Some(
            fs::read_to_string(home.join("token"))
                .ok()?
                .trim()
                .to_owned(),
        )
    } else {
        None
    };
    let status = request(&mut sender, port, "/admin/status", token.as_deref()).await?;
    if !matches_peer(&status)
        || status["startedAt"] != instance["startedAt"]
        || status["workspaceRoot"] != health["workspaceRoot"]
        || status["requireAuth"] != require_auth
        || read_instance()? != instance
    {
        return None;
    }
    let ack = request(&mut sender, port, "/admin/stop", token.as_deref()).await?;
    (ack["ok"] == true && ack["stopping"] == true).then_some(Settings { root, require_auth })
}

impl RuntimeSupervisor {
    pub(super) async fn handoff_vscode(
        &self,
        peer: &HealthProbeResult,
        dir: &Path,
        candidate: &RuntimeManifest,
    ) -> Result<(), &'static str> {
        if !(candidate.args.is_empty() && self.config.port == MCP_PORT)
            && candidate.args != ["--port", &self.config.port.to_string()]
        {
            return Err("Rust MCP 启动参数与共享端口不匹配");
        }
        // Prove the executable can actually start on this machine before
        // interrupting the working service. Build info never binds the port.
        manifest::validate_native_runtime_identity(dir, candidate)
            .map_err(|_| "Rust MCP 程序身份校验失败")?;
        let mut cmd = tokio::process::Command::new(dir.join(&candidate.entry));
        cmd.arg("--build-info").current_dir(dir).kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let info = timeout(Duration::from_secs(5), cmd.output())
            .await
            .ok()
            .and_then(Result::ok)
            .filter(|out| out.status.success())
            .and_then(|out| serde_json::from_slice::<Value>(&out.stdout).ok())
            .ok_or("Rust MCP 启动预检失败")?;
        if info["marker"] != "keepwork-mcp-build-v1"
            || info["product"] != RUST_MCP_PRODUCT
            || info["engine"] != "rust"
            || info["version"] != candidate.version
            || info["commit"] != candidate.commit
        {
            return Err("Rust MCP 构建信息不匹配");
        }
        let settings = timeout(
            Duration::from_secs(4),
            release(&self.mcp_home, self.config.port, peer),
        )
        .await
        .ok()
        .flatten()
        .ok_or("无法确认原实例身份或退出请求未获确认")?;
        *self.inherited_settings.lock().unwrap() = Some(settings);
        // Node acknowledges before closing the listener. The normal startup
        // path checks vacancy again and verifies the new child's identity.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if matches!(
                tokio::time::timeout_at(deadline, self.require_vacant_port()).await,
                Ok(Ok(()))
            ) {
                return Ok(());
            }
        }
        Err("原服务端口仍被占用")
    }
}
