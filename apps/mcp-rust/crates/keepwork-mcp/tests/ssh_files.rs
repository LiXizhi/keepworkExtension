//! Isolated restricted-stdio and loopback HTTP contracts. No private host files,
//! real SSH credentials, SSH servers, user accounts or model calls are used.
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
        #[cfg(not(windows))]
        let parent = std::env::temp_dir().canonicalize().unwrap();
        // Windows CI can inherit TEMP under another user's profile. Use the
        // checkout drive so opening ancestors does not depend on that ACL.
        #[cfg(windows)]
        let parent = std::env::current_dir().unwrap().canonicalize().unwrap();
        let home = parent.join(format!("kp-ssh-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(home.join("shared/sub")).unwrap();
        std::fs::write(home.join("private.txt"), "not shared").unwrap();
        std::fs::write(home.join("shared/sub/notes.txt"), "shared text").unwrap();
        Self { home }
    }
    fn app(&self) -> axum::Router {
        router(Arc::new(AppState::new_at(
            8089,
            self.home.clone(),
            true,
            "fixture-token".into(),
            Identity::from_env(Some("standalone".into()), None),
            self.home.join("personas"),
        )))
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

#[cfg(windows)]
fn dos_path(path: &std::path::Path) -> &str {
    let path = path.to_str().unwrap();
    path.strip_prefix(r"\\?\").unwrap_or(path)
}

#[cfg(windows)]
fn junction(link: &std::path::Path, target: &std::path::Path) {
    // A junction on the same volume needs no symlink privilege or Developer Mode.
    let output = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J", dos_path(link), dos_path(target)])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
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

#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_ssh_password_files_are_private_from_workspace_endpoints() {
    use axum::{body::Body, http::Request};

    let f = Fixture::new();
    let app = f.app();
    let request = |method: &str, uri: &str, body: Body| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header("Content-Type", "application/json")
            .header("Authorization", "Bearer fixture-token")
            .header("Origin", "https://keepwork.com")
            .body(body)
            .unwrap()
    };
    let save = json!({"action":"save-with-password","owner":"alice","password":"fixture SSH password",
        "profile":{"id":"fixture","name":"Host","owner":"alice","user":"reader","host":"example.invalid","port":22}});
    let (status, result) = post(&app, save, "fixture-token").await;
    assert_eq!(status, 200, "{result}");
    let store = f.home.join("ssh-files-v1/.passwords");
    assert!(store.join("vault.key").is_file());
    std::os::unix::fs::symlink(&store, f.home.join("alias")).unwrap();
    for (method, endpoint, root, path, status) in [
        (
            "GET",
            "file",
            &f.home,
            "ssh-files-v1/.passwords/vault.key",
            403,
        ),
        ("GET", "file", &f.home, "alias/vault.key", 403),
        ("GET", "file", &store, "vault.key", 403),
        ("PUT", "file", &store, "vault.key", 403),
        ("DELETE", "dir", &f.home, "ssh-files-v1", 403),
        ("GET", "file", &f.home, "shared/sub/notes.txt", 200),
    ] {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("root", root.to_str().unwrap())
            .append_pair("path", path)
            .append_pair("links", "include")
            .finish();
        let uri = format!("/fs/{endpoint}?{query}");
        let response = app
            .clone()
            .oneshot(request(method, &uri, Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{method} {uri}");
    }
}

#[tokio::test]
async fn http_keeps_explicit_origin_auth_body_limits_and_owner_isolation() {
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    let f = Fixture::new();
    let app = f.app();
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

async fn post(app: &axum::Router, body: Value, token: &str) -> (u16, Value) {
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    let response = app
        .clone()
        .oneshot(
            Request::post("/ssh-files")
                .header("Origin", "https://keepwork.com")
                .header("Content-Type", "application/json")
                .header("Authorization", format!("Bearer {token}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    if status == 200 {
        assert_eq!(response.headers()["Cache-Control"], "no-store");
    }
    let value =
        serde_json::from_slice(&to_bytes(response.into_body(), 128 * 1024).await.unwrap()).unwrap();
    (status, value)
}

#[tokio::test]
async fn config_suggestions_are_owner_only_and_never_part_of_the_team_catalog() {
    let f = Fixture::new();
    let app = f.app();
    let token = "fixture-token";
    let send = |body| post(&app, body, token);
    let (_, profiles) = send(json!({"action":"profiles","owner":"alice"})).await;
    assert_eq!(profiles["sshConfigApi"], "hosts-v1");
    assert!(profiles.get("hosts").is_none());
    let discover = json!({"action":"ssh-config-hosts","owner":"alice"});
    assert_eq!(post(&app, discover.clone(), "wrong").await.0, 401);
    for field in ["path", "relay", "binding", "actor"] {
        let mut invalid = discover.clone();
        invalid[field] = json!("invalid");
        assert_eq!(send(invalid).await.1["error"], "unsupported-operation");
    }
    let mut rpc = json!({"action":"rpc","owner":"alice","actor":"bob","relay":true,
        "consent":true,"binding":"peer","method":"catalog"});
    assert_eq!(send(rpc.clone()).await.1, json!({"profiles":[]}));
    rpc["method"] = json!("ssh-config-hosts");
    assert_eq!(send(rpc).await.1["error"], "unsupported-operation");
}

#[cfg(unix)]
#[tokio::test]
async fn http_managed_identity_is_local_owner_scoped_and_reuses_the_request() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let app = f.app();
    let send = |body: Value, token: &'static str| post(&app, body, token);
    let token = "fixture-token";
    let (_, profiles) = send(json!({"action":"profiles","owner":"alice"}), token).await;
    let id = uuid::Uuid::new_v4();
    let generate = json!({"action":"identity-prepare","owner":"alice","requestId":id.to_string()});
    if !["/usr/bin/ssh", "/usr/bin/ssh-keygen"]
        .iter()
        .all(|path| std::path::Path::new(path).is_file())
    {
        assert!(profiles.get("identityApi").is_none());
        assert_eq!(
            send(generate, token).await.1["error"],
            "ssh-identity-unsupported"
        );
        return;
    }
    assert_eq!(profiles["identityApi"], "managed-v1");
    let mut restore = generate.clone();
    restore["existingOnly"] = json!(true);
    assert_eq!(send(generate.clone(), "wrong-token").await.0, 401);
    let (status, missing) = send(restore.clone(), token).await;
    assert_eq!(status, 400);
    assert_eq!(missing["error"], "ssh-identity-missing");
    assert!(!f.home.join("ssh-files-v1").exists());

    let ((status, identity), retry) =
        tokio::join!(send(generate.clone(), token), send(generate.clone(), token));
    assert_eq!(status, 200);
    assert_eq!(retry, (200, identity.clone()));
    assert_eq!(identity.as_object().unwrap().len(), 2);
    let key = identity["publicKey"].as_str().unwrap();
    assert!(key.starts_with("ssh-ed25519 "));
    assert_eq!(send(restore.clone(), token).await, (200, identity.clone()));
    let restarted = keepwork_mcp::ssh_files::Manager::open(f.home.join("ssh-files-v1"));
    assert_eq!(restarted.execute(restore.clone()).await.unwrap(), identity);
    let mut second = generate.clone();
    second["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    let (_, second) = send(second, token).await;
    assert_ne!(identity["publicKey"], second["publicKey"]);
    let identity_path = PathBuf::from(identity["identityFile"].as_str().unwrap());
    assert!(identity_path.starts_with(f.home.join("ssh-files-v1")));
    assert_eq!(
        std::fs::metadata(&identity_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let mut other_owner = restore.clone();
    other_owner["owner"] = json!("bob");
    assert_eq!(
        send(other_owner, token).await.1["error"],
        "ssh-identity-missing"
    );
    let mut relay = generate;
    relay["relay"] = json!(true);
    assert_eq!(send(relay, token).await.1["error"], "unsupported-operation");

    let mut save = json!({"action":"save","owner":"bob","profile":{
        "id":"fixture","owner":"bob","name":"SSH","host":"example.invalid","port":22,"user":"reader","identityFile":identity_path}});
    assert_eq!(send(save.clone(), token).await.0, 400);
    save["owner"] = json!("alice");
    assert_eq!(send(save, token).await.0, 200);
    let (status, grant) = send(json!({"action":"export-create","owner":"alice","name":"Shared","rootId":"shared","root":f.home.join("shared"),
        "publicKey":key,"expiresAt":chrono::Utc::now().timestamp_millis()+60000}), token).await;
    assert_eq!(status, 200);
    let authorization = grant["authorizedKey"].as_str().unwrap();
    assert!(authorization.starts_with("restrict,command=\""));
    assert!(authorization.ends_with(key));

    let public_path = identity_path.with_extension("key.pub");
    std::fs::remove_file(&public_path).unwrap();
    let second_public =
        PathBuf::from(second["identityFile"].as_str().unwrap()).with_extension("key.pub");
    std::os::unix::fs::symlink(second_public, public_path).unwrap();
    assert_eq!(
        send(restore, token).await.1["error"],
        "ssh-identity-unavailable"
    );
}

#[cfg(any(unix, windows))]
mod local_shares {
    use super::*;
    use base64::Engine;

    fn create(f: &Fixture) -> Value {
        json!({
            "action":"local-share-create", "owner":"alice", "name":"Documents",
            "root":f.home.join("shared"), "shareUsers":["bob","carol"], "relayConsent":true,
            "expiresAt":chrono::Utc::now().timestamp_millis() + 60_000
        })
    }

    pub(super) fn rpc(id: &Value, method: &str, params: Value) -> Value {
        json!({
            "action":"rpc", "owner":"alice", "actor":"bob", "binding":"peer-b",
            "relay":true, "consent":true, "profileId":id, "method":method, "params":params
        })
    }

    pub(super) async fn request(app: &axum::Router, body: Value, expected: u16) -> Value {
        let (status, reply) = post(app, body.clone(), "fixture-token").await;
        assert_eq!(status, expected, "request {body} returned {reply}");
        if expected == 400 {
            assert_eq!(reply["ok"], false);
            assert!(reply.get("data").is_none());
        }
        reply
    }

    #[tokio::test]
    async fn requires_explicit_consent_members_and_a_limited_lifetime() {
        let f = Fixture::new();
        let app = f.app();
        let list = json!({"action":"export-list","owner":"alice"});
        let empty = request(&app, list.clone(), 200).await;
        assert_eq!(empty["localShareApi"], "members-v1");
        assert_eq!(empty["exports"], json!([]));
        assert_eq!(empty["localShares"], json!([]));
        assert_eq!(post(&app, create(&f), "wrong-token").await.0, 401);

        let now = chrono::Utc::now().timestamp_millis();
        for (field, value) in [
            ("relayConsent", json!(false)),
            ("shareUsers", json!([])),
            ("shareUsers", json!(["_guest"])),
            ("shareUsers", json!(vec!["alice"; 33])),
            ("shareUsers", json!(["bob,carol"])),
            ("expiresAt", json!(now - 1)),
            ("expiresAt", json!(now + 8 * 86_400_000)),
            ("root", json!("/")),
            ("root", json!(f.home)),
            ("relay", json!(true)),
            ("actor", json!("alice")),
            ("binding", json!("peer-a")),
        ] {
            let mut body = create(&f);
            body[field] = value;
            request(&app, body, 400).await;
        }
        assert_eq!(request(&app, list, 200).await["localShares"], json!([]));
    }

    #[tokio::test]
    async fn members_use_the_read_only_catalog_and_revocation_invalidates_handles() {
        let f = Fixture::new();
        let body = create(&f);
        let grant = request(&f.app(), body.clone(), 200).await;
        let id = &grant["id"];
        assert!(id.as_str().is_some_and(|s| !s.is_empty()));
        let app = f.app(); // New manager must reload local grants without SSH profiles.
        let ok = |body| request(&app, body, 200);
        let denied = |body| request(&app, body, 400);
        let list = json!({"action":"export-list","owner":"alice"});
        let saved = ok(list.clone()).await;
        assert_eq!(saved["exports"], json!([]));
        assert_eq!(saved["localShares"], json!([grant]));
        for field in ["root", "name", "shareUsers", "expiresAt"] {
            assert_eq!(grant[field], body[field]);
        }
        assert_eq!(
            ok(json!({"action":"profiles","owner":"alice"})).await["profiles"],
            json!([])
        );
        let other = ok(json!({"action":"export-list","owner":"bob"})).await;
        assert_eq!(other["localShares"], json!([]));

        let catalog = rpc(id, "catalog", json!({}));
        let visible = json!([{"id":id,"name":"Documents"}]);
        assert_eq!(ok(catalog.clone()).await["profiles"], visible);
        let mut local = catalog.clone();
        local["relay"] = json!(false);
        assert_eq!(ok(local.clone()).await["profiles"], json!([]));
        local["actor"] = json!("alice");
        assert_eq!(ok(local).await["profiles"], visible);
        for actor in ["alice", "mallory"] {
            let mut remote = catalog.clone();
            remote["actor"] = json!(actor);
            assert_eq!(ok(remote.clone()).await["profiles"], json!([]));
            remote["method"] = json!("roots");
            denied(remote).await;
        }
        let mut unconsented = catalog;
        unconsented["consent"] = json!(false);
        denied(unconsented).await;

        let roots = ok(rpc(id, "roots", json!({}))).await;
        let root = &roots["roots"][0]["id"];
        assert!(root.is_string());
        assert_eq!(roots["roots"], json!([{"id":root,"name":"Documents"}]));
        let open = rpc(id, "open", json!({"rootId":root,"path":"sub/notes.txt"}));
        let opened = ok(open.clone()).await;
        let read = rpc(id, "read", json!({"handle":opened["handle"],"offset":0}));
        for (field, value) in [
            ("actor", json!("carol")),
            ("binding", json!("other-peer")),
            ("owner", json!("other-owner")),
            ("relay", json!(false)),
            ("consent", json!(false)),
        ] {
            let mut forged = read.clone();
            forged[field] = value;
            denied(forged).await;
        }
        let chunk = ok(read.clone()).await;
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(chunk["data"].as_str().unwrap())
                .unwrap(),
            b"shared text"
        );
        assert_eq!(chunk["next"], Value::Null);
        denied(json!({"action":"local-share-revoke","owner":"bob","id":id})).await;
        denied(rpc(id, "local-share-revoke", json!({"id":id}))).await;
        ok(json!({"action":"local-share-revoke","owner":"alice","id":id})).await;
        denied(read).await;
        denied(open).await;
        assert_eq!(request(&f.app(), list, 200).await["localShares"], json!([]));

        let mut own = create(&f);
        own["shareUsers"] = json!(["alice"]);
        let new_grant = ok(own).await;
        assert_ne!(new_grant["id"], *id);
        let mut remote = rpc(&new_grant["id"], "roots", json!({}));
        denied(remote.clone()).await;
        remote["actor"] = json!("alice");
        assert_eq!(ok(remote).await["roots"][0]["name"], "Documents");
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn overlapping_grants_are_rejected_and_insecure_settings_do_not_disable_ssh() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new();
        let app = f.app();
        let grant = request(&app, create(&f), 200).await;
        let mut second = create(&f);
        second["shareUsers"] = json!(["dan", "bob"]);
        assert_eq!(
            request(&app, second.clone(), 400).await["error"],
            "local-share-exists"
        );
        second["shareUsers"] = json!(["dan", "dan"]);
        let other = request(&app, second, 200).await;
        assert_eq!(other["shareUsers"], json!(["dan"]));
        assert_ne!(other["id"], grant["id"]);
        let path = f.home.join("ssh-files-v1/local-shares.json");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let restarted = f.app();
        let config = json!({"action":"export-list","owner":"alice"});
        let response = request(&restarted, config, 200).await;
        assert!(response.get("localShareApi").is_none());
        assert_eq!(response["localShareError"], "local-share-unavailable");
        assert_eq!(response["exports"], json!([]));
        let catalog = rpc(&grant["id"], "catalog", json!({}));
        assert_eq!(
            request(&restarted, catalog, 200).await["profiles"],
            json!([])
        );
        request(&restarted, create(&f), 400).await;
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[tokio::test]
    async fn paginates_the_same_root_and_rejects_links_and_directory_replacement() {
        let f = Fixture::new();
        let shared = f.home.join("shared");
        for index in 0..12 {
            std::fs::write(shared.join(format!("file-{index:02}")), "sample").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(f.home.join("private.txt"), shared.join("link")).unwrap();
        std::fs::hard_link(f.home.join("private.txt"), shared.join("hard")).unwrap();
        let app = f.app();
        let ok = |body| request(&app, body, 200);
        let denied = |body| request(&app, body, 400);
        let grant = ok(create(&f)).await;
        let id = &grant["id"];
        let roots = ok(rpc(id, "roots", json!({}))).await;
        let root = &roots["roots"][0]["id"];
        let page = |offset| rpc(id, "list", json!({"rootId":root,"path":"","offset":offset}));
        let first = ok(page(0)).await;
        assert_eq!(first["items"].as_array().unwrap().len(), 12);
        assert_eq!(first["next"], 12);
        let second = ok(page(12)).await;
        assert_eq!(
            second["items"],
            json!([{"name":"file-11","directory":false}])
        );
        assert_eq!(second["next"], Value::Null);
        assert_eq!(ok(page(0)).await, first);

        for path in [
            "../private.txt",
            #[cfg(unix)]
            "link",
            "hard",
            "/private.txt",
        ] {
            denied(rpc(id, "open", json!({"rootId":root,"path":path}))).await;
        }
        denied(rpc(id, "list", json!({"rootId":"other","path":""}))).await;
        denied(rpc(
            id,
            "open",
            json!({"rootId":root,"path":"sub/notes.txt","followLinks":true}),
        ))
        .await;
        let open = rpc(id, "open", json!({"rootId":root,"path":"sub/notes.txt"}));
        let opened = ok(open.clone()).await;
        let handle = &opened["handle"];
        ok(rpc(id, "close", json!({"handle":handle}))).await;
        denied(rpc(id, "read", json!({"handle":handle,"offset":0}))).await;
        let opened = ok(open.clone()).await;
        std::fs::rename(&shared, f.home.join("old")).unwrap();
        std::fs::create_dir_all(shared.join("sub")).unwrap();
        std::fs::write(shared.join("sub/notes.txt"), "replacement").unwrap();
        denied(rpc(
            id,
            "read",
            json!({"handle":opened["handle"],"offset":0}),
        ))
        .await;
        denied(open.clone()).await;
        request(&f.app(), open, 400).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_shares_hide_junctions_and_accept_unicode_filenames() {
        let f = Fixture::new();
        let shared = f.home.join("shared");
        let outside = f.home.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("private.txt"), "outside share").unwrap();
        std::fs::write(shared.join("资料.txt"), "public text").unwrap();
        junction(&shared.join("junction"), &outside);

        let app = f.app();
        let mut invalid = create(&f);
        invalid["root"] = json!(shared.join("junction"));
        request(&app, invalid, 400).await;
        let grant = request(&app, create(&f), 200).await;
        let id = &grant["id"];
        let roots = request(&app, rpc(id, "roots", json!({})), 200).await;
        let root = &roots["roots"][0]["id"];
        let op = |method, path| rpc(id, method, json!({"rootId":root,"path":path}));
        assert_eq!(
            request(&app, op("list", ""), 200).await["items"],
            json!([{"name":"sub","directory":true},{"name":"资料.txt","directory":false}])
        );
        request(&app, op("list", "junction"), 400).await;
        for path in [
            "junction/private.txt",
            r"sub\notes.txt",
            "sub/notes.txt:stream",
        ] {
            request(&app, op("open", path), 400).await;
        }
        let opened = request(&app, op("open", "资料.txt"), 200).await;
        let chunk = request(
            &app,
            rpc(id, "read", json!({"handle":opened["handle"],"offset":0})),
            200,
        )
        .await;
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(chunk["data"].as_str().unwrap())
                .unwrap(),
            b"public text"
        );
    }
}

#[cfg(any(unix, windows))]
mod terminal_roots {
    use super::local_shares::{request, rpc};
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use uuid::Uuid;

    fn create(f: &Fixture) -> Value {
        json!({
            "action":"terminal-roots-create","owner":"alice","member":"bob",
            "sessionId":Uuid::new_v4().to_string(), "roots":[f.home.join("shared")],
            "expiresAt":chrono::Utc::now().timestamp_millis() + 60_000
        })
    }

    fn read(body: &Value, grant: &Value, index: usize, method: &str, path: &str) -> Value {
        json!({
            "action":"terminal-roots-read","owner":body["owner"],"member":body["member"],
            "sessionId":body["sessionId"],"grantId":grant["grantId"],
            "index":index,"method":method,"path":path
        })
    }

    fn revoke(body: &Value, grant: &Value) -> Value {
        json!({
            "action":"terminal-roots-revoke","owner":body["owner"],"member":body["member"],
            "sessionId":body["sessionId"],"grantId":grant["grantId"]
        })
    }

    #[tokio::test]
    async fn private_to_owner_session_never_exported_or_relayed() {
        use axum::{
            body::{to_bytes, Body},
            http::Request,
        };
        let f = Fixture::new();
        let app = f.app();
        let health = app
            .clone()
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(health.status(), 200);
        let health: Value =
            serde_json::from_slice(&to_bytes(health.into_body(), 32768).await.unwrap()).unwrap();
        assert_eq!(health["terminalRootsApi"], "readonly-v1");
        let mut body = create(&f);
        fs::create_dir(f.home.join("second")).unwrap();
        fs::write(f.home.join("second/notes.txt"), "second root").unwrap();
        body["roots"] = json!([f.home.join("shared"), f.home.join("second")]);
        assert_eq!(post(&app, body.clone(), "bad-token").await.0, 401);
        let grant = request(&app, body.clone(), 200).await;
        let id = &grant["grantId"];
        Uuid::parse_str(id.as_str().unwrap()).unwrap();
        assert_eq!(grant, json!({"grantId":id}));
        request(&app, body.clone(), 400).await;
        let list = json!({"action":"export-list","owner":"alice"});
        let saved = request(&app, list, 200).await;
        assert_eq!(saved["terminalRootsApi"], "readonly-v1");
        assert_eq!(saved["exports"], json!([]));
        assert_eq!(saved["localShares"], json!([]));
        assert!(!saved.to_string().contains(id.as_str().unwrap()));
        let catalog = request(&app, rpc(id, "catalog", json!({})), 200).await;
        assert_eq!(catalog["profiles"], json!([]));
        for method in ["roots", "list", "terminal-roots-read"] {
            request(&app, rpc(id, method, json!({"rootId":id,"path":""})), 400).await;
        }
        let ls = read(&body, &grant, 0, "list", "");
        let stop = revoke(&body, &grant);
        request(&f.app(), ls.clone(), 400).await; // A new manager has no grants.
        for (field, value) in [
            ("owner", json!("mallory")),
            ("member", json!("carol")),
            ("sessionId", json!(Uuid::new_v4().to_string())),
            ("grantId", json!(Uuid::new_v4().to_string())),
            ("actor", json!("bob")),
            ("binding", json!("peer-b")),
            ("relay", json!(false)),
            ("extra", Value::Null),
        ] {
            for mut forged in [ls.clone(), stop.clone()] {
                forged[field] = value.clone();
                request(&app, forged, 400).await;
            }
        }
        assert_eq!(
            request(&app, ls.clone(), 200).await,
            json!({"items":[{"name":"sub","directory":true}],"limited":false})
        );
        for (index, path, expected) in [
            (0, "sub/notes.txt", "shared text"),
            (1, "notes.txt", "second root"),
        ] {
            assert_eq!(
                request(&app, read(&body, &grant, index, "cat", path), 200).await,
                json!({"text":expected})
            );
        }
        request(&app, read(&body, &grant, 2, "list", ""), 400).await;
        request(&app, stop, 200).await;
        request(&app, ls.clone(), 400).await;
        let replacement = request(&app, body, 200).await;
        assert_ne!(replacement, grant);
        request(&app, ls, 400).await;
    }

    #[tokio::test]
    async fn rejects_invalid_grants_and_replaced_roots() {
        let f = Fixture::new();
        let app = f.app();
        let shared = f.home.join("shared");
        #[cfg(unix)]
        symlink(&shared, f.home.join("alias")).unwrap();
        #[cfg(windows)]
        junction(&f.home.join("alias"), &shared);
        let settings = f.home.join("ssh-files-v1");
        fs::create_dir_all(&settings).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        for (field, value) in [
            ("member", json!("_guest")),
            ("sessionId", json!("bad")),
            ("expiresAt", json!(now)),
            ("expiresAt", json!(now + 31 * 60_000)),
            ("relay", json!(false)),
            ("actor", json!("bob")),
            ("binding", json!("peer")),
            ("relayConsent", json!(true)),
            ("roots", json!([])),
            ("roots", json!([shared, shared])),
            ("roots", json!(vec![&shared; 9])),
            ("roots", json!(["shared"])),
            ("roots", json!(["/"])),
            ("roots", json!(["/etc"])),
            ("roots", json!([f.home])),
            ("roots", json!([settings])),
            #[cfg(windows)]
            ("roots", json!([dos_path(&settings)])),
            ("roots", json!([f.home.join("alias/sub")])),
            ("roots", json!([shared, f.home.join("private.txt")])),
        ] {
            let mut invalid = create(&f);
            invalid[field] = value;
            request(&app, invalid, 400).await;
        }
        let body = create(&f);
        let grant = request(&app, body.clone(), 200).await;
        fs::rename(&shared, f.home.join("moved")).unwrap();
        fs::create_dir(&shared).unwrap();
        fs::write(shared.join("private.txt"), "replaced").unwrap();
        request(&app, read(&body, &grant, 0, "list", ""), 400).await;
        request(&app, read(&body, &grant, 0, "cat", "private.txt"), 400).await;
    }

    #[tokio::test]
    async fn grants_expire_without_a_revoke_request() {
        let f = Fixture::new();
        let app = f.app();
        let mut body = create(&f);
        body["expiresAt"] = json!(chrono::Utc::now().timestamp_millis() + 500);
        let grant = request(&app, body.clone(), 200).await;
        let ls = read(&body, &grant, 0, "list", "");
        request(&app, ls.clone(), 200).await;
        tokio::time::sleep(std::time::Duration::from_millis(550)).await;
        request(&app, ls, 400).await;
    }

    #[test]
    fn revoking_while_io_is_pending_discards_the_result() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let f = Fixture::new();
            let manager = keepwork_mcp::ssh_files::Manager::open(f.home.join("ssh-files-v1"));
            let body = create(&f);
            let grant = manager.execute(body.clone()).await.unwrap();
            // Keep the worker occupied while the read passes authorization and queues I/O.
            let (release, held) = std::sync::mpsc::channel::<()>();
            let blocker = tokio::task::spawn_blocking(move || held.recv());
            let cat = read(&body, &grant, 0, "cat", "sub/notes.txt");
            let mut reading = std::pin::pin!(manager.execute(cat));
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(std::future::Future::poll(reading.as_mut(), &mut cx).is_pending());
            manager.execute(revoke(&body, &grant)).await.unwrap();
            release.send(()).unwrap();
            blocker.await.unwrap().unwrap();
            assert!(reading.await.is_err());
        });
    }

    #[tokio::test]
    async fn confines_text_and_directory_reads_and_limits_responses() {
        let f = Fixture::new();
        let app = f.app();
        let shared = f.home.join("shared");
        #[cfg(unix)]
        symlink(f.home.join("private.txt"), shared.join("link")).unwrap();
        fs::hard_link(f.home.join("private.txt"), shared.join("hard")).unwrap();
        fs::write(shared.join(".env"), "private").unwrap();
        fs::write(shared.join("binary"), [0xff]).unwrap();
        fs::write(shared.join("nul"), b"a\0b").unwrap();
        fs::write(shared.join("too-big"), vec![b'x'; 65537]).unwrap();
        fs::write(shared.join("limit"), vec![b'x'; 65536]).unwrap();
        let body = create(&f);
        let grant = request(&app, body.clone(), 200).await;
        let op = |method, path| read(&body, &grant, 0, method, path);
        for path in [
            "",
            "../private.txt",
            "/private.txt",
            #[cfg(unix)]
            "link",
            "hard",
            ".env",
            "binary",
            "nul",
            "too-big",
        ] {
            request(&app, op("cat", path), 400).await;
        }
        request(&app, op("exec", "ls"), 400).await;
        request(&app, op("list", ".."), 400).await;
        assert_eq!(
            request(&app, op("cat", "limit"), 200).await["text"]
                .as_str()
                .unwrap()
                .len(),
            65536
        );
        let sub = shared.join("sub");
        for i in 0..128 {
            fs::write(sub.join(i.to_string()), "").unwrap();
        }
        let result = request(&app, op("list", "sub"), 200).await;
        assert_eq!(result["items"].as_array().unwrap().len(), 128);
        assert_eq!(result["limited"], true);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn accepts_dos_roots_and_unicode_names_but_keeps_junctions_outside_the_grant() {
        let f = Fixture::new();
        let app = f.app();
        let shared = f.home.join("shared");
        let outside = f.home.join("outside");
        let file = "资料.txt";
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("private.txt"), "outside share").unwrap();
        fs::write(shared.join(file), "shared text").unwrap();
        junction(&shared.join("junction"), &outside);

        let mut body = create(&f);
        body["roots"] = json!([dos_path(&shared)]);
        let grant = request(&app, body.clone(), 200).await;
        let op = |method, path| read(&body, &grant, 0, method, path);
        assert_eq!(
            request(&app, op("list", ""), 200).await["items"],
            json!([{"name":"sub","directory":true},{"name":file,"directory":false}])
        );
        assert_eq!(
            request(&app, op("cat", file), 200).await,
            json!({"text":"shared text"})
        );
        request(&app, op("list", "junction"), 400).await;
        for path in [
            "junction/private.txt",
            r"sub\notes.txt",
            "sub/notes.txt:stream",
        ] {
            request(&app, op("cat", path), 400).await;
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn concurrent_root_listings_each_scan_the_whole_directory() {
        let f = Fixture::new();
        let app = f.app();
        let shared = f.home.join("shared");
        for index in 0..64 {
            fs::write(shared.join(format!("notes-{index:02}.txt")), "").unwrap();
        }
        let body = create(&f);
        let grant = request(&app, body.clone(), 200).await;
        let list = || request(&app, read(&body, &grant, 0, "list", ""), 200);
        let expected = list().await;
        assert_eq!(expected["items"].as_array().unwrap().len(), 65);
        let (first, second, third) = tokio::join!(list(), list(), list());
        for result in [first, second, third] {
            assert_eq!(result, expected);
        }
    }
}

#[tokio::test]
async fn direct_sessions_require_the_local_owner_and_current_profile_and_are_not_rpc_methods() {
    let f = Fixture::new();
    let app = f.app();
    let send = |body| post(&app, body, "fixture-token");
    let (_, caps) = send(json!({"action":"profiles","owner":"alice"})).await;
    assert_eq!(caps["api"], "readonly-v1");
    if keepwork_mcp::ssh_files::available() {
        assert_eq!(caps["sshDirectApi"], "openssh-v1");
        assert!(caps["sshTerminal"].is_boolean());
        if cfg!(any(target_os = "macos", windows)) {
            assert_eq!(caps["sshPasswordApi"], "system-v1");
            assert_eq!(caps["savedPasswordIds"], json!([]));
        } else {
            assert!(caps.get("sshPasswordApi").is_none());
        }
    }
    let (_, saved) = send(
        json!({"action":"save","owner":"alice","profile":{"id":"fixture",
        "owner":"alice","user":"reader","name":"Host","host":"example.invalid","port":22,
        "identityFile":f.home.join("missing")}}),
    )
    .await;
    let revision = &saved["profile"]["revision"];
    assert!(revision.is_string());
    let credential = json!({"action":"save-with-password","owner":"alice",
        "profile":saved["profile"],"password":"synthetic\ninvalid"});
    assert_eq!(post(&app, credential.clone(), "wrong").await.0, 401);
    let (status, failure) = send(credential.clone()).await;
    assert_eq!(status, 400);
    assert!(!failure.to_string().contains("synthetic"));
    if caps["sshPasswordApi"] == "system-v1" {
        assert_eq!(failure["error"], "ssh-password-invalid");
    } else {
        assert_eq!(failure["error"], "ssh-password-unsupported");
    }
    for action in ["save-with-password", "direct-terminal-answer"] {
        let (_, denied) = send(
            json!({"action":"rpc","owner":"alice","actor":"alice","relay":true,
            "binding":"peer","consent":true,"method":action,"params":credential}),
        )
        .await;
        assert_eq!(denied["error"], "unsupported-operation");
    }
    let mut answer = json!({"action":"direct-terminal-answer","owner":"alice","profileId":"fixture",
        "revision":revision,"sessionId":"unknown","promptId":"random","answer":"yes"});
    assert_eq!(send(answer.clone()).await.0, 400);
    answer["relay"] = json!(false);
    assert_eq!(send(answer).await.1["error"], "invalid-request");
    for mut request in [
        json!({"action":"direct-terminal","owner":"alice","profileId":"fixture","revision":revision,"cols":80,"rows":24}),
        json!({"action":"direct-sftp","owner":"alice","profileId":"fixture","revision":revision,"operation":{"method":"connect"}}),
        json!({"action":"direct-sftp","owner":"alice","profileId":"fixture","revision":revision,
            "operation":{"method":"chat-connect","harness":"codebuddy","threadId":"4126cbe8-656e-4a94-89de-4967fb3ef8be","cwd":"/workspace"}}),
    ] {
        assert_eq!(post(&app, request.clone(), "wrong").await.0, 401);
        let (_, rpc) = send(
            json!({"action":"rpc","owner":"alice","actor":"alice","relay":true,
            "binding":"peer","consent":true,"method":request["action"],"params":request}),
        )
        .await;
        assert_eq!(rpc["error"], "unsupported-operation");
        for key in ["actor", "binding", "relay", "command", "password", "host"] {
            let mut invalid = request.clone();
            invalid[key] = json!("untrusted");
            assert_eq!(send(invalid).await.1["error"], "invalid-request");
        }
        if keepwork_mcp::ssh_files::available() {
            assert_eq!(send(request.clone()).await.1["error"], "ssh-key-missing");
        }
        request["owner"] = json!("bob");
        assert_eq!(send(request.clone()).await.1["error"], "stale-revision");
        request["owner"] = json!("alice");
        request["revision"] = json!("outdated");
        assert_eq!(send(request).await.1["error"], "stale-revision");
    }
}
