use super::{error, identifier, now, API, COMMAND, FRAME, TTL};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Profile {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub identity_file: String,
    #[serde(default)]
    pub share_users: Vec<String>,
    #[serde(default)]
    pub share_roots: Vec<String>,
    #[serde(default)]
    pub share_expires_at: i64,
    #[serde(default)]
    pub relay_consent: bool,
    #[serde(default)]
    pub revision: String,
}

fn account(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 128
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
        && !["_guest", "_unverified"].contains(&value)
}

impl Profile {
    fn validate(&self) -> Result<(), String> {
        if !account(&self.owner)
            || !identifier(&self.id)
            || self.name.is_empty()
            || self.name.len() > 120
            || self.name.chars().any(char::is_control)
            || self.port == 0
            || self.host.is_empty()
            || self.host.len() > 253
            || !self
                .host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
            || self.host.starts_with('-')
            || self.user.is_empty()
            || self.user.len() > 64
            || !self
                .user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            || self.user.starts_with('-')
            || !self.identity_file.is_empty()
                && (!Path::new(&self.identity_file).is_absolute()
                    || self.identity_file.chars().any(char::is_control))
            || self.share_users.len() > 32
            || self.share_users.iter().any(|s| !account(s))
            || self.share_roots.len() > 16
            || self.share_roots.iter().any(|s| !identifier(s))
        {
            return Err(error());
        }
        Ok(())
    }
    fn allowed(&self, actor: &str, relay: bool) -> bool {
        if !relay {
            return actor == self.owner;
        }
        self.relay_consent
            && self.share_expires_at > now()
            && !self.share_roots.is_empty()
            && (actor == self.owner || self.share_users.iter().any(|user| user == actor))
    }
}

fn ssh_binary() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        let path = PathBuf::from("/usr/bin/ssh");
        path.is_file().then_some(path)
    }
    #[cfg(windows)]
    {
        let path = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/OpenSSH/ssh.exe");
        path.is_file().then_some(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}
pub fn available() -> bool {
    ssh_binary().is_some()
}

fn ssh_arguments(profile: &Profile) -> Vec<String> {
    let mut args = vec![
        "-T".into(),
        "-F".into(),
        if cfg!(windows) {
            "NUL".into()
        } else {
            "/dev/null".into()
        },
    ];
    for option in [
        "BatchMode=yes",
        "StrictHostKeyChecking=yes",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ClearAllForwardings=yes",
        "ControlMaster=no",
        "ControlPath=none",
        "PermitLocalCommand=no",
        "ProxyCommand=none",
        "ProxyJump=none",
        "RequestTTY=no",
        "EscapeChar=none",
        "ConnectTimeout=8",
        "ServerAliveInterval=10",
        "ServerAliveCountMax=1",
    ] {
        args.extend(["-o".into(), option.into()]);
    }
    if !profile.identity_file.is_empty() {
        args.extend([
            "-o".into(),
            "IdentitiesOnly=yes".into(),
            "-i".into(),
            profile.identity_file.clone(),
        ]);
    }
    args.extend([
        "-p".into(),
        profile.port.to_string(),
        "-l".into(),
        profile.user.clone(),
        "--".into(),
        profile.host.clone(),
        COMMAND.into(),
    ]);
    args
}

struct Connection {
    id: String,
    _child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    at: i64,
}
impl Connection {
    async fn start(profile: &Profile) -> Result<Self, String> {
        let mut command = Command::new(ssh_binary().ok_or("ssh-client-unavailable")?);
        command.args(ssh_arguments(profile));
        Self::start_command(command).await
    }
    async fn start_command(mut command: Command) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| error())?;
        let input = child.stdin.take().ok_or_else(error)?;
        let output = BufReader::new(child.stdout.take().ok_or_else(error)?);
        let mut session = Self {
            id: uuid::Uuid::new_v4().to_string(),
            _child: child,
            input,
            output,
            at: now(),
        };
        let hello = session.rpc("hello", json!({})).await?;
        if hello["sshFilesVersion"] != 1 || hello["chunkSize"] != super::CHUNK {
            return Err("ssh-files-unsupported".into());
        }
        Ok(session)
    }
    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = uuid::Uuid::new_v4().to_string();
        let mut line = serde_json::to_vec(&json!({"id":id,"method":method,"params":params}))
            .map_err(|_| error())?;
        if line.len() >= FRAME {
            return Err(error());
        }
        line.push(b'\n');
        let response = tokio::time::timeout(std::time::Duration::from_secs(12), async {
            self.input.write_all(&line).await.map_err(|_| error())?;
            self.input.flush().await.map_err(|_| error())?;
            let mut bytes = Vec::new();
            let length = (&mut self.output)
                .take((FRAME + 1) as u64)
                .read_until(b'\n', &mut bytes)
                .await
                .map_err(|_| error())?;
            if length == 0 || length > FRAME || bytes.last() != Some(&b'\n') {
                return Err(error());
            }
            let value: Value = serde_json::from_slice(&bytes).map_err(|_| error())?;
            if value["id"] != id {
                return Err(error());
            }
            if value["ok"] != true {
                let code = value["error"].as_str().unwrap_or("");
                return Err(
                    if [
                        "ssh-file-too-large",
                        "transfer-limit",
                        "unsupported-operation",
                    ]
                    .contains(&code)
                    {
                        code.into()
                    } else {
                        error()
                    },
                );
            }
            self.at = now();
            Ok(value["value"].clone())
        })
        .await
        .map_err(|_| "ssh-files-timeout".to_string())?;
        response
    }
}

#[derive(Clone)]
struct Transfer {
    owner: String,
    actor: String,
    binding: String,
    profile: String,
    remote: String,
    root: String,
    revision: String,
    connection: String,
    relay: bool,
    at: i64,
}
pub struct Manager {
    pub(super) home: PathBuf,
    profiles: Mutex<Result<Vec<Profile>, String>>,
    connections: tokio::sync::Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<Connection>>>>,
    transfers: Mutex<BTreeMap<String, Transfer>>,
}
impl Manager {
    pub fn open(home: PathBuf) -> Self {
        let profiles = read_profiles(&home.join("profiles.json"));
        Self {
            home,
            profiles: Mutex::new(profiles),
            connections: tokio::sync::Mutex::new(BTreeMap::new()),
            transfers: Mutex::new(BTreeMap::new()),
        }
    }
    fn profile(&self, owner: &str, id: &str, actor: &str, relay: bool) -> Result<Profile, String> {
        self.profiles
            .lock()
            .map_err(|_| error())?
            .as_ref()
            .map_err(Clone::clone)?
            .iter()
            .find(|p| p.id == id && p.owner == owner && p.allowed(actor, relay))
            .cloned()
            .ok_or_else(error)
    }
    fn check(&self, profile: &Profile, actor: &str, relay: bool) -> Result<(), String> {
        let current = self.profile(&profile.owner, &profile.id, actor, relay)?;
        if current.revision != profile.revision {
            return Err(error());
        }
        Ok(())
    }
    async fn connection(
        &self,
        profile: &Profile,
    ) -> Result<Arc<tokio::sync::Mutex<Connection>>, String> {
        let mut connections = self.connections.lock().await;
        connections.retain(|_, connection| match connection.try_lock() {
            Ok(session) => now() - session.at < TTL,
            Err(_) => true,
        });
        if let Some(connection) = connections.get(&profile.id) {
            return Ok(Arc::clone(connection));
        }
        if connections.len() >= 4 {
            return Err("ssh-connection-limit".into());
        }
        let connection = Arc::new(tokio::sync::Mutex::new(Connection::start(profile).await?));
        connections.insert(profile.id.clone(), Arc::clone(&connection));
        Ok(connection)
    }
    pub async fn execute(&self, body: Value) -> Result<Value, String> {
        let owner = body["owner"]
            .as_str()
            .filter(|s| account(s))
            .ok_or_else(error)?;
        let action = body["action"].as_str().unwrap_or("");
        if action.starts_with("export-") {
            return super::exports::execute(&self.home, owner, &body);
        }
        if action == "profiles" {
            let profiles = self.profiles.lock().map_err(|_| error())?;
            return Ok(
                json!({"api":API,"profiles":profiles.as_ref().map_err(Clone::clone)?.iter().filter(|p|p.owner==owner).collect::<Vec<_>>()}),
            );
        }
        if action == "save" {
            let mut profile: Profile =
                serde_json::from_value(body["profile"].clone()).map_err(|_| error())?;
            profile.owner = owner.into();
            if profile.id.is_empty() {
                profile.id = uuid::Uuid::new_v4().to_string();
            }
            let expected_revision = profile.revision.clone();
            profile.revision = uuid::Uuid::new_v4().to_string();
            profile.validate()?;
            if profile.relay_consent
                && (profile.share_expires_at <= now()
                    || profile.share_expires_at > now() + 7 * 24 * 60 * 60 * 1000)
            {
                return Err(error());
            }
            {
                let mut stored = self.profiles.lock().map_err(|_| error())?;
                let mut next = stored.as_ref().map_err(Clone::clone)?.clone();
                if next.iter().any(|p| p.id == profile.id && p.owner != owner) {
                    return Err(error());
                }
                if let Some(previous) = next.iter().find(|p| p.id == profile.id) {
                    if expected_revision != previous.revision {
                        return Err("stale-revision".into());
                    }
                } else if !expected_revision.is_empty() {
                    return Err("stale-revision".into());
                }
                next.retain(|p| p.id != profile.id);
                if next.len() >= 32 {
                    return Err("ssh-profile-limit".into());
                }
                next.push(profile.clone());
                self.persist(&next)?;
                *stored = Ok(next);
            }
            self.connections.lock().await.remove(&profile.id);
            self.transfers
                .lock()
                .map_err(|_| error())?
                .retain(|_, t| t.profile != profile.id);
            return Ok(json!({"profile":profile}));
        }
        let id = body["profileId"].as_str().unwrap_or("");
        if action == "remove" || action == "disconnect" {
            self.profile(owner, id, owner, false)?;
            self.connections.lock().await.remove(id);
            self.transfers
                .lock()
                .map_err(|_| error())?
                .retain(|_, t| t.profile != id);
            if action == "remove" {
                let mut stored = self.profiles.lock().map_err(|_| error())?;
                let mut next = stored.as_ref().map_err(Clone::clone)?.clone();
                next.retain(|p| p.id != id);
                self.persist(&next)?;
                *stored = Ok(next);
            } else {
                let mut stored = self.profiles.lock().map_err(|_| error())?;
                let mut next = stored.as_ref().map_err(Clone::clone)?.clone();
                if let Some(profile) = next.iter_mut().find(|p| p.id == id && p.owner == owner) {
                    profile.revision = uuid::Uuid::new_v4().to_string();
                }
                self.persist(&next)?;
                *stored = Ok(next);
            }
            return Ok(json!({}));
        }
        if action != "rpc" {
            return Err("unsupported-operation".into());
        }
        let actor = body["actor"]
            .as_str()
            .filter(|s| account(s))
            .ok_or_else(error)?;
        let relay = body["relay"].as_bool().ok_or_else(error)?;
        let binding = body["binding"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(error)?;
        let method = body["method"].as_str().unwrap_or("");
        if relay && body["consent"] != true {
            return Err("ssh-relay-consent-required".into());
        }
        if method == "catalog" {
            return Ok(
                json!({"profiles":self.profiles.lock().map_err(|_|error())?.as_ref().map_err(Clone::clone)?.iter()
                .filter(|p|p.owner==owner && p.allowed(actor,relay)).map(|p|json!({"id":p.id,"name":p.name})).collect::<Vec<_>>() }),
            );
        }
        if !["roots", "list", "open", "read", "close"].contains(&method) {
            return Err("unsupported-operation".into());
        }
        let profile = self.profile(owner, id, actor, relay)?;
        let mut params = body["params"].clone();
        if params.is_null() {
            params = json!({});
        }
        if !params.is_object() {
            return Err(error());
        }
        let mut transfer = None;
        if method == "read" || method == "close" {
            let handle = params["handle"].as_str().ok_or_else(error)?.to_owned();
            let mut transfers = self.transfers.lock().map_err(|_| error())?;
            transfers.retain(|_, t| now() - t.at < TTL);
            let entry = transfers
                .get(&handle)
                .filter(|t| {
                    t.owner == owner
                        && t.actor == actor
                        && t.binding == binding
                        && t.profile == id
                        && t.relay == relay
                        && t.revision == profile.revision
                })
                .cloned()
                .ok_or_else(error)?;
            if relay && !profile.share_roots.contains(&entry.root) {
                return Err(error());
            }
            params["handle"] = json!(entry.remote);
            transfer = Some((handle.to_owned(), entry));
        } else if method != "roots" {
            let root = params["rootId"].as_str().ok_or_else(error)?;
            if relay && !profile.share_roots.iter().any(|id| id == root) {
                return Err(error());
            }
        }
        let connection = self.connection(&profile).await?;
        let mut session = connection.lock().await;
        self.check(&profile, actor, relay)?;
        if transfer
            .as_ref()
            .is_some_and(|(_, t)| t.connection != session.id)
        {
            return Err(error());
        }
        let mut result = match session.rpc(method, params.clone()).await {
            Ok(value) => value,
            Err(reason) => {
                drop(session);
                self.connections.lock().await.remove(id);
                return Err(reason);
            }
        };
        self.check(&profile, actor, relay)?;
        if method == "roots" && relay {
            let roots = result["roots"].as_array_mut().ok_or_else(error)?;
            roots.retain(|root| {
                root["id"]
                    .as_str()
                    .is_some_and(|id| profile.share_roots.iter().any(|allowed| allowed == id))
            });
        }
        if method == "open" {
            let remote = result["handle"]
                .as_str()
                .filter(|s| identifier(s))
                .ok_or_else(error)?
                .to_string();
            let handle = uuid::Uuid::new_v4().to_string();
            let mut transfers = self.transfers.lock().map_err(|_| error())?;
            transfers.retain(|_, t| now() - t.at < TTL);
            if transfers.len() >= 16 {
                return Err("transfer-limit".into());
            }
            transfers.insert(
                handle.clone(),
                Transfer {
                    owner: owner.into(),
                    actor: actor.into(),
                    binding: binding.into(),
                    profile: id.into(),
                    remote,
                    root: params["rootId"].as_str().ok_or_else(error)?.into(),
                    revision: profile.revision.clone(),
                    connection: session.id.clone(),
                    relay,
                    at: now(),
                },
            );
            result["handle"] = json!(handle);
        }
        if let Some((handle, _)) = transfer {
            let mut transfers = self.transfers.lock().map_err(|_| error())?;
            if method == "close" {
                transfers.remove(&handle);
            } else if let Some(entry) = transfers.get_mut(&handle) {
                entry.at = now();
            }
        }
        Ok(result)
    }
    fn persist(&self, profiles: &[Profile]) -> Result<(), String> {
        std::fs::create_dir_all(&self.home).map_err(|_| error())?;
        if std::fs::symlink_metadata(&self.home)
            .map_err(|_| error())?
            .file_type()
            .is_symlink()
        {
            return Err(error());
        }
        let destination = self.home.join("profiles.json");
        let temporary = self.home.join(format!("{}.tmp", uuid::Uuid::new_v4()));
        let bytes = serde_json::to_vec(profiles).map_err(|_| error())?;
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            std::fs::set_permissions(&self.home, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| error())?;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|_| error())?;
        let outcome = file
            .write_all(&bytes)
            .and_then(|_| file.sync_all())
            .and_then(|_| super::replace_file(&temporary, &destination));
        if outcome.is_err() {
            let _ = std::fs::remove_file(&temporary);
            return Err(error());
        }
        Ok(())
    }
}

fn read_profiles(path: &Path) -> Result<Vec<Profile>, String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(error()),
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > 262144 {
        return Err(error());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::getuid() } || meta.nlink() != 1
        {
            return Err(error());
        }
    }
    let bytes = std::fs::read(path).map_err(|_| error())?;
    let profiles: Vec<Profile> = serde_json::from_slice(&bytes).map_err(|_| error())?;
    let mut ids = std::collections::BTreeSet::new();
    if profiles.len() > 32
        || profiles
            .iter()
            .any(|p| p.validate().is_err() || !ids.insert(&p.id))
    {
        return Err(error());
    }
    Ok(profiles)
}

#[cfg(all(unix, test))]
#[path = "transport_tests.rs"]
mod transport_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> Profile {
        serde_json::from_value(json!({"id":"fixture","name":"Test","owner":"alice","host":"example.invalid","port":22,"user":"reader"})).unwrap()
    }
    #[test]
    fn ssh_transport_is_fixed_noninteractive_and_does_not_skip_host_verification() {
        let profile = profile();
        profile.validate().unwrap();
        let args = ssh_arguments(&profile);
        for flag in [
            "StrictHostKeyChecking=yes",
            "BatchMode=yes",
            "ForwardAgent=no",
            "ClearAllForwardings=yes",
            "ProxyCommand=none",
            "ControlPath=none",
        ] {
            assert!(args.iter().any(|s| s == flag));
        }
        assert_eq!(args.last().unwrap(), COMMAND);
        for host in [
            "-oProxyCommand=bad",
            "host;cat /etc/passwd",
            "user@host",
            "a\nb",
        ] {
            let mut p = profile.clone();
            p.host = host.into();
            assert!(p.validate().is_err());
        }
    }
    #[test]
    fn team_membership_never_implies_file_or_relay_access() {
        let mut p = profile();
        assert!(p.allowed("alice", false));
        assert!(!p.allowed("bob", false));
        assert!(!p.allowed("bob", true));
        p.share_users = vec!["bob".into()];
        p.share_roots = vec!["docs".into()];
        p.share_expires_at = now() + 60000;
        assert!(!p.allowed("bob", true));
        p.relay_consent = true;
        assert!(p.allowed("bob", true));
        assert!(!p.allowed("charlie", true));
        p.share_expires_at = now() - 1;
        assert!(!p.allowed("bob", true));
    }
    #[tokio::test]
    async fn profiles_are_owner_scoped_and_revocation_survives_restart() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let manager = Manager::open(home.clone());
        let saved = manager
            .execute(json!({"action":"save","owner":"alice","profile":profile()}))
            .await
            .unwrap();
        assert!(manager
            .execute(json!({"action":"remove","owner":"bob","profileId":"fixture"}))
            .await
            .is_err());
        assert_eq!(
            manager
                .execute(json!({"action":"profiles","owner":"bob"}))
                .await
                .unwrap()["profiles"],
            json!([])
        );
        let reopened = Manager::open(home.clone());
        assert_eq!(
            reopened
                .execute(json!({"action":"profiles","owner":"alice"}))
                .await
                .unwrap()["profiles"][0]["revision"],
            saved["profile"]["revision"]
        );
        reopened
            .execute(json!({"action":"disconnect","owner":"alice","profileId":"fixture"}))
            .await
            .unwrap();
        assert_eq!(
            reopened
                .execute(json!({"action":"save","owner":"alice","profile":saved["profile"]}))
                .await
                .unwrap_err(),
            "stale-revision"
        );
        reopened
            .execute(json!({"action":"remove","owner":"alice","profileId":"fixture"}))
            .await
            .unwrap();
        assert_eq!(
            Manager::open(home.clone())
                .execute(json!({"action":"profiles","owner":"alice"}))
                .await
                .unwrap()["profiles"],
            json!([])
        );
        std::fs::remove_dir_all(home).unwrap();
    }
}
