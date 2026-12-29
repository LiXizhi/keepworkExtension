//! Opt-in encrypted-wire test. The only substitution is a private known_hosts path
//! for synthetic fixture keys. Production SSH construction has no such override.
use super::*;
use std::io::BufRead;

struct Fixture {
    home: PathBuf,
    server: std::process::Child,
    profile: Profile,
}
impl Fixture {
    fn new() -> Self {
        let home = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kp-ssh-wire-{}", uuid::Uuid::new_v4()));
        let python = std::env::var("KEEPWORK_SSH_TEST_PYTHON")
            .expect("test-only Python with Paramiko required");
        let binary = std::env::var("KEEPWORK_SSH_TEST_BINARY")
            .expect("compiled keepwork-mcp test service required");
        let mut server = std::process::Command::new(python)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ssh_server.py"))
            .arg(&home)
            .arg(binary)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(server.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let ready: Value = serde_json::from_str(&line).unwrap();
        let profile = serde_json::from_value(json!({"id":"fixture","name":"Synthetic SSH","owner":"alice","host":"127.0.0.1","port":ready["port"],"user":"reader","identityFile":home.join("visitor"),"shareUsers":["bob"],"shareRoots":["docs"],"shareExpiresAt":now()+60000,"relayConsent":true})).unwrap();
        Self {
            home,
            server,
            profile,
        }
    }
    async fn connect(&self, key: &str, hosts: &str) -> Result<Connection, String> {
        let mut profile = self.profile.clone();
        profile.identity_file = self.home.join(key).to_string_lossy().into_owned();
        let mut command = Command::new(ssh_binary().unwrap());
        command
            .arg("-o")
            .arg(format!(
                "UserKnownHostsFile={}",
                self.home.join(hosts).display()
            ))
            .args(["-o", "GlobalKnownHostsFile=/dev/null"])
            .args(ssh_arguments(&profile));
        Connection::start_command(command).await
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn rpc(method: &str, params: Value) -> Value {
    json!({"action":"rpc","owner":"alice","actor":"bob","binding":"verified-peer-a","relay":true,"consent":true,"profileId":"fixture","method":method,"params":params})
}

#[tokio::test]
#[ignore = "requires test-only Python/Paramiko and a compiled keepwork-mcp; see docs/remote-ssh-files-design.md"]
async fn real_ssh_broker_binds_handles_filters_roots_and_discards_revoked_inflight_data() {
    use base64::Engine;
    let fixture = Fixture::new();
    assert!(
        fixture.connect("visitor", "unknown_hosts").await.is_err(),
        "unknown host key must fail"
    );
    assert!(
        fixture.connect("wrong", "known_hosts").await.is_err(),
        "unapproved visitor key must fail"
    );
    let connection = fixture.connect("visitor", "known_hosts").await.unwrap();
    let manager = Arc::new(Manager::open(fixture.home.join("broker")));
    let saved = manager
        .execute(json!({"action":"save","owner":"alice","profile":fixture.profile}))
        .await
        .unwrap();
    manager.connections.lock().await.insert(
        "fixture".into(),
        Arc::new(tokio::sync::Mutex::new(connection)),
    );
    assert_eq!(
        manager.execute(rpc("roots", json!({}))).await.unwrap()["roots"],
        json!([{"id":"docs","name":"Documents"}])
    );
    assert!(manager
        .execute(rpc("open", json!({"rootId":"other","path":"secret.txt"})))
        .await
        .is_err());
    let handle = manager
        .execute(rpc("open", json!({"rootId":"docs","path":"notes.txt"})))
        .await
        .unwrap()["handle"]
        .clone();
    for (field, value) in [
        ("binding", json!("other-peer")),
        ("actor", json!("charlie")),
        ("owner", json!("other-owner")),
        ("relay", json!(false)),
    ] {
        let mut request = rpc("read", json!({"handle":handle,"offset":0}));
        request[field] = value;
        assert!(manager.execute(request).await.is_err());
    }
    let bytes = manager
        .execute(rpc("read", json!({"handle":handle,"offset":0})))
        .await
        .unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(bytes["data"].as_str().unwrap())
            .unwrap(),
        b"synthetic shared content"
    );
    std::fs::write(fixture.home.join("hold"), "").unwrap();
    let inflight = {
        let manager = Arc::clone(&manager);
        let handle = handle.clone();
        tokio::spawn(async move {
            manager
                .execute(rpc("read", json!({"handle":handle,"offset":0})))
                .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !fixture.home.join("reading").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    manager
        .execute(json!({"action":"disconnect","owner":"alice","profileId":"fixture"}))
        .await
        .unwrap();
    std::fs::remove_file(fixture.home.join("hold")).unwrap();
    assert!(
        inflight.await.unwrap().is_err(),
        "no response delivery after revocation"
    );
    assert!(manager
        .execute(rpc("read", json!({"handle":handle,"offset":0})))
        .await
        .is_err());
    assert_eq!(
        manager
            .execute(json!({"action":"save","owner":"alice","profile":saved["profile"]}))
            .await
            .unwrap_err(),
        "stale-revision"
    );
    let mut profile = manager
        .execute(json!({"action":"profiles","owner":"alice"}))
        .await
        .unwrap()["profiles"][0]
        .clone();
    profile["relayConsent"] = json!(false);
    manager
        .execute(json!({"action":"save","owner":"alice","profile":profile}))
        .await
        .unwrap();
    assert_eq!(
        manager.execute(rpc("catalog", json!({}))).await.unwrap()["profiles"],
        json!([])
    );
}
