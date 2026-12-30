//! Isolated restricted-stdio and loopback HTTP contracts. No private host files,
//! SSH credentials, real SSH servers, user accounts or model calls are used.
use keepwork_mcp::http::{router, AppState};
use keepwork_mcp::identity::Identity;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

struct Fixture {
    home: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let home = parent.join(format!("kp-ssh-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(home.join("shared/sub")).unwrap();
        std::fs::write(home.join("private.txt"), "not shared").unwrap();
        std::fs::write(home.join("shared/sub/notes.txt"), "shared text").unwrap();
        Self { home }
    }
    #[cfg(unix)]
    fn policy(&self, expires: i64) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(self.home.join("policy.json"),serde_json::to_vec(&json!({"version":1,"expiresAt":expires,"roots":[{"id":"docs","name":"Documents","path":self.home.join("shared")}]})).unwrap()).unwrap();
        std::fs::set_permissions(
            self.home.join("policy.json"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[cfg(unix)]
struct Server {
    child: std::process::Child,
    input: std::process::ChildStdin,
    output: std::io::BufReader<std::process::ChildStdout>,
}
#[cfg(unix)]
impl Server {
    fn new(f: &Fixture) -> Self {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_keepwork-mcp"))
            .args([
                "--ssh-files-policy",
                f.home.join("policy.json").to_str().unwrap(),
            ])
            .env_remove("SSH_ORIGINAL_COMMAND")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }
    fn call(&mut self, method: &str, params: Value) -> Value {
        use std::io::{BufRead, Write};
        let request =
            json!({"id":uuid::Uuid::new_v4().to_string(),"method":method,"params":params});
        writeln!(self.input, "{request}").unwrap();
        self.input.flush().unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert!(line.len() < 14 * 1024);
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["id"], request["id"]);
        value
    }
}
#[cfg(unix)]
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
#[test]
fn restricted_stdio_has_immutable_snapshots_and_rechecks_expiry_and_revocation() {
    use base64::Engine;
    let f = Fixture::new();
    f.policy(chrono::Utc::now().timestamp_millis() + 60000);
    let mut server = Server::new(&f);
    assert_eq!(
        server.call("hello", json!({}))["value"]["sshFilesVersion"],
        1
    );
    assert_eq!(
        server.call("roots", json!({}))["value"]["roots"],
        json!([{"id":"docs","name":"Documents"}])
    );
    assert_eq!(
        server.call("list", json!({"rootId":"docs","path":""}))["value"]["items"],
        json!([{"name":"sub","directory":true}])
    );
    let opened = server.call("open", json!({"rootId":"docs","path":"sub/notes.txt"}));
    assert_eq!(opened["ok"], true);
    let handle = opened["value"]["handle"].clone();
    std::fs::write(f.home.join("shared/sub/notes.txt"), "changed later").unwrap();
    let bytes = server.call("read", json!({"handle":handle,"offset":0}));
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(bytes["value"]["data"].as_str().unwrap())
            .unwrap(),
        b"shared text"
    );
    f.policy(0);
    assert_eq!(
        server.call("read", json!({"handle":handle,"offset":0}))["ok"],
        false
    );
    assert_eq!(server.call("roots", json!({}))["ok"], false);
}

#[cfg(unix)]
#[test]
fn unknown_operations_root_enumeration_and_argument_overrides_fail_closed() {
    let f = Fixture::new();
    f.policy(chrono::Utc::now().timestamp_millis() + 60000);
    let mut server = Server::new(&f);
    for (method, params) in [
        ("exec", json!({"command":"cat ../private.txt"})),
        ("list", json!({"rootId":"other","path":""})),
        ("open", json!({"rootId":"docs","path":"../private.txt"})),
        (
            "open",
            json!({"rootId":"docs","path":"sub/notes.txt","followLinks":true}),
        ),
        ("roots", json!({"root":"/"})),
    ] {
        let result = server.call(method, params);
        assert_eq!(result["ok"], false);
        assert!(!result.to_string().contains("not shared"));
    }
    let opened = server.call("open", json!({"rootId":"docs","path":"sub/notes.txt"}));
    std::fs::rename(f.home.join("shared"), f.home.join("old")).unwrap();
    std::fs::create_dir(f.home.join("shared")).unwrap();
    assert_eq!(
        server.call(
            "read",
            json!({"handle":opened["value"]["handle"],"offset":0})
        )["ok"],
        false
    );
}

#[cfg(unix)]
#[test]
fn nonprivate_policy_and_foreign_forced_command_do_not_start_the_service() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.policy(chrono::Utc::now().timestamp_millis() + 60000);
    for (mode, command) in [(0o644, "keepwork-files-v1"), (0o600, "sh -c anything")] {
        std::fs::set_permissions(
            f.home.join("policy.json"),
            std::fs::Permissions::from_mode(mode),
        )
        .unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_keepwork-mcp"))
            .args([
                "--ssh-files-policy",
                f.home.join("policy.json").to_str().unwrap(),
            ])
            .env("SSH_ORIGINAL_COMMAND", command)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
}

#[tokio::test]
async fn http_keeps_explicit_origin_auth_body_limits_and_owner_isolation() {
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    let f = Fixture::new();
    let state = Arc::new(AppState::new_at(
        8089,
        f.home.clone(),
        true,
        "fixture-token".into(),
        Identity::from_env(Some("standalone".into()), None),
        f.home.join("personas"),
    ));
    let app = router(state);
    for (origin, token, status) in [
        ("", "fixture-token", 403),
        ("https://evil.invalid", "fixture-token", 403),
        ("https://keepwork.com", "wrong", 401),
    ] {
        let mut request = Request::builder()
            .method("POST")
            .uri("/ssh-files")
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {token}"));
        if !origin.is_empty() {
            request = request.header("Origin", origin);
        }
        let response = app
            .clone()
            .oneshot(
                request
                    .body(Body::from(r#"{"action":"profiles","owner":"alice"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    let request = |body: String| {
        Request::builder()
            .method("POST")
            .uri("/ssh-files")
            .header("Origin", "https://keepwork.com")
            .header("Content-Type", "application/json")
            .header("Authorization", "Bearer fixture-token")
            .body(Body::from(body))
            .unwrap()
    };
    let response=app.clone().oneshot(request(json!({"action":"save","owner":"alice","profile":{"id":"example","name":"SSH test","owner":"alice","host":"example.invalid","user":"reader","port":22}}).to_string())).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["Cache-Control"], "no-store");
    let response = app
        .clone()
        .oneshot(request(
            json!({"action":"profiles","owner":"bob"}).to_string(),
        ))
        .await
        .unwrap();
    let value: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 32768).await.unwrap()).unwrap();
    assert_eq!(value["profiles"], json!([]));
    let response=app.clone().oneshot(request(json!({"action":"rpc","owner":"alice","actor":"bob","binding":"peer","relay":true,"consent":true,"method":"catalog"}).to_string())).await.unwrap();
    let value: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 32768).await.unwrap()).unwrap();
    assert_eq!(value["profiles"], json!([]));
    assert_eq!(
        app.oneshot(request("x".repeat(32769)))
            .await
            .unwrap()
            .status(),
        413
    );
}
