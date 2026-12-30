//! OpenSSH owns authentication. SFTP and saved-password PTYs use SSH_ASKPASS which
//! invokes this same binary for each interactive question. Answers travel only
//! over a short-lived authenticated loopback socket and the helper's stdout.
use super::password::Login;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

const ENV: &str = "KEEPWORK_SFTP_ASKPASS";
const LIMIT: usize = 4096;

pub fn run_helper() -> Option<i32> {
    let setting = std::env::var_os(ENV)?;
    Some(if helper(&setting.to_string_lossy()).is_ok() {
        0
    } else {
        1
    })
}

fn helper(setting: &str) -> Result<(), ()> {
    let (port, key) = setting.split_once('/').ok_or(())?;
    let port = port.parse::<u16>().map_err(|_| ())?;
    if key.len() != 36 || std::env::args_os().len() != 2 {
        return Err(());
    }
    if std::env::var("SSH_ASKPASS_PROMPT").as_deref() == Ok("none") {
        return Ok(());
    }
    let prompt = std::env::args_os().nth(1).ok_or(())?;
    let text = prompt.to_string_lossy();
    if text.is_empty() || text.len() > LIMIT {
        return Err(());
    }
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).map_err(|_| ())?;
    socket
        .set_read_timeout(Some(Duration::from_secs(130)))
        .map_err(|_| ())?;
    socket.write_all(key.as_bytes()).map_err(|_| ())?;
    socket
        .write_all(&(text.len() as u32).to_be_bytes())
        .map_err(|_| ())?;
    socket.write_all(text.as_bytes()).map_err(|_| ())?;
    let mut response = Zeroizing::new(Vec::new());
    socket
        .take((LIMIT + 2) as u64)
        .read_to_end(&mut response)
        .map_err(|_| ())?;
    if response.len() > LIMIT + 1 || response.last() != Some(&b'\n') {
        return Err(());
    }
    std::io::stdout().write_all(&response).map_err(|_| ())
}

type Environment = Vec<(&'static str, OsString)>;

pub(super) struct Questions {
    socket: TcpListener,
    key: String,
}

impl Questions {
    pub async fn open(executable: &Path) -> std::io::Result<(Self, Environment)> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let key = uuid::Uuid::new_v4().to_string();
        let env = vec![
            ("SSH_ASKPASS", executable.as_os_str().to_owned()),
            ("SSH_ASKPASS_REQUIRE", "force".into()),
            ("DISPLAY", ":0".into()),
            ("LC_ALL", "C".into()),
            (ENV, format!("{}/{key}", socket.local_addr()?.port()).into()),
        ];
        Ok((Self { socket, key }, env))
    }

    pub async fn next(&self, login: &mut Option<Login>) -> std::io::Result<Prompt> {
        loop {
            let prompt = self.receive().await?;
            if let Some(secret) = Login::answer(login, &prompt.text).await {
                prompt.answer(&secret).await?;
            } else {
                return Ok(prompt);
            }
        }
    }

    async fn receive(&self) -> std::io::Result<Prompt> {
        let (mut socket, _) = self.socket.accept().await?;
        let mut key = [0; 36];
        socket.read_exact(&mut key).await?;
        if key != self.key.as_bytes() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let length = socket.read_u32().await? as usize;
        if !(1..=LIMIT).contains(&length) {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let mut text = vec![0; length];
        socket.read_exact(&mut text).await?;
        let text = String::from_utf8_lossy(&text).into_owned();
        let confirm = text.contains("Are you sure you want to continue connecting")
            && text.contains("SHA256:");
        Ok(Prompt {
            socket,
            text,
            confirm,
        })
    }
}

pub(super) struct Prompt {
    socket: tokio::net::TcpStream,
    pub text: String,
    pub confirm: bool,
}

impl Prompt {
    pub fn description(&self, id: &str) -> serde_json::Value {
        serde_json::json!({"prompt":self.text,"confirm":self.confirm,"promptId":id})
    }

    pub async fn answer(mut self, text: &str) -> std::io::Result<()> {
        if text.len() > LIMIT || text.contains(['\r', '\n', '\0']) || self.confirm && text != "yes"
        {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        self.socket.write_all(text.as_bytes()).await?;
        self.socket.write_all(b"\n").await?;
        self.socket.shutdown().await
    }
}

// A PTY's output is controlled by the remote account. It is never scanned
// for prompts. Only questions received from our own askpass helper can
// trigger credential lookup or the separate, one-use confirmation dialog.
#[cfg(any(not(any(target_vendor = "win7", feature = "win7-compat")), windows))]
mod terminal {
    use super::*;
    use serde_json::Value;
    use std::sync::{Arc, Mutex};
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    struct Pending {
        description: Value,
        reply: oneshot::Sender<Zeroizing<String>>,
    }

    pub(crate) struct TerminalLogin {
        pub env: Environment,
        pending: Arc<Mutex<Option<Pending>>>,
        worker: tokio::task::JoinHandle<()>,
    }

    impl Drop for TerminalLogin {
        fn drop(&mut self) {
            self.worker.abort();
        }
    }

    impl TerminalLogin {
        pub(in crate::ssh_files) async fn start(
            executable: &Path,
            login: Login,
        ) -> std::io::Result<Self> {
            let (questions, env) = Questions::open(executable).await?;
            let pending = Arc::new(Mutex::new(None));
            let slot = Arc::clone(&pending);
            let worker = tokio::spawn(async move {
                let mut login = Some(login);
                while let Ok(Ok(prompt)) =
                    timeout(Duration::from_secs(30), questions.next(&mut login)).await
                {
                    let (reply, receive) = oneshot::channel();
                    let description = prompt.description(&uuid::Uuid::new_v4().to_string());
                    *slot.lock().unwrap() = Some(Pending { description, reply });
                    let response = timeout(Duration::from_secs(120), receive).await;
                    slot.lock().unwrap().take();
                    let Ok(Ok(answer)) = response else { break };
                    if prompt.answer(&answer).await.is_err() {
                        break;
                    }
                }
            });
            Ok(Self {
                env,
                pending,
                worker,
            })
        }

        pub(crate) fn prompt(&self) -> Option<Value> {
            self.pending
                .lock()
                .ok()?
                .as_ref()
                .map(|p| p.description.clone())
        }

        pub(crate) fn answer(&self, id: &str, response: String) -> Result<(), String> {
            let mut pending = self.pending.lock().unwrap();
            let question = pending.as_ref().ok_or("stale-revision")?;
            if question.description["promptId"] != id
                || (question.description["confirm"] == true && response != "yes")
                || response.len() > LIMIT
                || response.contains(['\r', '\n', '\0'])
            {
                return Err("invalid-request".into());
            }
            pending
                .take()
                .unwrap()
                .reply
                .send(Zeroizing::new(response))
                .map_err(|_| "stale-revision".into())
        }
    }
}
#[cfg(any(not(any(target_vendor = "win7", feature = "win7-compat")), windows))]
pub(crate) use terminal::TerminalLogin;
