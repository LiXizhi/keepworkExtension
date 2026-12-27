use super::*;

#[test]
fn matching_staged_and_bundled_upgrade_promotes_once_after_an_older_cache() {
    let root = root();
    let release = fixture_manifest("0.2.224");
    write_bundle(&root.join("bundle"), &release);
    write_bundle(&root.join("store/pending"), &release);
    write_bundle(&root.join("store/current"), &fixture_manifest("0.2.194"));
    let supervisor = RuntimeSupervisor::new(RuntimeConfig {
        id: "mcp".into(),
        products: vec![RUST_MCP_PRODUCT.into()],
        port: 0,
        health_path: "/health".into(),
        updates_enabled: false,
        bundled_dir: root.join("bundle"),
        store_dir: root.join("store"),
        feed_url: String::new(),
    });
    supervisor
        .save_active_record(&ActiveRuntimeRecord {
            current: Some("current".into()),
            pending: Some("pending".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        supervisor
            .select_best_local_runtime(true)
            .unwrap()
            .2
            .as_deref(),
        Some("pending")
    );
    assert_eq!(supervisor.select_best_local_runtime(false).unwrap().2, None);
    write_bundle(&root.join("store/current"), &release);
    assert_eq!(
        supervisor
            .select_best_local_runtime(true)
            .unwrap()
            .2
            .as_deref(),
        Some("current")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rust_takes_priority_over_vscode_node_regardless_of_version() {
    let root = root();
    write_bundle(&root, &fixture_manifest("0.2.224"));
    let mut candidate = validate_runtime_dir(&root, RUST_MCP_PRODUCT).unwrap();
    let mut peer = HealthProbeResult {
        compatible: true,
        pid: std::process::id() + 1,
        runtime_version: "0.1.84".into(),
        runtime_commit: String::new(),
        runtime_built_at: String::new(),
        runtime_engine: String::new(),
        host_kind: "vscode-extension".into(),
    };
    assert!(vscode_handoff::eligible(&peer, &candidate));
    peer.runtime_engine = "node".into();
    assert!(vscode_handoff::eligible(&peer, &candidate));
    for version in ["", "unknown", "0.2.224", "0.3.0"] {
        peer.runtime_version = version.into();
        assert!(vscode_handoff::eligible(&peer, &candidate));
    }
    peer.runtime_engine = "rust".into();
    assert!(!vscode_handoff::eligible(&peer, &candidate));
    peer.runtime_engine = "node".into();
    peer.runtime_version = "0.1.84".into();
    for owner in ["local-helper", "desktop", "unknown"] {
        peer.host_kind = owner.into();
        assert!(!vscode_handoff::eligible(&peer, &candidate));
    }
    peer.host_kind = "vscode-extension".into();
    candidate.engine = "node".into();
    assert!(!vscode_handoff::eligible(&peer, &candidate));
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn stop_uses_one_connection_and_requires_a_matching_admin_identity() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    for (version, changed) in [
        (Some("0.1.84"), true),
        (Some("0.1.84"), false),
        (None, true),
        (None, false),
    ] {
        let root = root();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = HealthProbeResult {
            compatible: true,
            pid: std::process::id() + 1,
            runtime_version: version.unwrap_or_default().into(),
            runtime_commit: String::new(),
            runtime_built_at: String::new(),
            runtime_engine: String::new(),
            host_kind: "vscode-extension".into(),
        };
        let mut body =
            json!({"name":"keepwork-mcp","pid":peer.pid,"port":port,"startedAt":"original"});
        fs::write(root.join("instance.json"), body.to_string()).unwrap();
        body["ok"] = json!(true);
        body["hostKind"] = json!(peer.host_kind);
        if let Some(version) = version {
            body["runtimeVersion"] = json!(version);
        }
        body["workspaceRoot"] = json!(root);
        body["fsApi"] = json!("workspace");
        body["requireAuth"] = json!(false);
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut conn = BufReader::new(socket);
            let mut requests = Vec::new();
            loop {
                let mut line = String::new();
                if conn.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                requests.push(line.trim().to_owned());
                loop {
                    line.clear();
                    if conn.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                if changed && requests.len() == 2 {
                    if version.is_some() {
                        body["startedAt"] = json!("replacement");
                    } else {
                        body["runtimeVersion"] = json!("1.0.0");
                    }
                }
                if requests.len() == 3 {
                    body = json!({"ok":true,"stopping":true});
                }
                let response = body.to_string();
                conn.get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                            response.len(),
                            response
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            }
            requests
        });
        let accepted = tokio::time::timeout(
            Duration::from_secs(3),
            vscode_handoff::release(&root, port, &peer),
        )
        .await
        .unwrap();
        let requests = tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        let mut expected = vec!["GET /health HTTP/1.1", "GET /admin/status HTTP/1.1"];
        if !changed {
            expected.push("POST /admin/stop HTTP/1.1");
        }
        assert_eq!(requests, expected);
        assert_eq!(accepted.is_some(), !changed);
        fs::remove_dir_all(root).unwrap();
    }
}

// Opt-in end-to-end check with independent released binaries. Never start a
// fixture on the shared port or allow either daemon to touch the live profile.
#[tokio::test]
#[ignore = "set KP_TEST_VSCODE_CLI and KP_TEST_RUST_BUNDLE to installed artifacts"]
async fn live_vscode_to_rust_handoff() {
    let cli = PathBuf::from(std::env::var_os("KP_TEST_VSCODE_CLI").unwrap());
    let bundle = PathBuf::from(std::env::var_os("KP_TEST_RUST_BUNDLE").unwrap());
    let real = validate_runtime_dir(&bundle, RUST_MCP_PRODUCT).unwrap();
    assert!(real.is_rust());
    for (startup, auth) in [(true, false), (true, true), (false, false), (false, true)] {
        let root = root();
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_ne!(port, MCP_PORT);
        let ws = root.join("custom-workspace");
        let dir = root.join("store/staged");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::copy(bundle.join(&real.entry), dir.join(&real.entry)).unwrap();
        let mut raw: Value =
            serde_json::from_slice(&fs::read(bundle.join("runtime.json")).unwrap()).unwrap();
        raw["args"] = json!(["--port", port.to_string()]);
        raw["env"] = json!({"USERPROFILE":root,"HOME":root,"KEEPWORK_MCP_REQUIRE_AUTH":"0"});
        fs::write(dir.join("runtime.json"), raw.to_string()).unwrap();
        write_bundle(&root.join("bundle"), &fixture_manifest("0.0.1"));
        let mut supervisor = RuntimeSupervisor::new(RuntimeConfig {
            id: "mcp".into(),
            products: vec![RUST_MCP_PRODUCT.into()],
            port,
            health_path: "/health".into(),
            updates_enabled: false,
            bundled_dir: root.join("bundle"),
            store_dir: root.join("store"),
            feed_url: String::new(),
        });
        supervisor.mcp_home = root.join(".keepwork-mcp");
        supervisor
            .save_active_record(&ActiveRuntimeRecord {
                pending: startup.then(|| "staged".into()),
                current: (!startup).then(|| "staged".into()),
                ..Default::default()
            })
            .unwrap();
        let mut node = tokio::process::Command::new("node");
        node.arg(&cli)
            .arg("--port")
            .arg(port.to_string())
            .arg("--root")
            .arg(&ws)
            .env("USERPROFILE", &root)
            .env("HOME", &root)
            .env("KEEPWORK_MCP_REQUIRE_AUTH", "0")
            .current_dir(&root)
            .kill_on_drop(true)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if auth {
            node.arg("--require-auth");
        }
        if !startup {
            node.env("KEEPWORK_MCP_RUNTIME_VERSION", "99.0.0");
        }
        let mut child = node.spawn().unwrap();
        let before = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(peer) = supervisor.probe_health().await {
                    break peer;
                }
                assert!(child.try_wait().unwrap().is_none());
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(Some(before.pid), child.id());
        assert_eq!(before.host_kind, "vscode-extension");
        if !startup {
            assert_eq!(before.runtime_version, "99.0.0");
        }
        // An instance record from another process must never authorize a stop.
        let instance_file = supervisor.mcp_home.join("instance.json");
        let instance = fs::read(&instance_file).unwrap();
        fs::write(&instance_file, b"{}").unwrap();
        let refused = supervisor.ensure_started(startup).await;
        assert_eq!(refused.state, "attached");
        assert_eq!(refused.pid, before.pid);
        assert!(!refused.error.is_empty());
        assert!(child.try_wait().unwrap().is_none());
        fs::write(&instance_file, instance).unwrap();
        let token = auth.then(|| fs::read_to_string(supervisor.mcp_home.join("token")).unwrap());
        println!(
            "port={port} startup={startup} auth={auth} | before: {} {} pid={} | mismatched instance preserved",
            before.host_kind, before.runtime_version, before.pid
        );
        let status = supervisor.ensure_started(startup).await;
        assert_eq!(status.state, "running", "{}", status.error);
        assert_eq!(status.engine, "rust");
        assert_eq!(status.version, real.version);
        assert_eq!(status.owner, "desktop");
        assert!(tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
        let record = RuntimeSupervisor::load_active_record(&root.join("store"));
        assert_eq!(record.current.as_deref(), Some("staged"));
        assert!(record.pending.is_none());
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let health: Value = client
            .get(format!("http://127.0.0.1:{port}/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["pid"], status.pid);
        assert_eq!(health["requireAuth"], auth);
        if let Some(token) = token {
            let admin = format!("http://127.0.0.1:{port}/admin/status");
            assert!(!client
                .get(&admin)
                .send()
                .await
                .unwrap()
                .status()
                .is_success());
            assert!(client
                .get(&admin)
                .bearer_auth(token.trim())
                .send()
                .await
                .unwrap()
                .status()
                .is_success());
        }
        assert_eq!(Path::new(health["workspaceRoot"].as_str().unwrap()), ws);
        assert_eq!(supervisor.ensure_started(true).await.pid, status.pid);
        println!("port={port} auth={auth} | after: {} {} pid={} | workspace preserved, restart reused PID", status.engine, status.version, status.pid);
        drop(supervisor);
        fs::remove_dir_all(root).unwrap();
    }
}
