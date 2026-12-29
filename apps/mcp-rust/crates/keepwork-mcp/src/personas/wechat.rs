//! A native window grant is local to one owner/persona and one daemon lifetime.
use super::{util::now_ms, wechat_native, PersonaError};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use tokio::sync::oneshot;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_alerts.rs"]
mod alerts;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_attention.rs"]
mod attention;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_private.rs"]
mod private;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_typing.rs"]
mod typing;

const LEGACY: &str =
    "本机已有网页版微信绑定，请使用原 Keepwork 助手管理或解除后再连接 Windows 微信";
#[path = "wechat_directory.rs"]
mod directory;

const OTHER: &str = "本机微信已绑定其他分身";
const UNKNOWN_SEND: &str = "无法确认微信发送结果，请先查看会话，避免重复发送";
const CHANGED: &str = "微信授权已更改，请重新检查连接";
const PREVIEW_ONLY: &str = "仅可预览会话";

#[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
#[path = "wechat_visual.rs"]
pub(super) mod visual;

type Native = Box<dyn Fn(Value) -> BoxFuture<'static, Result<Value, PersonaError>> + Send + Sync>;

#[derive(Clone, Deserialize, Serialize)]
struct Window {
    #[serde(skip)]
    draft_only: bool,
    hwnd: String,
    pid: u32,
    started: String,
    #[serde(rename = "sendMode", default)]
    send_mode: Option<String>,
    #[serde(rename = "chatReadVersion", skip_serializing_if = "Option::is_none")]
    chat_read_version: Option<u8>,
    #[serde(rename = "targetDraftVersion", default, skip_serializing_if = "Option::is_none")]
    target_draft_version: Option<u8>,
    #[serde(rename = "imagePreview", default)]
    image_preview: bool,
    #[serde(default)]
    history: bool,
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
    #[serde(rename = "draftAnchor", default, skip_serializing)]
    draft_anchor: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    key: String,
    name: String,
    preview: String,
    time: String,
    pinned: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AutoReplySettings {
    enabled: bool,
    contacts: Vec<String>,
    groups: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    group_nicknames: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    group_aliases: Vec<String>,
    #[serde(default)]
    knowledge: Vec<String>,
    /// `allow` keeps the historical public-directory list. `exclude` treats
    /// `knowledge` as private paths; an empty list means the rest of the brain.
    #[serde(default)]
    knowledge_mode: String,
    #[serde(default)]
    background_drafts: bool,
    #[serde(default)]
    background_send: bool,
    /// Older clients still send this. Enabling auto-reply no longer stops later sends.
    #[serde(default)]
    #[allow(dead_code)]
    stop_after_send: bool,
}

impl AutoReplySettings {
    fn from_request(input: &Value) -> Result<Self, PersonaError> {
        let invalid = || PersonaError::bad("请提供有效的微信自动回复会话名单");
        let mut settings: Self = serde_json::from_value(input.clone()).map_err(|_| invalid())?;
        if settings.knowledge_mode.is_empty() {
            settings.knowledge_mode = "allow".into();
        }
        #[cfg(not(all(windows, not(target_vendor = "win7"))))]
        if !settings.group_aliases.is_empty() {
            return Err(PersonaError::unsupported("当前助手不支持微信群聊称呼"));
        }
        for names in [
            &settings.contacts,
            &settings.groups,
            &settings.knowledge,
            &settings.group_aliases,
        ] {
            let unique: std::collections::HashSet<_> = names.iter().collect();
            if names.len() > 50
                || unique.len() != names.len()
                || names.iter().any(|name| {
                    name.is_empty()
                        || name.trim() != name
                        || name.encode_utf16().count() > 100
                        || name.chars().any(char::is_control)
                })
            {
                return Err(invalid());
            }
        }
        if settings.group_nicknames.iter().any(|(group, name)| {
            !settings.groups.contains(group)
                || name.trim().is_empty()
                || name.trim() != name
                || name.encode_utf16().count() > 100
                || name.chars().any(char::is_control)
        }) {
            return Err(invalid());
        }
        if settings.enabled && settings.contacts.is_empty() && settings.groups.is_empty() {
            return Err(invalid());
        }
        if settings
            .contacts
            .iter()
            .any(|contact| settings.groups.contains(contact))
        {
            return Err(PersonaError::bad("同一个微信会话不能同时列为私聊和群聊"));
        }
        if settings.knowledge_mode != "allow" && settings.knowledge_mode != "exclude" {
            return Err(invalid());
        }
        if settings.background_send
            && (!settings.enabled
                || !settings.background_drafts
                || (settings.contacts.is_empty() && settings.groups.is_empty()))
        {
            return Err(invalid());
        }
        Ok(settings)
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) fn contains_alias(body: &str, aliases: &[impl AsRef<str>]) -> bool {
    aliases.iter().any(|alias| {
        let name = alias.as_ref();
        !name.is_empty() && body.contains(name)
    })
}

#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) fn mentions_nickname(body: &str, nickname: &str) -> bool {
    !nickname.is_empty()
        && body.match_indices(['@', '＠']).any(|(index, marker)| {
            // Exclude email/user identifiers and longer nicknames with a common prefix.
            let embedded = body[..index]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            !embedded
                && body[index + marker.len()..]
                    .strip_prefix(nickname)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        })
}

#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) struct GroupMessage<'a> {
    pub(super) body: &'a str,
    pub(super) quote: Option<(&'a str, &'a str)>,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl<'a> GroupMessage<'a> {
    // WeChat 4.2 omits the native reference from the session preview.
    // Never scan it for mentions or use it as the new question.
    pub(super) fn parse(raw: &'a str) -> Option<Self> {
        let Some((body, reference)) = raw.split_once("\n引用 ") else {
            return Some(Self {
                body: raw,
                quote: None,
            });
        };
        let body = body.strip_suffix('\r').unwrap_or(body);
        let (author, text) = reference.split_once(" 的消息 : ")?;
        if body.trim().is_empty()
            || text.trim().is_empty()
            || author.is_empty()
            || author.trim() != author
            || author.chars().any(char::is_control)
            || author.encode_utf16().count() > 100
        {
            return None;
        }
        Some(Self {
            body,
            quote: Some((author, text)),
        })
    }

    fn matches_alias(&self, aliases: &[String]) -> bool {
        contains_alias(self.body, aliases)
    }

    fn addressed_to(&self, nickname: Option<&str>, badge: usize) -> bool {
        match nickname {
            Some(name) => {
                mentions_nickname(self.body, name)
                    || self.quote.is_some_and(|(author, _)| author == name)
            }
            // A conversation badge alone cannot identify one of several messages.
            None => badge == 1 && (self.quote.is_none() || self.body.contains(['@', '＠'])),
        }
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplySnapshot {
    transcript_id: Vec<i32>,
    bubble_ids: Vec<Vec<i32>>,
    directions: Vec<Option<String>>,
    questions: Vec<Option<String>>,
    #[serde(default)]
    latest_sender: Option<String>,
    // Bound locally after comparing consecutive observations. Never take an
    // earlier target from an untrusted snapshot or advance a truncated cursor.
    #[serde(skip)]
    earlier_alias: Option<usize>,
    #[serde(default)]
    group_mention_badge: Option<u32>,
    #[serde(default)]
    is_group: bool,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl ReplySnapshot {
    fn latest_seen_in(&self, previous: Option<&Self>) -> bool {
        previous.is_some_and(|old| {
            old.transcript_id == self.transcript_id
                && self
                    .bubble_ids
                    .last()
                    .is_some_and(|id| old.bubble_ids.contains(id))
        })
    }

    fn latest_group_message(&self) -> Option<GroupMessage<'_>> {
        self.group_message_at(self.questions.len().checked_sub(1)?)
    }

    fn group_message_at(&self, index: usize) -> Option<GroupMessage<'_>> {
        if !self.is_group || self.directions.get(index)?.as_deref()? != "incoming" {
            return None;
        }
        GroupMessage::parse(self.questions.get(index)?.as_deref()?)
    }

    fn earlier_alias_candidate(
        &self,
        previous: Option<&Self>,
        aliases: &[String],
    ) -> Option<usize> {
        if aliases.is_empty() || !self.is_group {
            return None;
        }
        let old = previous.filter(|old| old.is_group && old.transcript_id == self.transcript_id)?;
        let start = self
            .bubble_ids
            .iter()
            .position(|id| Some(id) == old.bubble_ids.last())?
            + 1;
        // Only a contiguous, newly appended suffix is eligible. Never scan
        // back across our own reply or recover an old question after a rebuild.
        if !old.bubble_ids.ends_with(&self.bubble_ids[..start]) {
            return None;
        }
        self.alias_before_tail(start, Some(old), aliases)
    }

    fn alias_before_tail(
        &self,
        start: usize,
        old: Option<&Self>,
        aliases: &[String],
    ) -> Option<usize> {
        let tail = self.bubble_ids.len().checked_sub(1)?;
        for i in (start..=tail).rev() {
            if self.directions[i].as_deref() == Some("outgoing")
                || old.is_some_and(|previous| previous.bubble_ids.contains(&self.bubble_ids[i]))
            {
                break;
            }
            if i < tail
                && self.questions[i]
                    .as_deref()
                    .and_then(GroupMessage::parse)
                    .is_some_and(|m| m.matches_alias(aliases))
            {
                return Some(i);
            }
        }
        None
    }

    fn group_reply_target(&self, question: &str) -> Option<GroupReplyTarget> {
        let index = self
            .earlier_alias
            .unwrap_or(self.bubble_ids.len().checked_sub(1)?);
        if self.group_message_at(index)?.body != question {
            return None;
        }
        Some(GroupReplyTarget {
            transcript_id: self.transcript_id.clone(),
            bubble_id: self.bubble_ids[index].clone(),
            raw_bubble_text: self.questions[index].clone()?,
            // WeChat's session row identifies only the tail. The sender of
            // an earlier bubble is learned from its verified native quote.
            sender: self
                .latest_sender
                .clone()
                .filter(|name| self.earlier_alias.is_none() && !name.trim().is_empty()),
        })
    }

    // Qt recycles the list when a long reply moves the old bubbles off screen.
    // Earlier, partially visible avatars must not veto a new tail.
    // Without overlap require independent new row evidence.
    fn fresh_group_tail(
        &self,
        previous: Option<&Self>,
        old: Option<&GroupNoticeBaseline>,
        current: &GroupNoticeBaseline,
    ) -> bool {
        if self.latest_seen_in(previous) || self.bubble_ids.is_empty() {
            return false;
        }
        if previous.is_some_and(|p| {
            p.transcript_id == self.transcript_id
                && p.bubble_ids
                    .last()
                    .is_some_and(|id| self.bubble_ids.contains(id))
        }) {
            return true;
        }
        let changed =
            old.is_some_and(|o| o.key != current.key && (o.key.is_some() || previous.is_some()));
        changed
            && current.pending.as_ref().is_some_and(|row| {
                row.matches_text(self) && self.latest_sender.as_ref() == Some(&row.sender)
            })
            && !previous.is_some_and(|p| {
                p.questions.last() == self.questions.last() && p.latest_sender == self.latest_sender
            })
    }

    fn new_incoming(&self, previous: Option<&Self>) -> Option<Vec<usize>> {
        let Some(previous) = previous.filter(|old| old.transcript_id == self.transcript_id) else {
            return Some(Vec::new());
        };
        let overlap = (1..=previous.bubble_ids.len().min(self.bubble_ids.len()))
            .rev()
            .find(|&length| previous.bubble_ids.ends_with(&self.bubble_ids[..length]));
        let Some(overlap) = overlap else {
            return Some(Vec::new());
        };
        let new_directions = &self.directions[overlap..];
        if new_directions.iter().any(Option::is_none) {
            return None;
        }
        Some(
            self.bubble_ids[overlap..]
                .iter()
                .zip(&self.directions[overlap..])
                .enumerate()
                .filter_map(|(index, (id, direction))| {
                    (direction.as_deref() == Some("incoming") && !previous.bubble_ids.contains(id))
                        .then_some(overlap + index)
                })
                .collect(),
        )
    }

    fn is_consistent(&self) -> bool {
        !self.transcript_id.is_empty()
            && self.bubble_ids.len() == self.directions.len()
            && self.bubble_ids.len() == self.questions.len()
            && self.bubble_ids.len() <= 100
            && self.bubble_ids.iter().all(|id| !id.is_empty())
            && self
                .bubble_ids
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                == self.bubble_ids.len()
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
const OWNER_NEEDED_REPLY: &str = "【分身代答】这条我暂时没有足够的公开资料，请主人处理。";

// WeChat can render the space after an @ as U+2005 in the bubble and ASCII in the list.
#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) fn group_preview_matches(preview: &str, question: &str) -> bool {
    let spaces = |ch| if ch == '\u{2005}' { ' ' } else { ch };
    preview
        .trim()
        .chars()
        .map(spaces)
        .eq(question.trim().chars().map(spaces))
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Clone, Deserialize, PartialEq)]
struct GroupPreview {
    sender: String,
    text: String,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl GroupPreview {
    fn matches(&self, snapshot: &ReplySnapshot) -> bool {
        snapshot.directions.last().and_then(Option::as_deref) == Some("incoming")
            && self.matches_text(snapshot)
    }

    fn matches_text(&self, snapshot: &ReplySnapshot) -> bool {
        snapshot
            .questions
            .last()
            .and_then(Option::as_deref)
            .and_then(GroupMessage::parse)
            .is_some_and(|message| group_preview_matches(&self.text, message.body))
            && snapshot
                .latest_sender
                .as_ref()
                .is_none_or(|sender| sender == &self.sender)
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Default)]
struct GroupNoticeBaseline {
    key: Option<String>,
    unread: bool,
    count: Option<u64>,
    // Opening the group clears the unread count. Keep the evidence if the bubble
    // is not readable until the next poll.
    pending: Option<GroupPreview>,
    // Never keep raising WeChat if a covered avatar stays unreadable.
    focus_attempt: Option<Vec<i32>>,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl GroupNoticeBaseline {
    fn from_notice(notice: &Value) -> Self {
        let pending: Option<GroupPreview> =
            serde_json::from_value(notice["nicknameMention"].clone())
                .ok()
                .or_else(|| serde_json::from_value(notice["quoteCandidate"].clone()).ok());
        let key = pending
            .as_ref()
            .map(|m| format!("{}\n{}", m.sender, m.text))
            .or_else(|| {
                notice["noticeKey"]
                    .as_str()
                    .or_else(|| notice["mentionPreview"].as_str())
                    .map(str::to_owned)
            });
        Self {
            key,
            focus_attempt: None,
            count: notice["rowUnreadCount"].as_u64(),
            unread: notice["rowUnread"] == true
                || notice["groupMentionBadge"].as_u64().is_some_and(|n| n > 0),
            pending,
        }
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Debug, PartialEq)]
struct GroupReplyTarget {
    transcript_id: Vec<i32>,
    bubble_id: Vec<i32>,
    raw_bubble_text: String,
    sender: Option<String>,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Debug, PartialEq)]
pub(super) struct DraftInputs {
    pub(super) question: String,
    pub(super) quoted_context: Option<Value>,
    pub(super) history: Vec<Value>,
    pub(super) forecast: Option<super::wechat_weather::Forecast>,
    pub(super) knowledge: Vec<String>,
    pub(super) knowledge_mode: String,
    group: Option<GroupReplyTarget>,
}

struct Binding {
    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    draft_session: String,
    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    last_submit_click: i64,
    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    watch: Option<visual::Watch>,
    directory: directory::Directory,
    owner: String,
    id: String,
    window: Window,
    snapshot: Snapshot,
    checked: i64,
    recent_recipient: Option<String>,
    auto_reply: AutoReplySettings,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    auto_reply_snapshots: std::collections::HashMap<String, ReplySnapshot>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    reply_questions: std::collections::HashMap<String, String>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    private_rows: std::collections::HashMap<String, private::Row>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    private_pending: std::collections::HashMap<String, String>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    private_scanned: bool,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    group_previews: std::collections::HashMap<String, String>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    group_notice_baselines: std::collections::HashMap<String, GroupNoticeBaseline>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    focused_group: Option<String>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    group_return_targets: std::collections::HashMap<String, String>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    alerts: alerts::HiddenAlerts,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    typing: Option<typing::Monitor>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    background_drafts: std::collections::HashMap<String, Value>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    history: super::reply_context::History,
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
    directory_scan: bool,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    waiting_for_keyboard: bool,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Clone, Copy)]
enum WindowPark {
    Hide,
    Minimize,
}

#[derive(Default)]
struct State {
    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    connect_challenge: Option<String>,
    binding: Option<Binding>,
    pending: Option<Pending>,
    /// Set when a background check had to restore a tray or minimized window.
    #[cfg(all(windows, not(target_vendor = "win7")))]
    window_park: Option<WindowPark>,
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
    #[cfg(all(windows, not(target_vendor = "win7")))]
    async fn wait_for_keyboard(&mut self) -> Result<std::sync::Arc<typing::Signal>, PersonaError> {
        let signal = self
            .service
            .lock()
            .binding
            .as_ref()
            .and_then(|b| b.typing.as_ref())
            .map(|monitor| monitor.signal.clone())
            .ok_or_else(|| PersonaError::bad(CHANGED))?;
        if !signal.busy() {
            return Ok(signal);
        }
        if let Some(pending) = self.service.lock().pending.as_mut() {
            pending.waiting_for_keyboard = true;
        }
        while signal.busy() {
            tokio::select! {
                biased;
                _ = &mut self.canceled => return Err(PersonaError::bad(CHANGED)),
                _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
            }
        }
        if let Some(pending) = self.service.lock().pending.as_mut() {
            pending.waiting_for_keyboard = false;
        }
        Ok(signal)
    }

    // Keep the captured notification and the cancellable reservation while
    // waiting. These calls can only wake or select, never write or send.
    #[cfg(all(windows, not(target_vendor = "win7")))]
    async fn automatic_open(&mut self, mut packet: Value) -> Result<Value, PersonaError> {
        loop {
            let signal = self.wait_for_keyboard().await?;
            packet["typingEvent"] = json!(signal.name);
            let result = self.call(packet.clone(), CHANGED).await?;
            if !typing::deferred(&result) || result["manualReview"] == true {
                return Ok(result);
            }
        }
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    async fn recheck_covered_quote(
        &mut self,
        window: &Window,
        recipient: &str,
        before: &ReplySnapshot,
    ) -> Result<Option<ReplySnapshot>, PersonaError> {
        let opened = self
            .automatic_open(json!({"action":"open-group-chat","window":window,
            "recipient":recipient,"ifCurrent":recipient,"background":true}))
            .await?;
        if opened["verified"] != true || opened["recipient"] != recipient {
            return Ok(None);
        }
        let observed = self
            .call(
                json!({"action":"observe-chat","window":window,"recipient":recipient}),
                CHANGED,
            )
            .await?;
        if observed["verified"] != true || observed["recipient"] != recipient {
            return Ok(None);
        }
        let Ok(after) = serde_json::from_value::<ReplySnapshot>(observed) else {
            return Ok(None);
        };
        Ok((after.is_consistent()
            && after.latest_group_message().is_some()
            && after.transcript_id == before.transcript_id
            && after.bubble_ids.last() == before.bubble_ids.last()
            && after.latest_sender == before.latest_sender
            && after.questions.last() == before.questions.last())
        .then_some(after))
    }

    async fn call(
        &mut self,
        mut packet: Value,
        canceled_error: &str,
    ) -> Result<Value, PersonaError> {
        if packet["background"] == true
            && packet["action"]
                .as_str()
                .is_some_and(|v| v.starts_with("observe-"))
        {
            if let Some(binding) = self.service.lock().binding.as_ref() {
                packet["configuredGroups"] = json!(binding.auto_reply.groups);
                packet["groupAliases"] = json!(binding.auto_reply.group_aliases);
            }
        }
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
    mac: bool,
    #[cfg(windows)]
    unbind_prompt: tokio::sync::Mutex<()>,
    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    click_key: Option<Vec<u8>>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    start_typing: fn() -> Option<typing::Monitor>,
    legacy: PathBuf,
    state: Mutex<State>,
    available: fn() -> bool,
    native: Native,
}

impl PersonaWechat {
    pub(crate) fn new(dir: &Path) -> Self {
        Self {
            legacy: dir.join("wechat-binding.json"),
            #[cfg(windows)]
            unbind_prompt: Default::default(),
            mac: cfg!(target_os="macos"),
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            click_key: {
                use base64::Engine;
                std::env::var("KEEPWORK_WECHAT_CLICK_PUBLIC_KEY").ok()
                    .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                    .filter(|key| key.len() == 32)
            },
            #[cfg(all(windows, not(target_vendor = "win7")))]
            start_typing: typing::Monitor::start,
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
            directory_scan: false,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            waiting_for_keyboard: false,
        });
        Operation {
            service: self,
            canceled,
        }
    }

    pub(crate) fn view(&self, owner: &str, id: &str) -> Value {
        self.view_locked(&mut self.lock(), owner, id)
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn focused_group(&self, owner: &str, id: &str) -> Option<String> {
        self.lock()
            .binding
            .as_ref()
            .filter(|b| b.belongs_to(owner, id))?
            .focused_group
            .clone()
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn focused_private(&self, owner: &str, id: &str) -> Option<String> {
        let state = self.lock();
        let binding = state.binding.as_ref().filter(|b| b.belongs_to(owner, id))?;
        let name = binding.recent_recipient.clone()?;
        binding
            .auto_reply
            .contacts
            .iter()
            .any(|contact| contact == &name)
            .then_some(name)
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
            #[cfg(windows)]
            if !self.mac {
                view["localUnbindVersion"] = json!(1);
            }
            return view;
        }
        if self.mac {
            view["macWechatVersion"] = json!(1);
        } else {
            view["windowsDirectoryVersion"] = json!(1);
            view["windowsImagePreviewVersion"] = json!(1);
            view["windowsConnectVersion"] = json!(1);
            view["windowsSendGrantVersion"] = json!(1);
            view["windowsChatReadVersion"] = json!(1);
            view["windowsHistoryVersion"] = json!(2);
        }
        #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
        {
            view["windowsTargetDraftVersion"] = json!(1);
            if self.click_key.is_some() && state.binding.as_ref().is_none_or(|b| b.snapshot.expired) {
                view["windowsDirectConnectVersion"] = json!(1);
                view["connectChallenge"] = json!(state.connect_challenge
                    .get_or_insert_with(|| uuid::Uuid::new_v4().to_string()));
            }
        }
        // Targeted drafting has its own native grant. Never infer it from send/read.
        #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
        if let Some(b) = state.binding.as_ref().filter(|b| {
            !b.snapshot.expired && matches!(b.snapshot.status.as_str(), PREVIEW_ONLY | "已连接")
        }) {
            view["windowsDraftFillVersion"] = json!(1);
            view["draftSession"] = json!(b.draft_session);
            view["wechatCacheVersion"] = json!(1);
            view["wechatCacheRevision"] = json!(b.directory.cache_revision.to_string());
            view["windowsTargetDraftGranted"] = json!(b.window.target_draft_version == Some(1));
            if self.click_key.is_some() && b.snapshot.status == PREVIEW_ONLY && b.window.target_draft_version == Some(1) {
                view["windowsSubmitTextVersion"] = json!(1);
                view["visualChatVersion"] = json!(1);
                view["visualWatch"] = b.watch.as_ref().map(visual::Watch::view).unwrap_or(Value::Null);
            }
        }
        if let Some(binding) = state.binding.as_ref().filter(|b| {
            (b.snapshot.status == PREVIEW_ONLY || b.window.draft_only) && !b.snapshot.expired
        }) {
            view["connectionMode"] = json!(if self.mac {"macos"} else {"windows"});
            view["status"] = json!(binding.snapshot.status);
            view["draftOnly"] = json!(binding.window.draft_only);
            view["windowsNotice"] = json!(binding.snapshot.notice);
            view["rows"] = json!(binding.snapshot.rows);
            view["last"] = json!(binding.checked);
            return view;
        }
        view["windowsAutoReplySettingsVersion"] = json!(1);
        #[cfg(all(windows, not(target_vendor = "win7")))]
        {
            view["windowsAutoReplyCheckVersion"] = json!(1);
            view["windowsGroupNoticeVersion"] = json!(1);
            view["windowsGroupAutoReplyVersion"] = json!(1);
            view["windowsOpenGroupMentionVersion"] = json!(1);
            view["windowsGroupPreviewMentionVersion"] = json!(1);
            view["windowsGroupAliasesVersion"] = json!(1);
            view["windowsAutoReplyDraftVersion"] = json!(1);
            view["windowsAutoReplyPreviewVersion"] = json!(1);
            view["windowsAutoReplyPreviewNameVersion"] = json!(1);
            view["windowsAutoReplyBackgroundDraftVersion"] = json!(1);
            view["windowsAutoReplyBackgroundSendVersion"] = json!(1);
            view["windowsAutoReplyPublicBrainVersion"] = json!(1);
            view["windowsQuietHiddenCheckVersion"] = json!(1);
        }
        if let Some(binding) = &state.binding {
            view["autoReply"] = json!(binding.auto_reply);
            view["autoReplyStatus"] = json!("监听待接入");
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if binding.auto_reply.enabled && binding.auto_reply.background_drafts {
                view["autoReplyStatus"] = json!("正在检查已打开的私聊");
                view["backgroundDrafts"] = json!(binding.background_drafts);
            }
            let snapshot = &binding.snapshot;
            view["connectionMode"] = json!("windows");
            view["status"] = json!(snapshot.status);
            if let Some(notice) = &snapshot.notice {
                view["windowsNotice"] = json!(notice);
            }
            if !snapshot.expired {
                if binding.window.chat_read_version == Some(1) {
                    view["windowsChatReadGranted"] = json!(true);
                    if binding.window.image_preview {
                        view["windowsImagePreviewGranted"] = json!(true);
                    }
                    if binding.window.history {
                        view["windowsHistoryGranted"] = json!(true);
                    }
                }
                view["windowsSendMode"] = json!(binding.window.send_mode);
                if snapshot.status == "已连接" {
                    view["windowsSendVersion"] = json!(1);
                    self.directory_view(binding, &mut view);
                    if let Some(rows) = &snapshot.rows {
                        view["rows"] = json!(rows);
                        view["last"] = json!(binding.checked);
                    }
                }
            }
        }
        view
    }

    // The prompt revokes one specific local grant. Never transfer its data or
    // permissions, and don't block the original owner's actions while waiting.
    #[cfg(windows)]
    pub(super) async fn request_local_unbind(
        &self,
        owner: &str,
        id: &str,
        still_exists: impl Fn() -> bool + Send,
    ) -> Result<(Value, String), PersonaError> {
        let _prompt = self.unbind_prompt.try_lock()
            .map_err(|_| PersonaError::bad("本机已有解绑确认窗口，请先处理"))?;
        if self.mac || !still_exists() {
            return Err(PersonaError::bad(CHANGED));
        }
        let grant = {
            let mut state = self.lock();
            self.ensure_native(&mut state)?;
            state.check_idle()?;
            state.binding.as_ref().filter(|b| !b.belongs_to(owner, id))
                .ok_or_else(|| PersonaError::bad(CHANGED))?.directory.id.clone()
        };
        // Only the native dialog can approve. Never forward browser input.
        let result = (self.native)(json!({"action":"confirm-local-unbind"})).await?;
        if result["approved"] != true {
            return Err(PersonaError::bad("本机未确认解绑，原绑定已保留"));
        }
        if !still_exists() {
            return Err(PersonaError::bad(CHANGED));
        }
        let mut state = self.lock();
        self.ensure_native(&mut state)?;
        state.check_idle()?;
        let previous = state.binding.as_ref()
            .filter(|b| b.directory.id == grant && !b.belongs_to(owner, id))
            .ok_or_else(|| PersonaError::bad(CHANGED))?.owner.clone();
        state.binding = None;
        #[cfg(not(target_vendor = "win7"))]
        { state.connect_challenge = None; }
        Ok((self.view_locked(&mut state, owner, id), previous))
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

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn background_targets(&self) -> Option<(String, String, Vec<String>)> {
        let mut state = self.lock();
        // An idle daemon has no authorized window to inspect.
        state.binding.as_ref()?;
        self.ensure_native(&mut state).ok()?;
        state.check_idle().ok()?;
        let binding = state.binding.as_ref()?;
        let rules = &binding.auto_reply;
        if !rules.enabled
            || !rules.background_drafts
            || binding.snapshot.expired
            || binding.window.chat_read_version != Some(1)
        {
            return None;
        }
        Some((
            binding.owner.clone(),
            binding.id.clone(),
            rules
                .contacts
                .iter()
                .chain(&rules.groups)
                .filter(|name| !self.paused(&binding.owner, &binding.id, name))
                .cloned()
                .collect(),
        ))
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    fn note_wake(state: &mut State, value: &Value) {
        if value["wokenFromTray"] == true {
            state.window_park = Some(WindowPark::Hide);
        } else if value["wokenFromMinimized"] == true && state.window_park.is_none() {
            state.window_park = Some(WindowPark::Minimize);
        }
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    #[allow(dead_code)]
    async fn park_noted_window(&self, owner: &str, id: &str) {
        let (window, park) = {
            let mut state = self.lock();
            let park = state.window_park.take();
            let window = state
                .binding
                .as_ref()
                .filter(|binding| binding.belongs_to(owner, id))
                .map(|binding| binding.window.clone());
            (window, park)
        };
        let (Some(window), Some(park)) = (window, park) else {
            return;
        };
        let mut operation = {
            let mut state = self.lock();
            if state.pending.is_some() {
                state.window_park = Some(park);
                return;
            }
            self.begin(&mut state, owner, id, false)
        };
        let hide = matches!(park, WindowPark::Hide);
        let _ = operation
            .call(
                json!({"action":"park-wechat-window","window":window,"hide":hide,"minimize":!hide}),
                CHANGED,
            )
            .await;
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) async fn background_tick<F>(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
        still_exists: impl FnOnce() -> bool + Send,
        generate: impl FnOnce(String) -> F,
    ) -> bool
    where
        F: std::future::Future<Output = Result<Value, PersonaError>>,
    {
        self.background_tick_work(owner, id, recipient, still_exists, generate)
            .await
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    async fn background_tick_work<F>(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
        still_exists: impl FnOnce() -> bool + Send,
        generate: impl FnOnce(String) -> F,
    ) -> bool
    where
        F: std::future::Future<Output = Result<Value, PersonaError>>,
    {
        if self.paused(owner, id, recipient) {
            return false;
        }
        let group = {
            let state = self.lock();
            state.binding.as_ref().is_some_and(|binding| {
                binding.belongs_to(owner, id)
                    && binding
                        .auto_reply
                        .groups
                        .iter()
                        .any(|name| name == recipient)
            })
        };
        if group {
            if !still_exists() {
                return false;
            }
            match self.capture_group_question(owner, id, recipient).await {
                Ok(true) => {}
                Ok(false) => {
                    // Opening the group already clears WeChat's unread @ badge.
                    // Jumping back to the previous private chat here drops the
                    // question before a reply can be sent.
                    self.clear_group_return(owner, id, recipient);
                    return false;
                }
                Err(_) => {
                    self.record_background_draft(
                        owner,
                        id,
                        recipient,
                        json!({"status":"group-notice-unverified"}),
                    );
                    self.clear_group_return(owner, id, recipient);
                    return true;
                }
            }
        } else if !still_exists()
            || !self
                .capture_private_question(owner, id, recipient)
                .await
                .unwrap_or(false)
        {
            return false;
        }
        let Ok(expected) = self.draft_inputs(owner, id, recipient, true) else {
            if group {
                self.record_background_draft(
                    owner,
                    id,
                    recipient,
                    json!({"status":"group-question-unavailable"}),
                );
                self.clear_group_return(owner, id, recipient);
            }
            return false;
        };
        let mut result = generate(expected.question.clone())
            .await
            .unwrap_or_else(|_| json!({"status":"draft-error"}));
        let send_requested = self.view(owner, id)["autoReply"]["backgroundSend"] == true;
        if send_requested && result["status"] == "needs-owner" && result["text"].as_str().is_none()
        {
            // A detected question must not stay silent. This is not an answer.
            result["text"] = json!(OWNER_NEEDED_REPLY);
        }
        if send_requested && matches!(result["status"].as_str(), Some("draft" | "needs-owner")) {
            if let Some(text) = result["text"].as_str() {
                match self
                    .send_background_reply(owner, id, recipient, &expected, text)
                    .await
                {
                    Ok(Some(sent)) => {
                        result["text"] = json!(sent);
                        result["status"] = json!("sent");
                    }
                    Ok(None) => result["status"] = json!("draft-not-sent"),
                    Err(_) => result["status"] = json!("send-unverified"),
                }
            }
        }
        if result["status"] != "sent" && result["status"] != "send-unverified" {
            if let (Some(sender), Some(text)) = (
                expected
                    .group
                    .as_ref()
                    .and_then(|group| group.sender.as_ref()),
                result["text"].as_str(),
            ) {
                result["text"] = json!(format!("@{sender} {text}"));
            }
        }
        self.record_background_draft(owner, id, recipient, result);
        if group {
            // Stay in the group. Switching back to the previous private chat
            // is what the user sees as jumping out after the model returns.
            self.clear_group_return(owner, id, recipient);
            let mut state = self.lock();
            state.window_park = None;
        }
        true
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    fn consume_hidden_wake(&self, owner: &str, id: &str, recipient: &str, notice: &Value) -> bool {
        let mut state = self.lock();
        let Some(b) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) else {
            return false;
        };
        b.auto_reply.enabled
            && b.auto_reply.background_drafts
            && b.window.chat_read_version == Some(1)
            && b.alerts.consume(notice, &b.auto_reply, recipient)
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn typing_active(&self) -> bool {
        self.lock()
            .binding
            .as_ref()
            .and_then(|binding| binding.typing.as_ref())
            .is_some_and(|monitor| monitor.signal.busy())
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn attention_pending(&self) -> bool {
        self.lock()
            .binding
            .as_ref()
            .is_some_and(|b| b.alerts.pending())
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn next_alert_target(&self, owner: &str, id: &str) -> Option<String> {
        self.lock()
            .binding
            .as_mut()
            .filter(|b| b.belongs_to(owner, id))?
            .alerts
            .next_targets
            .pop_front()
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    fn observed_visible(&self, owner: &str, id: &str) {
        if let Some(binding) = self
            .lock()
            .binding
            .as_mut()
            .filter(|b| b.belongs_to(owner, id))
        {
            binding.alerts.mark_visible();
        }
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    async fn capture_group_question(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
    ) -> Result<bool, PersonaError> {
        let (mut operation, window, nickname, aliases) = {
            let mut state = self.lock();
            let binding = self.connected_window(&mut state, owner, id)?;
            if !binding.auto_reply.enabled
                || !binding.auto_reply.background_drafts
                || binding.window.chat_read_version != Some(1)
                || !binding
                    .auto_reply
                    .groups
                    .iter()
                    .any(|name| name == recipient)
            {
                return Ok(false);
            }
            let window = binding.window.clone();
            let nickname = binding.auto_reply.group_nicknames.get(recipient).cloned();
            let aliases = binding.auto_reply.group_aliases.clone();
            (
                self.begin(&mut state, owner, id, true),
                window,
                nickname,
                aliases,
            )
        };
        let inspect_group = nickname.is_some() || !aliases.is_empty();
        let probe = json!({"action":"observe-group-notice","window":window,"recipient":recipient,"nickname":nickname,"includeOpenChat":true,"background":true});
        let mut notice = operation.call(probe.clone(), CHANGED).await?;
        if notice["windowHidden"] == true {
            if let Some(b) = self
                .lock()
                .binding
                .as_mut()
                .filter(|b| b.belongs_to(owner, id))
            {
                b.focused_group = None;
            }
            if !self.consume_hidden_wake(owner, id, recipient, &notice) {
                return Ok(false);
            }
            let woken = operation
                .automatic_open(json!({"action":"wake-window","window":window}))
                .await?;
            if woken["verified"] != true {
                return Ok(false);
            }
            notice = operation.call(probe, CHANGED).await?;
        } else if notice["verified"] == true {
            self.observed_visible(owner, id);
        }
        if notice["verified"] != true || notice["recipient"] != recipient {
            if let Some(b) = self.lock().binding.as_mut().filter(|b| {
                b.belongs_to(owner, id) && b.focused_group.as_deref() == Some(recipient)
            }) {
                b.focused_group = None;
            }
            return Ok(false);
        }
        {
            let mut state = self.lock();
            Self::note_wake(&mut state, &notice);
            if let Some(b) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) {
                if notice["groupOpen"] == true && inspect_group {
                    b.focused_group = Some(recipient.into());
                } else if b.focused_group.as_deref() == Some(recipient) {
                    b.focused_group = None;
                }
            }
        }
        if inspect_group && notice["groupOpen"] == true && notice["groupMentionBadge"].is_null() {
            let observed = notice["openChat"].take();
            if observed["verified"] != true || observed["recipient"] != recipient {
                return Ok(false);
            }
            let mut snapshot: ReplySnapshot = serde_json::from_value(observed)
                .map_err(|_| PersonaError::bad("无法核对已打开的群聊"))?;
            if !snapshot.is_group || !snapshot.is_consistent() {
                return Ok(false);
            }
            let mut baseline = GroupNoticeBaseline::from_notice(&notice);
            let tail = snapshot
                .questions
                .last()
                .and_then(Option::as_deref)
                .and_then(GroupMessage::parse);
            let tail_addressed = tail.as_ref().is_some_and(|m| {
                m.addressed_to(nickname.as_deref(), 0) || m.matches_alias(&aliases)
            });
            let needs_sender = tail.as_ref().is_some_and(|m| {
                (m.quote.is_some() && m.addressed_to(nickname.as_deref(), 0))
                    || m.matches_alias(&aliases)
            });
            let (fresh, pending, may_focus, earlier) = {
                let state = self.lock();
                let Some(binding) = state.binding.as_ref().filter(|b| b.belongs_to(owner, id))
                else {
                    return Ok(false);
                };
                let previous = binding.auto_reply_snapshots.get(recipient);
                let old = binding.group_notice_baselines.get(recipient);
                let pending = old.and_then(|b| b.pending.clone());
                // A rebuilt list may expose the bubble even before the
                // session row catches up. Do not consume the new ID yet.
                if needs_sender
                    && !snapshot.latest_seen_in(previous)
                    && snapshot.latest_sender.is_none()
                    && !pending.as_ref().is_some_and(|row| row.matches(&snapshot))
                {
                    return Ok(false);
                }
                let fresh = if let Some(row) = &pending {
                    row.matches_text(&snapshot) && !snapshot.latest_seen_in(previous)
                } else {
                    snapshot.fresh_group_tail(previous, old, &baseline)
                        || (previous.is_none()
                            && snapshot.latest_group_message().is_some_and(|m| {
                                m.quote.is_none() && m.addressed_to(nickname.as_deref(), 0)
                            }))
                };
                let earlier = if fresh && !tail_addressed && pending.is_none() {
                    snapshot.earlier_alias_candidate(previous, &aliases)
                } else {
                    None
                };
                (
                    fresh,
                    pending,
                    binding.auto_reply.background_send
                        && window.send_mode.as_deref() == Some("session"),
                    earlier,
                )
            };
            // The session row and UIA name can be read while another window
            // covers the avatars. Only raise the same authorized chat for a
            // fresh quote or alias, then verify direction on the same ID.
            let covered = earlier.map_or_else(
                || snapshot.directions.last().is_some_and(Option::is_none),
                |i| snapshot.directions[i..].iter().any(Option::is_none),
            );
            if fresh && covered {
                if !may_focus
                    || (!needs_sender && earlier.is_none())
                    || snapshot.latest_sender.is_none()
                    || !baseline
                        .pending
                        .as_ref()
                        .is_some_and(|row| row.matches_text(&snapshot))
                {
                    return Ok(false);
                }
                {
                    let mut state = self.lock();
                    let Some(old) = state
                        .binding
                        .as_mut()
                        .filter(|b| b.belongs_to(owner, id))
                        .and_then(|b| b.group_notice_baselines.get_mut(recipient))
                    else {
                        return Ok(false);
                    };
                    if old.focus_attempt.as_ref() == snapshot.bubble_ids.last() {
                        return Ok(false);
                    }
                    old.focus_attempt = snapshot.bubble_ids.last().cloned();
                }
                let Some(visible) = operation
                    .recheck_covered_quote(&window, recipient, &snapshot)
                    .await?
                else {
                    return Ok(false);
                };
                if let Some(index) = earlier {
                    if visible.bubble_ids != snapshot.bubble_ids
                        || visible.questions[index] != snapshot.questions[index]
                    {
                        return Ok(false);
                    }
                }
                snapshot = visible;
            }
            if let Some(expected) = pending.filter(|p| p.matches(&snapshot)) {
                snapshot.latest_sender = Some(expected.sender);
            }
            snapshot.earlier_alias = earlier.filter(|&i| {
                snapshot.directions[i..]
                    .iter()
                    .all(|d| d.as_deref() == Some("incoming"))
            });
            let question = if let Some(index) = snapshot.earlier_alias {
                snapshot.group_message_at(index)
            } else {
                snapshot
                    .latest_group_message()
                    .filter(|_| fresh && tail_addressed)
            }
            .map(|m| m.body.to_owned());
            let mut state = self.lock();
            let Some(binding) = state.binding.as_mut().filter(|b| {
                b.belongs_to(owner, id)
                    && b.auto_reply.enabled
                    && b.auto_reply.background_drafts
                    && b.auto_reply.groups.iter().any(|group| group == recipient)
                    && b.auto_reply.group_nicknames.get(recipient) == nickname.as_ref()
                    && b.auto_reply.group_aliases == aliases
            }) else {
                return Ok(false);
            };
            baseline.pending = None;
            binding
                .group_notice_baselines
                .insert(recipient.into(), baseline);
            binding
                .auto_reply_snapshots
                .insert(recipient.into(), snapshot);
            if let Some(question) = question {
                binding.group_previews.remove(recipient);
                binding.reply_questions.insert(recipient.into(), question);
                return Ok(true);
            }
            return Ok(false);
        }
        let unread_count = notice["groupMentionBadge"]
            .as_u64()
            .filter(|count| (1..=20).contains(count))
            .unwrap_or(0) as usize;
        let mut baseline = GroupNoticeBaseline::from_notice(&notice);
        let row_preview = baseline.pending.take();
        let preview = row_preview.as_ref().map(|m| m.text.as_str()).or_else(|| {
            (unread_count > 0)
                .then(|| notice["mentionPreview"].as_str())
                .flatten()
        });
        if !notice["groupMentionBadge"].is_null() && preview.is_none() {
            self.record_background_draft(
                owner,
                id,
                recipient,
                json!({"status":"group-preview-unavailable"}),
            );
            return Ok(false);
        }
        let notice_key = baseline.key.clone();
        let (is_new, first_observation, added_unread) = {
            let mut state = self.lock();
            let Some(binding) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) else {
                return Ok(false);
            };
            if !binding.auto_reply.enabled
                || !binding.auto_reply.background_drafts
                || !binding
                    .auto_reply
                    .groups
                    .iter()
                    .any(|name| name == recipient)
            {
                return Ok(false);
            }
            let previous = binding.group_notice_baselines.get(recipient);
            let first = previous.is_none();
            // A closed group exposes only its last preview. Recover earlier
            // aliases only within a measured increase in the unread count.
            let added = previous
                .filter(|old| !aliases.is_empty() && old.key != baseline.key)
                .and_then(|old| {
                    let (_, anchor) = old.key.as_deref()?.split_once('\n')?;
                    let count = baseline.count?.checked_sub(old.count.unwrap_or(0))?;
                    (2..=20)
                        .contains(&count)
                        .then(|| (count as usize, anchor.to_owned()))
                });
            let fresh = previous.map_or(
                baseline.unread && !notice["quoteCandidate"].is_object(),
                |old| {
                    old.key != baseline.key
                        || (!old.unread && baseline.unread)
                        || baseline.count > old.count
                },
            );
            if fresh {
                baseline.pending = row_preview.clone();
            }
            binding
                .group_notice_baselines
                .insert(recipient.into(), baseline);
            (fresh, first, added)
        };
        let Some(preview) = preview.filter(|_| is_new) else {
            return Ok(false);
        };
        let report = |status| {
            self.record_background_draft(owner, id, recipient, json!({"status":status}));
        };
        let opened = operation
            .automatic_open(
                json!({"action":"open-group-chat","window":window,"recipient":recipient,"background":true}),
            )
            .await;
        let Ok(opened) = opened else {
            report("group-open-failed");
            return Ok(false);
        };
        if opened["verified"] != true || opened["recipient"] != recipient {
            report("group-open-failed");
            return Ok(false);
        }
        if inspect_group {
            if let Some(b) = self
                .lock()
                .binding
                .as_mut()
                .filter(|b| b.belongs_to(owner, id))
            {
                b.focused_group = Some(recipient.into());
            }
        }
        if let Some(previous) = opened["returnTo"]
            .as_str()
            .filter(|previous| *previous != recipient)
        {
            let mut state = self.lock();
            if let Some(binding) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) {
                binding
                    .group_return_targets
                    .insert(recipient.into(), previous.into());
            }
        }

        let mut snapshot = None;
        let mut status = "group-snapshot-unverified";
        for attempt in 0..3 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            let result = operation
                .call(
                    json!({"action":"observe-chat","window":window,"recipient":recipient}),
                    CHANGED,
                )
                .await;
            let Ok(result) = result else { continue };
            if result["verified"] != true || result["recipient"] != recipient {
                continue;
            }
            let Ok(observed) = serde_json::from_value::<ReplySnapshot>(result) else {
                continue;
            };
            if !observed.is_consistent()
                || !observed.is_group
                || observed.questions.len() < unread_count
            {
                continue;
            }
            if observed.directions.last().and_then(Option::as_deref) != Some("incoming")
                || observed
                    .questions
                    .last()
                    .and_then(Option::as_deref)
                    .is_none_or(|text| text.trim().is_empty())
            {
                status = "group-incoming-unverified";
                continue;
            }
            if row_preview
                .as_ref()
                .is_some_and(|mention| !mention.matches(&observed))
            {
                status = "group-mention-unverified";
                continue;
            }
            snapshot = Some(observed);
            break;
        }
        let Some(mut snapshot) = snapshot else {
            report(status);
            return Ok(false);
        };
        let Some(message) = snapshot.latest_group_message() else {
            return Ok(false);
        };
        let text = message.body.to_owned();
        let quoted = message.quote.is_some();
        let addressed = message.addressed_to(nickname.as_deref(), unread_count);
        let alias = !addressed && message.matches_alias(&aliases);
        // Opening a group can clear the notice before the snapshot reads its sender.
        let preview_matches = group_preview_matches(preview, &text);
        if snapshot.latest_sender.is_none() && preview_matches {
            snapshot.latest_sender = row_preview
                .as_ref()
                .map(|m| m.sender.clone())
                .or_else(|| notice["mentionSender"].as_str().map(str::to_owned));
        }
        let mut state = self.lock();
        let Some(binding) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) else {
            return Ok(false);
        };
        if !binding.auto_reply.enabled
            || !binding.auto_reply.background_drafts
            || binding.auto_reply.group_nicknames.get(recipient) != nickname.as_ref()
            || binding.auto_reply.group_aliases != aliases
            || !binding
                .auto_reply
                .groups
                .iter()
                .any(|name| name == recipient)
            || binding
                .group_notice_baselines
                .get(recipient)
                .and_then(|baseline| baseline.key.as_ref())
                != notice_key.as_ref()
        {
            return Ok(false);
        }
        if let Some(baseline) = binding.group_notice_baselines.get_mut(recipient) {
            baseline.pending = None;
        }
        if snapshot.latest_seen_in(binding.auto_reply_snapshots.get(recipient)) {
            return Ok(false);
        }
        if let Some((count, _)) = added_unread.filter(|(count, anchor)| {
            !addressed
                && !alias
                && snapshot.bubble_ids.len() > *count
                && snapshot.questions[snapshot.bubble_ids.len() - count - 1]
                    .as_deref()
                    .and_then(GroupMessage::parse)
                    .is_some_and(|m| group_preview_matches(anchor, m.body))
                && row_preview
                    .as_ref()
                    .is_some_and(|row| row.matches(&snapshot))
        }) {
            let start = snapshot.bubble_ids.len() - count;
            let previous = binding.auto_reply_snapshots.get(recipient);
            if let Some(i) = snapshot
                .alias_before_tail(start, previous, &aliases)
                .filter(|&i| {
                    snapshot.directions[i..]
                        .iter()
                        .all(|d| d.as_deref() == Some("incoming"))
                })
            {
                let Some(question) = snapshot.group_message_at(i).map(|m| m.body.to_owned()) else {
                    return Ok(false);
                };
                snapshot.earlier_alias = Some(i);
                binding.reply_questions.insert(recipient.into(), question);
                binding.group_previews.remove(recipient);
                binding
                    .auto_reply_snapshots
                    .insert(recipient.into(), snapshot);
                return Ok(true);
            }
        }
        // A changed row is only a wake-up signal. Bind quoted text to a
        // verified sender and the current message before calling the model.
        if !(addressed || alias)
            || ((quoted || alias)
                && (first_observation
                    || snapshot.latest_sender.is_none()
                    || !preview_matches
                    || notice["mentionSender"]
                        .as_str()
                        .is_some_and(|s| Some(s) != snapshot.latest_sender.as_deref())))
        {
            binding
                .auto_reply_snapshots
                .insert(recipient.into(), snapshot);
            return Ok(false);
        }
        binding.reply_questions.insert(recipient.into(), text);
        binding
            .group_previews
            .insert(recipient.into(), preview.into());
        binding
            .auto_reply_snapshots
            .insert(recipient.into(), snapshot);
        Ok(true)
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    fn clear_group_return(&self, owner: &str, id: &str, recipient: &str) {
        let mut state = self.lock();
        if let Some(binding) = state
            .binding
            .as_mut()
            .filter(|binding| binding.belongs_to(owner, id))
        {
            binding.group_return_targets.remove(recipient);
        }
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn record_background_draft(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
        draft: Value,
    ) {
        let mut state = self.lock();
        if let Some(binding) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) {
            if binding.auto_reply.enabled
                && binding.auto_reply.background_drafts
                && binding
                    .auto_reply
                    .contacts
                    .iter()
                    .chain(&binding.auto_reply.groups)
                    .any(|contact| contact == recipient)
            {
                binding.background_drafts.insert(recipient.into(), draft);
            }
        }
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn is_auto_reply_group(&self, owner: &str, id: &str, recipient: &str) -> bool {
        self.lock().binding.as_ref().is_some_and(|binding| {
            binding.belongs_to(owner, id)
                && binding
                    .auto_reply
                    .groups
                    .iter()
                    .any(|group| group == recipient)
        })
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn preview_scope(&self, owner: &str, id: &str) -> (Vec<String>, String) {
        self.lock()
            .binding
            .as_ref()
            .filter(|b| {
                b.belongs_to(owner, id)
                    && b.auto_reply.enabled
                    && b.window.chat_read_version == Some(1)
            })
            .map(|b| {
                (
                    b.auto_reply.knowledge.clone(),
                    b.auto_reply.knowledge_mode.clone(),
                )
            })
            .unwrap_or_else(|| (vec![], "allow".into()))
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn draft_inputs(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
        background: bool,
    ) -> Result<DraftInputs, PersonaError> {
        let mut state = self.lock();
        let binding = self.connected_window(&mut state, owner, id)?;
        if !binding.auto_reply.enabled
            || (background && !binding.auto_reply.background_drafts)
            || binding.window.chat_read_version != Some(1)
            || !binding
                .auto_reply
                .contacts
                .iter()
                .chain(&binding.auto_reply.groups)
                .any(|name| name == recipient)
        {
            return Err(PersonaError::bad("请先启用该私聊的回复规则并授权读取"));
        }
        let question = binding
            .reply_questions
            .get(recipient)
            .cloned()
            .ok_or_else(|| PersonaError::bad("尚未识别到新的入站文字消息"))?;
        let group = if binding
            .auto_reply
            .groups
            .iter()
            .any(|name| name == recipient)
        {
            Some(
                binding
                    .auto_reply_snapshots
                    .get(recipient)
                    .and_then(|snapshot| snapshot.group_reply_target(&question))
                    .ok_or_else(|| PersonaError::bad("无法核对群消息"))?,
            )
        } else {
            None
        };
        let quoted_context = group
            .as_ref()
            .and_then(|target| GroupMessage::parse(&target.raw_bubble_text)?.quote)
            .map(|(author, text)| json!({"author":author, "text":text}));
        let sender = group.as_ref().and_then(|g| g.sender.as_deref());
        let (history, previous) = if group.is_some() && sender.is_none() {
            (Vec::new(), None)
        } else {
            binding.history.context(
                recipient,
                sender,
                quoted_context.as_ref(),
                binding
                    .auto_reply
                    .group_nicknames
                    .get(recipient)
                    .map(String::as_str),
            )
        };
        Ok(DraftInputs {
            history,
            forecast: super::wechat_weather::parse(&question, previous),
            question,
            quoted_context,
            knowledge: binding.auto_reply.knowledge.clone(),
            knowledge_mode: binding.auto_reply.knowledge_mode.clone(),
            group,
        })
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn group_reply_context(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
    ) -> (Option<String>, Option<String>) {
        let state = self.lock();
        let Some(binding) = state.binding.as_ref().filter(|b| b.belongs_to(owner, id)) else {
            return (None, None);
        };
        (
            binding.auto_reply.group_nicknames.get(recipient).cloned(),
            binding.group_previews.get(recipient).cloned(),
        )
    }

    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    fn consume_click(&self, state: &mut State, owner: &str, id: &str, input: &Value) -> Result<(), PersonaError> {
        use base64::Engine;
        use ring::signature::{UnparsedPublicKey, ED25519};
        let denied = || PersonaError::bad("请在桌面端重新点击微信");
        let key = self.click_key.as_deref().ok_or_else(denied)?;
        let challenge = state.connect_challenge.as_ref().ok_or_else(denied)?;
        let time = input["click"]["time"].as_i64().ok_or_else(denied)?;
        let choice = input["choice"].as_str().ok_or_else(denied)?;
        if input["windowsDirectConnectVersion"] != 1 || now_ms().abs_diff(time) > 15000
            || !(choice.is_empty() || (choice.len() == 64 && choice.bytes().all(|b| b.is_ascii_hexdigit())))
        {
            return Err(denied());
        }
        let sig = input["click"]["signature"].as_str().filter(|s| s.len() == 88).ok_or_else(denied)?;
        let signature = base64::engine::general_purpose::STANDARD.decode(sig).map_err(|_| denied())?;
        let message = format!("wechat-connect-v1\n{challenge}\n{time}\n{owner}\n{id}\n{choice}");
        UnparsedPublicKey::new(&ED25519, key).verify(message.as_bytes(), &signature).map_err(|_| denied())?;
        state.connect_challenge = None;
        Ok(())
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
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            Some("clear-wechat-cache") => {
                if !still_exists() {
                    return Err(PersonaError::bad(CHANGED));
                }
                return self.clear_wechat_cache(owner, id, input);
            }
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            Some("read-visual-chat" | "watch-visual-chat" | "stop-visual-chat") => {
                return self.visual_action(owner,id,input,still_exists).await;
            }
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            Some(action @ ("fill-windows-draft" | "fill-target-draft" | "submit-target-text")) => {
                let submit = action == "submit-target-text";
                let text = input["text"].as_str().filter(|s| {
                    !s.trim().is_empty() && s.encode_utf16().count() <= 12000
                        && !s.chars().any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
                }).ok_or_else(|| PersonaError::bad("请填写 1 到 12000 个字符的微信草稿"))?;
                if input["windowsDraftFillVersion"] != 1 || input.get("background").is_some() {
                    return Err(PersonaError::bad("请手动选择填入微信"));
                }
                let (mut op, packet) = {
                    let mut state = self.lock();
                    state.check_idle()?;
                    let b = state.binding.as_mut().filter(|b| {
                        b.belongs_to(owner, id) && !b.snapshot.expired
                            && matches!(b.snapshot.status.as_str(), PREVIEW_ONLY | "已连接")
                            && input["draftSession"].as_str() == Some(&b.draft_session)
                    }).ok_or_else(|| PersonaError::bad(CHANGED))?;
                    let mut packet = json!({"action":"fill-draft","window":b.window,"text":text});
                    if action == "fill-target-draft" || submit {
                        if input["windowsTargetDraftVersion"] != 1 || b.window.target_draft_version != Some(1) {
                            return Err(PersonaError::bad("请重新连接微信并授权切换会话和填入草稿"));
                        }
                        let invalid = || PersonaError::bad("会话已变化或无法唯一识别，请刷新列表或手动填入");
                        if input["snapshotTime"].as_i64() != Some(b.checked) {
                            return Err(invalid());
                        }
                        let name = input["recipient"].as_str().filter(|s| {
                            !s.trim().is_empty() && !s.contains(['…', '\n', '\r']) && !s.contains("...")
                        }).ok_or_else(invalid)?;
                        let mut rows = b.snapshot.rows.iter().flatten().filter(|r| r.name == name);
                        let row = rows.next().ok_or_else(invalid)?;
                        if rows.next().is_some() { return Err(invalid()); }
                        packet["action"] = json!(action);
                        packet["recipient"] = json!(row.name);
                        if b.snapshot.status == PREVIEW_ONLY {
                            let anchor = row.draft_anchor.as_ref().filter(|a| a.len() == 44).ok_or_else(invalid)?;
                            packet["draftAnchor"] = json!(anchor);
                        }
                        if submit {
                            use base64::Engine;
                            use ring::signature::{UnparsedPublicKey, ED25519};
                            let denied = || PersonaError::bad("请在桌面端核对内容后点击「直接发送」");
                            let key = self.click_key.as_deref().ok_or_else(denied)?;
                            let time = input["click"]["time"].as_i64().ok_or_else(denied)?;
                            if input["windowsSubmitTextVersion"] != 1 || b.snapshot.status != PREVIEW_ONLY
                                || time <= b.last_submit_click || now_ms().abs_diff(time) > 15000
                                || name.chars().any(char::is_control) {
                                return Err(denied());
                            }
                            let sig = input["click"]["signature"].as_str().filter(|s| s.len()==88).ok_or_else(denied)?;
                            let signature = base64::engine::general_purpose::STANDARD.decode(sig).map_err(|_| denied())?;
                            let message = format!("wechat-submit-v1\n{}\n{time}\n{owner}\n{id}\n{}\n{name}\n{text}", b.draft_session, b.checked);
                            UnparsedPublicKey::new(&ED25519,key).verify(message.as_bytes(),&signature).map_err(|_| denied())?;
                            b.last_submit_click = time;
                        }
                        // Any manual intervention takes the active conversation back.
                        b.watch = None;
                    }
                    (self.begin(&mut state, owner, id, true), packet)
                };
                if !still_exists() {
                    return Err(PersonaError::bad(CHANGED));
                }
                if submit {
                    // Once dispatched, even cancellation or timeout may mean a click was delivered.
                    let result = op.call(packet, UNKNOWN_SEND).await.unwrap_or(Value::Null);
                    return Ok(match result["state"].as_str() {
                        Some("submitted") => json!({"state":"submitted"}),
                        Some("blocked") => json!({"state":"blocked","error":result["error"]}),
                        _ => json!({"state":"unknown"}),
                    });
                }
                // Draft-only requests never delegate to send or retry.
                let result = op.call(packet, CHANGED).await?;
                return match result["state"].as_str() {
                    Some("paste-requested" | "canceled" | "filled") => Ok(json!({"state":result["state"]})),
                    _ => Err(PersonaError::bad("请在微信中核对草稿，未执行发送")),
                };
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            Some("check-group-notice") => {
                let recipient = input["recipient"]
                    .as_str()
                    .ok_or_else(|| PersonaError::bad("请选择已配置的微信群聊"))?;
                let (mut operation, window, nickname, aliases) = {
                    let mut state = self.lock();
                    let binding = self.connected_window(&mut state, owner, id)?;
                    if binding.window.chat_read_version != Some(1)
                        || !binding
                            .auto_reply
                            .groups
                            .iter()
                            .any(|group| group == recipient)
                    {
                        return Err(PersonaError::bad("请先授权读取并保存此微信群聊的规则"));
                    }
                    let window = binding.window.clone();
                    let nickname = binding.auto_reply.group_nicknames.get(recipient).cloned();
                    let aliases = binding.auto_reply.group_aliases.clone();
                    (
                        self.begin(&mut state, owner, id, false),
                        window,
                        nickname,
                        aliases,
                    )
                };
                let probe = json!({"action":"observe-group-notice","window":window,"recipient":recipient,"nickname":nickname,"groupAliases":aliases});
                let mut result = operation.call(probe.clone(), CHANGED).await?;
                if result["windowHidden"] == true && result["verified"] != true {
                    operation
                        .call(json!({"action":"wake-window","window":window}), CHANGED)
                        .await?;
                    result = operation.call(probe, CHANGED).await?;
                }
                if result["verified"] != true || result["recipient"] != recipient {
                    return Err(PersonaError::bad("无法核对指定微信群聊"));
                }
                return Ok(
                    json!({"verified":true,"groupMentionBadge":result["groupMentionBadge"],"nicknameMention":result["nicknameMention"].is_object(),"aliasMention":result["aliasMention"]==true,"groupOpen":result["groupOpen"]}),
                );
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            Some("check-auto-reply") => {
                let recipient = input["recipient"]
                    .as_str()
                    .ok_or_else(|| PersonaError::bad("请选择要检查的微信会话"))?;
                let (mut operation, window) = {
                    let mut state = self.lock();
                    let binding = self.connected_window(&mut state, owner, id)?;
                    let rules = &binding.auto_reply;
                    if !rules
                        .contacts
                        .iter()
                        .chain(&rules.groups)
                        .any(|name| name == recipient)
                    {
                        return Err(PersonaError::bad("请先保存此微信会话的自动回复规则"));
                    }
                    if binding.window.chat_read_version != Some(1) {
                        return Err(PersonaError::bad("请先授权读取指定微信会话"));
                    }
                    let window = binding.window.clone();
                    (
                        self.begin(&mut state, owner, id, input["background"] == true),
                        window,
                    )
                };
                let mut result = operation
                    .call(
                        json!({"action":"observe-chat","window":window,"recipient":recipient,"background":input["background"] == true}),
                        CHANGED,
                    )
                    .await?;
                if result["windowHidden"] == true
                    && (input["background"] == true || result["verified"] != true)
                {
                    let wake = if input["background"] == true {
                        self.consume_hidden_wake(owner, id, recipient, &result)
                    } else {
                        true
                    };
                    if !wake {
                        return Ok(json!({
                            "verified": true,
                            "windowHidden": true,
                            "newIncomingCount": 0,
                            "draftAvailable": false
                        }));
                    }
                    let packet = json!({"action":"wake-window","window":window});
                    if input["background"] == true {
                        operation.automatic_open(packet).await?;
                    } else {
                        operation.call(packet, CHANGED).await?;
                    }
                    result = operation
                        .call(
                            json!({"action":"observe-chat","window":window,"recipient":recipient,"background":input["background"] == true}),
                            CHANGED,
                        )
                        .await?;
                }
                if input["background"] == true && result["verified"] == true {
                    self.observed_visible(owner, id);
                    let mut state = self.lock();
                    Self::note_wake(&mut state, &result);
                }
                let invalid = || PersonaError::bad("无法核对指定微信会话");
                if result["verified"] != true || result["recipient"] != recipient {
                    return Err(invalid());
                }
                let snapshot: ReplySnapshot =
                    serde_json::from_value(result).map_err(|_| invalid())?;
                if !snapshot.is_consistent() {
                    return Err(invalid());
                }
                let mut state = self.lock();
                let binding = state
                    .binding
                    .as_mut()
                    .filter(|binding| binding.belongs_to(owner, id))
                    .ok_or_else(invalid)?;
                let rules = &binding.auto_reply;
                if !rules
                    .contacts
                    .iter()
                    .chain(&rules.groups)
                    .any(|name| name == recipient)
                {
                    return Err(invalid());
                }
                // An owner can explicitly recheck an already visible question
                // after restarting the helper. Ordinary polling never replays it.
                if let Some(expected) = input["reviewQuestion"].as_str() {
                    let latest = snapshot.questions.last().and_then(Option::as_deref);
                    if !rules.enabled
                        || !rules.contacts.iter().any(|name| name == recipient)
                        || latest != Some(expected)
                    {
                        return Err(PersonaError::bad(
                            "未核实当前会话最后一条入站问题与指定原文一致",
                        ));
                    }
                    let count = snapshot.bubble_ids.len();
                    binding
                        .reply_questions
                        .insert(recipient.into(), expected.into());
                    binding
                        .auto_reply_snapshots
                        .insert(recipient.into(), snapshot);
                    return Ok(json!({"verified":true,"visibleCount":count,"draftAvailable":true}));
                }
                if rules.groups.iter().any(|group| group == recipient) {
                    return Ok(json!({
                        "verified":true,
                        "visibleCount":snapshot.bubble_ids.len(),
                        "groupMentionBadge":snapshot.group_mention_badge
                    }));
                }
                let previous = binding.auto_reply_snapshots.get(recipient);
                let Some(new_incoming) = snapshot.new_incoming(previous) else {
                    return Ok(
                        json!({"verified":true,"visibleCount":snapshot.bubble_ids.len(),"waitingForDirection":true}),
                    );
                };
                let base = previous.is_none();
                if rules.enabled && rules.contacts.iter().any(|name| name == recipient) {
                    if let Some(question) = new_incoming
                        .iter()
                        .rev()
                        .find_map(|&i| snapshot.questions[i].clone())
                    {
                        binding.reply_questions.insert(recipient.into(), question);
                    }
                }
                let has_draft_input = binding.reply_questions.contains_key(recipient);
                let count = snapshot.bubble_ids.len();
                binding
                    .auto_reply_snapshots
                    .insert(recipient.into(), snapshot);
                return Ok(
                    json!({"verified":true,"visibleCount":count,"newIncomingCount":new_incoming.len(),"baselineCreated":base,"draftAvailable":has_draft_input}),
                );
            }
            Some("set-auto-reply") => {
                let settings = AutoReplySettings::from_request(&input["settings"])?;
                #[cfg(all(windows, not(target_vendor = "win7")))]
                let mut settings = settings;
                #[cfg(all(windows, not(target_vendor = "win7")))]
                let mut baseline_operation = {
                    let mut state = self.lock();
                    // The user must be able to turn off automation during a
                    // long typing pause. No native operation is in progress
                    // here, and disabling takes no new reservation.
                    let stopping = !settings.enabled || !settings.background_drafts;
                    let binding = if stopping
                        && state.pending.as_ref().is_some_and(|p| {
                            p.waiting_for_keyboard && p.owner == owner && p.id == id
                        }) {
                        self.ensure_native(&mut state)?;
                        Self::authorized_window(&state, owner, id)?
                    } else {
                        self.connected_window(&mut state, owner, id)?
                    };
                    // Older clients cannot edit aliases. Only an explicit [] clears them.
                    if input["settings"].get("groupAliases").is_none() {
                        settings
                            .group_aliases
                            .clone_from(&binding.auto_reply.group_aliases);
                    }
                    if settings.enabled
                        && settings.background_drafts
                        && (!settings.groups.is_empty() || !settings.contacts.is_empty())
                        && binding.window.chat_read_version == Some(1)
                    {
                        let window = binding.window.clone();
                        Some((self.begin(&mut state, owner, id, true), window))
                    } else {
                        None
                    }
                };
                #[cfg(all(windows, not(target_vendor = "win7")))]
                let mut baselines = std::collections::HashMap::new();
                #[cfg(all(windows, not(target_vendor = "win7")))]
                let mut open_snapshots = std::collections::HashMap::new();
                #[cfg(all(windows, not(target_vendor = "win7")))]
                let mut private_rows = std::collections::HashMap::new();
                #[cfg(all(windows, not(target_vendor = "win7")))]
                let mut private_scanned = false;
                #[cfg(all(windows, not(target_vendor = "win7")))]
                if let Some((operation, window)) = baseline_operation.as_mut() {
                    if !settings.contacts.is_empty() {
                        // Seed all visible private rows at save time without switching chats.
                        if let Ok(v) = operation.call(json!({"action":"observe-private-state","window":window,"contacts":settings.contacts}), CHANGED).await {
                            private_scanned = v["verified"] == true;
                            private::seed(&v, &settings.contacts, &mut private_rows, &mut open_snapshots);
                        }
                    }
                    for group in &settings.groups {
                        let notice = operation
                            .call(
                                json!({"action":"observe-group-notice","window":window,"recipient":group,"nickname":settings.group_nicknames.get(group),"groupAliases":settings.group_aliases}),
                                CHANGED,
                            )
                            .await;
                        if let Ok(notice) = notice {
                            if notice["verified"] == true && notice["recipient"] == *group {
                                // An unread @ already on screen is still a question.
                                // Do not snapshot or baseline it, or the first tick skips it.
                                let unread_mention = (notice["rowUnread"] == true
                                    && notice["nicknameMention"].is_object())
                                    || notice["mentionPreview"].is_string()
                                    || notice["groupMentionBadge"]
                                        .as_u64()
                                        .is_some_and(|count| (1..=20).contains(&count));
                                if unread_mention {
                                    continue;
                                }
                                if notice["groupOpen"] == true
                                    && (settings.group_nicknames.contains_key(group)
                                        || !settings.group_aliases.is_empty())
                                {
                                    let observed = operation.call(json!({"action":"observe-chat","window":window,"recipient":group}), CHANGED).await?;
                                    if observed["verified"] != true
                                        || observed["recipient"] != *group
                                    {
                                        return Err(PersonaError::bad(
                                            "保存前无法确认已打开的群聊",
                                        ));
                                    }
                                    let snapshot: ReplySnapshot = serde_json::from_value(observed)
                                        .map_err(|_| {
                                            PersonaError::bad("无法记录已打开群聊的消息位置")
                                        })?;
                                    if !snapshot.is_group || !snapshot.is_consistent() {
                                        return Err(PersonaError::bad(
                                            "无法记录已打开群聊的消息位置",
                                        ));
                                    }
                                    // Retain only the legacy first-tick exception for
                                    // explicit mentions, never an existing quote.
                                    if !snapshot.latest_group_message().is_some_and(|m| {
                                        m.quote.is_none()
                                            && m.addressed_to(
                                                settings
                                                    .group_nicknames
                                                    .get(group)
                                                    .map(String::as_str),
                                                0,
                                            )
                                    }) {
                                        open_snapshots.insert(group.clone(), snapshot);
                                    }
                                } else if notice["groupOpen"] == true {
                                    let parked = operation
                                        .call(
                                            json!({
                                                "action":"open-group-chat","window":window,
                                                "recipient":"文件传输助手","ifCurrent":group
                                            }),
                                            CHANGED,
                                        )
                                        .await?;
                                    if parked["verified"] != true
                                        || parked["recipient"] != "文件传输助手"
                                    {
                                        return Err(PersonaError::bad(
                                            "微信仍在监听群，请切到其他会话后保存规则",
                                        ));
                                    }
                                }
                                let mut baseline = GroupNoticeBaseline::from_notice(&notice);
                                baseline.pending = None;
                                baselines.insert(group.clone(), baseline);
                            }
                        }
                    }
                }
                let mut state = self.lock();
                self.ensure_native(&mut state)?;
                #[cfg(all(windows, not(target_vendor = "win7")))]
                if baseline_operation.is_some()
                    && state
                        .pending
                        .as_ref()
                        .is_none_or(|pending| pending.cancel.is_none())
                {
                    return Err(PersonaError::bad(CHANGED));
                }
                let binding = state
                    .binding
                    .as_mut()
                    .filter(|binding| binding.belongs_to(owner, id) && !binding.snapshot.expired)
                    .ok_or_else(|| PersonaError::bad("请先连接当前分身的 Windows 微信"))?;
                if settings.background_send
                    && (binding.window.send_mode.as_deref() != Some("session")
                        || binding.window.chat_read_version != Some(1))
                {
                    return Err(PersonaError::bad(
                        "启用自动发送前，请授权微信读取和本次连接直接发送",
                    ));
                }
                #[cfg(all(windows, not(target_vendor = "win7")))]
                if baseline_operation.is_some() {
                    if binding.typing.is_none() {
                        binding.typing = Some((self.start_typing)().ok_or_else(|| {
                            PersonaError::bad("无法启用微信打字保护，请重新开启自动回复")
                        })?);
                    }
                } else {
                    binding.typing = None;
                }
                binding.auto_reply = settings;
                #[cfg(all(windows, not(target_vendor = "win7")))]
                {
                    binding
                        .alerts
                        .configure(&binding.window, &binding.auto_reply);
                    binding.focused_group = open_snapshots
                        .iter()
                        .find(|(name, snap)| {
                            snap.is_group
                                && (binding.auto_reply.group_nicknames.contains_key(*name)
                                    || !binding.auto_reply.group_aliases.is_empty())
                        })
                        .map(|(name, _)| name.clone());
                    binding.auto_reply_snapshots = open_snapshots;
                    binding.private_rows = private_rows;
                    binding.private_pending.clear();
                    binding.private_scanned = private_scanned;
                    binding.reply_questions.clear();
                    binding.group_previews.clear();
                    binding.background_drafts.clear();
                    binding.history = Default::default();
                    binding.group_notice_baselines = baselines;
                    binding.group_return_targets.clear();
                }
                state.cancel(owner, id, true);
                return Ok(self.view_locked(&mut state, owner, id));
            }
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            Some("connect-windows-direct") => true,
            Some("connect-windows") if !self.mac => true,
            Some(
                "directory-sync" | "directory-stop" | "directory-read" | "directory-resume"
                | "directory-send",
            ) if !self.mac => {
                if !still_exists() {
                    return Err(PersonaError::bad(CHANGED));
                }
                return self.directory_request(owner, id, input).await;
            }
            Some("check-windows") => false,
            Some("unbind" | "revoke-windows-send") => {
                let mut state = self.lock();
                let revoke = input["action"] == "revoke-windows-send";
                if let Some(binding) = state.binding.as_mut().filter(|b| b.belongs_to(owner, id)) {
                    if revoke {
                        binding.window.confirm();
                        binding.auto_reply.background_send = false;
                        #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
                        { binding.watch = None; }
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
                ));
            }
        };
        let (mut op, current_window) = {
            let mut state = self.lock();
            state.check_idle()?;
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            if input["action"] == "connect-windows-direct" {
                self.consume_click(&mut state, owner, id, input)?;
                if state.binding.as_ref().is_some_and(|b| !b.snapshot.expired) {
                    return Ok(self.view_locked(&mut state, owner, id));
                }
            }
            let window = match &state.binding {
                Some(b) if !b.belongs_to(owner, id) => return Err(PersonaError::bad(OTHER)),
                Some(b) if !select && b.snapshot.expired => {
                    return Ok(self.view_locked(&mut state, owner, id));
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
        let mut window = if input["action"] == "connect-windows-direct" {
            // Discovery returns only signed-client candidates. Never accept an HWND
            // or permission bits supplied by the browser.
            let result = op.call(json!({"action":"discover"}), CHANGED).await?;
            let candidates = result["windows"].as_array().ok_or_else(|| PersonaError::bad(CHANGED))?;
            let mut choices = Vec::new();
            let mut selected = None;
            for entry in candidates {
                let mut window = Window::from_selection(entry.clone(), false, false)?;
                let key = super::util::sha256_hex(&[window.pid.to_string().as_bytes(), b":",
                    window.hwnd.as_bytes(), b":", window.started.as_bytes()]);
                choices.push(json!({"key":key,"minimized":entry["minimized"] == true}));
                if input["choice"] == key || (input["choice"] == "" && candidates.len() == 1) {
                    window.draft_only = true;
                    window.target_draft_version = Some(1);
                    selected = Some(window);
                }
            }
            let Some(window) = selected else {
                let mut state = self.lock();
                let mut view = self.view_locked(&mut state, owner, id);
                view["windowChoices"] = json!(choices);
                return Ok(view);
            };
            window
        } else if select {
            let offered = input["sendGrantVersion"].as_u64() == Some(1);
            let offer_read = input["chatReadVersion"].as_u64() == Some(1);
            let offer_images = offer_read && input["imagePreviewVersion"] == 1;
            let offer_target = cfg!(all(windows, not(target_vendor = "win7"))) && input["windowsTargetDraftVersion"] == 1;
            let offer_history =
                offer_read && input["directoryVersion"] == 1 && input["historyVersion"] == 2;
            let result = op
                .call(
                    json!({"action":"select","persona":id,"offerSessionSend":offered,"offerChatRead":offer_read,
                        "offerTargetDraft":offer_target,"offerImagePreview":offer_images,"offerHistory":offer_history}),
                    CHANGED,
                )
                .await?;
            let mut window = Window::from_selection(result, offered, offer_read)?;
            window.target_draft_version = window.target_draft_version.filter(|v| offer_target && *v == 1);
            window.image_preview &= offer_images && window.chat_read_version == Some(1);
            window.history &= offer_history && window.chat_read_version == Some(1);
            window
        } else {
            current_window.expect("checked above")
        };
        let read = op
            .call(
                json!({"action":"read","window":window,"directory":input["directoryVersion"]==1}),
                CHANGED,
            )
            .await;
        let snapshot: Snapshot = read
            .and_then(|v| {
                serde_json::from_value(v)
                    .map_err(|_| PersonaError::bad("微信窗口识别结果无效，请刷新重试。"))
            })
            .unwrap_or_else(|error| Snapshot {
                status: if self.mac {
                    error.message
                } else {
                    "暂时无法读取所选微信窗口，请打开微信主窗口后重新检查".into()
                },
                expired: false,
                rows: None,
                notice: None,
            });
        if snapshot.expired || snapshot.status == PREVIEW_ONLY {
            window.confirm();
            window.chat_read_version = None;
            window.image_preview = false;
            window.history = false;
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
        if let Some(binding) = state
            .binding
            .as_mut()
            .filter(|binding| !select && binding.belongs_to(owner, id) && !snapshot.expired)
        {
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            if let Some(w) = &binding.watch {
                if !w.matches(&snapshot) { binding.watch=None; }
            }
            if snapshot.status == PREVIEW_ONLY {
                binding.window = window;
                binding.recent_recipient = None;
                binding.auto_reply.enabled = false;
                binding.auto_reply.background_send = false;
                #[cfg(all(windows, not(target_vendor = "win7")))]
                {
                    binding.alerts = Default::default();
                    binding.typing = None;
                }
            }
            if input["directoryVersion"] == 1 {
                if let Some(rows) = &snapshot.rows {
                    binding.directory.refresh_visible(rows);
                }
            }
            binding.snapshot = snapshot;
            binding.checked = now_ms();
            binding.directory.cache_revision = uuid::Uuid::new_v4();
            return Ok(self.view_locked(&mut state, owner, id));
        }
        state.binding = Some(Binding {
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            draft_session: uuid::Uuid::new_v4().to_string(),
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            last_submit_click: 0,
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            watch: None,
            directory: Default::default(),
            owner: owner.into(),
            id: id.into(),
            window,
            snapshot,
            checked: now_ms(),
            recent_recipient: None,
            auto_reply: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            auto_reply_snapshots: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            reply_questions: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            private_rows: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            private_pending: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            private_scanned: false,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            group_previews: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            group_notice_baselines: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            focused_group: None,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            group_return_targets: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            alerts: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            typing: None,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            background_drafts: Default::default(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            history: Default::default(),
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
        Self::authorized_window(state, owner, id)
    }

    fn authorized_window<'a>(
        state: &'a State,
        owner: &str,
        id: &str,
    ) -> Result<&'a Binding, PersonaError> {
        let binding = state
            .binding
            .as_ref()
            .ok_or_else(|| PersonaError::bad("请在该分身的微信面板连接账号"))?;
        if !binding.belongs_to(owner, id) {
            return Err(PersonaError::bad(OTHER));
        }
        if binding.window.draft_only {
            return Err(PersonaError::bad("快捷连接仅支持预览和填入草稿，请在微信中手动发送"));
        }
        if binding.snapshot.status == PREVIEW_ONLY {
            return Err(PersonaError::bad("微信当前仅可预览会话，无法核对聊天控件，请恢复无障碍支持后重新连接"));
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

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) async fn send_background_reply(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
        expected: &DraftInputs,
        text: &str,
    ) -> Result<Option<String>, PersonaError> {
        if text.trim().is_empty() || text.encode_utf16().count() > 12000 {
            return Ok(None);
        }
        let (mut operation, window, transcript_id, bubble_id, alias) = {
            let mut state = self.lock();
            let binding = self.connected_window(&mut state, owner, id)?;
            let rules = &binding.auto_reply;
            if !rules.enabled
                || !rules.background_drafts
                || !rules.background_send
                || self.paused(owner, id, recipient)
                || binding.window.send_mode.as_deref() != Some("session")
                || binding.window.chat_read_version != Some(1)
                || !rules
                    .contacts
                    .iter()
                    .chain(&rules.groups)
                    .any(|name| name == recipient)
                || binding.reply_questions.get(recipient) != Some(&expected.question)
                || rules.knowledge != expected.knowledge
                || rules.knowledge_mode != expected.knowledge_mode
                || rules.groups.iter().any(|name| name == recipient) != expected.group.is_some()
            {
                return Ok(None);
            }
            let Some(snapshot) = binding.auto_reply_snapshots.get(recipient) else {
                return Ok(None);
            };
            let transcript_id = snapshot.transcript_id.clone();
            let alias = expected.group.is_some()
                && contains_alias(&expected.question, &rules.group_aliases);
            let bubble_id = if let Some(target) = &expected.group {
                if snapshot.group_reply_target(&expected.question).as_ref() != Some(target)
                    || (target.sender.is_none() && (!alias || snapshot.earlier_alias.is_none()))
                {
                    return Ok(None);
                }
                target.bubble_id.clone()
            } else {
                if snapshot.questions.last().and_then(Option::as_ref) != Some(&expected.question) {
                    return Ok(None);
                }
                let Some(id) = snapshot.bubble_ids.last() else {
                    return Ok(None);
                };
                id.clone()
            };
            let window = binding.window.clone();
            let binding = state.binding.as_mut().expect("verified binding");
            // Consume this question before native input so a missing receipt cannot
            // authorize a duplicate. Enabling auto-reply must not turn later sends off.
            binding.reply_questions.remove(recipient);
            binding.group_previews.remove(recipient);
            let operation = self.begin(&mut state, owner, id, true);
            (operation, window, transcript_id, bubble_id, alias)
        };
        let (receipt, earlier, plain) = loop {
            let signal = operation.wait_for_keyboard().await?;
            let live = operation
                .call(
                    json!({"action":"observe-chat","window":window,"recipient":recipient}),
                    CHANGED,
                )
                .await?;
            if live["verified"] != true || live["recipient"] != recipient {
                return Ok(None);
            }
            let Ok(mut live) = serde_json::from_value::<ReplySnapshot>(live) else {
                return Ok(None);
            };
            if !live.is_consistent() || live.transcript_id != transcript_id {
                return Ok(None);
            }
            let Some(index) = live.bubble_ids.iter().position(|id| id == &bubble_id) else {
                return Ok(None);
            };
            let earlier = index + 1 < live.bubble_ids.len();
            let raw = expected
                .group
                .as_ref()
                .map_or(&expected.question, |target| &target.raw_bubble_text);
            if (earlier && !alias)
                || live.questions[index].as_ref() != Some(raw)
                || expected.group.as_ref().is_some_and(|target| {
                    !live.is_group
                        || (target.sender.is_none() && !earlier)
                        || (!earlier
                            && live
                                .latest_sender
                                .as_ref()
                                .is_some_and(|sender| Some(sender) != target.sender.as_ref()))
                })
            {
                return Ok(None);
            }
            if (expected.quoted_context.is_some() || alias)
                && live.latest_sender.is_some()
                && live.directions[index..].iter().any(Option::is_none)
            {
                let Ok(Some(visible)) = operation
                    .recheck_covered_quote(&window, recipient, &live)
                    .await
                else {
                    return Ok(None);
                };
                if visible.bubble_ids != live.bubble_ids
                    || visible.questions[index].as_ref() != Some(raw)
                {
                    return Ok(None);
                }
                live = visible;
            }
            // The plain packet stays compatible with the original text-mention path.
            // Only the embedded sender may choose between the two before button-down.
            let mut packet = json!({
                "action":"send","window":window,"recipient":recipient,"text":text,
                "stayInChat":true,"background":true,"typingEvent":signal.name
            });
            let plain = if let Some(target) = &expected.group {
                if live.directions[index..]
                    .iter()
                    .any(|d| d.as_deref() != Some("incoming"))
                {
                    return Ok(None);
                }
                packet["quote"] = json!({
                    "transcriptId":transcript_id,"bubbleId":bubble_id,
                    "sender":target.sender,"question":expected.question,"body":text
                });
                if target.raw_bubble_text != expected.question {
                    packet["quote"]["rawBubbleText"] = json!(target.raw_bubble_text);
                }
                if earlier {
                    // Never fall back to an @ using the newer message's author.
                    packet["quote"]["requireNative"] = json!(true);
                    packet["quote"]["tailBubbleId"] = json!(live.bubble_ids.last());
                    text.to_owned()
                } else {
                    let Some(sender) = target.sender.as_deref() else {
                        return Ok(None);
                    };
                    let fallback = format!("@{sender} {text}");
                    if fallback.encode_utf16().count() > 12000 {
                        return Ok(None);
                    }
                    fallback
                }
            } else {
                text.to_owned()
            };
            packet["text"] = json!(plain);
            if signal.busy() {
                continue;
            }
            let receipt = operation.call(packet, UNKNOWN_SEND).await?;
            if typing::deferred(&receipt) {
                if receipt["manualReview"] == true {
                    return Ok(None);
                }
                // No button-down, menu or draft. Re-read the actual conversation
                // before trying again, even if typing stopped while IPC completed.
                continue;
            }
            break (receipt, earlier, plain);
        };
        if expected.group.is_some() && receipt["notSent"] == true && receipt["verified"] == false {
            return Ok(None);
        }
        let verified_sender = if earlier {
            let sender = receipt["quotedSender"].as_str().filter(|s| {
                !s.is_empty()
                    && s.trim() == *s
                    && s.encode_utf16().count() <= 100
                    && !s.chars().any(char::is_control)
            });
            if sender.is_none()
                || receipt["quotedBubbleId"] != json!(bubble_id)
                || expected
                    .group
                    .as_ref()
                    .and_then(|t| t.sender.as_deref())
                    .is_some_and(|s| Some(s) != sender)
            {
                return Err(PersonaError::bad(UNKNOWN_SEND));
            }
            sender.map(str::to_owned)
        } else {
            expected.group.as_ref().and_then(|g| g.sender.clone())
        };
        let sent = match (receipt.get("quotedBubbleId"), &expected.group) {
            (None, _) => plain,
            (Some(id), Some(_)) if id == &json!(bubble_id) => text.to_owned(),
            _ => return Err(PersonaError::bad(UNKNOWN_SEND)),
        };
        if receipt["verified"] != true
            || receipt["recipient"] != recipient
            || receipt["text"] != sent
        {
            return Err(PersonaError::bad(UNKNOWN_SEND));
        }
        // Only a verified send can establish a topic for a subsequent lookup.
        let mut state = self.lock();
        if let Some(binding) = state
            .binding
            .as_mut()
            .filter(|b| b.belongs_to(owner, id) && b.auto_reply.enabled)
        {
            binding.history.record(
                recipient,
                verified_sender,
                &expected.question,
                &sent,
                expected.forecast.clone(),
            );
        }
        Ok(Some(sent))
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
