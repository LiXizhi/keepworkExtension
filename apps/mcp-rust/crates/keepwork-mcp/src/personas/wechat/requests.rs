impl PersonaWechat {
    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    fn consume_click(&self, state: &mut State, owner: &str, id: &str, input: &Value) -> Result<(), PersonaError> {
        use base64::Engine;
        use ring::signature::{UnparsedPublicKey, ED25519};
        let denied = || PersonaError::bad("请在桌面端重新点击微信");
        let key = self.click_key.as_deref().ok_or_else(denied)?;
        let challenge = state.connect_challenge.as_ref().ok_or_else(denied)?;
        let time = input["click"]["time"].as_i64().ok_or_else(denied)?;
        let choice = input["choice"].as_str().ok_or_else(denied)?;
        let ax = input["action"] == "connect-mac-accessibility";
        let valid_choice = if ax {
            self.mac && input["macAccessibilityReadVersion"] == 1 &&
                (choice == "ax" || (choice.starts_with("ax") && choice.len() == 64 && choice[2..].bytes().all(|b| b.is_ascii_hexdigit())))
        } else {
            choice.is_empty() || (choice.len() == 64 && choice.bytes().all(|b| b.is_ascii_hexdigit()))
        };
        if input["windowsDirectConnectVersion"] != 1 || now_ms().abs_diff(time) > 15000
            || !valid_choice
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

    #[cfg(all(windows, not(target_vendor = "win7")))]
    async fn activate_fallback(&self, op: &mut Operation<'_>, owner: &str, id: &str, window: &Window) -> Result<Value, PersonaError> {
        if !window.unified || !window.ocr_fallback || !window.history || window.chat_read_version != Some(1) {
            return Err(PersonaError::bad("未授权 OCR 兜底，请打开微信聊天页后重试。"));
        }
        // Only an explicit, failed native read can request fallback. Never replay a send.
        let mut packet = json!({"action":"ocr-fallback","window":window,"persona":id,"inboxOwner":owner});
        if let Some(account) = &window.local_history_account {
            packet["savedInboxScope"] = json!(local::scope(owner, id, account));
            packet["window"]["localHistoryAccount"] = json!(account);
        }
        if let Some(b) = &self.lock().inbox {
            packet["savedInboxScope"] = json!(b.saved_scope());
            packet["inboxOwner"] = json!(owner);
        }
        let mut verified = op.call(packet, CHANGED).await?;
        let selected = Window::from_selection(verified.clone(), true, true)?;
        if selected.hwnd != window.hwnd || selected.pid != window.pid || selected.started != window.started {
            return Err(PersonaError::bad(CHANGED));
        }
        verified["sendMode"] = json!(window.send_mode);
        verified["targetDraftVersion"] = Value::Null;
        verified["imagePreview"] = json!(false);
        let mut state = self.lock();
        if !state.pending.as_ref().is_some_and(|p| p.cancel.is_some()) {
            return Err(PersonaError::bad(CHANGED));
        }
        self.ensure_native(&mut state)?;
        let inbox = self.verify_inbox(owner, id, &verified, None)?;
        state.binding = None;
        state.connect_challenge = None;
        state.inbox = Some(inbox);
        Ok(self.view_locked(&mut state, owner, id))
    }

    pub(crate) async fn request(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
        still_exists: impl FnOnce() -> bool + Send,
    ) -> Result<Value, PersonaError> {
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if matches!(input["action"].as_str(), Some("read-local-history" | "revoke-local-history")) {
            if !still_exists() { return Err(PersonaError::bad(CHANGED)); }
            return self.local_request(owner, id, input);
        }
        self.ensure_native(&mut self.lock())?;
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if input.get("localHistoryId").is_some() {
            self.checked_local(owner, id, input)?;
        }
        let unified = cfg!(all(windows, not(target_vendor = "win7"))) && !self.mac
            && !wechat_native::uia_only() && input["action"] == "connect-windows"
            && input["windowsUnifiedConnectVersion"] == 1;
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if !unified && (self.lock().inbox.is_some()
            || (input["action"] == "connect-windows" && input["windowsOcrInboxVersion"] == 1)) {
            return self.inbox_request(owner, id, input, still_exists).await;
        }
        let select = match input["action"].as_str() {
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            Some("clear-wechat-cache") => {
                #[cfg(all(windows, not(target_vendor = "win7")))]
                let _manual = self.inbox_gate.read().await;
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
                        b.belongs_to(owner, id) && b.window.accessibility_only.is_none() && !b.snapshot.expired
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
            Some("connect-windows-direct" | "connect-mac-accessibility") => true,
            Some("connect-windows") if !self.mac => true,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            Some("directory-history-preview") if !self.mac && !wechat_native::uia_only() => {
                if !still_exists() { return Err(PersonaError::bad(CHANGED)); }
                return self.history_preview(owner, id, input);
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            Some("directory-refresh") if !self.mac && !wechat_native::uia_only() => {
                if !still_exists() { return Err(PersonaError::bad(CHANGED)); }
                return self.refresh_open_chat(owner, id, input).await;
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            Some("directory-follow") if !self.mac && !wechat_native::uia_only() => {
                if input["windowsChatFollowVersion"] != 1 || input.get("background").is_some()
                    || !still_exists() {
                    return Err(PersonaError::bad(CHANGED));
                }
                return self.directory_request(owner, id, input).await;
            }
            Some(
                "directory-sync"
                | "directory-stop"
                | "directory-read"
                | "directory-resume"
                | "directory-send"
                | "directory-open-image"
                | "directory-fetch-images",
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
                        #[cfg(all(windows, not(target_vendor = "win7")))]
                        self.forget_history_access(owner, id)?;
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
        let ax = input["action"] == "connect-mac-accessibility";
        let direct = ax || input["action"] == "connect-windows-direct";
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let _gate = if unified { Some(self.inbox_gate.read().await) } else { None };
        let (mut op, current_window) = {
            let mut state = self.lock();
            state.check_idle()?;
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            if direct {
                self.consume_click(&mut state, owner, id, input)?;
                if state.binding.as_ref().is_some_and(|b| !b.snapshot.expired) {
                    return Ok(self.view_locked(&mut state, owner, id));
                }
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if state.inbox.as_ref().is_some_and(|b| !unified || !b.belongs_to(owner, id)) {
                return Err(PersonaError::bad(OTHER));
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
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let mut visible_only = false;
        let mut window = if direct {
            // Discovery returns only signed-client candidates. Never accept an HWND
            // or permission bits supplied by the browser.
            let discover = if ax { json!({"action":"discover","accessibilityOnly":true}) } else { json!({"action":"discover"}) };
            let result = op.call(discover, CHANGED).await?;
            let candidates = result["windows"].as_array().ok_or_else(|| PersonaError::bad(CHANGED))?;
            let mut choices = Vec::new();
            let mut selected = None;
            for entry in candidates {
                let mut window = Window::from_selection(entry.clone(), false, false)?;
                let key = super::util::sha256_hex(&[window.pid.to_string().as_bytes(), b":",
                    window.hwnd.as_bytes(), b":", window.started.as_bytes()]);
                let key = if ax { format!("ax{}", &key[..62]) } else { key };
                choices.push(json!({"key":key,"minimized":entry["minimized"] == true}));
                if input["choice"] == key || (input["choice"] == (if ax { "ax" } else { "" }) && candidates.len() == 1) {
                    window.draft_only = true;
                    window.accessibility_only = ax.then_some(true);
                    window.target_draft_version = (!ax).then_some(1);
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
            // Only clients with an embedded fallback opt out of waiting for a
            // tray window. Discovery neither grants access nor opens the picker.
            if unified && input["windowsWebFallbackVersion"] == 1 {
                let result = op.call(json!({"action":"discover"}), CHANGED).await?;
                let windows = result["windows"].as_array().ok_or_else(|| PersonaError::bad(CHANGED))?;
                if windows.is_empty() {
                    let mut error = PersonaError::bad("未找到可用的 Windows 微信主窗口");
                    error.code = Some("wechat-window-not-found");
                    return Err(error);
                }
            }
            let offered = input["sendGrantVersion"].as_u64() == Some(1);
            let offer_read = input["chatReadVersion"].as_u64() == Some(1);
            let offer_images = offer_read && input["imagePreviewVersion"] == 1;
            let offer_target = cfg!(all(windows, not(target_vendor = "win7"))) && input["windowsTargetDraftVersion"] == 1;
            let offer_history =
                offer_read && input["directoryVersion"] == 1 && input["historyVersion"] == 2;
            let fallback = unified && offer_history && (cfg!(test) || wechat_native::ocr_available());
            let mut offer = json!({"action":"select","persona":id,"offerSessionSend":offered,"offerChatRead":offer_read,
                "offerTargetDraft":offer_target,"offerImagePreview":offer_images,"offerHistory":offer_history});
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if offer_images {
                offer["offerChatMedia"] = json!(true);
            }
            if unified {
                offer["offerUnified"] = json!(true);
                offer["offerOcrFallback"] = json!(fallback);
            }
            #[cfg(all(windows, not(target_vendor = "win7")))]
            let offer_local = !wechat_native::uia_only() && offer_history && !self.mac
                && input["windowsLocalHistoryVersion"] == 1 && (cfg!(test) || wechat_native::ocr_available());
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if offer_local {
                self.offer_local(owner, id, &mut offer)?;
            }
            // A partial connection must never replace a persistent grant.
            #[cfg(all(windows, not(target_vendor = "win7")))]
            let allow_visible = offer_local && unified && offer["savedInboxScope"].is_null()
                && self.lock().inbox.is_none();
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if allow_visible {
                offer["allowVisibleOnly"] = json!(true);
            }
            let result = op.call(offer, CHANGED).await?;
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if result["localHistoryDeferred"] == true {
                if !allow_visible || !result["localHistoryAccount"].is_null() {
                    return Err(PersonaError::bad(CHANGED));
                }
                visible_only = true;
            }
            let mut window = Window::from_selection(result, offered, offer_read)?;
            window.target_draft_version = window.target_draft_version.filter(|v| offer_target && *v == 1);
            window.image_preview &= offer_images && window.chat_read_version == Some(1);
            window.history &= offer_history && window.chat_read_version == Some(1);
            window.unified = unified;
            window.ocr_fallback &= fallback && window.history;
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if !offer_local || !window.history {
                window.local_history_account = None;
            }
            window
        } else {
            current_window.expect("checked above")
        };
        let read_request = json!({"action":"read","window":window,"directory":input["directoryVersion"]==1});
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let read_request = if visible_only {
            let mut request = read_request;
            request["visibleOnly"] = json!(true);
            if window.image_preview && window.chat_read_version == Some(1) {
                request["includeDirectoryAvatars"] = json!(true);
            }
            request
        } else { read_request };
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let mut visible_directory = visible_only.then(directory::Directory::default);
        let read = op.call(read_request, CHANGED).await;
        if self.mac {
            window.system_capture = read.as_ref().ok()
                .filter(|result| result["status"] == PREVIEW_ONLY && result["systemCapture"] == true)
                .map(|_| true);
            window.display_crop = read.as_ref().ok()
                .filter(|result| result["status"] == PREVIEW_ONLY && result["displayCrop"] == true)
                .map(|_| true);
        }
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if !visible_only && window.unified && window.ocr_fallback && window.history && window.chat_read_version == Some(1)
            && read.as_ref().is_ok_and(|v| v["uiaUnavailable"] == true && v["expired"] != true
                && v["status"] == "未能读取会话列表")
        {
            return self.activate_fallback(&mut op, owner, id, &window).await;
        }
        let snapshot: Snapshot = read
            .and_then(|v| {
                // Keep avatar bytes in the local directory only. Snapshot rows
                // deliberately omit them and are also used outside the sidebar.
                #[cfg(all(windows, not(target_vendor = "win7")))]
                if let Some(directory) = visible_directory.as_mut().filter(|_| window.image_preview) {
                    directory.cache_avatars(&v["rows"]);
                }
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
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if visible_only && (snapshot.expired || snapshot.status != "已连接") {
            return Err(PersonaError::bad("系统持续报告输入，无法核对微信账号，也未能读取可见会话。请打开微信主窗口，切到聊天页后重新连接。"));
        }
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
            if input["directoryVersion"] == 1 && !binding.directory.local_display {
                if let Some(rows) = &snapshot.rows {
                    binding.directory.refresh_visible(rows);
                }
            }
            binding.snapshot = snapshot;
            binding.checked = now_ms();
            binding.directory.cache_revision = uuid::Uuid::new_v4();
            return Ok(self.view_locked(&mut state, owner, id));
        }
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if let Some(inbox) = &state.inbox {
            if visible_only || !unified || !inbox.belongs_to(owner, id) || snapshot.expired || snapshot.status != "已连接" {
                return Err(PersonaError::bad("微信窗口暂时不可用，已保留原连接。请打开聊天页后重新连接。"));
            }
            // Retire the persisted grant only after the replacement UIA probe succeeds.
            inbox.revoke()?;
            state.inbox = None;
        }
        #[cfg(all(windows, not(target_vendor = "win7")))]
        let directory = if let Some(visible) = visible_directory {
            visible
        } else if select && !self.mac && !snapshot.expired && snapshot.status == "已连接" {
            self.bind_local(owner, id, &window)?
        } else {
            if select && !self.mac {
                self.forget_history_access(owner, id)?;
                window.local_history_account = None;
            }
            Default::default()
        };
        #[cfg(not(all(windows, not(target_vendor = "win7"))))]
        let directory = Default::default();
        state.binding = Some(Binding {
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            draft_session: uuid::Uuid::new_v4().to_string(),
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            last_submit_click: 0,
            #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
            watch: None,
            directory,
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
        #[cfg(all(windows, not(target_vendor = "win7")))]
        if visible_only {
            // The panel displays this notice and skips automatic scrolling on connect.
            let mut view = self.view_locked(&mut state, owner, id);
            if view["localHistoryNotice"].is_null() {
                view["localHistoryNotice"] = json!("微信窗口已连接。系统持续报告输入，未核对微信号，未开启离线查看。可手动同步全部会话，或在系统空闲时重新连接以启用离线查看。");
            }
            return Ok(view);
        }
        Ok(self.view_locked(&mut state, owner, id))
    }

}
