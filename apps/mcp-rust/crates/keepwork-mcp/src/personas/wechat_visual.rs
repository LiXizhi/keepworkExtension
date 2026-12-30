//! Signed, per-chat visual reads and optional foreground replies. Nothing is
//! written to disk. A read click cannot authorize the background worker.
use super::*;
use crate::personas::{auto_reply, AppState};
use std::sync::Arc;

#[derive(Deserialize, Serialize, Clone, PartialEq, Debug)]
struct Bubble {
    id: String,
    direction: String,
    text: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    messages: Vec<Bubble>,
    stamp: String,
    at_tail: bool,
    empty: bool,
    group: bool,
}
impl Frame {
    fn parse(raw: Value) -> Result<Self, PersonaError> {
        let invalid = || PersonaError::bad("未能核对可见微信文字，请在微信打开聊天页后重试");
        let f: Self = serde_json::from_value(raw).map_err(|_| invalid())?;
        if f.stamp.len() != 44
            || f.messages.len() > 20
            || f.messages.iter().any(|m| {
                m.id.len() != 44
                    || !matches!(m.direction.as_str(), "in" | "out" | "unknown")
                    || m.text.trim().is_empty()
                    || m.text.encode_utf16().count() > 2000
            })
        {
            return Err(invalid());
        }
        Ok(f)
    }
}

pub(super) struct Watch {
    recipient: String,
    anchor: String,
    epoch: i64,
    previous: Vec<Bubble>,
    candidate: Option<String>,
    enabled: bool,
    status: &'static str,
}
impl Watch {
    pub(super) fn clear_cached_messages(&mut self, name: Option<&str>) -> Result<(), PersonaError> {
        if name.is_some_and(|name| name != self.recipient) {
            return Ok(());
        }
        if self.enabled {
            return Err(PersonaError::bad("请先停止该会话的自动回复，再清理消息。"));
        }
        self.previous.clear();
        self.candidate = None;
        Ok(())
    }

    pub(super) fn matches(&self, s: &Snapshot) -> bool {
        s.status == PREVIEW_ONLY
            && !s.expired
            && anchor(s, &self.recipient) == Some(self.anchor.as_str())
    }
    pub(super) fn view(&self) -> Value {
        json!({"recipient":self.recipient,"enabled":self.enabled,"status":self.status})
    }
    // Require a stable tail twice and overlap with the last known screen.
    // A scroll, lost tracking, manual draft or unrecognized last item only
    // re-establishes the baseline. Never reply to history on first contact.
    fn question(&mut self, f: &Frame) -> bool {
        let rows = &f.messages;
        let overlap = (1..=self.previous.len().min(rows.len()))
            .rev()
            .find(|&n| self.previous[self.previous.len() - n..] == rows[..n])
            .unwrap_or(0);
        let incoming = rows.last().is_some_and(|m| {
            m.direction == "in"
                && !m.text.contains("【分身代答】")
                && !m.text.contains("【AI 代答】")
        });
        if f.group
            || !f.at_tail
            || !f.empty
            || !incoming
            || overlap == 0
            || overlap == rows.len()
            || rows[overlap..].iter().any(|m| m.direction != "in")
            || self.previous.iter().any(|m| Some(m) == rows.last())
        {
            self.previous = rows.clone();
            self.candidate = None;
            return false;
        }
        if self.candidate.as_deref() != Some(&f.stamp) {
            self.candidate = Some(f.stamp.clone());
            return false;
        }
        self.previous = rows.clone();
        self.candidate = None;
        self.status = "正在生成回复";
        true
    }
}

fn anchor<'a>(s: &'a Snapshot, name: &str) -> Option<&'a str> {
    let mut rows = s.rows.as_ref()?.iter().filter(|r| r.name == name);
    let key = rows.next()?.draft_anchor.as_deref()?;
    (rows.next().is_none() && key.len() == 44).then_some(key)
}

impl PersonaWechat {
    pub(super) async fn visual_action(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
        exists: impl FnOnce() -> bool + Send,
    ) -> Result<Value, PersonaError> {
        use base64::Engine;
        use ring::signature::{UnparsedPublicKey, ED25519};
        let denied = || PersonaError::bad("请重新选择微信会话并点击相应操作");
        let action = input["action"].as_str().ok_or_else(denied)?;
        if input["visualChatVersion"] != 1 || input.get("background").is_some() {
            return Err(denied());
        }
        let (mut op, packet, epoch) = {
            let mut state = self.lock();
            let valid = |b: &&mut Binding| {
                b.belongs_to(owner, id) && input["draftSession"] == b.draft_session
            };
            if action == "stop-visual-chat" {
                let b = state.binding.as_mut().filter(valid).ok_or_else(denied)?;
                b.watch = None;
                state.cancel(owner, id, true);
                return Ok(json!({"visualWatch":null}));
            }
            state.check_idle()?;
            let b = state.binding.as_mut().filter(valid).ok_or_else(denied)?;
            let name = input["recipient"]
                .as_str()
                .filter(|s| {
                    !s.trim().is_empty()
                        && !s.contains('…')
                        && !s.contains("...")
                        && !s.chars().any(char::is_control)
                })
                .ok_or_else(denied)?;
            let key = self.click_key.as_ref().ok_or_else(denied)?;
            let time = input["click"]["time"].as_i64().ok_or_else(denied)?;
            if b.snapshot.expired
                || b.snapshot.status != PREVIEW_ONLY
                || (if b.window.accessibility_only == Some(true) {
                    action != "read-visual-chat"
                } else {
                    b.window.target_draft_version != Some(1)
                })
                || input["snapshotTime"] != b.checked
                || time <= b.last_submit_click
                || now_ms().abs_diff(time) > 15000
            {
                return Err(denied());
            }
            let avatar = anchor(&b.snapshot, name).ok_or_else(denied)?;
            let sig = input["click"]["signature"]
                .as_str()
                .filter(|s| s.len() == 88)
                .ok_or_else(denied)?;
            let signature = base64::engine::general_purpose::STANDARD
                .decode(sig)
                .map_err(|_| denied())?;
            let message = format!(
                "wechat-visual-v1\n{}\n{time}\n{owner}\n{id}\n{}\n{name}\n{action}",
                b.draft_session, b.checked
            );
            UnparsedPublicKey::new(&ED25519, key)
                .verify(message.as_bytes(), &signature)
                .map_err(|_| denied())?;
            b.last_submit_click = time;
            if b.watch.as_ref().is_some_and(|w| w.recipient != name) {
                b.watch = None
            }
            let packet = json!({"action":"read-visual-chat","window":b.window,"recipient":name,"draftAnchor":avatar});
            (self.begin(&mut state, owner, id, true), packet, time)
        };
        if !exists() {
            return Err(denied());
        }
        let f = Frame::parse(op.call(packet.clone(), CHANGED).await?)?;
        let mut state = self.lock();
        if state
            .pending
            .as_ref()
            .and_then(|p| p.cancel.as_ref())
            .is_none()
        {
            return Err(denied());
        }
        let b = state.binding.as_mut().ok_or_else(denied)?;
        if action == "watch-visual-chat" {
            if f.group
                || !f.at_tail
                || !f.empty
                || !f.messages.iter().any(|m| m.direction != "unknown")
            {
                return Err(PersonaError::bad(
                    "请打开私聊并滚动到底部，保留至少一条可识别的文字消息，清空输入框后再开启",
                ));
            }
            b.watch = Some(Watch {
                recipient: packet["recipient"].as_str().unwrap().into(),
                anchor: packet["draftAnchor"].as_str().unwrap().into(),
                epoch,
                previous: f.messages.clone(),
                candidate: None,
                enabled: true,
                status: "等待新消息",
            });
        }
        Ok(
            json!({"messages":f.messages,"group":f.group,"visualWatch":b.watch.as_ref().map(Watch::view)}),
        )
    }
}

pub async fn run_visual_replies(state: Arc<AppState>) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let service = &state.personas.wechat;
        let target = {
            let s = service.lock();
            s.binding.as_ref().and_then(|b| {
                b.watch
                    .as_ref()
                    .filter(|w| w.enabled)
                    .map(|w| (b.owner.clone(), b.id.clone(), w.epoch))
            })
        };
        if let Some((owner, id, epoch)) = target {
            if state.presence.owner_client(&owner).is_some() {
                let _ = poll(&state, &owner, &id, epoch).await;
            } else if let Ok((w, _)) = watch(&mut service.lock(), &owner, &id, epoch) {
                w.previous.clear();
                w.candidate = None;
                w.status = "等待分身模型连接";
            }
        }
    }
}

fn watch<'a>(
    s: &'a mut State,
    owner: &str,
    id: &str,
    epoch: i64,
) -> Result<(&'a mut Watch, Window), PersonaError> {
    let b = s
        .binding
        .as_mut()
        .filter(|b| b.belongs_to(owner, id))
        .ok_or_else(|| PersonaError::bad(CHANGED))?;
    let w = b
        .watch
        .as_mut()
        .filter(|w| w.enabled && w.epoch == epoch && w.matches(&b.snapshot))
        .ok_or_else(|| PersonaError::bad(CHANGED))?;
    Ok((w, b.window.clone()))
}

async fn poll(state: &AppState, owner: &str, id: &str, epoch: i64) -> Result<(), PersonaError> {
    let service = &state.personas.wechat;
    let result = tick(service, owner, id, epoch, |messages| {
        generate(state, owner, id, epoch, messages)
    })
    .await?;
    if result {
        state.personas.notify(owner);
    }
    Ok(())
}

async fn generate(
    state: &AppState,
    owner: &str,
    id: &str,
    epoch: i64,
    messages: Vec<Bubble>,
) -> Result<Value, PersonaError> {
    let service = &state.personas.wechat;
    let profile = || {
        state
            .personas
            .persona_reply_profile(owner, id)
            .ok_or_else(|| PersonaError::bad(CHANGED))
    };
    let p = profile()?;
    let validate = || {
        let current = profile()?;
        if current.model != p.model
            || current.prompt != p.prompt
            || current.name != p.name
            || state.presence.owner_client(owner).is_none()
        {
            return Err(PersonaError::bad(CHANGED));
        }
        watch(&mut service.lock(), owner, id, epoch).map(|_| ())
    };
    let question = messages.last().unwrap().text.clone();
    let history = messages[..messages.len() - 1]
        .iter()
        .rev()
        .take(5)
        .rev()
        .filter(|m| m.direction != "unknown")
        .map(|m| {
            let author = if m.direction == "in" {
                "对方"
            } else {
                "本人"
            };
            let text = m.text.chars().take(512).collect::<String>();
            json!({"author":author,"text":text})
        })
        .collect();
    let answer = auto_reply::generate(
        auto_reply::Request {
            channel: auto_reply::Channel::Wechat,
            question,
            history,
            group: None,
            forecast: None,
            root: String::new(),
            scope: (vec![], "allow".into()),
            name: p.name.clone(),
            prompt: p.prompt.clone(),
            model: p.model.clone(),
            client: state.presence.owner_client(owner),
        },
        validate,
    )
    .await?;
    validate()?;
    Ok(answer)
}

async fn tick<F>(
    service: &PersonaWechat,
    owner: &str,
    id: &str,
    epoch: i64,
    generate: impl FnOnce(Vec<Bubble>) -> F,
) -> Result<bool, PersonaError>
where
    F: std::future::Future<Output = Result<Value, PersonaError>>,
{
    let (mut op, mut packet) = {
        let mut s = service.lock();
        service.ensure_native(&mut s)?;
        s.check_idle()?;
        let (w, window) = watch(&mut s, owner, id, epoch)?;
        let packet = json!({"action":"read-visual-chat","observeOnly":true,"window":window,"recipient":w.recipient,"draftAnchor":w.anchor});
        (service.begin(&mut s, owner, id, true), packet)
    };
    let observed = op
        .call(packet.clone(), CHANGED)
        .await
        .and_then(Frame::parse);
    drop(op);
    let f = {
        let mut s = service.lock();
        let (w, _) = watch(&mut s, owner, id, epoch)?;
        let Ok(f) = observed else {
            w.previous.clear();
            w.candidate = None;
            w.status = "等待目标会话可见";
            return Ok(false);
        };
        if !w.question(&f) {
            if w.status == "等待目标会话可见" {
                w.status = "等待新消息";
            }
            return Ok(false);
        }
        f
    };
    let answer = generate(f.messages).await.unwrap_or(Value::Null);
    let mut op = {
        let mut s = service.lock();
        service.ensure_native(&mut s)?;
        s.check_idle()?;
        let (w, _) = watch(&mut s, owner, id, epoch)?;
        let Some(text) = answer["text"].as_str().filter(|t| {
            answer["status"] == "draft"
                && answer.get("failure").is_none()
                && !t.trim().is_empty()
                && t.encode_utf16().count() <= 12000
        }) else {
            w.status = "需要本人处理";
            return Ok(true);
        };
        packet["action"] = json!("submit-target-text");
        packet["observeOnly"] = json!(false);
        packet["text"] = json!(text);
        packet["expectedStamp"] = json!(f.stamp);
        service.begin(&mut s, owner, id, true)
    };
    let result = op.call(packet, UNKNOWN_SEND).await;
    drop(op);
    {
        let mut s = service.lock();
        let (w, _) = watch(&mut s, owner, id, epoch)?;
        match result.as_ref().ok().and_then(|v| v["state"].as_str()) {
            Some("submitted") => {
                w.status = "已提交回复";
            }
            Some("blocked") => {
                w.status = "未发送，请检查微信";
            }
            _ => {
                w.enabled = false;
                w.status = UNKNOWN_SEND;
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
pub(super) async fn simulate(
    service: &PersonaWechat,
    epoch: i64,
    cancel: bool,
) -> Result<bool, PersonaError> {
    tick(service, "owner", "persona", epoch, |rows| async move {
        assert_eq!(rows.last().unwrap().text, "新问题");
        if cancel {
            service.lock().binding.as_mut().unwrap().watch = None;
        }
        Ok(json!({"status":"draft","text":"【分身代答】模拟回答"}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(rows: &[(&str, &str)]) -> Frame {
        Frame {
            messages: rows
                .iter()
                .map(|(direction, text)| Bubble {
                    direction: direction.to_string(),
                    text: text.to_string(),
                    id: text.repeat(44),
                })
                .collect(),
            stamp: "x".repeat(44),
            at_tail: true,
            empty: true,
            group: false,
        }
    }
    #[test]
    fn requires_two_stable_new_inbound_observations_after_baseline() {
        let baseline = frame(&[("out", "a")]);
        let watcher = || Watch {
            recipient: "target".into(),
            anchor: "x".repeat(44),
            epoch: 123,
            enabled: true,
            status: "",
            previous: baseline.messages.clone(),
            candidate: None,
        };
        let mut w = watcher();
        assert!(!w.question(&baseline));
        let fresh = frame(&[("out", "a"), ("in", "b")]);
        assert!(!w.question(&fresh));
        assert!(w.question(&fresh));
        assert!(!w.question(&fresh));
        let mut group = frame(&[("out", "a"), ("in", "b")]);
        group.group = true;
        let mut occupied = frame(&[("out", "a"), ("in", "b")]);
        occupied.empty = false;
        let mut scroll = frame(&[("out", "a"), ("in", "b")]);
        scroll.at_tail = false;
        for f in [
            group,
            occupied,
            scroll,
            frame(&[("in", "b")]),
            frame(&[("out", "a"), ("out", "b")]),
            frame(&[("out", "a"), ("unknown", "b")]),
            frame(&[("out", "a"), ("in", "【分身代答】")]),
        ] {
            let mut w = watcher();
            assert!(!w.question(&f));
            assert!(!w.question(&f));
        }
        assert!(Frame::parse(json!({"stamp":"s".repeat(44),"messages":[]})).is_err());
    }
}
