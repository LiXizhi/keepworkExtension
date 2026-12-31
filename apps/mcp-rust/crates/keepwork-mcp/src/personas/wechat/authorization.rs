#[derive(Clone, Deserialize, Serialize)]
struct Window {
    #[serde(skip)]
    draft_only: bool,
    #[serde(rename = "accessibilityOnly", skip_deserializing, skip_serializing_if = "Option::is_none")]
    accessibility_only: Option<bool>,
    // Native-only capture mode. Keep avatar checks in the same color space.
    #[serde(rename = "displayCrop", skip_deserializing, skip_serializing_if = "Option::is_none")]
    display_crop: Option<bool>,
    #[serde(rename = "systemCapture", skip_deserializing, skip_serializing_if = "Option::is_none")]
    system_capture: Option<bool>,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unified: bool,
    #[serde(rename = "ocrFallback", default, skip_serializing_if = "std::ops::Not::not")]
    ocr_fallback: bool,
    // Returned only by the native picker. Never copy this into a client view.
    #[cfg(all(windows, not(target_vendor = "win7")))]
    #[serde(rename = "localHistoryAccount", default, skip_serializing)]
    local_history_account: Option<String>,
}

impl Window {
    fn from_selection(value: Value, offered: bool, offer_read: bool) -> Result<Self, PersonaError> {
        let invalid = || PersonaError::bad("微信窗口已变化，请重新选择");
        let mut window: Self = serde_json::from_value(value).map_err(|_| invalid())?;
        let positive = |value: &str| {
            value.len() <= 20
                && value.bytes().all(|byte| byte.is_ascii_digit())
                && value.parse::<u64>().is_ok_and(|window_id| window_id > 0)
        };
        if window.pid == 0 || !positive(&window.hwnd) || !positive(&window.started) {
            return Err(invalid());
        }
        if !offered || window.send_mode.as_deref() != Some("session") {
            window.confirm();
        }
        window.chat_read_version = window.chat_read_version.filter(|version| offer_read && *version == 1);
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
    #[cfg(all(windows, not(target_vendor = "win7")))]
    history_preview: Option<directory::HistoryPreview>,
#[cfg(all(windows, not(target_vendor = "win7")))]
    inbox_poll: bool,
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
#[cfg(all(windows, not(target_vendor = "win7")))]
    inbox: Option<inbox::Inbox>,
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
        if let Some(pending) = self
            .pending
            .as_mut()
            .filter(|pending| pending.owner == owner && pending.id == id && (!revoke_only || pending.cancel_on_revoke))
        {
            if let Some(sender) = pending.cancel.take() {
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
            .and_then(|binding| binding.typing.as_ref())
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
    #[cfg(all(windows, not(target_vendor = "win7")))]
    inbox_gate: tokio::sync::RwLock<()>,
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
            #[cfg(all(windows, not(target_vendor = "win7")))]
            inbox_gate: Default::default(),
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
            state: Mutex::new(State {
                #[cfg(all(windows, not(target_vendor = "win7")))]
                inbox: inbox::Inbox::load(dir),
                ..Default::default()
            }),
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
            #[cfg(all(windows, not(target_vendor = "win7")))]
            history_preview: None,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            inbox_poll: false,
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
            .filter(|binding| binding.belongs_to(owner, id))?
            .focused_group
            .clone()
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn focused_private(&self, owner: &str, id: &str) -> Option<String> {
        let state = self.lock();
        let binding = state.binding.as_ref().filter(|binding| binding.belongs_to(owner, id))?;
        let name = binding.directory.focused_private.clone().or_else(|| binding.recent_recipient.clone())?;
        binding
            .auto_reply
            .contacts
            .iter()
            .any(|contact| contact == &name)
            .then_some(name)
    }

    pub(super) fn recent_recipient(&self, owner: &str, id: &str) -> Option<String> {
        let mut state = self.lock();
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if let Some(inbox) = &state.inbox {
            return inbox.recent(owner, id);
        }
        self.connected_window(&mut state, owner, id)
            .ok()?
            .recent_recipient
            .clone()
    }

    fn remember_recipient(&self, owner: &str, id: &str, name: &str) {
        let mut state = self.lock();
        if let Some(binding) = state.binding.as_mut().filter(|binding| binding.belongs_to(owner, id)) {
            binding.recent_recipient = Some(name.into());
        }
    }

    fn view_locked(&self, state: &mut State, owner: &str, id: &str) -> Value {
        #[cfg(all(windows, not(target_vendor = "win7")))]
        {
            let mut view = self.connection_view(state, owner, id);
            if state.inbox.is_none() {
                self.local_view(owner, id, &mut view);
            }
            view
        }
        #[cfg(not(all(windows, not(target_vendor = "win7"))))]
        self.connection_view(state, owner, id)
    }

    fn connection_view(&self, state: &mut State, owner: &str, id: &str) -> Value {
        let mut view = json!({"enabled": false, "status": "未绑定",
            "machine": gethostname::gethostname().to_string_lossy()});
        if !(self.available)() {
            return view;
        }
        if self.legacy_binding(state) {
            view["status"] = json!(LEGACY);
            return view;
        }
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if let Some(inbox) = &state.inbox {
            return inbox.view(owner, id, view);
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
            view["macScreenshotOcrVersion"] = json!(1);
            view["macSystemCaptureVersion"] = json!(1);
            #[cfg(target_os="macos")]
            if self.click_key.is_some() {
                view["macAccessibilityReadVersion"] = json!(1);
            }
        } else {
            view["windowsDirectoryVersion"] = json!(1);
            if !wechat_native::uia_only() {
                view["windowsImagePreviewVersion"] = json!(1);
                view["windowsSendGrantVersion"] = json!(1);
            }
            view["windowsConnectVersion"] = json!(1);
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if !wechat_native::uia_only() {
                view["windowsUnifiedConnectVersion"] = json!(1);
                view["windowsWebFallbackVersion"] = json!(1);
            }
            view["windowsChatReadVersion"] = json!(1);
            view["windowsHistoryVersion"] = json!(2);
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if wechat_native::ocr_available() {
                view["windowsOcrInboxVersion"] = json!(1);
            }
        }
        #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
        if !wechat_native::uia_only() {
            view["windowsTargetDraftVersion"] = json!(1);
            if self.click_key.is_some() && state.binding.as_ref().is_none_or(|b| b.snapshot.expired) {
                view["windowsDirectConnectVersion"] = json!(1);
                view["connectChallenge"] = json!(state.connect_challenge
                    .get_or_insert_with(|| uuid::Uuid::new_v4().to_string()));
            }
        }
        #[cfg(any(target_os="macos", all(windows, not(target_vendor = "win7"))))]
        if let Some(b) = state.binding.as_ref().filter(|b| b.window.accessibility_only == Some(true) && !b.snapshot.expired) {
            view["connectionMode"] = json!("macos");
            view["accessibilityOnly"] = json!(true);
            view["status"] = json!(b.snapshot.status);
            view["last"] = json!(b.checked);
            view["rows"] = json!(b.snapshot.rows);
            if b.snapshot.status == PREVIEW_ONLY && self.click_key.is_some() {
                view["draftSession"] = json!(b.draft_session);
                view["visualChatVersion"] = json!(1);
            }
            return view;
        }
        // Targeted drafting has its own native grant. Never infer it from send/read.
        #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
        if let Some(b) = state.binding.as_ref().filter(|b| {
            !b.snapshot.expired && matches!(b.snapshot.status.as_str(), PREVIEW_ONLY | "已连接")
        }) {
            if !wechat_native::uia_only() {
                view["windowsDraftFillVersion"] = json!(1);
            }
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
        if !wechat_native::uia_only() {
            view["windowsAutoReplySettingsVersion"] = json!(1);
        }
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
            if binding.window.unified && !snapshot.expired {
                view["windowsOcrFallbackAllowed"] = json!(binding.window.ocr_fallback);
                if snapshot.status == "已连接" {
                    view["windowsReadMethod"] = json!("uia");
                }
            }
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
                        #[cfg(all(windows, not(target_vendor = "win7")))]
                        if !self.mac && !wechat_native::uia_only() {
                            view["windowsChatMediaVersion"] = json!(1);
                            view["windowsAutoMediaVersion"] = json!(1);
                            view["windowsImageCacheVersion"] = json!(1);
                            if self.click_key.is_some() {
                                view["windowsImageOpenVersion"] = json!(1);
                                if binding.window.history {
                                    view["windowsImageSwitchVersion"] = json!(1);
                                    view["windowsImageFetchVersion"] = json!(1);
                                    view["windowsImageFetchForegroundVersion"] = json!(1);
                                }
                            }
                        }
                    }
                    if binding.window.history {
                        view["windowsHistoryGranted"] = json!(true);
                        #[cfg(all(windows, not(target_vendor = "win7")))]
                        if !self.mac && !wechat_native::uia_only() && snapshot.status == "已连接" && !binding.window.draft_only {
                            view["windowsChatRefreshVersion"] = json!(1);
                            view["windowsChatFollowVersion"] = json!(1);
                            view["windowsHistoryPreviewVersion"] = json!(1);
                        }
                    }
                }
                view["windowsSendMode"] = json!(binding.window.send_mode);
                if snapshot.status == "已连接" {
                    if !wechat_native::uia_only() {
                        view["windowsSendVersion"] = json!(1);
                    }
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
            Self::other_grant(&state, owner, id)?.0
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
        let (current, previous) = Self::other_grant(&state, owner, id)?;
        if current != grant {
            return Err(PersonaError::bad(CHANGED));
        }
        #[cfg(not(target_vendor = "win7"))]
        {
            if let Some(b) = state.binding.as_ref() {
                self.forget_history_access(&b.owner, &b.id)?;
            }
            if let Some(b) = state.inbox.as_ref() {
                b.revoke_local_access()?;
            }
        }
        #[cfg(not(target_vendor = "win7"))]
        if let Some(inbox) = &state.inbox {
            inbox.revoke()?;
            state.inbox = None;
        }
        state.binding = None;
        #[cfg(not(target_vendor = "win7"))]
        { state.connect_challenge = None; }
        Ok((self.view_locked(&mut state, owner, id), previous))
    }

    #[cfg(windows)]
    fn other_grant(state: &State, owner: &str, id: &str) -> Result<(String, String), PersonaError> {
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if let Some(inbox) = state.inbox.as_ref().filter(|b| !b.belongs_to(owner, id)) {
            return Ok((inbox.session.clone(), inbox.owner().into()));
        }
        state.binding.as_ref().filter(|b| !b.belongs_to(owner, id))
            .map(|b| (b.directory.id.clone(), b.owner.clone()))
            .ok_or_else(|| PersonaError::bad(CHANGED))
    }

    pub(crate) fn remove(&self, owner: &str, id: &str) -> Result<(), PersonaError> {
        let mut state = self.lock();
        state.cancel(owner, id, false);
        #[cfg(all(windows, not(target_vendor = "win7")))]
        self.forget_history_access(owner, id)?;
#[cfg(all(windows, not(target_vendor = "win7")))]
        if let Some(inbox) = state.inbox.as_ref().filter(|b| b.belongs_to(owner, id)) {
            inbox.revoke()?;
            state.inbox = None;
        }
        if state
            .binding
            .as_ref()
            .is_some_and(|binding| binding.belongs_to(owner, id))
        {
            state.binding = None;
        }
        Ok(())
    }

}
