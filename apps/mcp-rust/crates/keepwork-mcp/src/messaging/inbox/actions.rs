impl MessagingService {
    fn cancel_pending_replies(run: &mut Runtime, conversation: &str) {
        run.active.remove(conversation);
        if let Some(queue) = run.queues.remove(conversation) {
            for job in queue {
                if let Some(receipt) = run
                    .receipts
                    .iter_mut()
                    .find(|row| row["id"].as_str() == Some(job.receipt_id.as_str()))
                {
                    receipt["state"] = json!("cancelled");
                }
            }
        }
    }

    pub(crate) fn prepare_circle_send(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
    ) -> Result<(), MessageError> {
        self.assert_agent_binding(owner, agent_id, id)?;
        let mut inner = self.lock();
        let run = inner
            .runs
            .get_mut(id)
            .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
        if run.binding.channel != "dingtalk" {
            drop(inner);
            return self
                .inbox_action(owner, agent_id, id, conversation, "pause")
                .map(|_| ());
        }
        // A DingTalk circle post supersedes outstanding replies only. Never
        // change a persistent pause that the owner controls in the inbox.
        Self::cancel_pending_replies(run, conversation);
        self.persist_run(run);
        Ok(())
    }

    pub fn inbox_action(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        action: &str,
    ) -> Result<Value, MessageError> {
        if matches!(action, "pause" | "resume" | "read" | "clear") {
        } else {
            return Err(MessageError::bad("Unknown inbox action"));
        }
        self.assert_agent_binding(owner, agent_id, id)?;
        let mut inner = self.lock();
        if !inner.runs.contains_key(id) {
            return Err(MessageError::bad("Messaging configuration not found"));
        }
        let inbox_store = inner.inbox.entry(id.to_string()).or_default();
        match action {
            "read" => {
                let now = now_ms();
                let current = inbox_store.read.get(conversation).copied().unwrap_or(0);
                let read = std::cmp::max(current, now);
                inbox_store.read.insert(conversation.to_string(), read);
                let future_ids: Vec<String> = inbox_store
                    .messages
                    .iter()
                    .filter(|row| {
                        row["conversation"].as_str() == Some(conversation)
                            && row["direction"].as_str() == Some("in")
                            && row["time"]
                                .as_i64()
                                .map(|time| time > read)
                                .unwrap_or(false)
                    })
                    .filter_map(|row| row["id"].as_str().map(str::to_string))
                    .collect();
                inbox_store.read_future
                    .insert(conversation.to_string(), future_ids);
            }
            "clear" => {
                if !conversation.is_empty() {
                    inbox_store.messages
                        .retain(|row| row["conversation"].as_str() != Some(conversation));
                }
            }
            "pause" => {
                if !inbox_store.paused.iter().any(|item| *item == conversation) {
                    inbox_store.paused.push(conversation.to_string());
                }
                if let Some(run) = inner.runs.get_mut(id) {
                    Self::cancel_pending_replies(run, conversation);
                }
            }
            "resume" => {
                inbox_store.paused.retain(|item| *item != conversation);
            }
            _ => {}
        }
        inner.inbox.shrink_to_fit();
        self.save_inbox(&inner);
        if let Some(run) = inner.runs.get(id) {
            self.persist_run(run);
        }
        let owners = binding_owners(&inner, id);
        drop(inner);
        self.bump_owners(owners);
        Ok(json!({ "ok": true }))
    }

    pub(crate) async fn manual_reply(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        InboxTextReply {
            request_id,
            text,
            ai_tag,
        }: InboxTextReply<'_>,
    ) -> Result<Value, MessageError> {
        self.assert_agent_binding(owner, agent_id, id)?;
        if !regex_is_match(r"^[\w-]{1,160}$", request_id)
            || text.trim().is_empty()
            || text.chars().count() > 60_000
        {
            return Err(MessageError::bad("Invalid reply"));
        }
        let (channel, root, profile) = {
            let inner = self.lock();
            let run = inner
                .runs
                .get(id)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            (
                run.binding.channel.clone(),
                run.binding.root.clone(),
                run.binding.profile.clone(),
            )
        };
        if !ai_tag && channel != "dingtalk" {
            return Err(MessageError::unsupported("此渠道不支持钉钉 AI 发送标记"));
        }
        let message = {
            let mut guard = self.lock();
            let inner: &mut Inner = &mut guard;
            let inbox_store = inner.inbox.entry(id.to_string()).or_default();
            if let Some(previous) = inbox_store.messages.iter().find(|row| {
                row["id"].as_str() == Some(request_id) && row["direction"].as_str() == Some("out")
            }) {
                return Ok(previous.clone());
            }
            if let Some(state) = inbox_store.sends.get(request_id) {
                return Ok(json!({ "id": request_id, "state": state }));
            }
            let Some(target) = inbox_store.messages.iter().rev().find(|row| {
                row["conversation"].as_str() == Some(conversation)
                    && row["direction"].as_str() == Some("in")
            }) else {
                return Err(MessageError::bad("请选择已有会话"));
            };
            let target = Incoming {
                id: target["id"].as_str().unwrap_or("").to_string(),
                conversation: conversation.to_string(),
                sender: target["sender"].as_str().unwrap_or("").to_string(),
                text: String::new(),
                time: now_ms(),
                kind: target["kind"].as_str().unwrap_or("group").to_string(),
                thread: target["thread"].as_str().map(str::to_string),
                automated: false,
                mentioned_self: false,
                quoted: None,
                recovered: false,
            };
            if !inbox_store.paused.iter().any(|item| *item == conversation) {
                inbox_store.paused.push(conversation.to_string());
            }
            if let Some(run) = inner.runs.get_mut(id) {
                Self::cancel_pending_replies(run, conversation);
            }
            let row = json!({
                "id": request_id,
                "conversation": conversation,
                "sender": target.sender,
                "text": text,
                "time": now_ms(),
                "kind": target.kind,
                "direction": "out",
                "state": "sending",
            });
            inbox_store.messages.push(row.clone());
            inbox_store.sends.insert(request_id.to_string(), "unknown".into());
            if let Some(run) = inner.runs.get(id) {
                self.persist_run(run);
            }
            self.save_inbox(inner);
            // Message is returned; the guard drops when this scope ends,
            // before any send await below.
            Incoming {
                id: target.id.clone(),
                conversation: conversation.to_string(),
                sender: target.sender.clone(),
                text: String::new(),
                time: target.time,
                kind: target.kind.clone(),
                thread: target.thread.clone(),
                automated: false,
                mentioned_self: false,
                quoted: None,
                recovered: false,
            }
        };
        let mut external_denied = false;
        let delivery = if channel == "feishu" {
            feishu_send(
                &root,
                &profile,
                &message,
                request_id,
                text,
                FeishuSender::User,
            )
            .await
            .map(|(_, remote)| remote)
            .map_err(|failure| {
                external_denied = failure.external_draft.is_some();
                *failure.error
            })
        } else {
            dingtalk_send(&root, &profile, &message, request_id, text, false, ai_tag).await
        };
        let mut inner = self.lock();
        let state = match &delivery {
            Ok(_) => "sent",
            Err(error) if channel == "feishu" && error.code != Some("DELIVERY_UNKNOWN") => "failed",
            Err(error) if error.message == cli::AI_TAG_UNSUPPORTED => "failed",
            Err(_) => "unknown",
        };
        let inbox_store = inner.inbox.entry(id.to_string()).or_default();
        inbox_store.sends.insert(request_id.to_string(), state.into());
        // A live message can arrive while the CLI is waiting for a receipt.
        if let Some(row) = inbox_store.messages.iter_mut().find(|row| {
            row["id"] == request_id
                && row["conversation"] == conversation
                && row["direction"] == "out"
        }) {
            row["state"] = json!(state);
            if channel == "feishu" && delivery.as_ref().is_err_and(|e| e.message == FEISHU_DENIED) {
                row["feishuExternalDenied"] = json!(external_denied);
            }
            match &delivery {
                Ok(Some(remote)) => row["remoteMessageId"] = json!(remote),
                Err(error) if channel == "feishu" || error.message == cli::AI_TAG_UNSUPPORTED => {
                    row["error"] = json!(error.message);
                }
                _ => {}
            }
        }
        let owners = self.persist_run_and_notify(&mut inner, id);
        self.save_inbox(&inner);
        let found = inner
            .inbox
            .get(id)
            .and_then(|inbox_store| {
                inbox_store.messages.iter().find(|row| {
                    row["id"] == request_id
                        && row["conversation"] == conversation
                        && row["direction"] == "out"
                })
            })
            .cloned();
        drop(inner);
        self.bump_owners(owners);
        if let Some(row) = found {
            return Ok(row);
        }
        Ok(json!({ "id": request_id, "state": state }))
    }

}
