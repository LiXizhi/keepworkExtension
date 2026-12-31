//! User-initiated actions in the WeChat conversation directory.
//! A row key is valid only inside a single window grant and is rechecked natively.
use super::*;
use std::collections::{HashMap, HashSet};

#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) struct HistoryPreview {
    request: String,
    row: String,
    page: std::sync::Arc<std::sync::OnceLock<Value>>,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl PersonaWechat {
    // This lookup never acquires the native window or starts another scan.
    // Dropping the operation also drops the screen, including on cancellation.
    pub(super) fn history_preview(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
    ) -> Result<Value, PersonaError> {
        let state = self.lock();
        let b = Self::authorized_window(&state, owner, id)?;
        if input["directoryId"] != b.directory.id
            || input["windowsHistoryPreviewVersion"] != 1
            || !b.window.history
            || b.window.chat_read_version != Some(1)
        {
            return Err(PersonaError::bad(CHANGED));
        }
        let recipient = b.recipient_for(input)?;
        let page = state
            .pending
            .as_ref()
            .filter(|p| p.owner == owner && p.id == id && p.cancel.is_some())
            .and_then(|p| p.history_preview.as_ref())
            .filter(|p| input["historyPreviewId"] == p.request && input["rowKey"] == p.row)
            .and_then(|p| p.page.get());
        let Some(page) = page else {
            return Ok(json!({"pending":true}));
        };
        if page["verified"] != true
            || page["recipient"] != recipient
            || !page["messages"].as_array().is_some_and(|rows| {
                !rows.is_empty() && rows.len() <= 100 && rows.iter().all(|m| m["text"].is_string())
            })
        {
            return Err(PersonaError::bad(CHANGED));
        }
        Ok(
            json!({"verified":true,"recipient":recipient,"historyPreviewId":input["historyPreviewId"],
            "messages":page["messages"]}),
        )
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
struct HistoryImages {
    recipient: String,
    verified_row: String,
    keys: HashSet<String>,
    fetch_ticket: Option<(String, i64)>,
}

fn is_viewer_copy(url: &str) -> bool {
    url.len() <= 1_500_000
        && (url.starts_with("data:image/png;base64,iVBORw0KGgo")
            || url.starts_with("data:image/jpeg;base64,/9j/"))
}

#[cfg(all(windows, not(target_vendor = "win7")))]
fn valid_image_key(s: &str) -> bool {
    use base64::{engine::general_purpose::STANDARD, Engine};
    s.len() == 44 && STANDARD.decode(s).is_ok_and(|bytes| bytes.len() == 32)
}

#[cfg(all(windows, not(target_vendor = "win7")))]
fn checked_image_copies(
    input: &Value,
    value: Value,
    recipient: &str,
) -> Result<Value, PersonaError> {
    let denied = || PersonaError::bad("未能核对微信大图，请重新刷新消息");
    let requested = input["imageKeys"].as_array().ok_or_else(denied)?;
    let copies = value["copies"].as_array().ok_or_else(denied)?;
    if value["verified"] != true
        || value["recipient"] != recipient
        || copies.len() > requested.len()
    {
        return Err(denied());
    }
    let mut keys = HashSet::new();
    let mut verified = Vec::new();
    for copy in copies {
        let key = copy["key"].as_str().ok_or_else(denied)?;
        if !requested.contains(&copy["key"])
            || !keys.insert(key)
            || !copy["url"].as_str().is_some_and(is_viewer_copy)
        {
            return Err(denied());
        }
        verified.push(json!({"key":key,"url":copy["url"]}));
    }
    let mut result = json!({"verified":true,"recipient":recipient,"copies":verified});
    if matches!(
        value["reason"].as_str(),
        Some("busy" | "interrupted" | "changed" | "timeout" | "unverified" | "limit")
    ) {
        result["reason"] = value["reason"].clone();
    }
    Ok(result)
}

pub(super) struct Directory {
    pub(super) id: String,
    pub(super) cache_revision: uuid::Uuid,
    // A window check sees only one viewport. Never publish it over a saved list.
    pub(super) local_display: bool,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) restored_only: bool,
    // Scheduling hint only. A sidebar click must not change the implicit
    // recipient of an unrelated "send to the last person" command.
    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) focused_private: Option<String>,
    rows: Vec<Row>,
    complete: bool,
    notice: Option<String>,
    receipts: HashMap<String, Value>,
    // Local display data belongs to this window grant, never to model snapshots.
    avatars: HashMap<String, (String, String)>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    history_images: HashMap<String, HistoryImages>,
    // In-memory hint only. Never an anchor for merging or a key for opening a photo.
    #[cfg(all(windows, not(target_vendor = "win7")))]
    sticker_view: Option<String>,
}

impl Default for Directory {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            cache_revision: uuid::Uuid::new_v4(),
            local_display: false,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            restored_only: false,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            focused_private: None,
            rows: Vec::new(),
            complete: false,
            notice: None,
            receipts: HashMap::new(),
            avatars: HashMap::new(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            history_images: HashMap::new(),
            #[cfg(all(windows, not(target_vendor = "win7")))]
            sticker_view: None,
        }
    }
}

impl Directory {
    pub(super) fn cache_avatars(&mut self, rows: &Value) {
        for row in rows.as_array().into_iter().flatten() {
            let (Some(key), Some(name), Some(url)) = (
                row["key"].as_str(),
                row["name"].as_str(),
                row["avatarPreview"].as_str(),
            ) else {
                continue;
            };
            if !key.is_empty()
                && !name.trim().is_empty()
                && url.len() <= 10000
                && url.starts_with("data:image/png;base64,iVBORw0KGgo")
            {
                self.avatars.insert(key.into(), (name.into(), url.into()));
            }
        }
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn restore(&mut self, rows: &[Value], complete: bool) -> Result<(), PersonaError> {
        self.rows = rows
            .iter()
            .map(|r| serde_json::from_value(r.clone()))
            .collect::<Result<_, _>>()
            .map_err(|_| PersonaError::bad("本机微信会话目录不可读取"))?;
        self.complete = complete;
        self.restored_only = true;
        Ok(())
    }

    // Only the original full scan can supply neighbors for a recycled Qt
    // row. A partial merge may have appended rows from another viewport.
    fn read_context(&self, key: &str) -> Option<Vec<&str>> {
        if !self.complete {
            return None;
        }
        let index = self.rows.iter().position(|r| r.key == key)?;
        Some(
            (-2..=2)
                .map(|offset| {
                    index
                        .checked_add_signed(offset)
                        .and_then(|i| self.rows.get(i))
                        .map_or("", |r| r.key.as_str())
                })
                .collect(),
        )
    }

    // A routine window check covers one viewport. Keep previously scanned rows.
    pub(super) fn refresh_visible(&mut self, visible: &[Row]) {
        if self.rows.is_empty() {
            return;
        }
        for row in visible.iter().filter(|row| !row.key.is_empty()) {
            if let Some(old) = self.rows.iter_mut().find(|old| old.key == row.key) {
                if old.name != row.name {
                    self.complete = false;
                }
                *old = row.clone();
            } else {
                self.complete = false;
                self.rows.push(row.clone());
            }
        }
    }
}

impl Binding {
    fn directory_rows(&self) -> &[Row] {
        if self.directory.rows.is_empty() {
            self.snapshot.rows.as_deref().unwrap_or_default()
        } else {
            &self.directory.rows
        }
    }

    fn recipient_for(&self, input: &Value) -> Result<String, PersonaError> {
        let key = input["rowKey"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| PersonaError::bad(CHANGED))?;
        let rows = self.directory_rows();
        let row = rows
            .iter()
            .find(|r| r.key == key && input["recipient"] == r.name)
            .ok_or_else(|| PersonaError::bad("会话列表已变化，请刷新后重新选择"))?;
        if rows
            .iter()
            .filter(|r| r.name == row.name || r.key == key)
            .count()
            != 1
        {
            return Err(PersonaError::bad(
                "存在重名微信会话，无法确认目标，请在微信中核对",
            ));
        }
        Ok(row.name.clone())
    }
}

impl PersonaWechat {
    // Only the sidebar preview lives in this cache. The reader owns individual
    // bubbles and images. Never dispatch a cleanup request to native WeChat.
    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    pub(super) fn clear_wechat_cache(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
    ) -> Result<Value, PersonaError> {
        let changed = || PersonaError::bad("微信消息列表已变化，请重新打开微信面板。");
        let mut state = self.lock();
        state.check_idle()?;
        let b = state
            .binding
            .as_mut()
            .filter(|b| {
                b.belongs_to(owner, id)
                    && !b.snapshot.expired
                    && matches!(b.snapshot.status.as_str(), PREVIEW_ONLY | "已连接")
                    && input["wechatCacheVersion"] == 1
                    && input["draftSession"] == b.draft_session
                    && input["wechatCacheRevision"] == b.directory.cache_revision.to_string()
                    && input["confirmed"] == true
                    && input.get("background").is_none()
            })
            .ok_or_else(changed)?;
        let directory = b.snapshot.status == "已连接" && !b.window.draft_only;
        let target = match input["scope"].as_str() {
            Some("all") if input.get("rowIndex").is_none() && input.get("recipient").is_none() => {
                None
            }
            Some("conversation" | "message") => {
                let index = input["rowIndex"]
                    .as_u64()
                    .and_then(|i| usize::try_from(i).ok())
                    .ok_or_else(changed)?;
                let rows = if directory {
                    b.directory_rows()
                } else {
                    b.snapshot.rows.as_deref().unwrap_or_default()
                };
                let row = rows
                    .get(index)
                    .filter(|r| input["recipient"] == r.name)
                    .ok_or_else(changed)?;
                Some((index, row.name.clone(), row.key.clone()))
            }
            _ => return Err(changed()),
        };
        let clear_preview = match (input["scope"].as_str(), input.get("clearPreview")) {
            (Some("message"), Some(Value::Bool(clear))) => *clear,
            (Some("conversation" | "all"), None) => true,
            _ => return Err(changed()),
        };
        if let Some(watch) = &mut b.watch {
            watch.clear_cached_messages(target.as_ref().map(|(_, name, _)| name.as_str()))?;
        }
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if b.directory.local_display {
            let (store, scope) = self.checked_local(owner, id, input)?;
            store.transaction(|db| {
                if let Some((_, name, key)) = &target {
                    if input["rowKey"] != *key || input["directoryId"] != b.directory.id {
                        return Err(changed());
                    }
                    if input["scope"] == "message" {
                        let index = input["messageIndex"]
                            .as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or_else(changed)?;
                        let saved = input["localSavedAt"].as_i64().ok_or_else(changed)?;
                        return local::clear_message(
                            db,
                            &scope,
                            key,
                            name,
                            index,
                            saved,
                            clear_preview,
                        );
                    }
                }
                local::clear(
                    db,
                    &scope,
                    target.as_ref().map(|(_, _, key)| key.as_str()),
                    None,
                )
            })?;
        }
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if let Some((_, _, key)) = &target {
            if input["scope"] == "conversation" {
                b.directory.history_images.remove(key);
            }
        } else {
            b.directory.history_images.clear();
        }
        if clear_preview {
            // A snapshot can contain namesakes and no keys. Its index is
            // scoped to this exact revision. Match the other list by key only.
            let main_is_directory = directory && !b.directory.rows.is_empty();
            let clear = |rows: &mut [Row], primary: bool| {
                for (index, row) in rows.iter_mut().enumerate() {
                    if target.as_ref().is_none_or(|(i, name, key)| {
                        if primary {
                            *i == index
                        } else {
                            !key.is_empty() && row.key == *key && row.name == *name
                        }
                    }) {
                        row.preview.clear();
                    }
                }
            };
            clear(&mut b.directory.rows, main_is_directory);
            if let Some(rows) = &mut b.snapshot.rows {
                clear(rows, !main_is_directory);
            }
        }
        let previous = b.directory.cache_revision;
        b.directory.cache_revision = uuid::Uuid::new_v4();
        Ok(
            json!({"cleared":true, "wechatCacheVersion":1, "draftSession":b.draft_session,
            "previousRevision":previous.to_string(), "wechatCacheRevision":b.directory.cache_revision.to_string()}),
        )
    }

    // A marker only blocks automation. It can never authorize a window or recipient.
    fn pause_path(&self, owner: &str, id: &str, name: &str) -> PathBuf {
        let hash = super::super::util::sha256_hex(&[
            owner.as_bytes(),
            b"\0",
            id.as_bytes(),
            b"\0",
            name.as_bytes(),
        ]);
        self.legacy.with_file_name(format!("wechat-pause-{hash}"))
    }

    pub(super) fn paused(&self, owner: &str, id: &str, name: &str) -> bool {
        self.pause_path(owner, id, name)
            .try_exists()
            .unwrap_or(true)
    }

    pub(super) fn directory_view(&self, b: &Binding, view: &mut Value) {
        view["directoryId"] = json!(b.directory.id);
        view["directoryRows"] = json!(b.directory_rows());
        if b.window.image_preview && !b.snapshot.expired && !b.directory.avatars.is_empty() {
            if let Some(rows) = view["directoryRows"].as_array_mut() {
                for row in rows {
                    if let Some((name, url)) = b
                        .directory
                        .avatars
                        .get(row["key"].as_str().unwrap_or_default())
                    {
                        if row["name"] == name.as_str() {
                            row["avatarPreview"] = json!(url);
                        }
                    }
                }
            }
        }
        view["directoryComplete"] = json!(b.directory.complete);
        view["directoryNotice"] = json!(b.directory.notice);
        let paused: Vec<_> = b
            .auto_reply
            .contacts
            .iter()
            .chain(&b.auto_reply.groups)
            .filter(|name| self.paused(&b.owner, &b.id, name))
            .collect();
        view["pausedConversations"] = json!(paused);
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    fn authorize_image_click(
        &self,
        binding: &mut Binding,
        input: &Value,
        fetch_target: Option<&str>,
    ) -> Result<(), PersonaError> {
        use base64::Engine;
        use ring::signature::{UnparsedPublicKey, ED25519};
        let denied = || PersonaError::bad("请刷新消息后重新点击微信图片");
        if self.mac
            || binding.window.chat_read_version != Some(1)
            || !binding.window.image_preview
            || binding.snapshot.expired
            || binding.snapshot.status != "已连接"
            || (fetch_target.is_none() && input["windowsImageOpenVersion"] != 1)
            || (fetch_target.is_some()
                && (!binding.window.history || input["windowsImageFetchVersion"] != 1))
            || input["draftSession"] != binding.draft_session
            || input.get("background").is_some()
            || wechat_native::uia_only()
        {
            return Err(denied());
        }
        let key = self.click_key.as_deref().ok_or_else(denied)?;
        let click = if fetch_target == Some("refresh") {
            &input["imageFetchClick"]
        } else {
            &input["click"]
        };
        let time = click["time"].as_i64().ok_or_else(denied)?;
        if time <= binding.last_submit_click || now_ms().abs_diff(time) > 15_000 {
            return Err(denied());
        }
        let name = input["recipient"]
            .as_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or_else(denied)?;
        let base64 = base64::engine::general_purpose::STANDARD;
        let signature = click["signature"]
            .as_str()
            .filter(|s| s.len() == 88)
            .ok_or_else(denied)?;
        let signed = if let Some(target) = fetch_target {
            let row = input["rowKey"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
                .ok_or_else(denied)?;
            format!(
                "wechat-fetch-images-v1\n{}\n{time}\n{}\n{}\n{name}\n{row}\n{target}",
                binding.draft_session, binding.owner, binding.id
            )
        } else {
            let image = input["imageKey"]
                .as_str()
                .filter(|s| valid_image_key(s))
                .ok_or_else(denied)?;
            format!(
                "wechat-open-image-v1\n{}\n{time}\n{}\n{}\n{name}\n{image}",
                binding.draft_session, binding.owner, binding.id
            )
        };
        UnparsedPublicKey::new(&ED25519, key)
            .verify(
                signed.as_bytes(),
                &base64.decode(signature).map_err(|_| denied())?,
            )
            .map_err(|_| denied())?;
        binding.last_submit_click = time;
        Ok(())
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) async fn refresh_open_chat(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
    ) -> Result<Value, PersonaError> {
        let changed = || PersonaError::bad(CHANGED);
        let _poll = self.inbox_gate.try_write().map_err(|_| changed())?;
        let (mut op, packet, revision) = {
            let mut state = self.lock();
            state.check_idle()?;
            let b = Self::authorized_window(&state, owner, id)?;
            if input["directoryId"] != b.directory.id
                || input["windowsChatRefreshVersion"] != 1
                || b.window.chat_read_version != Some(1)
                || !b.window.history
                || b.directory.local_display != input["localHistoryId"].is_string()
            {
                return Err(changed());
            }
            let recipient = b.recipient_for(input)?;
            let key = input["rowKey"].as_str().ok_or_else(changed)?;
            let mut packet = json!({"action":"peek-chat","background":true,"window":b.window,
                "recipient":recipient,"rowKey":key,"rowContext":b.directory.read_context(key)});
            if input["includeLatestPage"] == true {
                packet["includeLatestPage"] = json!(true);
            }
            if b.window.image_preview
                && input["imagePreviewVersion"] == 1
                && input["windowsChatMediaVersion"] == 1
                && input["windowsAutoMediaVersion"] == 1
            {
                packet["includeImagePreviews"] = json!(true);
                packet["includeChatMedia"] = json!(true);
                packet["includeHistoryMedia"] = json!(true);
                if let Some(view) = &b.directory.sticker_view {
                    packet["previousStickerView"] = json!(view);
                }
            }
            let revision = b.directory.cache_revision;
            let op = self.begin(&mut state, owner, id, true);
            state.pending.as_mut().expect("reserved").inbox_poll = true;
            (op, packet, revision)
        };
        let value = op.call(packet, CHANGED).await?;
        let mut state = self.lock();
        let b = Self::authorized_window(&state, owner, id)?;
        if input["directoryId"] != b.directory.id
            || revision != b.directory.cache_revision
            || value["verified"] != true
            || value["recipient"] != b.recipient_for(input)?
            || !state.pending.as_ref().is_some_and(|p| p.cancel.is_some())
        {
            return Err(changed());
        }
        let visible = value["messages"]
            .as_array()
            .filter(|rows| rows.len() <= 40 && rows.iter().all(|m| m["text"].is_string()))
            .ok_or_else(changed)?;
        let mut result = if b.directory.local_display {
            let (store, scope) = self.checked_local(owner, id, input)?;
            store.transaction(|db| local::refresh(db, &scope, input, &value, false))?
        } else {
            // Without an offline grant, the short tail stays in this request.
            // It is only a comparison input, never sent to the native reader.
            let old = input["tail"]
                .as_array()
                .filter(|r| r.len() <= 8)
                .ok_or_else(changed)?;
            json!({"verified":true,"recipient":input["recipient"],
                "messages":local::screen_updates(old, visible, input, &value)})
        };
        let b = state.binding.as_mut().expect("checked window");
        b.directory.sticker_view = value["stickerView"]
            .as_str()
            .filter(|s| s.len() == 44)
            .map(str::to_owned);
        if let Some(last) = result["messages"].as_array().and_then(|v| v.last()) {
            let mut rows = b.directory_rows().to_vec();
            let row = rows
                .iter_mut()
                .find(|r| input["rowKey"] == r.key)
                .ok_or_else(changed)?;
            row.preview = last["text"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(160)
                .collect();
            if let Some(time) = local::latest_time(&value) {
                row.time = time.to_owned();
                result["latestTime"] = json!(time);
            } else if let Some(time) = last["time"].as_str() {
                row.time = time.to_owned();
            }
            b.directory.rows = rows;
            b.directory.cache_revision = uuid::Uuid::new_v4();
            result["wechatCacheRevision"] = json!(b.directory.cache_revision.to_string());
        }
        Ok(result)
    }

    pub(super) async fn directory_request(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
    ) -> Result<Value, PersonaError> {
        let action = input["action"].as_str().unwrap_or_default();
        // A user read or send may wait for one passive observation. Never
        // queue it behind another interactive operation.
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let _manual = if action == "directory-follow" {
            None
        } else {
            Some(self.inbox_gate.read().await)
        };
        let follow = action == "directory-follow";
        // A click may wait for a short native observation. Do not replay
        // navigation later if a long-running operation owns the window.
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let _selection = if follow {
            Some(
                tokio::time::timeout(std::time::Duration::from_secs(5), self.inbox_gate.write())
                    .await
                    .map_err(|_| PersonaError::bad("微信正在处理其他请求，请重新点选会话"))?,
            )
        } else {
            None
        };
        let sync = action == "directory-sync";
        let send = action == "directory-send";
        let request_id = input["requestId"].as_str().unwrap_or_default();
        let resume = action == "directory-resume";
        let mut new_pause = false;
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let mut preview = None;
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let mut issue_ticket = false;
        let (mut op, packet, recipient) = {
            let mut state = self.lock();
            let binding = Self::authorized_window(&state, owner, id)?;
            if input["directoryId"] != binding.directory.id {
                return Err(PersonaError::bad(CHANGED));
            }
            if action == "directory-stop" {
                if state.pending.as_ref().is_some_and(|p| p.directory_scan) {
                    state.cancel(owner, id, false);
                }
                return Ok(json!({"stopped":true}));
            }
            state.check_idle()?;
            let binding = state.binding.as_mut().expect("checked window");
            let mut packet = json!({"window":binding.window});
            let auto_media = cfg!(all(windows, not(target_vendor = "win7")))
                && !self.mac
                && !wechat_native::uia_only()
                && binding.window.image_preview
                && binding.window.chat_read_version == Some(1)
                && input["windowsAutoMediaVersion"] == 1;
            let mut recipient = String::new();
            if sync {
                if input["confirmed"] != true {
                    return Err(PersonaError::bad("请先确认滚动已授权的微信会话列表"));
                }
                if !binding.directory.local_display {
                    binding.directory.complete = false;
                }
                packet["action"] = json!("directory");
                if auto_media {
                    packet["includeDirectoryAvatars"] = json!(true);
                }
            } else {
                recipient = binding.recipient_for(input)?;
                #[cfg(all(windows, not(target_vendor = "win7")))]
                let image_row =
                    if matches!(action, "directory-open-image" | "directory-fetch-images")
                        && auto_media
                        && binding.window.history
                    {
                        binding
                            .directory
                            .history_images
                            .get(input["rowKey"].as_str().unwrap_or_default())
                            .filter(|entry| {
                                entry.recipient == recipient
                                    && if action == "directory-fetch-images" {
                                        input["imageKeys"].as_array().is_some_and(|keys| {
                                            let mut seen = HashSet::new();
                                            (1..=6).contains(&keys.len())
                                                && keys.iter().all(|k| {
                                                    k.as_str().is_some_and(|s| {
                                                        valid_image_key(s)
                                                            && seen.insert(s)
                                                            && entry.keys.contains(s)
                                                    })
                                                })
                                        })
                                    } else {
                                        entry.keys.contains(
                                            input["imageKey"].as_str().unwrap_or_default(),
                                        )
                                    }
                            })
                            .map(|entry| entry.verified_row.clone())
                    } else {
                        None
                    };
                #[cfg(all(windows, not(target_vendor = "win7")))]
                if binding.directory.restored_only && image_row.is_none() {
                    // A saved name or row id alone must never target a send. Require
                    // the live viewport or a new scan; explicit reads are re-verified
                    // by Find-WxTargetRow and Assert-WxSelected in the native helper.
                    let live = binding.snapshot.rows.as_deref().unwrap_or_default();
                    let matched = live
                        .iter()
                        .any(|r| r.name == recipient && input["rowKey"] == r.key)
                        && live.iter().filter(|r| r.name == recipient).count() == 1;
                    if !matched
                        && (!matches!(action, "directory-read" | "directory-follow")
                            || !input["rowKey"].as_str().is_some_and(|k| k.contains('#'))
                            || !binding.directory.complete)
                    {
                        return Err(PersonaError::bad(
                            "请先同步全部会话，核对当前微信中的联系人",
                        ));
                    }
                }
                packet["recipient"] = json!(recipient);
                packet["rowKey"] = input["rowKey"].clone();
                match action {
                    "directory-resume" => {
                        if !self.paused(owner, id, &recipient)
                            || binding.window.chat_read_version != Some(1)
                        {
                            return Err(PersonaError::bad("请检查暂停状态及微信读取授权"));
                        }
                        packet["action"] = json!("verify-row");
                    }
                    "directory-read" | "directory-follow" => {
                        if binding.window.chat_read_version != Some(1) {
                            return Err(PersonaError::bad(
                                "请重新选择微信窗口并授权读取指定会话的可见消息",
                            ));
                        }
                        packet["action"] = json!("read-chat");
                        #[cfg(all(windows, not(target_vendor = "win7")))]
                        if follow
                            && (!binding.window.history
                                || input["draftSession"] != binding.draft_session
                                || binding.directory.local_display
                                    != input["localHistoryId"].is_string())
                        {
                            return Err(PersonaError::bad(CHANGED));
                        }
                        let key = input["rowKey"].as_str().unwrap_or_default();
                        if let Some(context) = binding.directory.read_context(key) {
                            packet["rowContext"] = json!(context);
                        }
                        if !follow
                            && binding.window.image_preview
                            && input["imagePreviewVersion"] == 1
                        {
                            packet["includeImagePreviews"] = json!(true);
                            #[cfg(all(windows, not(target_vendor = "win7")))]
                            if input["windowsChatMediaVersion"] == 1 && !wechat_native::uia_only() {
                                packet["includeChatMedia"] = json!(true);
                            }
                        }
                        if !follow && binding.window.history && input["historyVersion"] == 2 {
                            packet["includeHistory"] = json!(true);
                            if auto_media && packet["includeChatMedia"] == true {
                                packet["includeHistoryMedia"] = json!(true);
                                if input["windowsImageCacheVersion"] == 1 {
                                    packet["includeImageCache"] = json!(true);
                                    // An expired click must not break ordinary chat reads.
                                    #[cfg(all(windows, not(target_vendor = "win7")))]
                                    if input.get("imageFetchClick").is_some() {
                                        issue_ticket = self
                                            .authorize_image_click(binding, input, Some("refresh"))
                                            .is_ok();
                                    }
                                }
                            }
                        }
                    }
                    #[cfg(all(windows, not(target_vendor = "win7")))]
                    "directory-open-image" => {
                        self.authorize_image_click(binding, input, None)?;
                        packet["action"] = json!("open-image");
                        packet["imageKey"] = input["imageKey"].clone();
                        if let Some(row) = image_row {
                            // Only this signed photo can use the row verified on
                            // the preceding read. Native code checks it again.
                            packet["rowKey"] = json!(row);
                            packet["seekImage"] = json!(true);
                            if input["windowsImageSwitchVersion"] == 1 {
                                packet["switchConversation"] = json!(true);
                            }
                        }
                    }
                    #[cfg(all(windows, not(target_vendor = "win7")))]
                    "directory-fetch-images" => {
                        let denied = || PersonaError::bad("请手动刷新消息或重新点击获取大图");
                        let row = image_row.ok_or_else(denied)?;
                        if input["windowsImageFetchVersion"] != 1
                            || input["draftSession"] != binding.draft_session
                            || self.click_key.is_none()
                            || input.get("background").is_some()
                        {
                            return Err(denied());
                        }
                        if let Some(ticket) = input.get("imageFetchTicket") {
                            let entry = binding
                                .directory
                                .history_images
                                .get_mut(input["rowKey"].as_str().ok_or_else(denied)?)
                                .ok_or_else(denied)?;
                            if input.get("click").is_some()
                                || !entry.fetch_ticket.as_ref().is_some_and(|(token, until)| {
                                    ticket.as_str() == Some(token.as_str()) && now_ms() <= *until
                                })
                            {
                                return Err(denied());
                            }
                            // Consume before operating the viewer, including on a native timeout.
                            entry.fetch_ticket = None;
                            if input["requireWechatForeground"] == true {
                                packet["requireWechatForeground"] = json!(true);
                            }
                        } else {
                            let keys = input["imageKeys"].as_array().ok_or_else(denied)?;
                            if keys.len() != 1 {
                                return Err(denied());
                            }
                            self.authorize_image_click(binding, input, keys[0].as_str())?;
                        }
                        packet["action"] = json!("fetch-images");
                        packet["rowKey"] = json!(row);
                        packet["imageKeys"] = input["imageKeys"].clone();
                    }
                    "directory-send" => {
                        if uuid::Uuid::parse_str(request_id).is_err() {
                            return Err(PersonaError::bad("缺少有效的发送标识"));
                        }
                        if let Some(receipt) = binding.directory.receipts.get(request_id) {
                            return Ok(receipt.clone());
                        }
                        let text = input["text"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 12000)
                            .ok_or_else(|| PersonaError::bad("请填写 1 到 12000 字的微信消息"))?;
                        if binding.auto_reply.enabled
                            && binding
                                .auto_reply
                                .contacts
                                .iter()
                                .chain(&binding.auto_reply.groups)
                                .any(|n| n == &recipient)
                        {
                            let path = self.pause_path(owner, id, &recipient);
                            match std::fs::create_dir_all(path.parent().unwrap())
                                .and_then(|_| std::fs::File::create_new(path))
                            {
                                Ok(_) => new_pause = true,
                                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                                Err(_) => {
                                    return Err(PersonaError::bad("无法暂停当前会话，未发送"))
                                }
                            }
                        }
                        binding
                            .directory
                            .receipts
                            .insert(request_id.into(), json!({"state":"unknown"}));
                        packet["action"] = json!("send");
                        packet["text"] = json!(text);
                    }
                    _ => return Err(PersonaError::bad("未知的微信会话操作")),
                }
            }
            let operation = self.begin(&mut state, owner, id, true);
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if action == "directory-read"
                && packet["includeHistory"] == true
                && !self.mac
                && !wechat_native::uia_only()
                && input["windowsHistoryPreviewVersion"] == 1
            {
                if let Some(request) = input["historyPreviewId"]
                    .as_str()
                    .filter(|s| s.len() == 36 && uuid::Uuid::parse_str(s).is_ok())
                {
                    let page = std::sync::Arc::new(std::sync::OnceLock::new());
                    state.pending.as_mut().expect("reserved").history_preview =
                        Some(HistoryPreview {
                            request: request.into(),
                            row: input["rowKey"].as_str().unwrap_or_default().into(),
                            page: page.clone(),
                        });
                    packet["includeHistoryPreview"] = json!(true);
                    preview = Some(page);
                }
            }
            state.pending.as_mut().expect("reserved").directory_scan = sync;
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if follow {
                state.pending.as_mut().expect("reserved").inbox_poll = true;
            }
            (operation, packet, recipient)
        };
        // Resume only on the exact selected chat. Reset the message cursor while
        // the window is reserved, so paused messages cannot trigger a late reply.
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let baseline = if resume {
            let verified = op.call(packet.clone(), CHANGED).await?;
            if verified["verified"] != true || verified["recipient"] != recipient {
                return Err(PersonaError::bad(CHANGED));
            }
            let observed=op.call(json!({"action":"observe-chat","window":packet["window"],"recipient":recipient}),CHANGED).await?;
            if observed["verified"] != true || observed["recipient"] != recipient {
                return Err(PersonaError::bad(CHANGED));
            }
            let snap: ReplySnapshot =
                serde_json::from_value(observed).map_err(|_| PersonaError::bad(CHANGED))?;
            if !snap.is_consistent() {
                return Err(PersonaError::bad(CHANGED));
            }
            Some(snap)
        } else {
            None
        };
        let history = packet["includeHistory"] == true;
        let history_media = packet["includeHistoryMedia"] == true;
        let image_cache = packet["includeImageCache"] == true;
        let directory_photos = packet["includeDirectoryAvatars"] == true;
        let native = op.call(packet, if send { UNKNOWN_SEND } else { CHANGED });
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let result = match preview {
            Some(slot) => wechat_native::HISTORY_PREVIEW.scope(slot, native).await,
            None => native.await,
        };
        #[cfg(not(all(windows, not(target_vendor = "win7"))))]
        let result = native.await;
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if (sync || action == "directory-read")
            && input["windowsUnifiedConnectVersion"] == 1
            && result
                .as_ref()
                .is_ok_and(|v| v["uiaUnavailable"] == true && v["expired"] != true)
        {
            let window = {
                let state = self.lock();
                let b = Self::authorized_window(&state, owner, id)?;
                if input["directoryId"] != b.directory.id
                    || !state.pending.as_ref().is_some_and(|p| p.cancel.is_some())
                {
                    return Err(PersonaError::bad(CHANGED));
                }
                b.window.clone()
            };
            // UIA and OCR row keys are different. Never carry a recipient across modes.
            let mut view = self.activate_fallback(&mut op, owner, id, &window).await?;
            view["windowsReadMethodChanged"] = json!(true);
            view["windowsNotice"] =
                json!("微信控件无法恢复，已切换到本机 OCR。请在新列表中重新选择会话。");
            return Ok(view);
        }
        let mut state = self.lock();
        let b = state
            .binding
            .as_mut()
            .filter(|b| b.belongs_to(owner, id) && input["directoryId"] == b.directory.id)
            .ok_or_else(|| PersonaError::bad(if send { UNKNOWN_SEND } else { CHANGED }))?;
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if action == "directory-fetch-images" {
            return checked_image_copies(input, result?, &recipient);
        }
        if action == "directory-open-image" {
            let value = result?;
            if value["requested"] != true || value["recipient"] != recipient {
                return Err(PersonaError::bad("请在微信中查看这张图片"));
            }
            return Ok(json!({"requested":true}));
        }
        if sync {
            let value = result?;
            let rows: Vec<Row> = serde_json::from_value(value["rows"].clone())
                .map_err(|_| PersonaError::bad("微信返回的列表不可读取"))?;
            let mut keys = HashSet::new();
            if rows.is_empty() {
                let reason = value["notice"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("微信列表没有可验证的会话。");
                return Err(PersonaError::bad(format!("{reason}已保留上次结果。")));
            }
            if rows
                .iter()
                .any(|r| r.name.trim().is_empty() || r.key.is_empty() || !keys.insert(&r.key))
            {
                return Err(PersonaError::bad(
                    "微信会话名称或标识缺失，或标识重复。已保留上次结果。",
                ));
            }
            let complete = value["complete"] == true && value["restored"] == true;
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if b.directory.local_display {
                let (store, scope) = self.live_history(b, input)?;
                let mut saved = value["rows"].as_array().cloned().unwrap_or_default();
                if !directory_photos {
                    for row in &mut saved {
                        if let Some(r) = row.as_object_mut() {
                            r.remove("avatarPreview");
                        }
                    }
                }
                if local::save_directory(store.connection(), &scope, &saved, complete)? {
                    let reason = value["notice"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("同步未完成。");
                    b.directory.notice = Some(format!("{reason}已保留上次完整的本机列表。"));
                    let mut view = self.view_locked(&mut state, owner, id);
                    view["localRetained"] = json!(true);
                    return Ok(view);
                }
                b.directory.restored_only = false;
            }
            b.directory.complete = complete;
            if b.directory.complete || !directory_photos {
                b.directory.avatars.clear();
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if b.directory.complete {
                b.directory
                    .history_images
                    .retain(|key, _| keys.contains(key));
            }
            if directory_photos {
                b.directory.cache_avatars(&value["rows"]);
            }
            if !b.directory.complete && !b.directory.rows.is_empty() && !b.directory.local_display {
                b.directory.refresh_visible(&rows);
            } else {
                b.directory.rows = rows;
            }
            b.directory.notice = value["notice"].as_str().map(String::from);
            b.checked = now_ms();
            b.directory.cache_revision = uuid::Uuid::new_v4();
            return Ok(self.view_locked(&mut state, owner, id));
        }
        if resume {
            let verified = result?;
            if verified["verified"] != true || verified["recipient"] != recipient {
                return Err(PersonaError::bad(CHANGED));
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if let Some(snap) = baseline {
                if snap.is_group != b.auto_reply.groups.contains(&recipient) {
                    return Err(PersonaError::bad("当前会话类型已变化，请重新检查微信"));
                }
                b.auto_reply_snapshots.insert(recipient.clone(), snap);
                b.private_pending.remove(&recipient);
                b.reply_questions.remove(&recipient);
                b.group_previews.remove(&recipient);
                if let Some(old) = b.group_notice_baselines.get_mut(&recipient) {
                    old.pending = None;
                }
            }
            std::fs::remove_file(self.pause_path(owner, id, &recipient))
                .map_err(|_| PersonaError::bad("无法恢复自动回复"))?;
            return Ok(self.view_locked(&mut state, owner, id));
        }
        if send {
            let mut receipt = match result {
                Ok(v)
                    if v["verified"] == true
                        && v["recipient"] == recipient
                        && v["text"] == input["text"] =>
                {
                    json!({"state":"sent"})
                }
                Err(err)
                    if err.message.contains("未发送")
                        || err.message.contains("未点击发送")
                        || err.message.contains("取消本条")
                        || err.message.contains("无法精确确认") =>
                {
                    json!({"state":"failed","error":err.message})
                }
                _ => json!({"state":"unknown"}),
            };
            if receipt["state"] == "failed" && new_pause {
                let _ = std::fs::remove_file(self.pause_path(owner, id, &recipient));
            }
            if receipt["state"] == "sent" {
                #[cfg(all(windows, not(target_vendor = "win7")))]
                if b.directory.local_display {
                    // A disk error must not turn a verified send into a retryable send.
                    if self
                        .live_history(b, input)
                        .and_then(|(store, scope)| {
                            store.transaction(|db| {
                                local::sent(
                                    db,
                                    &scope,
                                    input["rowKey"].as_str().unwrap_or_default(),
                                    input["text"].as_str().unwrap_or_default(),
                                    None,
                                )
                            })
                        })
                        .is_err()
                    {
                        receipt["notice"] = json!("已发送，但未能更新本机记录。");
                    }
                }
                let mut rows = b.directory_rows().to_vec();
                if let Some(index) = rows.iter().position(|r| input["rowKey"] == r.key) {
                    let mut row = rows.remove(index);
                    row.preview = input["text"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(160)
                        .collect();
                    row.time = chrono::Local::now().format("%H:%M").to_string();
                    let position = if row.pinned {
                        0
                    } else {
                        rows.iter().take_while(|r| r.pinned).count()
                    };
                    rows.insert(position, row);
                    b.directory.rows = rows;
                    b.directory.cache_revision = uuid::Uuid::new_v4();
                    receipt["wechatCacheRevision"] = json!(b.directory.cache_revision.to_string());
                }
            }
            receipt["paused"] = json!(self.paused(owner, id, &recipient));
            b.directory
                .receipts
                .insert(request_id.into(), receipt.clone());
            return Ok(receipt);
        }
        let mut value = result?;
        if value["verified"] != true
            || value["recipient"] != recipient
            || !value["messages"].is_array()
            || history != value["history"].is_object()
            || (history
                && (value["history"]["version"] != 2
                    || value["history"]["maxMessages"] != 100
                    || value["messages"].as_array().is_some_and(|m| m.len() > 100)))
        {
            return Err(PersonaError::bad("无法确认微信会话，未显示正文"));
        }
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if follow || history {
            // The open conversation loses its unread badge. Give only a
            // configured target priority. Do not advance its reply cursor.
            b.focused_group = b
                .auto_reply
                .groups
                .contains(&recipient)
                .then(|| recipient.clone());
            b.directory.focused_private = b
                .auto_reply
                .contacts
                .contains(&recipient)
                .then(|| recipient.clone());
            if follow {
                // The passive reader owns display updates and deduplication.
                return Ok(json!({"verified":true,"recipient":recipient}));
            }
        }
        let verified_row = value
            .as_object_mut()
            .and_then(|v| v.remove("verifiedRowKey"));
        #[cfg(not(all(windows, not(target_vendor = "win7"))))]
        drop(verified_row);
        let copy = value.as_object_mut().and_then(|v| v.remove("viewerCopy"));
        value
            .as_object_mut()
            .and_then(|v| v.remove("imageFetchTicket"));
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let complete = match value["history"]["reason"].as_str() {
            _ if value["history"]["unverifiedReason"].is_string() => false,
            Some("start") => value["truncated"] != true,
            Some("limit") => value["messages"].as_array().is_some_and(|m| m.len() == 100),
            _ => false,
        };
        // A failed join with an older viewport cannot invalidate pictures
        // already read from the verified suffix. It cannot make history complete.
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let verified_range = issue_ticket
            && history_media
            && value["truncated"] == true
            && value["history"]["reason"] == "unverified"
            && value["history"]["unverifiedReason"] == "gap"
            && value["history"]["verifiedImageRange"] == true
            && value["history"]["restored"].is_boolean()
            && value["messages"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["text"] == "[图片]"
                        && row["imagePreview"].is_string()
                        && matches!(row["direction"].as_str(), Some("incoming" | "outgoing"))
                        && row["imageKey"].as_str().is_some_and(valid_image_key)
                })
            });
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if !verified_range {
            if let Some(info) = value["history"].as_object_mut() {
                info.remove("verifiedImageRange");
            }
        }
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if history && b.directory.local_display && input["windowsLocalHistoryVersion"] == 1 {
            let (store, scope) = self.checked_local(owner, id, input)?;
            let initial_rows = store.transaction(|db| {
                // The user may cancel the first full scan and still open a
                // verified row. Save its viewport with the page for offline use.
                let initial = if !local::has_directory(db, &scope) {
                    let rows = b.directory_rows();
                    let visible = rows.iter().map(|r| json!(r)).collect::<Vec<_>>();
                    local::save_directory(db, &scope, &visible, false)?;
                    Some(rows.to_vec())
                } else {
                    None
                };
                local::save_page(
                    db,
                    &scope,
                    input["rowKey"].as_str().unwrap_or_default(),
                    &recipient,
                    &mut value,
                    complete,
                )?;
                Ok(initial)
            })?;
            if let Some(rows) = initial_rows {
                b.directory.rows = rows;
            }
            if value["localRetained"] != true {
                b.directory.cache_revision = uuid::Uuid::new_v4();
            }
            value["wechatCacheRevision"] = json!(b.directory.cache_revision.to_string());
        }
        if history_media && value["localRetained"] != true {
            let mut duplicates = HashSet::new();
            let mut images = HashSet::new();
            for message in value["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["text"] == "[图片]" && m["imagePreview"].is_string())
            {
                let Some(key) = message["imageKey"].as_str().filter(|k| k.len() == 44) else {
                    continue;
                };
                let id = key.to_owned();
                #[cfg(all(windows, not(target_vendor = "win7")))]
                if verified_range
                    && !matches!(message["direction"].as_str(), Some("incoming" | "outgoing"))
                {
                    duplicates.insert(id);
                    continue;
                }
                if !images.insert(id.clone()) {
                    duplicates.insert(id);
                }
            }
            images.retain(|id| !duplicates.contains(id));
            if let Some(copy) = copy.filter(|copy| {
                image_cache
                    && copy["key"].as_str().is_some_and(|id| images.contains(id))
                    && copy["url"].as_str().is_some_and(is_viewer_copy)
            }) {
                value["viewerCopy"] = json!({"key":copy["key"],"url":copy["url"]});
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            {
                let key = input["rowKey"].as_str().unwrap_or_default();
                // Preserve the directory key for lookup. Accept Qt cell changes
                // only if the native reader verified the same provider identity.
                let verified_row = verified_row
                    .as_ref()
                    .and_then(Value::as_str)
                    .filter(|actual| {
                        let Some((_, provider)) = key.rsplit_once('#') else {
                            return false;
                        };
                        provider.len() == 64
                            && provider.bytes().all(|b| b.is_ascii_hexdigit())
                            && actual
                                .rsplit_once('#')
                                .is_some_and(|(prefix, id)| !prefix.is_empty() && id == provider)
                    })
                    .unwrap_or(key);
                // "restored" describes the scroll offset, not chat identity. A
                // complete scan can end a few pixels away from its starting point.
                // Interrupted or cached reads never qualify. Native fetch verifies
                // the selected row, title and image pixels again before each click.
                let fetch_ticket = (issue_ticket
                    && (complete || verified_range)
                    && value["history"]["restored"].is_boolean()
                    && !images.is_empty())
                .then(|| {
                    let token = uuid::Uuid::new_v4().to_string();
                    value["imageFetchTicket"] = json!(token);
                    (token, now_ms() + 60_000)
                });
                b.directory.history_images.insert(
                    key.to_owned(),
                    HistoryImages {
                        recipient,
                        verified_row: verified_row.to_owned(),
                        keys: images,
                        fetch_ticket,
                    },
                );
            }
        }
        Ok(value)
    }
}
