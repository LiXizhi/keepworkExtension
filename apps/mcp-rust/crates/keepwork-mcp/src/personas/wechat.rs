//! A native window grant is local to one owner/persona and one daemon lifetime.
use super::{util::now_ms, wechat_native, PersonaError};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use tokio::sync::oneshot;

const LEGACY: &str =
    "本机已有网页版微信绑定，请使用原 Keepwork 助手管理或解除后再连接 Windows 微信";
const OTHER: &str = "本机微信已绑定其他分身";
const UNKNOWN_SEND: &str = "无法确认微信发送结果，请先查看会话，避免重复发送";
const CHANGED: &str = "微信授权已更改，请重新检查连接";

type Native = Box<dyn Fn(Value) -> BoxFuture<'static, Result<Value, PersonaError>> + Send + Sync>;

#[derive(Clone, Deserialize, Serialize)]
struct Window {
    hwnd: String,
    pid: u32,
    started: String,
    #[serde(rename = "sendMode", default)]
    send_mode: Option<String>,
    #[serde(rename = "chatReadVersion", skip_serializing_if = "Option::is_none")]
    chat_read_version: Option<u8>,
}

impl Window {
    fn from_selection(value: Value, offered: bool, offer_read: bool) -> Result<Self, PersonaError> {
        let invalid = || PersonaError::bad("微信窗口已变化，请重新选择");
        let mut window: Self = serde_json::from_value(value).map_err(|_| invalid())?;
        let positive = |value: &str| {
            value.len() <= 20
                && value.bytes().all(|b| b.is_ascii_digit())
                && value.parse::<u64>().is_ok_and(|n| n > 0)
        };
        if window.pid == 0 || !positive(&window.hwnd) || !positive(&window.started) {
            return Err(invalid());
        }
        if !offered || window.send_mode.as_deref() != Some("session") {
            window.confirm();
        }
        window.chat_read_version = window.chat_read_version.filter(|v| offer_read && *v == 1);
        Ok(window)
    }

    fn confirm(&mut self) {
        self.send_mode = Some("confirm".into());
    }
}

#[derive(Clone, Deserialize)]
struct Snapshot {
    status: String,
    notice: Option<String>,
    rows: Option<Vec<Row>>,
    #[serde(default)]
    expired: bool,
}

#[derive(Clone, Deserialize, Serialize)]
struct Row {
    name: String,
    preview: String,
    time: String,
    pinned: bool,
}

struct Binding {
    owner: String,
    id: String,
    window: Window,
    snapshot: Snapshot,
    checked: i64,
    recent_recipient: Option<String>,
}

impl Binding {
    fn belongs_to(&self, owner: &str, id: &str) -> bool {
        self.owner == owner && self.id == id
    }
}

struct Pending {
    owner: String,
    id: String,
    cancel: Option<oneshot::Sender<()>>,
    cancel_on_revoke: bool,
}

#[derive(Default)]
struct State {
    binding: Option<Binding>,
    pending: Option<Pending>,
}

impl State {
    fn cancel(&mut self, owner: &str, id: &str, revoke_only: bool) {
        if let Some(op) = self
            .pending
            .as_mut()
            .filter(|op| op.owner == owner && op.id == id && (!revoke_only || op.cancel_on_revoke))
        {
            if let Some(sender) = op.cancel.take() {
                let _ = sender.send(());
            }
        }
    }

    fn check_idle(&self) -> Result<(), PersonaError> {
        if self.pending.is_some() {
            return Err(PersonaError::bad("微信正在处理其他请求，请稍后重试"));
        }
        Ok(())
    }
}

// Keep the exclusive reservation until the native future has finished or been
// dropped. Removing an owner may cancel it, but cannot start an overlapping send.
struct Operation<'a> {
    service: &'a PersonaWechat,
    canceled: oneshot::Receiver<()>,
}

impl Operation<'_> {
    async fn call(&mut self, packet: Value, canceled_error: &str) -> Result<Value, PersonaError> {
        tokio::select! {
            biased;
            _ = &mut self.canceled => Err(PersonaError::bad(canceled_error)),
            result = (self.service.native)(packet) => result,
        }
    }
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        self.service.lock().pending = None;
    }
}

pub(crate) struct PersonaWechat {
    legacy: PathBuf,
    state: Mutex<State>,
    available: fn() -> bool,
    native: Native,
}

impl PersonaWechat {
    pub(crate) fn new(dir: &Path) -> Self {
        Self {
            legacy: dir.join("wechat-binding.json"),
            state: Mutex::default(),
            available: wechat_native::available,
            native: Box::new(|packet| Box::pin(wechat_native::request(packet))),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Node owns this file. Treat an unreadable path or a dangling symlink as an
    // existing binding too. Never open the file or expose another owner's data.
    fn legacy_binding(&self, state: &mut State) -> bool {
        if matches!(std::fs::symlink_metadata(&self.legacy), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            return false;
        }
        state.binding = None;
        if let Some(sender) = state.pending.as_mut().and_then(|p| p.cancel.take()) {
            let _ = sender.send(());
        }
        true
    }

    fn ensure_native(&self, state: &mut State) -> Result<(), PersonaError> {
        if !(self.available)() {
            return Err(PersonaError::unsupported(
                "当前本机服务未提供 Windows 微信窗口连接",
            ));
        }
        if self.legacy_binding(state) {
            return Err(PersonaError::bad(LEGACY));
        }
        Ok(())
    }

    fn begin<'a>(
        &'a self,
        state: &mut State,
        owner: &str,
        id: &str,
        cancel_on_revoke: bool,
    ) -> Operation<'a> {
        let (sender, canceled) = oneshot::channel();
        state.pending = Some(Pending {
            owner: owner.into(),
            id: id.into(),
            cancel: Some(sender),
            cancel_on_revoke,
        });
        Operation {
            service: self,
            canceled,
        }
    }

    pub(crate) fn view(&self, owner: &str, id: &str) -> Value {
        self.view_locked(&mut self.lock(), owner, id)
    }

    pub(super) fn recent_recipient(&self, owner: &str, id: &str) -> Option<String> {
        let mut state = self.lock();
        self.connected_window(&mut state, owner, id)
            .ok()?
            .recent_recipient
            .clone()
    }

    fn remember_recipient(&self, owner: &str, id: &str, name: &str) {
        let mut state = self.lock();
        if let Some(binding) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) {
            binding.recent_recipient = Some(name.into());
        }
    }

    fn view_locked(&self, state: &mut State, owner: &str, id: &str) -> Value {
        let mut view = json!({"enabled": false, "status": "未绑定",
            "machine": gethostname::gethostname().to_string_lossy()});
        if !(self.available)() {
            return view;
        }
        if self.legacy_binding(state) {
            view["status"] = json!(LEGACY);
            return view;
        }
        if state
            .binding
            .as_ref()
            .is_some_and(|b| !b.belongs_to(owner, id))
        {
            view["status"] = json!(OTHER);
            return view;
        }
        view["windowsConnectVersion"] = json!(1);
        view["windowsSendGrantVersion"] = json!(1);
        view["windowsChatReadVersion"] = json!(1);
        if let Some(binding) = &state.binding {
            let snapshot = &binding.snapshot;
            view["connectionMode"] = json!("windows");
            view["status"] = json!(snapshot.status);
            if let Some(notice) = &snapshot.notice {
                view["windowsNotice"] = json!(notice);
            }
            if !snapshot.expired {
                if binding.window.chat_read_version == Some(1) {
                    view["windowsChatReadGranted"] = json!(true);
                }
                view["windowsSendMode"] = json!(binding.window.send_mode);
                if snapshot.status == "已连接" {
                    view["windowsSendVersion"] = json!(1);
                    if let Some(rows) = &snapshot.rows {
                        view["rows"] = json!(rows);
                        view["last"] = json!(binding.checked);
                    }
                }
            }
        }
        view
    }

    pub(crate) fn remove(&self, owner: &str, id: &str) {
        let mut state = self.lock();
        state.cancel(owner, id, false);
        if state
            .binding
            .as_ref()
            .is_some_and(|b| b.belongs_to(owner, id))
        {
            state.binding = None;
        }
    }

    pub(crate) async fn request(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
        still_exists: impl FnOnce() -> bool + Send,
    ) -> Result<Value, PersonaError> {
        self.ensure_native(&mut self.lock())?;
        let select = match input["action"].as_str() {
            Some("connect-windows") => true,
            Some("check-windows") => false,
            Some("unbind" | "revoke-windows-send") => {
                let mut state = self.lock();
                let revoke = input["action"] == "revoke-windows-send";
                if let Some(binding) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) {
                    if revoke {
                        binding.window.confirm();
                    } else {
                        state.binding = None;
                    }
                } else if revoke
                    || !state
                        .pending
                        .as_ref()
                        .is_some_and(|p| p.owner == owner && p.id == id)
                {
                    return Err(PersonaError::bad("当前分身未绑定本机微信窗口"));
                }
                state.cancel(owner, id, revoke);
                return Ok(self.view_locked(&mut state, owner, id));
            }
            Some("login-status" | "stop") => {
                let mut state = self.lock();
                if state
                    .binding
                    .as_ref()
                    .is_some_and(|b| b.belongs_to(owner, id))
                {
                    return Ok(self.view_locked(&mut state, owner, id));
                }
                return Err(PersonaError::unsupported(
                    "当前本机服务仅支持手动连接 Windows 微信窗口",
                ));
            }
            _ => {
                return Err(PersonaError::unsupported(
                    "当前本机服务仅支持手动连接 Windows 微信窗口",
                ))
            }
        };
        let (mut op, current_window) = {
            let mut state = self.lock();
            state.check_idle()?;
            let window = match &state.binding {
                Some(b) if !b.belongs_to(owner, id) => return Err(PersonaError::bad(OTHER)),
                Some(b) if !select && b.snapshot.expired => {
                    return Ok(self.view_locked(&mut state, owner, id))
                }
                Some(b) => Some(b.window.clone()),
                None if !select => return Err(PersonaError::bad("请先选择本机微信窗口")),
                None => None,
            };
            (self.begin(&mut state, owner, id, true), window)
        };
        // Register first so remove() sees this operation if deletion follows
        // the existence check. Never acquire the persona store lock under ours.
        if !still_exists() {
            return Err(PersonaError::bad("分身已删除，请重新选择"));
        }
        let mut window = if select {
            let offered = input["sendGrantVersion"].as_u64() == Some(1);
            let offer_read = input["chatReadVersion"].as_u64() == Some(1);
            let result = op
                .call(
                    json!({"action":"select","persona":id,"offerSessionSend":offered,"offerChatRead":offer_read}),
                    CHANGED,
                )
                .await?;
            Window::from_selection(result, offered, offer_read)?
        } else {
            current_window.expect("checked above")
        };
        let read = op
            .call(json!({"action":"read","window":window}), CHANGED)
            .await;
        let snapshot: Snapshot = read
            .ok()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_else(|| Snapshot {
                status: "暂时无法读取所选 Windows 微信窗口，请打开微信主窗口后重新检查".into(),
                expired: false,
                rows: None,
                notice: None,
            });
        if snapshot.expired {
            window.confirm();
            window.chat_read_version = None;
        }
        let mut state = self.lock();
        if state
            .pending
            .as_ref()
            .and_then(|p| p.cancel.as_ref())
            .is_none()
        {
            return Err(PersonaError::bad(CHANGED));
        }
        self.ensure_native(&mut state)?;
        state.binding = Some(Binding {
            owner: owner.into(),
            id: id.into(),
            window,
            snapshot,
            checked: now_ms(),
            recent_recipient: None,
        });
        Ok(self.view_locked(&mut state, owner, id))
    }

    fn connected_window<'a>(
        &self,
        state: &'a mut State,
        owner: &str,
        id: &str,
    ) -> Result<&'a Binding, PersonaError> {
        self.ensure_native(state)?;
        state.check_idle()?;
        let binding = state
            .binding
            .as_ref()
            .ok_or_else(|| PersonaError::bad("请在该分身的微信面板连接账号"))?;
        if !binding.belongs_to(owner, id) {
            return Err(PersonaError::bad(OTHER));
        }
        if binding.snapshot.status != "已连接" || binding.snapshot.expired {
            return Err(PersonaError::bad("请先在微信面板确认已连接所选窗口"));
        }
        Ok(binding)
    }

    pub(super) async fn read_chat(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
    ) -> Result<String, PersonaError> {
        if recipient.trim().is_empty() || recipient.encode_utf16().count() > 100 {
            return Err(PersonaError::bad("请提供要读取的微信联系人名称"));
        }
        let (mut op, window) = {
            let mut state = self.lock();
            let binding = self.connected_window(&mut state, owner, id)?;
            if binding.window.chat_read_version != Some(1) {
                return Err(PersonaError::bad(
                    "请重新选择微信窗口并勾选「允许读取指定会话的可见消息」",
                ));
            }
            let window = binding.window.clone();
            (self.begin(&mut state, owner, id, false), window)
        };
        let result = op
            .call(
                json!({"action":"read-chat","window":window,"recipient":recipient}),
                CHANGED,
            )
            .await?;
        let invalid = || PersonaError::bad("未能核对指定微信会话的消息，请重新检查授权窗口");
        let name = result["recipient"].as_str().ok_or_else(invalid)?;
        let matches =
            name == recipient || (recipient.chars().count() >= 2 && name.ends_with(recipient));
        if !matches || result["verified"] != true {
            return Err(invalid());
        }
        let messages = result["messages"].as_array().ok_or_else(invalid)?;
        if messages.is_empty() {
            self.remember_recipient(owner, id, name);
            return Ok(format!("微信「{name}」中未读到可见消息。"));
        }
        let mut lines = vec![format!("微信「{name}」当前可见消息（按界面顺序）：")];
        for message in messages {
            let text = message["text"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(invalid)?;
            let sender = message["sender"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("发送方未标明");
            lines.push(format!("{sender}：{text}"));
        }
        if result["truncated"] == true {
            lines.push("（仅显示部分可见消息）".into());
        }
        self.remember_recipient(owner, id, name);
        Ok(lines.join("\n"))
    }

    pub(crate) async fn send(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
        text: &str,
        send_grant_version: bool,
    ) -> Result<String, PersonaError> {
        if recipient.trim().is_empty()
            || text.trim().is_empty()
            || recipient.encode_utf16().count() > 100
            || text.encode_utf16().count() > 12000
        {
            return Err(PersonaError::bad("请提供完整的微信会话名称和有效消息正文"));
        }
        let (mut op, mut window, recipient) = {
            let mut state = self.lock();
            let binding = self.connected_window(&mut state, owner, id)?;
            let mut names = binding
                .snapshot
                .rows
                .iter()
                .flatten()
                .map(|r| r.name.as_str())
                .filter(|name| name.eq_ignore_ascii_case(recipient));
            let matched = names.next();
            let recipient = if names.next().is_none() {
                matched.unwrap_or(recipient)
            } else {
                recipient
            }
            .to_owned();
            let window = binding.window.clone();
            let direct = send_grant_version && window.send_mode.as_deref() == Some("session");
            (self.begin(&mut state, owner, id, direct), window, recipient)
        };
        if !send_grant_version {
            window.confirm();
        }
        let receipt = op
            .call(
                json!({"action":"send","window":window,"recipient":recipient,"text":text}),
                UNKNOWN_SEND,
            )
            .await?;
        let resolved = receipt["recipient"].as_str().unwrap_or_default();
        let matches = resolved == recipient
            || (receipt["requestedRecipient"].as_str() == Some(recipient.as_str())
                && recipient.chars().count() >= 2
                && resolved.contains(&recipient));
        if receipt["verified"] != true || !matches || receipt["text"].as_str() != Some(text) {
            return Err(PersonaError::bad(UNKNOWN_SEND));
        }
        self.remember_recipient(owner, id, resolved);
        Ok(format!("微信「{resolved}」中已核实本次发出的消息：{text}"))
    }
}

#[cfg(test)]
#[path = "wechat_tests.rs"]
mod tests;
