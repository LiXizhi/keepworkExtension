//! Manage the classroom reader inside the existing MCP daemon. No BLE connection
//! or separate HTTP listener belongs to the desktop toolbar.
use crate::runtime::MCP_PORT;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

const NAME: &str = "bumi-mcp-npl-ble-bridge";
const ADMIN: &str = "/admin/bumi-npl-ble-bridge";
const READING: &str = "/npl/webparacraft/local-api/bumi-reading";

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Action {
    Status,
    Start,
    Stop,
    View,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Info {
    name: String,
    running: bool,
    supported: bool,
    port: u16,
    url: String,
}

type Reply = Result<Info, &'static str>;

fn reader_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}{READING}")
}

async fn request(home: &Path, port: u16, action: Action) -> Reply {
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|_| "offline")?;
    let base = format!("http://127.0.0.1:{port}");
    let health = client
        .get(format!("{base}/health"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| "offline")?
        .json::<Value>()
        .await
        .map_err(|_| "unsupported")?;
    if health["name"] != "keepwork-mcp" {
        return Err("unsupported");
    }
    let url = format!("{base}{ADMIN}");
    let mut req = match action {
        Action::Status | Action::View => client.get(url),
        Action::Start | Action::Stop => client
            .post(url)
            .json(&json!({"running":action==Action::Start})),
    }
    .header("X-Keepwork-Desktop", "1");
    // Match the tray's instance check. Never expose the local token to the webview.
    if health["requireAuth"] == true {
        let pid = health["pid"]
            .as_u64()
            .filter(|pid| *pid > 0)
            .ok_or("auth")?;
        let instance = tokio::fs::read(home.join("instance.json"))
            .await
            .map_err(|_| "auth")?;
        if serde_json::from_slice::<Value>(&instance).map_err(|_| "auth")?["pid"].as_u64()
            != Some(pid)
        {
            return Err("auth");
        }
        let token = tokio::fs::read_to_string(home.join("token"))
            .await
            .map_err(|_| "auth")?;
        if token.trim().is_empty() {
            return Err("auth");
        }
        req = req.bearer_auth(token.trim());
    }
    let response = req.send().await.map_err(|_| "offline")?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => return Err("unsupported"),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err("auth"),
        _ => return Err("unavailable"),
    }
    let info = response.json::<Info>().await.map_err(|_| "unsupported")?;
    if info.name != NAME || info.port != port || info.url != reader_url(port) || !info.supported {
        return Err("unsupported");
    }
    if matches!(action, Action::Start | Action::Stop) && info.running != (action == Action::Start) {
        return Err("unavailable");
    }
    Ok(info)
}

pub(super) async fn control(home: &Path, action: Action) -> Reply {
    request(home, MCP_PORT, action).await
}

pub(super) async fn enable_on_launch(home: &Path) {
    enable_if_stopped(home, MCP_PORT).await;
}

async fn enable_if_stopped(home: &Path, port: u16) {
    // A freshly launched daemon is already enabled. An attached daemon may
    // have been stopped from the previous desktop session. Never re-enable
    // from the periodic supervisor heartbeat or the toolbar status poll.
    if matches!(request(home, port, Action::Status).await, Ok(info) if !info.running) {
        let _ = request(home, port, Action::Start).await;
    }
}

pub(super) fn details(reply: &Reply, english: bool) -> String {
    let (zh, en) = match reply {
        Ok(info) if info.running => ("运行中", "Running"),
        Ok(_) => ("已停止", "Stopped"),
        Err("unsupported") => (
            "当前 MCP 不支持，请更新 Windows 版 Rust MCP。",
            "Unsupported. Update Rust MCP for Windows.",
        ),
        Err("auth") => (
            "无法验证 MCP 身份，请检查配对设置。",
            "Cannot authenticate with MCP. Check pairing settings.",
        ),
        Err("offline") => (
            "无法连接本机 MCP，请检查服务是否运行。",
            "Cannot reach the local MCP service. Check that it is running.",
        ),
        Err(_) => (
            "暂时无法获取状态，请稍后重试。",
            "Status unavailable. Try again shortly.",
        ),
    };
    let url = reader_url(MCP_PORT);
    if english {
        format!("Service: {NAME}\nStatus: {en}\nMCP port: {MCP_PORT}\nURL: {url}")
    } else {
        format!("服务名称　{NAME}\n运行状态　{zh}\nMCP 端口　{MCP_PORT}\nURL　{url}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn serve(listener: &TcpListener, status: &str, body: Value) -> String {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buf = [0; 1024];
        loop {
            let count = stream.read(&mut buf).await.unwrap();
            assert!(count > 0);
            request.extend_from_slice(&buf[..count]);
            let raw = String::from_utf8_lossy(&request).to_lowercase();
            if let Some((headers, data)) = raw.split_once("\r\n\r\n") {
                let size = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .and_then(|len| len.parse().ok())
                    .unwrap_or(0);
                if data.len() >= size {
                    break;
                }
            }
        }
        let body = body.to_string();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        String::from_utf8(request).unwrap().to_lowercase()
    }

    async fn health(listener: &TcpListener, auth: bool) {
        let req = serve(
            listener,
            "200 OK",
            json!({"name":"keepwork-mcp","requireAuth":auth,"pid":321}),
        )
        .await;
        assert!(req.starts_with("get /health "));
        assert!(!req.contains("authorization:"));
    }

    fn status(port: u16, running: bool) -> Value {
        json!({"name":NAME, "port":port, "url":reader_url(port), "supported":true, "running":running})
    }

    #[tokio::test]
    async fn launch_only_enables_a_stopped_bridge() {
        for running in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = async {
                health(&listener, false).await;
                let get = serve(&listener, "200 OK", status(port, running)).await;
                assert!(get.starts_with(&format!("get {ADMIN} ")));
                assert!(get.contains("\r\nx-keepwork-desktop: 1"));
                assert!(!get.contains("authorization:"));
                if !running {
                    health(&listener, false).await;
                    let post = serve(&listener, "200 OK", status(port, true)).await;
                    assert!(post.starts_with(&format!("post {ADMIN} ")));
                    assert!(post.ends_with(r#"{"running":true}"#));
                }
            };
            tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(enable_if_stopped(Path::new("."), port), server);
            })
            .await
            .unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(30), listener.accept())
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn authenticated_stop_is_local_and_dialog_does_not_disclose_credentials() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("token"), "bridge-private-fixture").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(home.join("instance.json"), r#"{"pid":999}"#).unwrap();
        let (denied, _) = tokio::join!(request(&home, port, Action::Stop), health(&listener, true));
        assert_eq!(denied.unwrap_err(), "auth");
        std::fs::write(home.join("instance.json"), r#"{"pid":321}"#).unwrap();
        let server = async {
            health(&listener, true).await;
            let post = serve(&listener, "200 OK", status(port, false)).await;
            assert!(post.starts_with(&format!("post {ADMIN} ")));
            assert!(post.contains("\r\nx-keepwork-desktop: 1"));
            assert!(post.contains("\r\nauthorization: bearer bridge-private-fixture"));
            assert!(!post.contains("origin:"));
            assert!(post.ends_with(r#"{"running":false}"#));
        };
        let (reply, _) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(request(&home, port, Action::Stop), server)
        })
        .await
        .unwrap();
        std::fs::remove_file(home.join("token")).unwrap();
        std::fs::remove_file(home.join("instance.json")).unwrap();
        std::fs::remove_dir(home).unwrap();
        assert!(!reply.as_ref().unwrap().running);
        for (english, expected) in [(false, "已停止"), (true, "Stopped")] {
            let text = details(&reply, english);
            assert!(
                text.contains(NAME)
                    && text.contains(expected)
                    && text.contains(&reader_url(MCP_PORT))
            );
            assert!(!text.contains("bridge-private-fixture"));
        }
    }

    #[tokio::test]
    async fn rejects_legacy_mcp_and_mismatched_reader() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut other = status(port, true);
        other["name"] = json!("bumi-npl-ble-bridge");
        for (code, body) in [("404 Not Found", json!({})), ("200 OK", other)] {
            let server = async {
                health(&listener, false).await;
                serve(&listener, code, body).await
            };
            let (reply, _) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(request(Path::new("."), port, Action::View), server)
            })
            .await
            .unwrap();
            assert_eq!(reply.unwrap_err(), "unsupported");
        }
    }
}
