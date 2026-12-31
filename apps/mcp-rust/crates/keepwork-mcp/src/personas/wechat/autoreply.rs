impl PersonaWechat {
    #[cfg(all(windows, not(target_vendor = "win7")))]
    pub(super) fn background_targets(&self) -> Option<(String, String, Vec<String>)> {
        let mut state = self.lock();
        // An idle daemon has no authorized window to inspect.
        state.binding.as_ref()?;
        self.ensure_native(&mut state).ok()?;
        if !state.pending.as_ref().is_some_and(|p| p.inbox_poll) {
            state.check_idle().ok()?;
        }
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
        // Let an in-progress chat refresh finish before inspecting the
        // actual open chat. Keep the window available during generation.
        let observation = self.inbox_gate.read().await;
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
        drop(observation);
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
        // A background model result is checked a second time on return.
        // Viewing a conversation doesn't change the question or its grant.
        let binding = if background && state.pending.as_ref().is_some_and(|p| p.inbox_poll) {
            self.ensure_native(&mut state)?;
            Self::authorized_window(&state, owner, id)?
        } else {
            self.connected_window(&mut state, owner, id)?
        };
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

}
