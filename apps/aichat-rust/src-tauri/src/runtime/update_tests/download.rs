use super::*;

#[tokio::test]
async fn staging_bootstraps_without_a_baseline_and_compares_only_observed_same_engine_versions() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (bundle, engine, peer_version, expected_staged) in [
        (None, "", "", true),
        (None, "", "9.0.0", true),
        (Some("0.2.0"), "", "9.0.0", true),
        (Some("0.2.0"), "node", "9.0.0", true),
        (Some("0.2.0"), "rust", "0.4.0", false),
        (None, "rust", "0.4.0", false),
    ] {
        let root = root();
        if let Some(version) = bundle {
            write_bundle(&root.join("bundle"), &fixture_manifest(version));
        }
        let mut feed = fixture_manifest("0.3.0");
        write_bundle(&root.join("remote"), &feed);
        let zip = root.join("runtime.zip");
        create_zip_from_dir(&root.join("remote"), &zip).unwrap();
        let bytes = fs::read(zip).unwrap();
        feed.size = bytes.len() as u64;
        feed.sha256 = sha256_hex(&bytes);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        feed.url = format!("http://127.0.0.1:{port}/runtime.zip");
        let remote = serde_json::to_vec(&feed).unwrap();
        let mut peer =
            json!({"name":"keepwork-mcp", "pid":std::process::id(), "hostKind":"vscode-extension"});
        if !engine.is_empty() {
            peer["runtimeEngine"] = json!(engine);
        }
        if !peer_version.is_empty() {
            peer["runtimeVersion"] = json!(peer_version);
        }
        let peer = serde_json::to_vec(&peer).unwrap();
        let downloads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&downloads);
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                let length = socket.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..length]);
                let body = if request.contains("GET /health ") {
                    &peer
                } else if request.contains("GET /feed ") {
                    &remote
                } else {
                    count.fetch_add(1, Ordering::Relaxed);
                    &bytes
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(body).await;
            }
        });
        let supervisor = RuntimeSupervisor::new(RuntimeConfig {
            id: "mcp".into(),
            products: vec![RUST_MCP_PRODUCT.into()],
            port,
            health_path: "/health".into(),
            updates_enabled: true,
            bundled_dir: root.join("bundle"),
            store_dir: root.join("store"),
            feed_url: format!("http://127.0.0.1:{port}/feed"),
        });
        assert_eq!(supervisor.ensure_started(false).await.state, "attached");
        let (status, staged) = supervisor.check_for_update().await;
        assert_eq!(
            staged, expected_staged,
            "bundle={bundle:?}, engine={engine}, peer={peer_version}: {}",
            status.update_error
        );
        assert_eq!(
            status.update_state,
            if expected_staged { "staged" } else { "idle" }
        );
        assert_eq!(status.owner, "vscode-extension");
        let active = RuntimeSupervisor::load_active_record(&root.join("store"));
        assert_eq!(active.pending.is_some(), expected_staged);
        assert!(
            active.current.is_none(),
            "a download never activates or replaces the peer"
        );
        assert!(supervisor.child.lock().unwrap().is_none());
        assert_eq!(
            downloads.load(Ordering::Relaxed),
            usize::from(expected_staged)
        );
        server.abort();
        let _ = server.await;
        drop(supervisor);
        fs::remove_dir_all(root).unwrap();
    }
}

#[tokio::test]
async fn mcp_download_reports_partial_progress_without_activating_the_runtime() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = root();
    let mut feed = fixture_manifest("0.3.0");
    write_bundle(&root.join("bundle"), &fixture_manifest("0.2.0"));
    write_bundle(&root.join("remote"), &feed);
    let zip = root.join("remote.zip");
    create_zip_from_dir(&root.join("remote"), &zip).unwrap();
    let payload = fs::read(zip).unwrap();
    feed.size = payload.len() as u64;
    feed.sha256 = sha256_hex(&payload);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    feed.url = format!("{base}/runtime.zip");
    let body = serde_json::to_string(&feed).unwrap();
    let (release, wait) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 2048];
        socket.read(&mut request).await.unwrap();
        socket
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        drop(socket);
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.read(&mut request).await.unwrap();
        socket
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let half = payload.len() / 2;
        socket.write_all(&payload[..half]).await.unwrap();
        wait.await.unwrap();
        socket.write_all(&payload[half..]).await.unwrap();
    });
    let supervisor = Arc::new(RuntimeSupervisor::new(RuntimeConfig {
        id: "mcp".into(),
        products: vec![RUST_MCP_PRODUCT.into()],
        port: 0,
        health_path: "/health".into(),
        updates_enabled: true,
        bundled_dir: root.join("bundle"),
        store_dir: root.join("store"),
        feed_url: format!("{base}/feed"),
    }));
    let task = {
        let supervisor = Arc::clone(&supervisor);
        tokio::spawn(async move { supervisor.check_for_update().await })
    };
    let observed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let status = supervisor.snapshot();
            if status.update_state == "downloading"
                && status.update_progress.is_some_and(|p| p > 0 && p < 100)
            {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    release.send(()).unwrap();
    let (status, staged) = task.await.unwrap();
    server.await.unwrap();
    assert!(observed.is_ok(), "partial MCP download must be observable");
    assert!(staged, "{}", status.update_error);
    assert_eq!(status.update_state, "staged");
    assert_eq!(status.update_progress, Some(100));
    assert!(supervisor.child.lock().unwrap().is_none());
    assert!(RuntimeSupervisor::load_active_record(&root.join("store"))
        .current
        .is_none());
    fs::remove_dir_all(root).unwrap();
}
