impl PersonaWechat {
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

    pub(super) async fn read_for_turn(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
        _instruction: &str,
    ) -> Result<String, PersonaError> {
#[cfg(all(windows, not(target_vendor = "win7")))]
        if self.lock().inbox.is_some() {
            let count = inbox::read_count(_instruction)?;
            return self.inbox_command(owner, id, recipient, None, count).await;
        }
        self.read_chat(owner, id, recipient).await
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
#[cfg(all(windows, not(target_vendor = "win7")))]
        if self.lock().inbox.is_some() {
            return self.inbox_command(owner, id, recipient, None, Some(100)).await;
        }
        let (mut operation, window) = {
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
        let result = operation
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
        // A refresh may have started while the reply was being generated.
        // Wait before rechecking the binding, target and exact live bubble.
        let _delivery = self.inbox_gate.read().await;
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
                    .and_then(|target| target.sender.as_deref())
                    .is_some_and(|s| Some(s) != sender)
            {
                return Err(PersonaError::bad(UNKNOWN_SEND));
            }
            sender.map(str::to_owned)
        } else {
            expected.group.as_ref().and_then(|group| group.sender.clone())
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
#[cfg(all(windows, not(target_vendor = "win7")))]
        if self.lock().inbox.is_some() {
            if !send_grant_version {
                return Err(PersonaError::bad("请在已授权的微信面板中发送"));
            }
            return self.inbox_command(owner, id, recipient, Some(text), Some(100)).await;
        }
        let (mut operation, mut window, recipient) = {
            let mut state = self.lock();
            let binding = self.connected_window(&mut state, owner, id)?;
            let mut names = binding
                .snapshot
                .rows
                .iter()
                .flatten()
                .map(|row| row.name.as_str())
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
        let receipt = operation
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
