impl MessagingService {
    // -----------------------------------------------------------------------
    // Pump and auto answers
    // -----------------------------------------------------------------------

    pub async fn pump_now(self: &Arc<Self>, binding_id: &str) {
        while let Some((conversation, job)) = self.claim_next_job(binding_id).await {
            let receipt_id = job.receipt_id.clone();
            self.execute_job(binding_id, conversation.clone(), job)
                .await;
            self.finish_job(binding_id, &conversation, &receipt_id);
            self.save_all(binding_id);
        }
    }

    pub(crate) async fn claim_next_job(
        self: &Arc<Self>,
        binding_id: &str,
    ) -> Option<(String, MessageJob)> {
        let mut guard = self.lock();
        let inner: &mut Inner = &mut guard;
        let now = now_ms();
        let run = inner.runs.get_mut(binding_id)?;
        if !run.binding.enabled || inner.closed || run.status != "listening" {
            return None;
        }
        let mut pick: Option<(String, i64)> = None;
        for (conversation, queue) in &run.queues {
            if queue
                .front()
                .is_none_or(|job| job.pending_group.is_some() || job.ready_at > now)
                || run.active.contains_key(conversation)
            {
                continue;
            }
            let times = inner
                .inbox
                .get(binding_id)
                .and_then(|inbox_store| inbox_store.auto_reply_times.get(conversation))
                .cloned()
                .unwrap_or_default();
            let wake = next_auto_reply_at(&times, now);
            if wake <= now && pick.as_ref().is_none_or(|(_, best)| wake < *best) {
                pick = Some((conversation.clone(), wake));
            }
        }
        let conversation = pick?.0;
        let queue = run.queues.get_mut(&conversation)?;
        let job = queue.pop_front()?;
        run.active
            .insert(conversation.clone(), job.receipt_id.clone());
        if let Some(receipt) = run
            .receipts
            .iter_mut()
            .find(|row| row["id"].as_str() == Some(job.receipt_id.as_str()))
        {
            receipt["state"] = json!("running");
            if let Some(map) = receipt.as_object_mut() {
                map.remove("reason");
            }
        }
        Some((conversation, job))
    }

    pub(crate) fn finish_job(&self, binding_id: &str, conversation: &str, receipt_id: &str) {
        let mut guard = self.lock();
        let inner: &mut Inner = &mut guard;
        let Some(run) = inner.runs.get_mut(binding_id) else {
            return;
        };
        if run.active.get(conversation).map(String::as_str) != Some(receipt_id) {
            return;
        }
        run.active.remove(conversation);
        let times = inner
            .inbox
            .get(binding_id)
            .and_then(|inbox_store| inbox_store.auto_reply_times.get(conversation))
            .cloned()
            .unwrap_or_default();
        let wake = next_auto_reply_at(&times, now_ms()).max(
            run.queues
                .get(conversation)
                .and_then(|q| q.front())
                .map_or(0, |j| j.ready_at),
        );
        run.wake.insert(conversation.to_string(), wake);
    }

    pub(crate) async fn pump_due(self: &Arc<Self>) {
        let ids: Vec<String> = {
            let inner = self.lock();
            inner
                .runs
                .values()
                .filter(|run| {
                    run.binding.enabled
                        && run.status == "listening"
                        && run.queues.values().any(|queue| !queue.is_empty())
                })
                .map(|run| run.binding.id.clone())
                .collect()
        };
        for id in ids {
            self.pump_now(&id).await;
        }
    }

    pub(crate) fn set_receipt(
        &self,
        binding_id: &str,
        receipt_id: &str,
        state: &str,
        reason: Option<&str>,
    ) {
        let mut inner = self.lock();
        if let Some(run) = inner.runs.get_mut(binding_id) {
            if let Some(receipt) = run
                .receipts
                .iter_mut()
                .find(|row| row["id"].as_str() == Some(receipt_id))
            {
                receipt["state"] = json!(state);
                match reason {
                    Some(reason) => receipt["reason"] = json!(reason),
                    None => {
                        if let Some(map) = receipt.as_object_mut() {
                            map.remove("reason");
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn execute_job(
        self: &Arc<Self>,
        binding_id: &str,
        conversation: String,
        job: MessageJob,
    ) {
        let route = job.circle_reply;
        let mut message = job.message;
        let receipt_id = job.receipt_id;
        let (
            channel,
            root,
            rules_dir,
            profile,
            self_id,
            agent_owner,
            agent_id,
            binding_prompt,
            feishu_sender,
        ) = {
            let mut guard = self.lock();
            let inner: &mut Inner = &mut guard;
            let Some(run) = inner.runs.get_mut(binding_id) else {
                return;
            };
            if run.active.get(&conversation) != Some(&receipt_id) {
                return;
            }
            if let Some(receipt) = run
                .receipts
                .iter_mut()
                .find(|row| row["id"].as_str() == Some(receipt_id.as_str()))
            {
                receipt["state"] = json!("running");
                if let Some(map) = receipt.as_object_mut() {
                    map.remove("reason");
                }
            }
            let inbox_store = inner.inbox.entry(binding_id.to_string()).or_default();
            let times = inbox_store
                .auto_reply_times
                .entry(conversation.clone())
                .or_default();
            times.retain(|time| *time > now_ms() - REPLY_HOUR);
            times.push(now_ms());
            (
                run.binding.channel.clone(),
                run.binding.root.clone(),
                run.binding.rules_dir.clone(),
                run.binding.profile.clone(),
                run.self_id.clone(),
                run.binding.agent_owner.clone(),
                run.binding.agent_id.clone(),
                run.binding.agent_prompt.clone().unwrap_or_default(),
                FeishuSender::for_auto_reply(&run.binding, &message),
            )
        };
        self.save_all(binding_id);
        let cancelled = || {
            let inner = self.lock();
            let owned = inner.runs.get(binding_id).is_some_and(|run| {
                run.binding.enabled
                    && run.active.get(&conversation) == Some(&receipt_id)
                    && run.binding.agent_owner == agent_owner
                    && run.binding.agent_id == agent_id
                    && run.binding.profile == profile
                    && run.binding.root == root
                    && run.binding.rules_dir == rules_dir
                    && run.binding.channel == channel
                    && run.self_id == self_id
            });
            let paused = inner
                .inbox
                .get(binding_id)
                .map(|inbox_store| inbox_store.paused.contains(&conversation))
                .unwrap_or(false);
            let stale = inner.closed || !owned || paused;
            drop(inner);
            if stale {
                self.set_receipt(binding_id, &receipt_id, "cancelled", Some("消息任务已取消"));
            }
            stale
        };
        if cancelled() {
            return;
        }
        // Keep the binding responder for cancellation and authentication. The
        // selected persona supplies only this turn's profile and circle role.
        let route_current = |message: &Incoming| {
            let Some(expected) = route.as_ref() else {
                return true;
            };
            let binding = self
                .lock()
                .runs
                .get(binding_id)
                .map(|run| run.binding.clone());
            binding
                .and_then(|b| self.select_circle_reply(&b, message))
                .as_ref()
                == Some(expected)
        };
        if !route_current(&message) {
            self.set_receipt(
                binding_id,
                &receipt_id,
                "cancelled",
                Some("圈子分工或智能体设置已变化"),
            );
            return;
        }
        let responder = route.as_ref().map(|r| &r.agent_id).or(agent_id.as_ref());
        let brain_root = if agent_id.is_some() {
            valid_root(&root).ok()
        } else {
            None
        };
        let (config, prompt) = match read_rules(&root, rules_dir.as_deref()) {
            Ok(rules) => rules,
            Err(_) => {
                self.set_receipt(
                    binding_id,
                    &receipt_id,
                    "error",
                    Some("无法读取自动回复规则，本次未发送。"),
                );
                return;
            }
        };
        let snapshot = if channel == "feishu" {
            feishu_conversation(&root, &profile, &message)
                .await
                .map(Some)
        } else {
            read_dingtalk_snapshot(
                &message,
                &[
                    std::time::Duration::from_secs(1),
                    std::time::Duration::from_secs(3),
                ],
                &cancelled,
                || dingtalk_conversation(&root, &profile, &message, &self_id),
            )
            .await
        };
        if cancelled() {
            return;
        }
        let snapshot = match snapshot {
            Ok(Some(rows)) => rows,
            Ok(None) => return,
            Err(error) => {
                self.fail_job(binding_id, &receipt_id, &error.message);
                return;
            }
        };
        let dingtalk_group = channel == "dingtalk" && message.kind != "direct";
        // The @ stream can win the race with the group stream and omit the
        // native parent. Only enrich an already-triggered mention in an
        // authorized group. Both snapshots must still agree on this row.
        if dingtalk_group
            && message.kind == "mention"
            && !message.recovered
            && message.quoted.is_none()
            && !self_id.is_empty()
            && message.sender != self_id
            && config.groups.contains(&message.conversation)
        {
            message.quoted = snapshot
                .iter()
                .find(|row| row.id == message.id)
                .and_then(|row| row.quoted.as_ref())
                .filter(|parent| parent.sender == self_id)
                .cloned();
        }
        let skip_reason = if !snapshot.iter().any(|row| row.id == message.id) {
            Some("原消息不可见或已撤回，保持沉默")
        } else if channel == "dingtalk"
            && message.kind == "direct"
            && !direct_current(&snapshot, &message)
        {
            Some("私聊身份不符或已收到新消息，保持沉默")
        } else if dingtalk_group && !super::dingtalk_quote::verify_group_target(&message, &snapshot)
        {
            Some("群消息或引用与历史记录不一致，保持沉默")
        } else if dingtalk_group
            && reply_trigger(&message, &config, 0, &self_id, route.as_ref()) != "reply"
        {
            Some("群消息未通过自动回复规则复核，保持沉默")
        } else {
            None
        };
        if let Some(reason) = skip_reason {
            self.set_receipt(binding_id, &receipt_id, "ignored", Some(reason));
            return;
        }
        if already_answered(&snapshot, &message, &self_id, channel == "feishu") {
            self.set_receipt(
                binding_id,
                &receipt_id,
                "ignored",
                Some("本人已回复，保持沉默"),
            );
            return;
        }
        let question = snapshot
            .iter()
            .find(|row| row.id == message.id)
            .map(|row| row.text.clone())
            .unwrap_or(message.text.clone());
        let quoted_text = message
            .quoted
            .as_ref()
            .filter(|quote| {
                channel == "dingtalk"
                    && !self_id.is_empty()
                    && quote.sender == self_id
                    && !quote.id.is_empty()
                    && !quote.text.trim().is_empty()
            })
            .map(|quote| {
                snapshot
                    .iter()
                    .find(|r| r.id == quote.id)
                    .map_or(quote.text.as_str(), |r| r.text.as_str())
            });
        let current_persona = || match (&agent_owner, responder) {
            (Some(owner), Some(id)) => self.personas.persona_reply_profile(owner, id),
            _ => None,
        };
        let persona = current_persona();
        if route.is_some() && persona.is_none() {
            self.set_receipt(
                binding_id,
                &receipt_id,
                "cancelled",
                Some("群聊智能体已不可用"),
            );
            return;
        }
        let read_brain = || match &persona {
            Some(reply) => agent_brain_instructions(&root, &reply.prompt),
            None => Ok(String::new()),
        };
        let brain = match read_brain() {
            Ok(instructions) => instructions,
            Err(message) => {
                self.fail_job(binding_id, &receipt_id, &message);
                return;
            }
        };
        let (name, role) = persona
            .as_ref()
            .map_or(("我的分身", binding_prompt.as_str()), |reply| {
                (reply.name.as_str(), reply.prompt.as_str())
            });
        let persona_model = persona
            .as_ref()
            .and_then(|profile| profile.model.as_deref());
        let model = if channel == "dingtalk" {
            config.dingtalk_model().or(persona_model)
        } else {
            persona_model
        };
        let Some(owner_hash) = agent_owner.as_ref() else {
            self.fail_job(
                binding_id,
                &receipt_id,
                "Message channel has no agent binding",
            );
            return;
        };
        let Some(client) = self
            .presence
            .owner_client(owner_hash)
            .filter(|client| !client.token.is_empty())
        else {
            self.fail_job(binding_id, &receipt_id, "需要登录 AIChat");
            return;
        };
        let history_key = sha256_hex(&[json!([
            binding_id,
            profile,
            root,
            owner_hash,
            responder,
            name,
            role,
            model,
            brain,
            config,
            prompt,
            conversation,
            message.sender
        ])
        .to_string()
        .as_bytes()]);
        let history_key = match &route {
            Some(r) => sha256_hex(&[history_key.as_bytes(), r.context.as_bytes()]),
            None => history_key,
        };
        let unchanged = || {
            if !route_current(&message) || current_persona() != persona {
                return false;
            }
            if let Some(id) = responder {
                let Some(expected_root) = &brain_root else {
                    return false;
                };
                let bound_root = self
                    .personas
                    .agent_root(owner_hash, id)
                    .and_then(|path| valid_root(&path).ok());
                if persona.is_none()
                    || bound_root.as_ref() != Some(expected_root)
                    || valid_root(&root).as_ref().ok() != Some(expected_root)
                {
                    return false;
                }
                if read_brain().as_ref().ok() != Some(&brain) {
                    return false;
                }
            }
            read_rules(&root, rules_dir.as_deref())
                .is_ok_and(|(live, rules)| live == config && rules == prompt)
        };
        let mut turn_history = Vec::new();
        let mut forecast = None;
        let answer = if channel == "dingtalk" {
            // Retain the verified-send cache for forecast state and anchored group quotes.
            let quote = quoted_text.map(dingtalk_quoted_context);
            let (history, previous) = if message.sender.is_empty()
                || (message.quoted.is_some() && quote.is_none())
            {
                (vec![], None)
            } else {
                self.lock()
                    .runs
                    .get(binding_id)
                    .map(|run| {
                        run.ding_history
                            .context(&history_key, None, quote.as_ref(), Some("本人"))
                    })
                    .unwrap_or_default()
            };
            let history = if !dingtalk_group || (quote.is_none() && message.quoted.is_none()) {
                let live = auto_reply::ding_history(&snapshot, &message, &self_id);
                if live.is_empty() && dingtalk_group {
                    history
                } else {
                    live
                }
            } else {
                history
            };
            let question = if message.kind == "mention" || message.mentioned_self {
                question
                    .trim()
                    .strip_prefix(['@', '＠'])
                    .and_then(|s| s.split_once(char::is_whitespace))
                    .map(|(_, rest)| rest.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&question)
            } else {
                &question
            };
            forecast = wechat_weather::parse(question, previous);
            let request = auto_reply::Request {
                channel: auto_reply::Channel::DingTalk {
                    guidance: ding_guidance(&brain, &prompt),
                },
                question: question.to_owned(),
                group: dingtalk_group.then(|| {
                    let mut group = json!({"quotedContext":quote});
                    if let Some(r) = &route {
                        group["circleRole"] = json!({"name":r.role,"context":r.context});
                    }
                    group
                }),
                history,
                forecast: forecast.clone(),
                scope: config.dingtalk_scope(
                    !dingtalk_group && !self_id.is_empty() && message.sender == self_id,
                ),
                root: root.clone(),
                name: name.to_owned(),
                prompt: role.to_owned(),
                model: model.map(str::to_string),
                client: Some(client),
            };
            let draft = Box::pin(auto_reply::generate(request, || {
                if cancelled() || !unchanged() {
                    return Err(PersonaError::bad(
                        "钉钉会话、知识范围或分身画像已更新，取消回复",
                    ));
                }
                Ok(())
            }))
            .await;
            match draft {
                Ok(result) if result["status"] == "draft" => result["text"]
                    .as_str()
                    .filter(|t| !t.trim().is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| "执行器未返回答案".to_string()),
                Ok(result) => {
                    self.set_receipt(
                        binding_id,
                        &receipt_id,
                        "ignored",
                        Some(result["failure"].as_str().unwrap_or("该请求需要主人处理")),
                    );
                    return;
                }
                Err(error) => Err(error.message),
            }
        } else {
            let evidence = auto_reply::FeishuEvidence::retrieve(&root, &config, &question).await;
            if cancelled() {
                return;
            }
            if !unchanged() {
                self.set_receipt(binding_id, &receipt_id, "ignored", Some("代答规则已变化"));
                return;
            }
            turn_history = if snapshot.is_empty() {
                self.lock()
                    .runs
                    .get(binding_id)
                    .and_then(|r| r.history.get(&history_key))
                    .cloned()
                    .unwrap_or_default()
            } else {
                conversation_context(&snapshot, &self_id, &message)
            };
            auto_reply::FeishuPrompt {
                name: persona.as_ref().map(|p| p.name.as_str()),
                role,
                brain: &brain,
                reply_prompt: &prompt,
                evidence: &evidence,
            }
            .generate(client, model, &turn_history, &question)
            .await
        };
        if cancelled() {
            return;
        }
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                self.fail_job(binding_id, &receipt_id, &error);
                return;
            }
        };
        let Some(text) = auto_reply::message_text(&answer) else {
            self.set_receipt(binding_id, &receipt_id, "ignored", Some("模型判断无需回复"));
            return;
        };
        let text = if dingtalk_group
            && responder.is_some_and(|id| !id.is_empty() && id != "default-persona")
            && persona.is_some()
        {
            let alias = crate::personas::identity::public_name(name, role).unwrap_or("分身");
            ding_persona_reply(&text, alias, route.as_ref().map(|r| r.role.as_str()))
        } else {
            text
        };
        let mut lookup_retried = false;
        let delivery = loop {
            let recheck = if channel == "feishu" {
                feishu_conversation(&root, &profile, &message).await
            } else {
                dingtalk_conversation(&root, &profile, &message, &self_id).await
            };
            match recheck {
                Ok(recheck) => {
                    // Unrelated new questions in a busy group must not cancel
                    // a verified reply to this specific message.
                    let same = if dingtalk_group && message.quoted.is_some() {
                        super::dingtalk_quote::verify_quoted_recheck(&message, &snapshot, &recheck)
                    } else {
                        recheck
                            .iter()
                            .map(|row| {
                                (row.id.as_str(), row.text.as_str(), row.time, row.automated)
                            })
                            .eq(snapshot.iter().map(|row| {
                                (row.id.as_str(), row.text.as_str(), row.time, row.automated)
                            }))
                    };
                    let context_changed = channel == "dingtalk"
                        && ((message.kind == "direct" && !direct_current(&recheck, &message))
                            || auto_reply::ding_history(&snapshot, &message, &self_id)
                                != auto_reply::ding_history(&recheck, &message, &self_id));
                    if !same
                        || context_changed
                        || already_answered(&recheck, &message, &self_id, channel == "feishu")
                    {
                        self.set_receipt(
                            binding_id,
                            &receipt_id,
                            "ignored",
                            Some("聊天已更新，取消过时回复"),
                        );
                        return;
                    }
                }
                Err(error)
                    if channel == "dingtalk" && cli::message_permission_denied(&error.message) =>
                {
                    self.fail_job(binding_id, &receipt_id, &error.message);
                    return;
                }
                Err(_) => {
                    // A failed re-read is treated like a stale conversation; the
                    // answer is canceled instead of being sent blind.
                    self.set_receipt(
                        binding_id,
                        &receipt_id,
                        "ignored",
                        Some("聊天已更新，取消过时回复"),
                    );
                    return;
                }
            }
            if !unchanged() {
                self.fail_job(
                    binding_id,
                    &receipt_id,
                    "Rules changed during execution; answer withheld",
                );
                return;
            }
            if cancelled() {
                return;
            }
            self.set_receipt(binding_id, &receipt_id, "sending", None);
            let delivery = if channel == "feishu" {
                match feishu_send(&root, &profile, &message, &receipt_id, &text, feishu_sender).await {
                    Ok((body, remote)) => Ok((body, remote)),
                    Err(DeliveryFailure { error, external_draft: None }) => Err(*error),
                    Err(DeliveryFailure { error, external_draft: Some(draft) }) => {
                        let mut inner = self.lock();
                        let Some(run) = inner.runs.get_mut(binding_id) else { return };
                        if run.active.get(&conversation) != Some(&receipt_id)
                            || run.binding.profile != profile || run.binding.root != root
                            || run.binding.channel != "feishu" || run.binding.agent_owner != agent_owner
                            || run.binding.agent_id != agent_id
                        {
                            return;
                        }
                        let partial = error.code == Some("DELIVERY_UNKNOWN");
                        if let Some(receipt) = run.receipts.iter_mut().find(|r| r["id"] == receipt_id) {
                            receipt["state"] = json!(if partial { "unknown" } else { "error" });
                            receipt["reason"] = json!(error.message);
                        }
                        Self::cancel_pending_replies(run, &conversation);
                        let inbox_store = inner.inbox.entry(binding_id.to_owned()).or_default();
                        if !inbox_store.paused.contains(&conversation) {
                            inbox_store.paused.push(conversation.clone());
                        }
                        inbox_store.messages.push(json!({
                            "id": format!("{receipt_id}-answer"), "conversation": conversation,
                            "sender": self_id, "text": draft, "time": now_ms(), "kind": message.kind,
                            "automated": true, "direction": "out", "feishuExternalDenied": true,
                            "state": if partial { "unknown" } else { "failed" }, "error": error.message
                        }));
                        trim_inbox(inbox_store);
                        // pump_now persists the inbox and notifies the owner on return.
                        return;
                    }
                }
            } else {
                dingtalk_send(&root, &profile, &message, &receipt_id, &text, true, true)
                    .await
                    .map(|remote| (text.clone(), remote))
            };
            if !lookup_retried
                && dingtalk_group
                && delivery
                    .as_ref()
                    .is_err_and(|e| e.code == Some("REPLY_LOOKUP_BUSY"))
            {
                // No part was dispatched. Reuse the generated answer and its key,
                // and repeat all identity, withdrawal and owner checks after waiting.
                lookup_retried = true;
                self.set_receipt(binding_id, &receipt_id, "running", None);
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                if cancelled() || !unchanged() {
                    self.set_receipt(binding_id, &receipt_id, "cancelled", Some("消息任务已取消"));
                    return;
                }
                continue;
            }
            break delivery;
        };
        match delivery {
            Ok((text, remote)) => {
                self.set_receipt(binding_id, &receipt_id, "done", None);
                {
                    let mut guard = self.lock();
                    let inner: &mut Inner = &mut guard;
                    if let Some(run) = inner.runs.get_mut(binding_id) {
                        let mut row = json!({
                            "id": format!("{receipt_id}-answer"),
                            "conversation": message.conversation,
                            "sender": self_id,
                            "text": text.clone(),
                            "time": now_ms(),
                            "kind": message.kind,
                            "automated": true,
                            "direction": "out",
                            "state": "sent",
                        });
                        if feishu_sender == FeishuSender::Representative {
                            row["sentAs"] = json!("bot");
                        }
                        if let Some(remote) = remote {
                            row["remoteMessageId"] = json!(remote);
                        }
                        let inbox_store = inner.inbox.entry(binding_id.to_string()).or_default();
                        inbox_store.messages.push(row);
                        trim_inbox(inbox_store);
                        if channel == "dingtalk" {
                            run.ding_history.record(
                                &history_key,
                                None,
                                &message.text,
                                &text,
                                forecast,
                            );
                            return;
                        }
                        run.history.insert(history_key.clone(), {
                            let mut rows = turn_history.clone();
                            rows.push((role_user(), message.text.clone()));
                            rows.push(("assistant".into(), answer.clone()));
                            rows.split_off(rows.len().saturating_sub(8))
                        });
                        if run.history.len() > 100 {
                            let first = run.history.keys().next().cloned();
                            if let Some(first) = first {
                                run.history.remove(&first);
                            }
                        }
                    }
                }
            }
            Err(error) if error.code == Some("DELIVERY_UNKNOWN") => {
                self.set_receipt(binding_id, &receipt_id, "unknown", Some(&error.message));
            }
            Err(error) => {
                self.fail_job(binding_id, &receipt_id, &error.message);
            }
        }
    }

    pub(crate) fn fail_job(&self, binding_id: &str, receipt_id: &str, reason: &str) {
        let mut inner = self.lock();
        if let Some(run) = inner.runs.get_mut(binding_id) {
            // Two companies can receive the same private message while only
            // one may read it. Keep denials on the receipt and preserve any
            // independent listener failure.
            if run.binding.channel != "dingtalk" || !cli::message_permission_denied(reason) {
                run.error = reason.to_string();
            }
            if let Some(receipt) = run
                .receipts
                .iter_mut()
                .find(|row| row["id"].as_str() == Some(receipt_id))
            {
                receipt["state"] = json!("error");
                receipt["reason"] = json!(reason);
            }
        }
        drop(inner);
    }

}
