//! Direct sessions belong to the local user only. Never expose these actions
//! through the restricted team/relay RPC.
use super::askpass::Questions;
use super::chat::{Chat, Harness, Target};
use super::client::{account, arguments, ssh_binary, Profile, Transport};
use super::password::Login;
use super::sftp::Sftp;
use super::MAX_FILE;
use crate::http::AppState;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use uuid::Uuid;

const LOST: &str = "ssh-sftp-disconnected";
const INVALID: &str = "invalid-request";
const STALE: &str = "stale-revision";
const TIMEOUT: &str = "ssh-files-timeout";
const LOGIN_FAILED: &str = "ssh-login-failed";
type Result<T> = std::result::Result<T, String>;

pub(super) fn terminal_supported() -> bool {
    // Compatibility ConPTY spawns its fixed PowerShell executable.
    !cfg!(any(target_vendor = "win7", feature = "win7-compat")) && crate::terminal::supported()
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Direct {
    #[serde(rename = "direct-terminal")]
    Terminal {
        owner: String,
        profile_id: String,
        revision: String,
        cols: u16,
        rows: u16,
        #[serde(default)]
        use_saved_password: bool,
    },
    #[serde(rename = "direct-terminal-answer")]
    TerminalAnswer {
        owner: String,
        profile_id: String,
        revision: String,
        session_id: String,
        prompt_id: String,
        answer: String,
    },
    #[serde(rename = "direct-sftp")]
    Sftp {
        owner: String,
        profile_id: String,
        revision: String,
        session_id: Option<String>,
        operation: Operation,
        #[serde(default)]
        use_saved_password: bool,
    },
}

#[derive(Deserialize)]
#[serde(
    tag = "method",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Operation {
    Connect,
    ChatConnect {
        harness: Harness,
        thread_id: String,
        cwd: String,
    },
    ChatSend {
        text: String,
    },
    Answer {
        prompt_id: String,
        answer: String,
    },
    List {
        path: String,
    },
    Read {
        path: String,
    },
    ReadWindow {
        path: String,
        tail: bool,
    },
    Upload {
        path: String,
        offset: usize,
        total: usize,
        data: String,
    },
    Close,
}

impl Operation {
    fn opens_channel(&self) -> bool {
        matches!(self, Self::Connect | Self::ChatConnect { .. })
    }
}

// Server-supplied keyboard-interactive prompts can mimic password prompts.
fn direct_arguments(profile: &Profile, transport: Transport, saved: bool) -> Vec<String> {
    let mut args = arguments(profile, transport);
    if saved {
        args.splice(
            0..0,
            [
                "-o".into(),
                "PreferredAuthentications=publickey,password".into(),
            ],
        );
    }
    args
}

pub(super) async fn dispatch(state: &AppState, origin: &str, body: Value) -> Result<Value> {
    let manager = &state.ssh_files;
    let action = body["action"].as_str().unwrap_or("");
    if !matches!(
        action,
        "direct-terminal" | "direct-terminal-answer" | "direct-sftp"
    ) {
        let mutation = match action {
            "save" | "save-with-password" => body["profile"]["id"].as_str(),
            "remove" | "disconnect" => body["profileId"].as_str(),
            _ => None,
        }
        .map(str::to_owned);
        let result = manager.execute(body).await?;
        if let Some(id) = mutation.filter(|s| !s.is_empty()) {
            manager.direct.invalidate(&id);
            #[cfg(any(not(any(target_vendor = "win7", feature = "win7-compat")), windows))]
            state.terminals.close_ssh(&id);
        }
        return Ok(result);
    }
    let direct: Direct = serde_json::from_value(body).map_err(|_| INVALID)?;
    let (owner, id, revision) = match &direct {
        Direct::Terminal {
            owner,
            profile_id,
            revision,
            ..
        }
        | Direct::TerminalAnswer {
            owner,
            profile_id,
            revision,
            ..
        }
        | Direct::Sftp {
            owner,
            profile_id,
            revision,
            ..
        } => (owner.clone(), profile_id.clone(), revision.clone()),
    };
    if !account(&owner) || origin.is_empty() {
        return Err(INVALID.into());
    }
    let current = || {
        manager
            .profile(&owner, &id, &owner, false)
            .ok()
            .filter(|p| p.revision == revision)
            .ok_or_else(|| STALE.to_string())
    };
    let profile = current()?;
    let binary = ssh_binary().ok_or("ssh-client-unavailable")?;
    if matches!(
        direct,
        Direct::Terminal { .. }
            | Direct::Sftp {
                operation: Operation::Connect | Operation::ChatConnect { .. },
                ..
            }
    ) && !profile.identity_file.is_empty()
        && !Path::new(&profile.identity_file).is_file()
    {
        return Err("ssh-key-missing".into());
    }
    match direct {
        Direct::TerminalAnswer {
            session_id,
            prompt_id,
            answer,
            ..
        } => {
            #[cfg(any(not(any(target_vendor = "win7", feature = "win7-compat")), windows))]
            {
                state
                    .terminals
                    .answer_ssh(&session_id, origin, &id, &prompt_id, answer)?;
                Ok(json!({}))
            }
            #[cfg(all(not(windows), any(target_vendor = "win7", feature = "win7-compat")))]
            {
                let _ = (session_id, prompt_id, answer);
                Err("ssh-terminal-unsupported".into())
            }
        }
        Direct::Terminal {
            cols,
            rows,
            use_saved_password,
            ..
        } => {
            if !terminal_supported() {
                return Err("ssh-terminal-unsupported".into());
            }
            #[cfg(any(not(any(target_vendor = "win7", feature = "win7-compat")), windows))]
            {
                let use_saved_password =
                    use_saved_password && !super::password::retired_keychain_password(&profile);
                let login = if use_saved_password {
                    let helper = std::env::current_exe().map_err(|_| LOGIN_FAILED)?;
                    let login = Login::for_profile(&manager.home, &profile)?;
                    Some(
                        super::TerminalLogin::start(&helper, login)
                            .await
                            .map_err(|_| LOGIN_FAILED)?,
                    )
                } else {
                    None
                };
                current()?;
                let result = state
                    .terminals
                    .create_ssh(
                        &state.root,
                        origin,
                        &id,
                        (Some(cols.into()), Some(rows.into())),
                        crate::terminal::SshCommand {
                            executable: binary.to_str().ok_or("ssh-client-unavailable")?.into(),
                            args: direct_arguments(
                                &profile,
                                Transport::Terminal,
                                use_saved_password,
                            ),
                            login,
                        },
                    )
                    .map_err(|e| {
                        if e.contains("limit reached") {
                            "ssh-connection-limit"
                        } else {
                            "ssh-terminal-failed"
                        }
                    })?;
                if current().is_err() {
                    let _ = state
                        .terminals
                        .close(result["id"].as_str().unwrap_or(""), origin);
                    return Err(STALE.into());
                }
                Ok(result)
            }
            #[cfg(all(not(windows), any(target_vendor = "win7", feature = "win7-compat")))]
            {
                let _ = (cols, rows, binary, use_saved_password);
                Err("ssh-terminal-unsupported".into())
            }
        }
        Direct::Sftp {
            session_id,
            operation,
            use_saved_password,
            ..
        } => {
            let launch = if operation.opens_channel() {
                let use_saved_password =
                    use_saved_password && !super::password::retired_keychain_password(&profile);
                let mut command = Command::new(binary);
                let chat = match &operation {
                    Operation::ChatConnect {
                        harness,
                        thread_id,
                        cwd,
                    } => {
                        let target = Target {
                            harness: *harness,
                            thread_id: thread_id.clone(),
                            cwd: cwd.clone(),
                        };
                        target.validate()?;
                        Some(target)
                    }
                    _ => None,
                };
                command.args(direct_arguments(
                    &profile,
                    if chat.is_some() {
                        Transport::Chat
                    } else {
                        Transport::Sftp
                    },
                    use_saved_password,
                ));
                if let Some(target) = &chat {
                    command.arg(target.command());
                }
                Some(SftpLaunch {
                    command,
                    chat,
                    helper: std::env::current_exe().map_err(|_| LOGIN_FAILED)?,
                    login: use_saved_password
                        .then(|| Login::for_profile(&manager.home, &profile))
                        .transpose()?,
                })
            } else if use_saved_password {
                return Err(INVALID.into());
            } else {
                None
            };
            let response = manager
                .direct
                .request(origin, &profile, session_id.as_deref(), operation, launch)
                .await?;
            current()?;
            Ok(response)
        }
    }
}

#[derive(Default)]
pub(super) struct Sessions(Mutex<BTreeMap<String, Slot>>);
struct Slot {
    origin: String,
    owner: String,
    profile: String,
    revision: String,
    chat_thread: Option<String>,
    send: mpsc::Sender<Message>,
    // Removing a profile or closing a dialog also cancels in-flight I/O.
    _cancel: oneshot::Sender<()>,
}
type Reply = oneshot::Sender<Result<Value>>;
type Message = (Operation, Reply);

struct SftpLaunch {
    command: Command,
    chat: Option<Target>,
    helper: std::path::PathBuf,
    login: Option<Login>,
}

impl Sessions {
    fn invalidate(&self, profile: &str) {
        self.0.lock().unwrap().retain(|_, s| s.profile != profile);
    }

    async fn request(
        &self,
        origin: &str,
        p: &Profile,
        id: Option<&str>,
        operation: Operation,
        launch: Option<SftpLaunch>,
    ) -> Result<Value> {
        let (send, receive) = oneshot::channel();
        let session_id;
        {
            let mut slots = self.0.lock().unwrap();
            slots.retain(|_, s| !s.send.is_closed());
            if operation.opens_channel() {
                if id.is_some() {
                    return Err(INVALID.into());
                }
                if slots.len() >= 4 {
                    return Err("ssh-connection-limit".into());
                }
                session_id = Uuid::new_v4().to_string();
                let (tx, mut rx) = mpsc::channel(1);
                let (cancel, stop) = oneshot::channel();
                let launch = launch.ok_or(INVALID)?;
                let chat_thread = launch.chat.as_ref().map(|target| target.thread_id.clone());
                if chat_thread.as_ref().is_some_and(|thread| {
                    slots.values().any(|slot| {
                        slot.owner == p.owner
                            && slot.profile == p.id
                            && slot.chat_thread.as_ref() == Some(thread)
                    })
                }) {
                    return Err("session-busy".into());
                }
                tokio::spawn(async move {
                    tokio::select! {
                        biased;
                        _ = stop => {},
                        _ = session(launch, &mut rx, send) => {},
                    }
                });
                slots.insert(
                    session_id.clone(),
                    Slot {
                        origin: origin.into(),
                        profile: p.id.clone(),
                        owner: p.owner.clone(),
                        revision: p.revision.clone(),
                        chat_thread,
                        send: tx,
                        _cancel: cancel,
                    },
                );
            } else {
                session_id = id.ok_or(INVALID)?.to_owned();
                let slot = slots
                    .get(&session_id)
                    .filter(|s| {
                        s.origin == origin
                            && s.owner == p.owner
                            && s.profile == p.id
                            && s.revision == p.revision
                    })
                    .ok_or(LOST)?;
                if matches!(operation, Operation::ChatSend { .. }) && slot.chat_thread.is_none() {
                    return Err(INVALID.into());
                }
                if matches!(operation, Operation::Close) {
                    slots.remove(&session_id);
                    return Ok(json!({}));
                }
                slot.send.try_send((operation, send)).map_err(|_| LOST)?;
            }
        }
        let mut response = receive.await.map_err(|_| LOST)??;
        response["sessionId"] = json!(session_id);
        Ok(response)
    }
}

async fn session(launch: SftpLaunch, rx: &mut mpsc::Receiver<Message>, first: Reply) {
    let mut reply = Some(first);
    let opened = login(launch, rx, &mut reply).await;
    let (channel, mut child) = match opened {
        Ok(value) => value,
        Err(e) => {
            if let Some(send) = reply {
                let _ = send.send(Err(e));
            }
            return;
        }
    };
    let mut sftp = match channel {
        Channel::Chat(chat) => {
            if reply
                .take()
                .unwrap()
                .send(Ok(json!({"ready":true})))
                .is_err()
            {
                return;
            }
            if let Ok(Some((op, send))) = timeout(Duration::from_secs(30), rx.recv()).await {
                let response = match op {
                    Operation::ChatSend { text } => {
                        timeout(Duration::from_secs(180), chat.send(&mut child, text))
                            .await
                            .unwrap_or_else(|_| Err("outcome-unknown".into()))
                    }
                    _ => Err(INVALID.into()),
                };
                let _ = send.send(response);
            }
            return;
        }
        Channel::Sftp(sftp) => sftp,
    };
    if reply
        .take()
        .unwrap()
        .send(Ok(
            json!({"home":sftp.home(),"readWindowVersion":1,"chatVersion":1}),
        ))
        .is_err()
    {
        return;
    }
    let mut upload = None;
    while let Ok(Some((op, send))) = timeout(Duration::from_secs(300), rx.recv()).await {
        let response = timeout(Duration::from_secs(90), execute(&mut sftp, &mut upload, op))
            .await
            .unwrap_or_else(|_| Err(TIMEOUT.into()));
        let broken = matches!(
            response.as_ref().err().map(String::as_str),
            Some(LOST | TIMEOUT)
        );
        if send.send(response).is_err() || broken {
            return;
        }
    }
}

enum Channel {
    Sftp(Sftp),
    Chat(Chat),
}

async fn login(
    launch: SftpLaunch,
    rx: &mut mpsc::Receiver<Message>,
    reply: &mut Option<Reply>,
) -> Result<(Channel, tokio::process::Child)> {
    let SftpLaunch {
        mut command,
        chat,
        helper,
        mut login,
    } = launch;
    let (questions, env) = Questions::open(&helper).await.map_err(|_| LOGIN_FAILED)?;
    command.envs(env);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| LOGIN_FAILED)?;
    let input = child.stdin.take().ok_or(LOST)?;
    let output = child.stdout.take().ok_or(LOST)?;
    let ready = async {
        match chat {
            Some(target) => Chat::connect(target, input, output)
                .await
                .map(Channel::Chat),
            None => Sftp::connect(input, output)
                .await
                .map(Channel::Sftp)
                .map_err(|_| LOGIN_FAILED.into()),
        }
    };
    tokio::pin!(ready);
    loop {
        let prompt = tokio::select! {
            result = &mut ready => return Ok((result?, child)),
            question = questions.next(&mut login) => question.map_err(|_| LOGIN_FAILED)?,
            _ = tokio::time::sleep(Duration::from_secs(20)) => return Err(TIMEOUT.into()),
        };
        let id = Uuid::new_v4().to_string();
        reply
            .take()
            .unwrap()
            .send(Ok(prompt.description(&id)))
            .map_err(|_| LOST)?;
        let (op, next) = timeout(Duration::from_secs(120), rx.recv())
            .await
            .map_err(|_| TIMEOUT)?
            .ok_or(LOST)?;
        *reply = Some(next);
        match op {
            Operation::Answer { prompt_id, answer } if prompt_id == id => {
                prompt.answer(&answer).await.map_err(|_| LOGIN_FAILED)?
            }
            _ => return Err(INVALID.into()),
        }
    }
}

struct Upload {
    path: String,
    total: usize,
    bytes: Vec<u8>,
}

async fn execute(sftp: &mut Sftp, upload: &mut Option<Upload>, op: Operation) -> Result<Value> {
    match op {
        Operation::List { path } => sftp.list(&path).await,
        Operation::Read { path } => Ok(json!({"data":STANDARD.encode(sftp.read(&path).await?)})),
        Operation::ReadWindow { path, tail } => {
            let (bytes, truncated) = sftp.read_window(&path, tail).await?;
            Ok(json!({"data":STANDARD.encode(bytes), "truncated":truncated}))
        }
        Operation::Upload {
            path,
            offset,
            total,
            data,
        } => {
            // Stage one bounded file per session. Only the final chunk can
            // create a remote file, always with exclusive-create semantics.
            if total > MAX_FILE {
                return Err("ssh-file-too-large".into());
            }
            let mut pending = if offset == 0 {
                Upload {
                    path: path.clone(),
                    total,
                    bytes: Vec::new(),
                }
            } else {
                upload.take().ok_or(INVALID)?
            };
            let chunk = STANDARD.decode(data).map_err(|_| INVALID)?;
            if pending.bytes.len() != offset
                || pending.path != path
                || pending.total != total
                || chunk.len() > 16384
                || offset + chunk.len() > total
                || (chunk.is_empty() && total != 0)
            {
                return Err(INVALID.into());
            }
            pending.bytes.extend(chunk);
            let next = pending.bytes.len();
            if next == total {
                *upload = None;
                sftp.upload(&path, &pending.bytes).await?;
            } else {
                *upload = Some(pending);
            }
            Ok(json!({"next":next}))
        }
        _ => Err(INVALID.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        serde_json::from_value(json!({"id":"test","name":"Test host","owner":"alice","user":"reader","host":"example.invalid","port":2222,"revision":"test-revision"})).unwrap()
    }

    #[test]
    fn terminal_and_sftp_are_distinct_from_restricted_rpc() {
        let p = profile();
        for mode in [Transport::Terminal, Transport::Sftp] {
            let args = direct_arguments(&p, mode, false);
            assert!(!args
                .iter()
                .any(|v| v.starts_with("PreferredAuthentications=")));
            let saved = direct_arguments(&p, mode, true);
            assert_eq!(
                &saved[..2],
                ["-o", "PreferredAuthentications=publickey,password"]
            );
            assert_eq!(saved[2..], args);
            for flag in [
                "StrictHostKeyChecking=ask",
                "ClearAllForwardings=yes",
                "ForwardAgent=no",
                "ProxyCommand=none",
                "ControlPath=none",
                "EscapeChar=none",
                "PermitLocalCommand=no",
            ] {
                assert!(args.iter().any(|s| s == flag));
            }
            assert!(!args.iter().any(|s| s == super::super::COMMAND));
            assert_eq!(args.iter().any(|s| s == "-s"), mode == Transport::Sftp);
            assert_eq!(
                args.last().unwrap(),
                if mode == Transport::Terminal {
                    &p.host
                } else {
                    "sftp"
                }
            );
        }
        let mut direct = json!({"action":"direct-sftp","owner":"alice","profileId":"test","revision":"test-revision","operation":{"method":"connect"}});
        assert!(serde_json::from_value::<Direct>(direct.clone()).is_ok());
        for key in [
            "relay",
            "actor",
            "binding",
            "command",
            "identityFile",
            "host",
        ] {
            direct[key] = json!("no");
            assert!(serde_json::from_value::<Direct>(direct.clone()).is_err());
            direct.as_object_mut().unwrap().remove(key);
        }
        direct["operation"] = json!({"method":"list","path":"/","command":"exec"});
        assert!(serde_json::from_value::<Direct>(direct).is_err());
    }

    #[cfg(all(unix, not(feature = "win7-compat")))]
    mod wire {
        use super::*;
        use std::io::BufRead;
        use std::path::PathBuf;

        struct Fixture {
            home: PathBuf,
            helper: PathBuf,
            profile: Profile,
            ready: Value,
            server: std::process::Child,
            sessions: Sessions,
        }
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = self.server.kill();
                let _ = self.server.wait();
                let _ = std::fs::remove_dir_all(&self.home);
            }
        }
        impl Fixture {
            fn new() -> Self {
                let home = std::env::temp_dir()
                    .canonicalize()
                    .unwrap()
                    .join(format!("kp-direct-{}", Uuid::new_v4()));
                let helper = PathBuf::from(std::env::var("KEEPWORK_SSH_TEST_BINARY").unwrap())
                    .canonicalize()
                    .unwrap();
                let mut server =
                    std::process::Command::new(std::env::var("KEEPWORK_SSH_TEST_PYTHON").unwrap())
                        .arg(
                            Path::new(env!("CARGO_MANIFEST_DIR"))
                                .join("tests/fixtures/direct_ssh.py"),
                        )
                        .arg(&home)
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()
                        .unwrap();
                let mut line = String::new();
                std::io::BufReader::new(server.stdout.take().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let ready: Value = serde_json::from_str(&line).unwrap();
                let mut profile = profile();
                profile.host = "127.0.0.1".into();
                profile.port = ready["port"].as_u64().unwrap() as u16;
                profile.identity_file = home.join("visitor").to_string_lossy().into_owned();
                Self {
                    home,
                    helper,
                    profile,
                    ready,
                    server,
                    sessions: Sessions::default(),
                }
            }
            fn args(&self, mode: Transport, hosts: &str, password: bool) -> Vec<String> {
                let mut args = vec![
                    "-o".into(),
                    format!("UserKnownHostsFile={}", self.home.join(hosts).display()),
                    "-o".into(),
                    "GlobalKnownHostsFile=/dev/null".into(),
                    "-o".into(),
                    "IdentityAgent=none".into(),
                ];
                if password {
                    args.extend(["-o".into(), "PreferredAuthentications=password".into()]);
                }
                args.extend(direct_arguments(
                    &self.profile,
                    mode,
                    crate::ssh_files::password::saved(&self.profile),
                ));
                args
            }
            async fn start(&self, hosts: &str, password: bool) -> Result<Value> {
                self.sftp(hosts, password, None).await
            }
            async fn sftp(
                &self,
                hosts: &str,
                password: bool,
                login: Option<Login>,
            ) -> Result<Value> {
                let mut command = Command::new(ssh_binary().unwrap());
                command.args(self.args(Transport::Sftp, hosts, password));
                self.sessions
                    .request(
                        "origin",
                        &self.profile,
                        None,
                        Operation::Connect,
                        Some(SftpLaunch {
                            command,
                            chat: None,
                            helper: self.helper.clone(),
                            login,
                        }),
                    )
                    .await
            }
            async fn request(&self, origin: &str, id: &str, op: Operation) -> Result<Value> {
                self.sessions
                    .request(origin, &self.profile, Some(id), op, None)
                    .await
            }
        }

        #[tokio::test]
        #[ignore = "requires test-only Python/Paramiko and debug keepwork-mcp"]
        async fn saved_password_openssh_logins_and_manual_retry() {
            use crate::ssh_files::{Manager, TerminalLogin};
            use crate::terminal::{SshCommand, TerminalManager};
            let mut f = Fixture::new();
            f.profile.identity_file = f.home.join("wrong").to_string_lossy().into_owned();
            f.profile.revision.clear();
            let manager = Manager::open(f.home.join("settings"));
            let secret = f.ready["password"].as_str().unwrap();
            let pty = TerminalManager::default();
            for wrong in [false, true] {
                let result = manager
                    .execute(json!({"action":"save-with-password","owner":"alice",
                    "profile":f.profile,"password":if wrong {"synthetic-invalid"} else {secret}}))
                    .await
                    .unwrap();
                f.profile = serde_json::from_value(result["profile"].clone()).unwrap();
                let login = || Login::for_profile(&manager.home, &f.profile).unwrap();
                let sftp = f.sftp("known_hosts", false, Some(login())).await.unwrap();
                let sid = sftp["sessionId"].as_str().unwrap();
                if wrong {
                    assert_eq!(sftp["confirm"], false);
                    let manual = Operation::Answer {
                        prompt_id: sftp["promptId"].as_str().unwrap().into(),
                        answer: secret.into(),
                    };
                    assert_eq!(
                        f.request("origin", sid, manual).await.unwrap()["home"],
                        f.ready["home"]
                    );
                } else {
                    assert_eq!(sftp["home"], f.ready["home"]);
                    assert!(f.sftp("changed_hosts", false, Some(login())).await.is_err());
                }
                f.request("origin", sid, Operation::Close).await.unwrap();
                let command = SshCommand {
                    executable: "/usr/bin/ssh".into(),
                    args: f.args(Transport::Terminal, "unknown_hosts", false),
                    login: Some(TerminalLogin::start(&f.helper, login()).await.unwrap()),
                };
                let tid = pty
                    .create_ssh(&f.home, "origin", &f.profile.id, (None, None), command)
                    .unwrap();
                let tid = tid["id"].as_str().unwrap();
                let mut answered = false;
                timeout(Duration::from_secs(10), async {
                    loop {
                        let result = pty.output(tid, "origin", 0).unwrap();
                        assert!(!result.to_string().contains(secret));
                        assert_eq!(result["closed"], false);
                        if let Some(prompt) = result.get("sshPrompt") {
                            assert!(!answered);
                            assert_eq!(prompt["confirm"], !wrong);
                            let id = prompt["promptId"].as_str().unwrap();
                            let answer = |origin, profile, question, value: &str| {
                                pty.answer_ssh(tid, origin, profile, question, value.into())
                            };
                            assert!(answer("other", &f.profile.id, id, "yes").is_err());
                            assert!(answer("origin", "other", id, "yes").is_err());
                            assert!(answer("origin", &f.profile.id, "wrong", "yes").is_err());
                            answer(
                                "origin",
                                &f.profile.id,
                                id,
                                if wrong { secret } else { "yes" },
                            )
                            .unwrap();
                            assert!(answer("origin", &f.profile.id, id, "yes").is_err());
                            answered = true;
                        }
                        if result["output"]
                            .as_str()
                            .unwrap()
                            .contains("SSH fixture ready")
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(30)).await;
                    }
                })
                .await
                .unwrap();
                assert!(answered);
                pty.close_ssh(&f.profile.id);
            }
            manager
                .execute(json!({"action":"remove","owner":"alice","profileId":f.profile.id}))
                .await
                .unwrap();
        }

        #[tokio::test]
        #[ignore = "requires test-only Python/Paramiko and debug keepwork-mcp"]
        async fn direct_openssh_pty_and_sftp() {
            let f = Fixture::new();
            let pty = crate::terminal::TerminalManager::default();
            let terminal = pty
                .create_ssh(
                    &f.home,
                    "origin",
                    &f.profile.id,
                    (None, None),
                    crate::terminal::SshCommand {
                        executable: "/usr/bin/ssh".into(),
                        args: f.args(Transport::Terminal, "known_hosts", false),
                        login: None,
                    },
                )
                .unwrap();
            let tid = terminal["id"].as_str().unwrap();
            assert!(pty.write(tid, "other", "no").is_err());
            for marker in ["SSH fixture ready", "echo: hello"] {
                timeout(Duration::from_secs(7), async {
                    while !pty.output(tid, "origin", 0).unwrap()["output"]
                        .as_str()
                        .unwrap()
                        .contains(marker)
                    {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                    }
                })
                .await
                .unwrap();
                if marker.starts_with("SSH") {
                    pty.write(tid, "origin", "hello\r").unwrap();
                }
            }
            pty.close_ssh(&f.profile.id);
            assert!(pty.output(tid, "origin", 0).is_err());
            assert!(f.start("changed_hosts", false).await.is_err());
            let known = f.start("known_hosts", false).await.unwrap();
            assert_eq!(known["home"], f.ready["home"]);
            f.request(
                "origin",
                known["sessionId"].as_str().unwrap(),
                Operation::Close,
            )
            .await
            .unwrap();
            let trust = f.start("unknown_hosts", true).await.unwrap();
            assert_eq!(trust["confirm"], true);
            let id = trust["sessionId"].as_str().unwrap();
            let answer = |value: &Value, s: &str| Operation::Answer {
                prompt_id: value["promptId"].as_str().unwrap().to_string(),
                answer: s.into(),
            };
            let login = f
                .request("origin", id, answer(&trust, "yes"))
                .await
                .unwrap();
            assert_eq!(login["confirm"], false);
            let logged = f
                .request(
                    "origin",
                    id,
                    answer(&login, f.ready["password"].as_str().unwrap()),
                )
                .await
                .unwrap();
            assert_eq!(logged["home"], f.ready["home"]);
            let list = || Operation::List {
                path: "/home/reader".into(),
            };
            assert!(f.request("other", id, list()).await.is_err());
            let entries = f.request("origin", id, list()).await.unwrap();
            assert_eq!(entries["items"][0]["name"], "docs");
            let read = f
                .request(
                    "origin",
                    id,
                    Operation::Read {
                        path: f.ready["file"].as_str().unwrap().into(),
                    },
                )
                .await
                .unwrap();
            assert_eq!(
                STANDARD.decode(read["data"].as_str().unwrap()).unwrap(),
                f.ready["content"].as_str().unwrap().as_bytes()
            );
            assert_eq!(logged["readWindowVersion"], 1);
            let preview = || Operation::ReadWindow {
                path: f.ready["file"].as_str().unwrap().into(),
                tail: false,
            };
            assert!(f.request("other", id, preview()).await.is_err());
            let part = f.request("origin", id, preview()).await.unwrap();
            assert_eq!(part["data"], read["data"]);
            assert_eq!(part["truncated"], false);
            let upload = |offset, data: &str| Operation::Upload {
                path: "/home/reader/new.txt".into(),
                offset,
                total: 4,
                data: STANDARD.encode(data),
            };
            assert!(f.request("origin", id, upload(2, "XX")).await.is_err());
            for attempt in 0..2 {
                f.request("origin", id, upload(0, "fi")).await.unwrap();
                let result = f.request("origin", id, upload(2, "le")).await;
                if attempt == 0 {
                    result.unwrap();
                } else {
                    assert!(result.is_err());
                }
            }
            assert_eq!(
                std::fs::read(f.home.join("files/new.txt")).unwrap(),
                b"file"
            );
            f.sessions.invalidate(&f.profile.id);
            assert!(f.request("origin", id, list()).await.is_err());
        }
    }
}
