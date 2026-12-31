use super::{error, identifier, now, password, vault, API, COMMAND, FRAME, TTL};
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

pub(super) fn account(value: &str) -> bool {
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

pub(super) fn ssh_binary() -> Option<PathBuf> {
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
    arguments(profile, Transport::Restricted)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Transport {
    Restricted,
    Terminal,
    Sftp,
    Chat,
}

pub(super) fn arguments(profile: &Profile, mode: Transport) -> Vec<String> {
    let restricted = mode == Transport::Restricted;
    let mut args = vec![
        if mode == Transport::Terminal {
            "-tt"
        } else {
            "-T"
        }
        .into(),
        "-F".into(),
        if cfg!(windows) {
            "NUL".into()
        } else {
            "/dev/null".into()
        },
    ];
    for option in [
        if restricted {
            "BatchMode=yes"
        } else {
            "BatchMode=no"
        },
        if restricted {
            "StrictHostKeyChecking=yes"
        } else {
            "StrictHostKeyChecking=ask"
        },
        "UpdateHostKeys=no",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ClearAllForwardings=yes",
        "ControlMaster=no",
        "ControlPath=none",
        "PermitLocalCommand=no",
        "ProxyCommand=none",
        "ProxyJump=none",
        "EscapeChar=none",
        "ConnectTimeout=8",
        "ServerAliveInterval=10",
        "ServerAliveCountMax=1",
    ] {
        args.extend(["-o".into(), option.into()]);
    }
    if mode == Transport::Sftp {
        args.push("-s".into());
    }
    if restricted {
        args.extend(["-o".into(), "RequestTTY=no".into()]);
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
    ]);
    match mode {
        Transport::Restricted => args.push(COMMAND.into()),
        Transport::Sftp => args.push("sftp".into()),
        Transport::Terminal | Transport::Chat => {}
    }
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

enum Target {
    Ssh(Profile),
    #[cfg(any(unix, windows))]
    Local(super::local::Share),
}
impl Target {
    fn revision(&self) -> &str {
        match self {
            Self::Ssh(profile) => &profile.revision,
            #[cfg(any(unix, windows))]
            Self::Local(share) => &share.id,
        }
    }
    fn allows_root(&self, root: &str, relay: bool) -> bool {
        match self {
            Self::Ssh(profile) => !relay || profile.share_roots.iter().any(|id| id == root),
            #[cfg(any(unix, windows))]
            Self::Local(share) => root == share.root_id(),
        }
    }
}

#[derive(Clone)]
enum OpenFile {
    Ssh {
        remote: String,
        connection: String,
    },
    #[cfg(any(unix, windows))]
    Local(super::local::Snapshot),
}

#[derive(Clone)]
struct Transfer {
    owner: String,
    actor: String,
    binding: String,
    profile: String,
    file: OpenFile,
    root: String,
    revision: String,
    relay: bool,
    at: i64,
}
pub struct Manager {
    pub(super) home: PathBuf,
    #[cfg(any(unix, windows))]
    local: super::local::Shares,
    #[cfg(any(unix, windows))]
    terminal_roots: super::terminal_roots::Grants,
    #[cfg(any(unix, windows))]
    local_reads: Arc<tokio::sync::Semaphore>,
    #[cfg(unix)]
    identities: tokio::sync::Mutex<()>,
    profiles: Mutex<Result<Vec<Profile>, String>>,
    profile_edits: tokio::sync::Mutex<()>,
    pub(super) direct: super::direct::Sessions,
    connections: tokio::sync::Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<Connection>>>>,
    transfers: Mutex<BTreeMap<String, Transfer>>,
}
impl Manager {
    #[cfg(target_os = "macos")]
    pub(crate) fn password_store_path(&self) -> PathBuf {
        vault::store_path(&self.home)
    }

    pub fn open(home: PathBuf) -> Self {
        let profiles = read_profiles(&home.join("profiles.json"));
        Self {
            #[cfg(any(unix, windows))]
            local: super::local::Shares::open(&home),
            #[cfg(any(unix, windows))]
            terminal_roots: Default::default(),
            #[cfg(any(unix, windows))]
            local_reads: Arc::new(tokio::sync::Semaphore::new(4)),
            home,
            #[cfg(unix)]
            identities: tokio::sync::Mutex::new(()),
            profiles: Mutex::new(profiles),
            profile_edits: Default::default(),
            direct: Default::default(),
            connections: tokio::sync::Mutex::new(BTreeMap::new()),
            transfers: Mutex::new(BTreeMap::new()),
        }
    }
    pub(super) fn profile(
        &self,
        owner: &str,
        id: &str,
        actor: &str,
        relay: bool,
    ) -> Result<Profile, String> {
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
    fn target(&self, owner: &str, id: &str, actor: &str, relay: bool) -> Result<Target, String> {
        // ':' is excluded from SSH profile IDs, including legacy profiles.
        #[cfg(any(unix, windows))]
        if id.starts_with("local:") {
            return self.local.get(owner, id, actor, relay).map(Target::Local);
        }
        self.profile(owner, id, actor, relay).map(Target::Ssh)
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
    pub async fn execute(&self, mut body: Value) -> Result<Value, String> {
        let owner = body["owner"]
            .as_str()
            .filter(|s| account(s))
            .ok_or_else(error)?;
        let action = body["action"].as_str().unwrap_or("");
        if action != "save-with-password" && body.get("password").is_some() {
            return Err("invalid-request".into());
        }
        if action != "rpc"
            && ["relay", "actor", "binding"]
                .iter()
                .any(|field| body.get(field).is_some())
        {
            return Err("unsupported-operation".into());
        }
        #[cfg(any(unix, windows))]
        if matches!(
            action,
            "terminal-roots-create" | "terminal-roots-read" | "terminal-roots-revoke"
        ) {
            return self
                .terminal_roots
                .execute(&self.home, &self.local_reads, body)
                .await;
        }
        #[cfg(any(unix, windows))]
        match action {
            "export-list" => {
                #[cfg(unix)]
                let mut result = super::exports::execute(&self.home, owner, &body)?;
                #[cfg(windows)]
                let mut result = json!({"exports": [], "sshExportSupported": false});
                result["terminalRootsApi"] = json!(super::TERMINAL_ROOTS_API);
                self.local.describe(owner, &mut result);
                return Ok(result);
            }
            "local-share-create" => return self.local.create(&self.home, owner, &body),
            "local-share-revoke" => {
                let id = body["id"].as_str().ok_or_else(error)?;
                self.local.revoke(&self.home, owner, id)?;
                self.transfers
                    .lock()
                    .map_err(|_| error())?
                    .retain(|_, t| t.profile != id);
                return Ok(json!({}));
            }
            _ => {}
        }
        if action.starts_with("export-") {
            return super::exports::execute(&self.home, owner, &body);
        }
        if action == "identity-prepare" {
            #[cfg(unix)]
            {
                let _guard = self.identities.lock().await;
                return super::identities::prepare(&self.home, owner, &body).await;
            }
            #[cfg(not(unix))]
            return Err("ssh-identity-unsupported".into());
        }
        if action == "ssh-config-hosts" {
            if body.as_object().is_none_or(|fields| fields.len() != 2) {
                return Err("unsupported-operation".into());
            }
            return tokio::task::spawn_blocking(super::config_hosts::discover)
                .await
                .map_err(|_| error())?;
        }
        if action == "profiles" {
            let profiles = self.profiles.lock().map_err(|_| error())?;
            let owned: Vec<_> = profiles
                .as_ref()
                .map_err(Clone::clone)?
                .iter()
                .filter(|p| p.owner == owner)
                .collect();
            let mut value = json!({"api":API,"sshConfigApi":"hosts-v1","profiles":owned});
            if available() {
                value["sshDirectApi"] = json!("openssh-v1");
                if vault::SUPPORTED {
                    value["sshPasswordApi"] = json!("system-v1");
                    value["savedPasswordIds"] = json!(owned
                        .iter()
                        .filter(|p| password::saved(p))
                        .map(|p| &p.id)
                        .collect::<Vec<_>>());
                }
                value["sshTerminal"] = json!(super::direct::terminal_supported());
            } else {
                value["sshDirectError"] = json!("ssh-client-unavailable");
            }
            #[cfg(unix)]
            if super::identities::available() {
                value["identityApi"] = json!("managed-v1");
                return Ok(value);
            }
            return Ok(value);
        }
        if matches!(action, "save" | "save-with-password") {
            let owner = owner.to_owned();
            let change = if action == "save-with-password" {
                if !available() {
                    return Err(vault::UNSUPPORTED.into());
                }
                if body
                    .as_object()
                    .is_none_or(|fields| fields.len() != 4 || !fields.contains_key("password"))
                {
                    return Err("invalid-request".into());
                }
                password::Change::parse(body["password"].take())?
            } else {
                password::Change::Keep
            };
            let mut profile: Profile =
                serde_json::from_value(body["profile"].clone()).map_err(|_| error())?;
            profile.owner = owner.clone();
            if profile.id.is_empty() {
                profile.id = uuid::Uuid::new_v4().to_string();
            }
            profile.validate()?;
            #[cfg(unix)]
            super::identities::validate_reference(
                &self.home,
                &owner,
                Path::new(&profile.identity_file),
            )?;
            if profile.relay_consent
                && (profile.share_expires_at <= now()
                    || profile.share_expires_at > now() + 7 * 24 * 60 * 60 * 1000)
            {
                return Err(error());
            }
            let _edit = self.profile_edits.lock().await;
            let before = self.profile_snapshot()?;
            let previous = before.iter().find(|p| p.id == profile.id);
            if previous.is_some_and(|p| p.owner != owner) {
                return Err(error());
            }
            if previous.map(|p| p.revision.as_str()).unwrap_or("") != profile.revision {
                return Err("stale-revision".into());
            }
            if previous.is_none() && before.len() >= 32 {
                return Err("ssh-profile-limit".into());
            }
            change.revise(&mut profile, previous);
            let mut next = before.clone();
            next.retain(|p| p.id != profile.id);
            next.push(profile.clone());
            self.persist(&profile.id, before, next, change).await?;
            self.connections.lock().await.remove(&profile.id);
            self.transfers
                .lock()
                .map_err(|_| error())?
                .retain(|_, t| t.profile != profile.id);
            return Ok(json!({"profile":profile}));
        }
        let id = body["profileId"].as_str().unwrap_or("");
        if action == "remove" || action == "disconnect" {
            let _edit = self.profile_edits.lock().await;
            let before = self.profile_snapshot()?;
            let index = before
                .iter()
                .position(|p| p.owner == owner && p.id == id)
                .ok_or_else(error)?;
            let mut next = before.clone();
            if action == "remove" {
                next.remove(index);
            } else {
                password::Change::Keep.revise(&mut next[index], Some(&before[index]));
            }
            self.persist(id, before, next, password::Change::Keep)
                .await?;
            self.connections.lock().await.remove(id);
            self.transfers
                .lock()
                .map_err(|_| error())?
                .retain(|_, t| t.profile != id);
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
            let mut profiles = Vec::new();
            #[cfg(any(unix, windows))]
            self.local.catalog(owner, actor, relay, &mut profiles);
            let stored = self.profiles.lock().map_err(|_| error())?;
            profiles.extend(
                stored
                    .as_ref()
                    .map_err(Clone::clone)?
                    .iter()
                    .filter(|p| p.owner == owner && p.allowed(actor, relay))
                    .map(|p| json!({"id":p.id, "name":p.name})),
            );
            return Ok(json!({"profiles":profiles}));
        }
        if !["roots", "list", "open", "read", "close"].contains(&method) {
            return Err("unsupported-operation".into());
        }
        let target = self.target(owner, id, actor, relay)?;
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
                        && t.revision == target.revision()
                })
                .cloned()
                .ok_or_else(error)?;
            if !target.allows_root(&entry.root, relay) {
                return Err(error());
            }
            transfer = Some((handle, entry.file));
        } else if method != "roots" {
            let root = params["rootId"].as_str().ok_or_else(error)?;
            if !target.allows_root(root, relay) {
                return Err(error());
            }
        }
        let (mut result, opened) = self
            .read_target(
                &target,
                method,
                params.clone(),
                transfer.as_ref().map(|(_, file)| file.clone()),
                actor,
                relay,
            )
            .await?;
        if self.target(owner, id, actor, relay)?.revision() != target.revision() {
            return Err(error());
        }
        if method == "roots" && relay {
            let roots = result["roots"].as_array_mut().ok_or_else(error)?;
            roots.retain(|root| {
                root["id"]
                    .as_str()
                    .is_some_and(|id| target.allows_root(id, relay))
            });
        }
        if let Some(file) = opened {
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
                    file,
                    root: params["rootId"].as_str().ok_or_else(error)?.into(),
                    revision: target.revision().into(),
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
    async fn read_target(
        &self,
        target: &Target,
        method: &str,
        mut params: Value,
        file: Option<OpenFile>,
        actor: &str,
        relay: bool,
    ) -> Result<(Value, Option<OpenFile>), String> {
        let profile = match target {
            Target::Ssh(profile) => profile,
            #[cfg(any(unix, windows))]
            Target::Local(share) => {
                // Limit work and memory while files are still opening, before
                // the completed snapshots count towards the transfer limit.
                let permit = Arc::clone(&self.local_reads)
                    .try_acquire_owned()
                    .map_err(|_| "transfer-limit")?;
                let snapshot = match file {
                    Some(OpenFile::Local(bytes)) => Some(bytes),
                    Some(_) => return Err(error()),
                    None => None,
                };
                let share = share.clone();
                let method = method.to_string();
                return tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let (value, opened) = share.read(&method, &params, snapshot.as_deref())?;
                    Ok((value, opened.map(OpenFile::Local)))
                })
                .await
                .map_err(|_| error())?;
            }
        };
        let connection = self.connection(profile).await?;
        let mut session = connection.lock().await;
        if self
            .profile(&profile.owner, &profile.id, actor, relay)?
            .revision
            != profile.revision
        {
            return Err(error());
        }
        if let Some(file) = file {
            match file {
                OpenFile::Ssh { remote, connection } if connection == session.id => {
                    params["handle"] = json!(remote);
                }
                _ => return Err(error()),
            }
        }
        let result = match session.rpc(method, params).await {
            Ok(value) => value,
            Err(reason) => {
                drop(session);
                self.connections.lock().await.remove(&profile.id);
                return Err(reason);
            }
        };
        let opened = if method == "open" {
            let remote = result["handle"]
                .as_str()
                .filter(|s| identifier(s))
                .ok_or_else(error)?;
            Some(OpenFile::Ssh {
                remote: remote.into(),
                connection: session.id.clone(),
            })
        } else {
            None
        };
        Ok((result, opened))
    }

    fn profile_snapshot(&self) -> Result<Vec<Profile>, String> {
        self.profiles.lock().map_err(|_| error())?.clone()
    }

    async fn persist(
        &self,
        id: &str,
        before: Vec<Profile>,
        next: Vec<Profile>,
        change: password::Change,
    ) -> Result<(), String> {
        let saved = change
            .persist(self.home.clone(), id.into(), before, next)
            .await?;
        *self.profiles.lock().map_err(|_| error())? = Ok(saved);
        Ok(())
    }
}

pub(super) fn read_private(path: &Path) -> Result<Vec<u8>, String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(b"[]".to_vec()),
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
    std::fs::read(path).map_err(|_| error())
}

fn read_profiles(path: &Path) -> Result<Vec<Profile>, String> {
    let bytes = read_private(path)?;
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
