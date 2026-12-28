//! Official @wecom/cli, with a separate CLI profile per origin and owner.
//! No shell commands or caller-supplied CLI flags, paths or recipient IDs.
use super::{store::PersonaStore, util::file_key, *};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{process::Stdio, time::Instant};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::Mutex as AsyncMutex,
    time::timeout,
};
use uuid::Uuid;
#[path = "wecom_install.rs"]
mod install;

const GROUPS: &[&str] = &["chat", "groups", "list"];
const USERS: &[&str] = &["contact", "users", "search"];
const HISTORY: &[&str] = &["chat", "messages", "list"];
const SEND: &[&str] = &["message", "send"];

fn executable() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "wecom-cli.exe"
    } else {
        "wecom-cli"
    };
    let mut paths = vec![];
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        paths.push(
            PathBuf::from(local).join(
                "Keepwork/tools/wecom-cli/node_modules/@wecom/cli-win32-x64/bin/wecom-cli.exe",
            ),
        );
    }
    for dir in
        std::env::split_paths(&crate::messaging::shell_child_path()).filter(|p| p.is_absolute())
    {
        paths.push(dir.join(name));
        #[cfg(windows)]
        paths.push(dir.join("node_modules/@wecom/cli-win32-x64/bin/wecom-cli.exe"));
    }
    paths.into_iter().find(|p| p.is_file())
}
fn token() -> String {
    Uuid::new_v4().to_string()
}
fn string<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("").trim()
}
fn invalid() -> PersonaError {
    PersonaError::bad("请刷新企业微信 CLI 连接后重试")
}
fn unsupported() -> PersonaError {
    PersonaError::unsupported("当前企业微信 CLI 不支持此操作，请更新 @wecom/cli")
}
fn unavailable() -> PersonaError {
    PersonaError::custom(
        502,
        json!({"error":"企业微信 CLI 未返回有效结果，请检查网络和授权"}),
    )
}
fn cli_error(code: i64) -> String {
    match code {
        853006 => {
            "企业微信未向当前企业开放此接口（853006）。重新安装或扫码不会改变接口权限。".into()
        }
        853004 | 893201 => "企业微信授权已失效，请断开后重新扫码".into(),
        _ => format!("企业微信 CLI 请求失败（{code}）"),
    }
}

#[derive(Default)]
pub(super) struct Sessions(Mutex<HashMap<String, Arc<AsyncMutex<Session>>>>);

struct Login {
    child: Child,
    path: PathBuf,
    start: Instant,
}
impl Drop for Login {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        let _ = std::fs::remove_file(&self.path);
    }
}
struct Session {
    id: String,
    dir: PathBuf,
    authorized: bool,
    login: Option<Login>,
    targets: HashMap<String, Target>,
    pages: HashMap<String, Value>,
    attempts: HashSet<String>,
}
struct Target {
    remote: String,
    group: bool,
}

impl Sessions {
    pub(super) fn remove(&self, owner: &str, id: &str) {
        self.0.lock().unwrap().remove(&file_key(owner, id));
    }
    pub(super) fn decorate(&self, owner: &str, id: &str, view: &mut Value) {
        if id != "default-persona" {
            return;
        }
        view["wecomCliVersion"] = json!(1);
        if let Some(slot) = self.0.lock().unwrap().get(&file_key(owner, id)) {
            if let Ok(s) = slot.try_lock() {
                if s.authorized {
                    view["wecomStatus"] = json!("connected");
                }
            }
        }
    }
    pub(super) async fn action(
        &self,
        store: &Arc<PersonaStore>,
        owner: &str,
        id: &str,
        input: &Value,
    ) -> Result<Value, PersonaError> {
        if id != "default-persona" || (!input.is_null() && input["version"] != 1) {
            return Err(unsupported());
        }
        let program = install::find(&store.dir).or_else(executable);
        if input["action"] == "install" {
            if input["installVersion"] != 1 || !install::supported() {
                return Err(unsupported());
            }
            if program.is_none() {
                Box::pin(install::ensure(&store.dir)).await?;
            }
            return Ok(json!({"version":1,"status":"installed"}));
        }
        let Some(program) = program else {
            return if input.is_null() {
                let mut status = json!({"version":1,"status":"missing"});
                if install::supported() {
                    status["installVersion"] = json!(1);
                }
                Ok(status)
            } else {
                Err(unsupported())
            };
        };
        let key = file_key(owner, id);
        let slot = self
            .0
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_insert_with(|| {
                Arc::new(AsyncMutex::new(Session::new(
                    store.dir.join("wecom-cli").join(key),
                )))
            })
            .clone();
        let mut s = slot
            .try_lock()
            .map_err(|_| PersonaError::bad("企业微信 CLI 正忙，请稍后重试"))?;
        if !input.is_null() && input["session"] != s.id {
            return Err(invalid());
        }
        let previous = s.authorized;
        let result = Box::pin(s.run(&program, input)).await;
        if previous != s.authorized {
            drop(s);
            store.notify(owner);
        }
        result
    }
}
impl Session {
    fn new(dir: PathBuf) -> Self {
        Self {
            id: token(),
            dir,
            authorized: false,
            login: None,
            targets: Default::default(),
            pages: Default::default(),
            attempts: Default::default(),
        }
    }
    fn command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(path);
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("WECOM_CLI_")
            {
                cmd.env_remove(key);
            }
        }
        // The CLI forbids writing the login PNG inside its credential directory.
        cmd.env("WECOM_CLI_CONFIG_DIR", self.dir.join("profile"))
            .env("PATH", crate::messaging::shell_child_path())
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        cmd
    }
    fn state(&self, status: &str) -> Value {
        json!({"version":1,"session":self.id,"status":status})
    }
    async fn status(&mut self, path: &Path) -> Result<Value, PersonaError> {
        let mut ended = false;
        if let Some(login) = &mut self.login {
            if login.child.try_wait().map_err(|_| unavailable())?.is_none()
                && login.start.elapsed() < Duration::from_secs(180)
            {
                let mut view = self.state("scanning");
                if let Some(qr) = self
                    .login
                    .as_ref()
                    .and_then(|l| std::fs::read(&l.path).ok())
                    .filter(|b| {
                        b.len() < 256000
                            && b.starts_with(b"\x89PNG\r\n\x1a\n")
                            && b.ends_with(b"IEND\xaeB\x60\x82")
                    })
                {
                    view["qr"] = json!(STANDARD.encode(qr));
                }
                return Ok(view);
            }
            self.login = None;
            ended = true;
        }
        let mut cmd = self.command(path);
        cmd.args(["auth", "show", "--status"]);
        let (_, out) = capture(cmd).await?;
        let ok = match std::str::from_utf8(&out).unwrap_or("").trim() {
            "authorized" => true,
            "unauthorized" => false,
            _ => return Err(unsupported()),
        };
        if self.authorized != ok {
            *self = Self::new(self.dir.clone());
            self.authorized = ok;
        }
        Ok(self.state(if ok {
            "connected"
        } else if ended {
            "expired"
        } else {
            "offline"
        }))
    }
    async fn run(&mut self, path: &Path, input: &Value) -> Result<Value, PersonaError> {
        std::fs::create_dir_all(self.dir.join("profile")).map_err(|_| unavailable())?;
        if input.is_null() {
            return self.status(path).await;
        }
        let action = string(input, "action");
        match action {
            "login" if !self.authorized && self.login.is_none() => {
                let qr = self.dir.join(format!("login-{}.png", token()));
                let child = self
                    .command(path)
                    .args([
                        "auth",
                        "init",
                        "--noninteractive",
                        "--no-browser",
                        "--output-qrcode",
                    ])
                    .arg(&qr)
                    .spawn()
                    .map_err(|_| unavailable())?;
                self.login = Some(Login {
                    child,
                    path: qr,
                    start: Instant::now(),
                });
                return Ok(self.state("scanning"));
            }
            "disconnect" => {
                if let Some(mut pending) = self.login.take() {
                    let _ = pending.child.kill().await;
                }
                let file = self.dir.join("profile/credentials.enc");
                if let Err(e) = std::fs::remove_file(file) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(unavailable());
                    }
                }
                *self = Self::new(self.dir.clone());
                return Ok(self.state("offline"));
            }
            _ if !self.authorized => return Err(invalid()),
            _ => {}
        }
        let local = string(input, "conversation");
        let (method, payload) = match action {
            "groups" => (GROUPS, self.range("groups", input)?),
            "search" => {
                let word = string(input, "query");
                if word.is_empty() || word.len() > 160 {
                    return Err(PersonaError::bad("请输入成员姓名"));
                }
                (USERS, json!({"keywords":[word],"search_mode":"list"}))
            }
            "history" => {
                let mut args = self.range(local, input)?;
                let target = self.targets.get(local).ok_or_else(invalid)?;
                args["chat_id"] = json!(target.remote);
                (HISTORY, args)
            }
            "send" => {
                let target = self.targets.get(local).ok_or_else(invalid)?;
                let body = string(input, "text");
                let rid = string(input, "requestId");
                if body.is_empty()
                    || body.chars().count() > 2048
                    || rid.is_empty()
                    || rid.len() > 128
                {
                    return Err(PersonaError::bad("企业微信文字消息限 1 至 2048 字"));
                }
                if self.attempts.len() >= 8192 {
                    return Err(invalid());
                }
                if !self.attempts.insert(rid.into()) {
                    return Ok(json!({"state":"unknown"}));
                }
                (
                    SEND,
                    json!({"chat_id":target.remote,"msg_type":"text","text":{"content":body}}),
                )
            }
            _ => return Err(unsupported()),
        };
        let mut cmd = self.command(path);
        cmd.args(method).arg("--json").arg(payload.to_string());
        let (success, output) = capture(cmd).await?;
        #[cfg(windows)]
        let output = if std::str::from_utf8(&output).is_err() {
            encoding_rs::GBK.decode(&output).0.into_owned().into_bytes()
        } else {
            output
        };
        let resp: Value = serde_json::from_slice(&output).map_err(|_| {
            if success {
                unavailable()
            } else {
                unsupported()
            }
        })?;
        self.parse(method, local, payload, success, &resp)
    }
    fn range(&self, key: &str, input: &Value) -> Result<Value, PersonaError> {
        if input["more"] == true {
            return self.pages.get(key).cloned().ok_or_else(invalid);
        }
        let end = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Shanghai);
        let begin = end - chrono::Duration::days(7) + chrono::Duration::minutes(1);
        let fmt = "%Y-%m-%d %H:%M:%S";
        Ok(
            json!({"begin_time":begin.format(fmt).to_string(),"end_time":end.format(fmt).to_string()}),
        )
    }

    fn parse(
        &mut self,
        method: &[&str],
        local: &str,
        mut payload: Value,
        success: bool,
        resp: &Value,
    ) -> Result<Value, PersonaError> {
        let code = resp["errcode"]
            .as_i64()
            .or_else(|| resp["error"]["code"].as_i64());
        if let Some(c) = code.filter(|&n| n != 0) {
            if method == SEND && resp["errcode"].as_i64().is_some() {
                return Ok(json!({"state":"failed","error":cli_error(c)}));
            }
            return Err(PersonaError::custom(502, json!({"error":cli_error(c)})));
        }
        if !success || !resp.is_object() || !resp["error"].is_null() {
            return Err(unavailable());
        }
        if method == SEND {
            let sent = code == Some(0) || resp == &json!({}) || resp["data"] == json!({});
            return Ok(json!({"state":if sent{"sent"}else{"unknown"}}));
        }
        let data = resp.get("data").filter(|v| v.is_object()).unwrap_or(resp);
        let key = if method == GROUPS { "groups" } else { local };
        let cursor = string(data, "next_cursor");
        let more = !cursor.is_empty()
            && cursor.len() <= 256
            && data["has_more"] != false
            && payload["cursor"] != cursor;
        if method != USERS {
            if more {
                payload["cursor"] = json!(cursor);
                self.pages.insert(key.into(), payload);
            } else {
                self.pages.remove(key);
            }
        }
        let field = if method == GROUPS {
            "chats"
        } else if method == USERS {
            "users"
        } else {
            "messages"
        };
        let rows = match data[field].as_array() {
            Some(rows) => rows.as_slice(),
            None if data[field].is_null()
                && (data[format!("{field}_count")] == 0
                    || data == &json!({})
                    || code == Some(0)) =>
            {
                &[]
            }
            _ => return Err(unavailable()),
        };
        if method == HISTORY {
            let peer = self.targets.get(local).filter(|c| !c.group);
            let messages:Vec<Value>=rows.iter().map(|m|{
                let sender=string(m,"userid");
                let direction=match (m["is_self"].as_bool(),peer) {
                    (Some(true),_)=>"out",(Some(false),_)=>"in",
                    (_,Some(t)) if !sender.is_empty()=>if sender==t.remote{"in"}else{"out"},
                    _=>"unknown",
                };
                json!({"senderName":string(m,"user_name"),"time":string(m,"send_time"),"text":body_text(m),"direction":direction})
            }).collect();
            return Ok(json!({"messages":messages,"more":more}));
        }
        let group = method == GROUPS;
        let mut chats = Vec::new();
        for row in rows {
            let remote = string(row, if group { "chat_id" } else { "userid" });
            if remote.is_empty() || remote.len() > 4096 {
                continue;
            }
            let name = string(row, if group { "chat_name" } else { "name" });
            let id = file_key(&self.id, &format!("{field}/{remote}"));
            if self.targets.len() >= 4096 && !self.targets.contains_key(&id) {
                return Err(invalid());
            }
            let info = if group {
                string(row, "last_msg_time").to_string()
            } else {
                row["departments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            self.targets.insert(
                id.clone(),
                Target {
                    remote: remote.to_owned(),
                    group,
                },
            );
            chats.push(
                json!({"id":id,"name":name,"group":group,"info":info,"count":row["msg_count"]}),
            );
        }
        Ok(json!({"conversations":chats,"more":more}))
    }
}
fn body_text(m: &Value) -> String {
    fn part(p: &Value) -> String {
        match string(p, "msg_type") {
            "text" => p["text"]["content"].as_str().unwrap_or("").to_owned(),
            "image" => "[图片]".into(),
            "video" => "[视频]".into(),
            "voice" => "[语音]".into(),
            "file" => format!("[文件] {}", string(&p["file"], "file_name")),
            _ => "[请在企业微信中查看]".into(),
        }
    }
    if m["msg_type"] == "mixed" {
        m["mixed"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(part)
            .collect()
    } else {
        part(m)
    }
}

async fn capture(mut cmd: Command) -> Result<(bool, Vec<u8>), PersonaError> {
    timeout(Duration::from_secs(15), async move {
        let mut child = cmd
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| unavailable())?;
        let mut data = vec![];
        let cap = 4_000_000;
        child
            .stdout
            .take()
            .ok_or_else(unavailable)?
            .take(cap + 1)
            .read_to_end(&mut data)
            .await
            .map_err(|_| unavailable())?;
        if data.len() as u64 > cap {
            return Err(unavailable());
        }
        let status = child.wait().await.map_err(|_| unavailable())?;
        Ok((status.success(), data))
    })
    .await
    .map_err(|_| unavailable())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wecom_cli_maps_groups_contacts_history_and_denials() {
        let mut s = Session::new(PathBuf::new());
        let payload = s.range("groups", &json!({})).unwrap();
        let page = s
            .parse(
                GROUPS,
                "",
                payload.clone(),
                true,
                &json!({"data":{
                    "chats":[{"chat_id":"remote","chat_name":"开发群","msg_count":3}],
                    "next_cursor":"page2","has_more":true
                }}),
            )
            .unwrap();
        assert_eq!(page["conversations"][0]["name"], "开发群");
        assert!(!page.to_string().contains("remote"));
        assert_eq!(
            s.range("groups", &json!({"more":true})).unwrap()["cursor"],
            "page2"
        );
        let people = s
            .parse(
                USERS,
                "",
                json!({}),
                true,
                &json!({"users":[{"userid":"person","name":"成员","departments":["部门"]}]}),
            )
            .unwrap();
        let chat = string(&people["conversations"][0], "id");
        assert_eq!(s.targets[chat].remote, "person");
        let rows=s.parse(HISTORY,chat,json!({}),true,&json!({"messages":[
            {"msg_type":"mixed","userid":"person","mixed":{"items":[{"msg_type":"text","text":{"content":"hi"}},{"msg_type":"image"}]}},
            {"msg_type":"text","userid":"self","text":{"content":"ok"}}
        ]})).unwrap();
        assert_eq!(rows["messages"][0]["text"], "hi[图片]");
        assert_eq!(rows["messages"][0]["direction"], "in");
        assert_eq!(rows["messages"][1]["direction"], "out");
        assert!(s
            .parse(
                GROUPS,
                "",
                payload,
                false,
                &json!({"errcode":853006,"errmsg":"hidden"})
            )
            .unwrap_err()
            .message
            .contains("853006"));
        assert_eq!(
            s.parse(SEND, chat, json!({}), true, &json!({"errcode":0}))
                .unwrap()["state"],
            "sent"
        );
        assert_eq!(
            s.parse(SEND, chat, json!({}), false, &json!({"errcode":853006}))
                .unwrap()["state"],
            "failed"
        );
        assert!(s
            .parse(
                SEND,
                chat,
                json!({}),
                false,
                &json!({"error":{"code":893999}})
            )
            .is_err());
    }
    #[tokio::test]
    async fn wecom_cli_legacy_and_stale_targets_fail_closed() {
        let dir = std::env::temp_dir().join(token());
        let store = PersonaStore::open(dir.clone());
        let id = "default-persona";
        let mut view = json!({"id":id});
        store.wecom.decorate("a", id, &mut view);
        assert!(view.get("wecomVersion").is_none());
        assert_eq!(view["wecomCliVersion"], 1);
        assert!(store
            .wecom
            .action(&store, "a", id, &json!({"action":"connect","botId":"x"}))
            .await
            .is_err());
        let mut s = Session::new(dir.clone());
        s.authorized = true;
        assert!(s
            .run(
                Path::new("no-program"),
                &json!({"action":"send","conversation":"external","text":"x","requestId":"t"})
            )
            .await
            .is_err());
        s.targets.insert(
            "known".into(),
            Target {
                remote: "person".into(),
                group: false,
            },
        );
        let send = json!({"action":"send","conversation":"known","text":"x","requestId":"t"});
        assert!(s.run(Path::new("no-program"), &send).await.is_err());
        assert_eq!(
            s.run(Path::new("no-program"), &send).await.unwrap()["state"],
            "unknown"
        );
        let _ = std::fs::remove_dir(dir.join("profile"));
        let _ = std::fs::remove_dir(dir);
    }

    #[tokio::test]
    #[ignore = "requires installed official CLI and access to the WeCom QR login service"]
    async fn wecom_cli_qr_smoke() {
        let dir = std::env::temp_dir().join(token());
        let mut s = Session::new(dir.clone());
        let path = executable().unwrap();
        assert_eq!(
            s.run(&path, &Value::Null).await.unwrap()["status"],
            "offline"
        );
        s.run(&path, &json!({"action":"login"})).await.unwrap();
        let mut ready = false;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let state = s.status(&path).await.unwrap();
            if state["status"] != "scanning" {
                break;
            }
            if string(&state, "qr").starts_with("iVBOR") {
                ready = true;
                break;
            }
        }
        s.run(&path, &json!({"action":"disconnect"})).await.unwrap();
        assert!(std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .all(|e| e.path().extension().is_none_or(|s| s != "png")));
        let _ = std::fs::remove_dir(dir.join("profile"));
        let _ = std::fs::remove_dir(dir);
        assert!(ready, "CLI did not provide a login QR");
    }
}
