//! Message flow: incoming decisions, job queue, reply execution, inbox views and actions.

use super::*;
use super::{dingtalk::*, feishu::*, lifecycle::*, policy::*, service::*};
use crate::personas::{auto_reply, wechat_weather, CircleReply};

pub(crate) struct InboxTextReply<'a> {
    pub(crate) request_id: &'a str,
    pub(crate) text: &'a str,
    pub(crate) ai_tag: bool,
}

fn ding_guidance(brain: &str, prompt: &str) -> auto_reply::DingGuidance {
    auto_reply::DingGuidance {
        brain: brain.into(),
        policy: if prompt == DEFAULT_PROMPT {
            DING_DEFAULT_PROMPT
        } else {
            prompt
        }
        .into(),
    }
}

fn direct_current(rows: &[Incoming], target: &Incoming) -> bool {
    let Some(current) = rows.iter().find(|r| r.id == target.id) else {
        return false;
    };
    !target.sender.is_empty()
        && current.sender == target.sender
        && current.conversation == target.conversation
        && !current.automated
        && !rows.iter().any(|r| {
            r.id != current.id
                && r.sender == target.sender
                && r.conversation == target.conversation
                && r.time > current.time
        })
}

// Feishu history is chronological even when the CLI rounds several messages
// to one minute. Compare against the target in this read, not its search time.
pub(super) fn already_answered(
    rows: &[Incoming],
    message: &Incoming,
    self_id: &str,
    feishu: bool,
) -> bool {
    let target_time = rows
        .iter()
        .find(|r| r.id == message.id)
        .map_or(message.time, |r| r.time);
    let later = if feishu {
        let Some(index) = rows.iter().position(|row| row.id == message.id) else {
            return true;
        };
        &rows[index + 1..]
    } else {
        rows
    };
    later.iter().any(|row| {
        row.conversation == message.conversation
            && row.id != message.id
            && (feishu || row.time >= target_time)
            && if row.automated {
                message.recovered
            } else {
                row.sender == self_id
            }
    })
}

pub(crate) enum IncomingDecision {
    Done,
    Save,
    SaveQueue,
}

#[derive(PartialEq)]
pub(crate) struct FeishuPreviewConfig {
    pub(crate) root: String,
    pub(crate) config: MessageConfig,
    pub(crate) prompt: String,
    profile: String,
    rules_dir: String,
}

pub(crate) async fn generate_reply<F, T>(
    channel: &str,
    model: Option<&str>,
    cancelled: impl Fn() -> bool,
    mut generate: impl FnMut(String, crate::personas::AnswerFormat) -> F,
) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>>,
{
    use crate::personas::{AnswerFormat, MODEL_AT_CAPACITY, MODEL_NOT_FOUND, MODEL_TOOL_MARKUP};
    let format = if channel == "dingtalk" {
        AnswerFormat::Json
    } else {
        AnswerFormat::Stream
    };
    let answer = generate(model.unwrap_or("keepwork-pro").into(), format).await;
    if channel == "dingtalk"
        && model.is_none()
        && answer.as_ref().err().is_some_and(|error| {
            matches!(
                error.as_str(),
                MODEL_AT_CAPACITY | MODEL_NOT_FOUND | MODEL_TOOL_MARKUP
            )
        })
        && !cancelled()
    {
        return generate("keepwork-flash".into(), format).await;
    }
    answer
}

pub(super) async fn read_dingtalk_snapshot<F, R>(
    message: &Incoming,
    delays: &[std::time::Duration],
    cancelled: impl Fn() -> bool,
    mut read: R,
) -> Result<Option<Vec<Incoming>>, MessageError>
where
    R: FnMut() -> F,
    F: std::future::Future<Output = Result<Vec<Incoming>, MessageError>>,
{
    let mut rows = read().await?;
    for delay in delays {
        if message.recovered || rows.iter().any(|row| row.id == message.id) {
            break;
        }
        if cancelled() {
            return Ok(None);
        }
        tokio::time::sleep(*delay).await;
        if cancelled() {
            return Ok(None);
        }
        rows = read().await?;
    }
    Ok(Some(rows))
}

pub(crate) fn trim_inbox(box_: &mut InboxStore) {
    // Match the listener's deduplication budget. A single live delivery after
    // a busy day's imports used to evict all but the latest 1,000 messages.
    const LIMIT: usize = 10_000;
    if box_.messages.len() > LIMIT {
        let drop_from = box_.messages.len() - LIMIT;
        box_.messages.drain(0..drop_from);
    }
}

fn insert_delivery(box_: &mut InboxStore, row: Value, time: i64) {
    // Search results can arrive newest first or lag behind an event.
    let index = box_
        .messages
        .partition_point(|m| m["time"].as_i64().unwrap_or(0) <= time);
    box_.messages.insert(index, row);
    trim_inbox(box_);
}

#[cfg(test)]
pub(crate) fn decide_incoming(
    inner: &mut Inner,
    binding_id: &str,
    message: &Incoming,
    recovered: bool,
    all_groups: bool,
) -> IncomingDecision {
    decide_routed(inner, binding_id, message, recovered, all_groups, None)
}

type DingScope = (Vec<String>, String);
const DING_WAIT_MS: i64 = 5 * 60 * 1000;

fn reply_trigger(
    message: &Incoming,
    config: &MessageConfig,
    since: i64,
    self_id: &str,
    route: Option<&CircleReply>,
) -> String {
    let reason = trigger(message, config, since, self_id);
    if reason == "not-triggered"
        && message.kind == "group"
        && !message.recovered
        && route.is_some_and(|r| r.named)
        && config.groups.contains(&message.conversation)
    {
        return "reply".into();
    }
    reason
}

pub(super) fn decide_routed(
    inner: &mut Inner,
    binding_id: &str,
    message: &Incoming,
    recovered: bool,
    all_groups: bool,
    circle_reply: Option<CircleReply>,
) -> IncomingDecision {
    let total: usize = inner
        .runs
        .values()
        .map(|run| run.queues.values().map(|queue| queue.len()).sum::<usize>())
        .sum();
    let Some(run) = inner.runs.get_mut(binding_id) else {
        return IncomingDecision::Done;
    };
    if !run.binding.enabled || inner.closed {
        return IncomingDecision::Done;
    }
    let first_feishu_sweep = run.binding.channel == "feishu"
        && run.starting
        && run.status == "connecting"
        && run.owns_identity;
    if run.status != "listening" && !first_feishu_sweep && !recovered {
        return IncomingDecision::Done;
    }
    // An @app can lose consent while the search or group read is in flight.
    if run.binding.channel == "feishu"
        && message.kind == "mention"
        && !message.mentioned_self
        && !run
            .binding
            .feishu_bot_mentions
            .get(&message.conversation)
            .is_some_and(|bot| message.time >= bot.since)
    {
        return IncomingDecision::Done;
    }
    // Disjoint-field borrows: `run` lives in inner.runs; the inbox map and the
    // identity set are sibling fields.
    let box_ = inner.inbox.entry(binding_id.to_string()).or_default();
    if box_.removed(&message.conversation, &message.id) {
        return IncomingDecision::Done;
    }
    if run.binding.channel == "dingtalk"
        && message.sender == run.self_id
        && box_.messages.iter().any(|row| {
            row["direction"] == "out"
                && row["image"].is_object()
                && (row["conversation"] == message.conversation
                    || row["remoteConversationId"] == message.conversation)
                && row["remoteMessageId"] == message.id
        })
    {
        return IncomingDecision::Done;
    }
    // DWS can replay the owner's own sends before the listener's start time.
    // The "old" trigger result must not turn these into incoming peer messages.
    let late_own_direct = run.binding.channel == "dingtalk"
        && message.kind == "direct"
        && !run.self_id.is_empty()
        && message.sender == run.self_id
        && message.time < run.since;
    if recovered || late_own_direct || (run.binding.channel == "feishu" && message.time < run.since)
    {
        if box_
            .messages
            .iter()
            .any(|row| row["id"] == message.id && row["conversation"] == message.conversation)
        {
            return IncomingDecision::Done;
        }
        let direction = if message.sender == run.self_id {
            "out"
        } else {
            "in"
        };
        insert_delivery(
            box_,
            message.to_row(direction, Some("synced")),
            message.time,
        );
        return IncomingDecision::Save;
    }
    if box_.messages.iter().any(|row| {
        matches!(
            row["state"].as_str(),
            Some("recovered" | "recovery-claimed" | "synced")
        ) && row["id"].as_str() == Some(message.id.as_str())
            && row["conversation"].as_str() == Some(message.conversation.as_str())
    }) {
        return IncomingDecision::Done;
    }
    let digest = digest_message(&run.identity, message);
    if run
        .seen
        .iter()
        .any(|key| key == &digest || key == &format!("{}:{}", digest, message.kind))
    {
        return IncomingDecision::Done;
    }
    // Only attempt recovery after deduplication and a failed read. Never
    // dispatch a message with broader defaults if the pair cannot be verified.
    let config = match read_rules(&run.binding.root, run.binding.rules_dir.as_deref()) {
        Ok((config, _)) => config,
        Err(_) => {
            let b = &inner.runs[binding_id].binding;
            let restored = super::rule_backup::ensure(&inner.home, inner, b)
                .and_then(|_| read_rules(&b.root, b.rules_dir.as_deref()));
            match restored {
                Ok((config, _)) => config,
                Err(error) => {
                    let run = inner.runs.get_mut(binding_id).unwrap();
                    if run.owns_identity {
                        inner.identities.remove(&run.identity);
                    }
                    halt_runtime(run);
                    run.status = "error".into();
                    run.error = error.message;
                    run.owns_identity = false;
                    run.identity.clear();
                    return IncomingDecision::Save;
                }
            }
        }
    };
    let run = inner.runs.get_mut(binding_id).unwrap();
    let box_ = inner.inbox.get_mut(binding_id).unwrap();
    let mut reason = reply_trigger(
        message,
        &config,
        run.since,
        &run.self_id,
        circle_reply.as_ref(),
    );
    // Only the bound account can ask itself in a private chat. The
    // subsequent DWS read must confirm that row and delivery goes to self_id.
    if reason == "self"
        && run.binding.channel == "dingtalk"
        && message.kind == "direct"
        && config.dingtalk_brain.as_deref() == Some("all")
        && !message.automated
        && !recovered
        && !automated_text(&message.text)
        && message.conversation == run.self_id
    {
        reason = "reply".into();
    }
    run.receipts
        .push(json!({ "id": digest, "time": now_ms(), "state": "ignored" }));
    if run.receipts.len() > 200 {
        let drop_from = run.receipts.len() - 200;
        run.receipts.drain(0..drop_from);
    }
    if reason == "self" {
        if run.binding.channel == "dingtalk" && !message.automated {
            if let Some(queue) = run.queues.get_mut(&message.conversation) {
                queue.retain(|job| {
                    if job.message.time > message.time {
                        return true;
                    }
                    if let Some(r) = run.receipts.iter_mut().find(|r| r["id"] == job.receipt_id) {
                        r["state"] = json!("ignored");
                        r["reason"] = json!("本人已回复，保持沉默");
                    }
                    false
                });
            }
        }
        // Frequent overlapping personal searches also return our own messages.
        // A later enriched self-mention has a different kind and remains eligible.
        if run.binding.channel == "feishu" {
            run.seen.push(format!("{}:{}", digest, message.kind));
            run.seen.drain(..run.seen.len().saturating_sub(10_000));
        }
        if !box_.messages.iter().any(|row| {
            row["direction"] == "out"
                && ((row["id"] == message.id && row["conversation"] == message.conversation)
                    || (row["state"] == "sent" && row["remoteMessageId"] == message.id
                        && (row["conversation"] == message.conversation
                            || row["remoteConversationId"] == message.conversation)))
        }) {
            let mut row = message.to_row("out", Some("sent"));
            row["remoteEvent"] = json!(true);
            insert_delivery(box_, row, message.time);
        }
        return IncomingDecision::Save;
    }
    if reason != "echo"
        && !box_.messages.iter().any(|row| {
            row["id"].as_str() == Some(message.id.as_str())
                && row["conversation"].as_str() == Some(message.conversation.as_str())
                && row["direction"].as_str() == Some("in")
        })
    {
        insert_delivery(box_, message.to_row("in", None), message.time);
    }
    let seen_key = if reason == "reply" {
        digest.clone()
    } else {
        format!("{}:{}", digest, message.kind)
    };
    run.seen.push(seen_key);
    if run.seen.len() > 10_000 {
        let drop_from = run.seen.len() - 10_000;
        run.seen.drain(0..drop_from);
    }
    if reason != "reply" {
        if let Some(receipt) = run
            .receipts
            .iter_mut()
            .find(|row| row["id"].as_str() == Some(digest.as_str()))
        {
            receipt["reason"] = json!(reason);
        }
        return IncomingDecision::Save;
    }
    if subscription_key(&config, all_groups) != run.subscriptions {
        if let Some(receipt) = run
            .receipts
            .iter_mut()
            .find(|row| row["id"].as_str() == Some(digest.as_str()))
        {
            receipt["state"] = json!("error");
            receipt["reason"] = json!("监听群或称呼开关已变化，请重新启用服务");
        }
        run.error = "监听群或称呼开关已变化，请重新启用服务".into();
        let (identity, owns) = (run.identity.clone(), run.owns_identity);
        run.identity = String::new();
        run.owns_identity = false;
        run.status = "error".into();
        if owns {
            inner.identities.remove(&identity);
        }
        halt_runtime(run);
        return IncomingDecision::Save;
    }
    if box_.paused.contains(&message.conversation) {
        if let Some(receipt) = run
            .receipts
            .iter_mut()
            .find(|row| row["id"].as_str() == Some(digest.as_str()))
        {
            receipt["reason"] = json!("taken-over");
        }
        return IncomingDecision::Save;
    }
    let now = now_ms();
    let ding = run.binding.channel == "dingtalk";
    // One pending turn per private conversation. Reordered events must
    // neither replace a newer question nor create a second reply.
    let mut total = total;
    if ding && message.kind == "direct" {
        if let Some(queue) = run.queues.get_mut(&message.conversation) {
            if queue.iter().any(|job| job.message.time > message.time) {
                if let Some(r) = run.receipts.last_mut() {
                    r["reason"] = json!("已有更新的私聊消息");
                }
                return IncomingDecision::Save;
            }
            for job in queue.drain(..) {
                total -= 1;
                if let Some(r) = run.receipts.iter_mut().find(|r| r["id"] == job.receipt_id) {
                    r["state"] = json!("ignored");
                    r["reason"] = json!("已合并到最新私聊消息");
                }
            }
        }
    }
    let queue_length = run
        .queues
        .get(&message.conversation)
        .map(|queue| queue.len())
        .unwrap_or(0);
    if total >= 100 || queue_length >= 20 {
        if let Some(receipt) = run
            .receipts
            .iter_mut()
            .find(|row| row["id"].as_str() == Some(digest.as_str()))
        {
            receipt["state"] = json!("rejected");
            receipt["reason"] = json!("Queue limit reached");
        }
        return IncomingDecision::Save;
    }
    let ready_at = if ding {
        now.max(message.time).saturating_add(DING_WAIT_MS)
    } else {
        now
    };
    let job = MessageJob {
        ready_at,
        circle_reply,
        message: message.clone(),
        receipt_id: digest.clone(),
        pending_group: None,
    };
    if let Some(receipt) = run
        .receipts
        .iter_mut()
        .find(|row| row["id"].as_str() == Some(digest.as_str()))
    {
        receipt["state"] = json!("queued");
        if let Some(map) = receipt.as_object_mut() {
            map.remove("reason");
        }
    }
    let times = box_
        .auto_reply_times
        .get(&message.conversation)
        .cloned()
        .unwrap_or_default();
    let wake = next_auto_reply_at(&times, now).max(ready_at);
    run.queues
        .entry(message.conversation.clone())
        .or_default()
        .push_back(job);
    run.wake.insert(message.conversation.clone(), wake);
    IncomingDecision::SaveQueue
}

impl MessagingService {
    pub(crate) async fn receive_event(
        self: &Arc<Self>,
        binding_id: &str,
        generation: u64,
        event: Value,
    ) {
        let (binding, self_id, since) = {
            let inner = self.lock();
            let Some(run) = inner.runs.get(binding_id).filter(|run| {
                run.generation == generation
                    && run.binding.enabled
                    && run.binding.channel == "dingtalk"
            }) else {
                return;
            };
            let (_, corp) = run.binding.listener_slot();
            if !belongs_to_organization(&event, corp)
                || !belongs_to_organization(&event["quoted_message"], corp)
            {
                return;
            }
            (run.binding.clone(), run.self_id.clone(), run.since)
        };
        let Some(mut message) = incoming_from_event(&event) else {
            return;
        };
        // A directly bound assistant has no circle role. Only match its
        // exact public name on our own account, not other users' headings.
        if message.kind != "direct" && message.sender == self_id && !message.automated {
            if let (Some(owner), Some(id)) = (&binding.agent_owner, &binding.agent_id) {
                if id != "default-persona" {
                    if let Some(profile) = self.personas.persona_reply_profile(owner, id) {
                        let alias =
                            crate::personas::identity::public_name(&profile.name, &profile.prompt)
                                .unwrap_or("分身");
                        let tag = ding_persona_tag(alias, None);
                        message.automated =
                            message.text.lines().next().is_some_and(|line| line == tag);
                    }
                }
            }
        }
        if message.kind != "direct" && event["quoted_message"].is_object() {
            if self
                .lock()
                .runs
                .get(binding_id)
                .is_none_or(|run| run.self_id == message.sender)
            {
                return;
            }
            let configured = read_rules(&binding.root, binding.rules_dir.as_deref())
                .is_ok_and(|(config, _)| config.groups.contains(&message.conversation));
            if !configured {
                message.quoted = None;
            } else if message.quoted.is_none() {
                message.quoted = super::dingtalk_quote::resolve_partial_quote(
                    &binding.root,
                    &binding.profile,
                    &message,
                    &event["quoted_message"],
                )
                .await;
            }
        }
        // A group event can precede the native @ event. A verified self
        // quote already triggers a job, but the outer @ still selects its role.
        let quotes_self = message.quoted.as_ref().is_some_and(|q| q.sender == self_id);
        if message.kind == "group"
            && message.time >= since
            && !message.automated
            && !self_id.is_empty()
            && message.sender != self_id
            && (event["quoted_message"].is_null() || quotes_self)
            && !event["forward_messages"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        {
            if let Some(token) = group_address(&message.text) {
                let eligible = read_rules(&binding.root, binding.rules_dir.as_deref()).is_ok_and(
                    |(config, _)| {
                        config.groups.contains(&message.conversation)
                            && (quotes_self
                                || trigger(&message, &config, since, &self_id) == "not-triggered")
                    },
                );
                if eligible {
                    message.mentioned_self = matches!(
                        tokio::time::timeout(
                            std::time::Duration::from_secs(8),
                            addressed_to_self(
                                &binding.root,
                                &binding.profile,
                                &message.conversation,
                                &self_id,
                                token
                            ),
                        )
                        .await,
                        Ok(Some(true))
                    );
                }
            }
        }
        self.handle_incoming_generation(binding_id, message, false, Some(generation))
            .await;
    }

    pub(super) fn select_circle_reply(
        &self,
        binding: &Binding,
        message: &Incoming,
    ) -> Option<CircleReply> {
        if binding.channel != "dingtalk"
            || binding.agent_id.as_deref() != Some("default-persona")
            || message.kind == "direct"
            || message.recovered
            || message.automated
            || automated_text(&message.text)
        {
            return None;
        }
        let target =
            json!({"channel":binding.channel,"account":binding.profile,"id":message.conversation});
        self.personas.circle_reply(
            &self.home,
            binding.agent_owner.as_deref()?,
            &binding.root,
            &target,
            &message.text,
            message.kind == "mention" || message.mentioned_self,
        )
    }

    pub(crate) async fn handle_incoming_generation(
        self: &Arc<Self>,
        binding_id: &str,
        message: Incoming,
        recovered: bool,
        generation: Option<u64>,
    ) {
        let mut message = message;
        message.recovered = recovered;
        let Some(binding) = self
            .lock()
            .runs
            .get(binding_id)
            .map(|run| run.binding.clone())
        else {
            return;
        };
        let all_groups = Self::has_available_agent(&binding, &self.personas.lock().rows);
        let route = if all_groups {
            self.select_circle_reply(&binding, &message)
        } else {
            None
        };
        let (decision, pending) = {
            let mut inner = self.lock();
            if generation.is_some_and(|value| {
                inner
                    .runs
                    .get(binding_id)
                    .is_none_or(|run| run.generation != value)
            }) {
                return;
            }
            let decision = decide_routed(
                &mut inner, binding_id, &message, recovered, all_groups, route,
            );
            enterprise::admit(&mut inner, binding_id, &message, decision)
        };
        if let Some(key) = pending {
            self.schedule_group_decision(key);
        }
        match decision {
            IncomingDecision::Done => {}
            IncomingDecision::Save => self.save_all(binding_id),
            IncomingDecision::SaveQueue => {
                self.save_all(binding_id);
                let service = Arc::clone(self);
                let watched = binding_id.to_string();
                tokio::spawn(async move {
                    service.pump_now(&watched).await;
                });
            }
        }
    }

    /// Persists binding state, receipts and inbox, then bumps persona watchers.
    pub fn save_all(&self, binding_id: &str) {
        let owners = {
            let inner = self.lock();
            self.persist_bindings(&inner);
            self.save_inbox(&inner);
            if let Some(run) = inner.runs.get(binding_id) {
                self.persist_run(run);
            }
            binding_owners(&inner, binding_id)
        };
        self.bump_owners(owners);
    }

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
                .and_then(|box_| box_.auto_reply_times.get(conversation))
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
            .and_then(|box_| box_.auto_reply_times.get(conversation))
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
            let box_ = inner.inbox.entry(binding_id.to_string()).or_default();
            let times = box_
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
                .map(|box_| box_.paused.contains(&conversation))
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
                    Err(DeliveryFailure { error, external_draft: None }) => Err(error),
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
                        let box_ = inner.inbox.entry(binding_id.to_owned()).or_default();
                        if !box_.paused.contains(&conversation) {
                            box_.paused.push(conversation.clone());
                        }
                        box_.messages.push(json!({
                            "id": format!("{receipt_id}-answer"), "conversation": conversation,
                            "sender": self_id, "text": draft, "time": now_ms(), "kind": message.kind,
                            "automated": true, "direction": "out", "feishuExternalDenied": true,
                            "state": if partial { "unknown" } else { "failed" }, "error": error.message
                        }));
                        trim_inbox(box_);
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
                        let box_ = inner.inbox.entry(binding_id.to_string()).or_default();
                        box_.messages.push(row);
                        trim_inbox(box_);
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

    // -----------------------------------------------------------------------
    // Inbox, options and persona-facing routes
    // -----------------------------------------------------------------------

    /// Cached live group name, then the agent's configured group display name,
    /// then the raw conversation ID — Node `inboxName` fallback order.
    /// Inbox display name for a conversation: runtime cache first, then the
    /// persona's configured messaging groups. `groups` is prefetched by the
    /// caller before the messaging lock is taken (the personas lock sits above).
    pub(crate) fn inbox_name(
        inner: &Inner,
        groups: &[Value],
        binding_id: &str,
        conversation: &str,
    ) -> String {
        let key = format!("{binding_id}\0{conversation}");
        if let Some((name, _)) = inner.group_names.get(&key) {
            if !name.is_empty() {
                return name.clone();
            }
        }
        let run = inner.runs.get(binding_id);
        let channel = run
            .map(|run| run.binding.channel.clone())
            .unwrap_or_else(|| "dingtalk".to_string());
        let profile = run
            .map(|run| run.binding.profile.clone())
            .unwrap_or_default();
        for group in groups {
            if group["id"].as_str() == Some(conversation)
                && group["account"].as_str() == Some(profile.as_str())
                && group["channel"].as_str().unwrap_or("dingtalk") == channel
            {
                if let Some(name) = group["name"].as_str().filter(|name| !name.is_empty()) {
                    return name.to_string();
                }
            }
        }
        conversation.to_string()
    }

    /// Return complete cached history immediately. Optional display-name reads
    /// run in a deduplicated, bounded background queue and never delay the view.
    pub async fn named_inbox_view(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        before: i64,
    ) -> Result<Value, MessageError> {
        let view = self
            .inbox_view(owner, agent_id, id, conversation, before)
            .await?;
        let (channel, root, profile, closed) = {
            let inner = self.lock();
            let run = inner
                .runs
                .get(id)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            (
                run.binding.channel.clone(),
                run.binding.root.clone(),
                run.binding.profile.clone(),
                inner.closed,
            )
        };

        // Group targets: the focused conversation, else every conversation whose
        // latest row is a group message, capped at 100 like Node.
        let mut group_targets: Vec<String> = if !conversation.is_empty() {
            let rows = view["messages"].as_array();
            let legacy_denial = channel == "feishu" && rows.is_some_and(|rows| {
                rows.iter().any(unclassified_denial)
            });
            if !legacy_denial && rows.is_some_and(|rows| {
                rows.last().is_some_and(|row| row["kind"] == "direct")
                    || rows
                        .iter()
                        .any(|row| row["chatName"].as_str().is_some_and(|s| !s.is_empty()))
            }) {
                Vec::new()
            } else {
                vec![conversation.to_string()]
            }
        } else {
            view["conversations"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter(|row| {
                            row.get("last").and_then(|last| last["kind"].as_str()) != Some("direct")
                                && row["last"]["chatName"].as_str().is_none_or(str::is_empty)
                        })
                        .take(100)
                        .filter_map(|row| row["id"].as_str())
                        .filter(|key| !key.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };

        // Sender targets: every inbound row in the focused window, else each
        // conversation's latest inbound row, deduplicated by the cache key.
        let mut sender_rows: Vec<Value> = if !conversation.is_empty() {
            view["messages"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .rev()
                        .filter(|row| row["direction"].as_str() == Some("in"))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        } else {
            view["conversations"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| row.get("last"))
                        .filter(|last| last["direction"].as_str() == Some("in"))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };
        // When we spoke last, the contact is still the last inbound sender.
        if conversation.is_empty() && matches!(channel.as_str(), "dingtalk" | "feishu") {
            let mut missing: HashSet<&str> = view["conversations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| {
                    row["last"]["kind"] == "direct"
                        && row["last"]["direction"] == "out"
                        && row["name"] == row["id"]
                })
                .filter_map(|row| row["id"].as_str())
                .collect();
            if !missing.is_empty() {
                if let Some(inbox) = self.lock().inbox.get(id) {
                    for row in inbox.messages.iter().rev() {
                        if row["direction"] == "in"
                            && row["kind"] == "direct"
                            && missing.remove(row["conversation"].as_str().unwrap_or(""))
                        {
                            sender_rows.push(row.clone());
                        }
                        if missing.is_empty() {
                            break;
                        }
                    }
                }
            }
        }
        let mut sender_targets: Vec<(String, Value)> = Vec::new();
        let mut seen = HashSet::new();
        for row in sender_rows {
            let sender = row["sender"].as_str().unwrap_or("");
            if sender.is_empty() || row["senderName"].as_str().is_some_and(|s| !s.is_empty()) {
                continue;
            }
            let key = format!(
                "{id}\0{channel}\0{profile}\0{root}\0{}\0{sender}",
                row["conversation"].as_str().unwrap_or("")
            );
            if seen.insert(key.clone()) {
                sender_targets.push((key, row));
            }
        }

        {
            let mut inner = self.lock();
            group_targets.retain(|group| {
                let key = format!("{id}\0{group}");
                let fresh = inner.group_names.get(&key).is_some_and(|(name, time)| {
                    now_ms() - *time < if name.is_empty() { 30_000 } else { 300_000 }
                });
                !closed
                    && !fresh
                    && inner.metadata_reads.len() < 512
                    && inner.metadata_reads.insert(format!("group\0{key}"))
            });
            sender_targets.retain(|(key, _)| {
                let fresh = inner
                    .sender_names
                    .get(key)
                    .is_some_and(|(name, time)| !name.is_empty() || now_ms() - *time < 30_000);
                !closed
                    && !fresh
                    && inner.metadata_reads.len() < 512
                    && inner.metadata_reads.insert(format!("sender\0{key}"))
            });
        }
        let warm_groups = (!group_targets.is_empty()).then(|| {
            tokio::spawn(warm_group_names(
                Arc::clone(self),
                id.to_string(),
                channel.clone(),
                root.clone(),
                profile.clone(),
                group_targets,
            ))
        });
        let warm_senders = (!sender_targets.is_empty()).then(|| {
            tokio::spawn(warm_sender_names(
                Arc::clone(self),
                channel,
                root,
                profile,
                sender_targets,
            ))
        });
        // Dropping JoinHandles detaches these bounded readers. Repeated view
        // requests share the in-flight keys rather than spawning more CLI calls.
        drop((warm_groups, warm_senders));
        Ok(view)
    }

    pub async fn inbox_view(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        before: i64,
    ) -> Result<Value, MessageError> {
        self.inbox_window(owner, agent_id, id, conversation, before, None)
    }
    pub(super) fn inbox_window(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        before: i64,
        before_id: Option<&str>,
    ) -> Result<Value, MessageError> {
        // Prefetch before the lock: personas owns the outer lock.
        let groups = self.personas.persona_messaging_groups(owner, agent_id);
        self.assert_agent_binding(owner, agent_id, id)?;
        let inner = self.lock();
        let (channel, profile, root) = {
            let run = inner
                .runs
                .get(id)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            (
                run.binding.channel.clone(),
                run.binding.profile.clone(),
                run.binding.root.clone(),
            )
        };
        let box_ = inner.inbox.get(id);
        let messages = box_.map(|box_| box_.messages.as_slice()).unwrap_or(&[]);
        let sender_name = |row: &Value| {
            if let Some(name) = row["senderName"].as_str().filter(|name| !name.is_empty()) {
                return name.to_owned();
            }
            let key = format!(
                "{id}\0{channel}\0{profile}\0{root}\0{}\0{}",
                row["conversation"].as_str().unwrap_or(""),
                row["sender"].as_str().unwrap_or("")
            );
            inner
                .sender_names
                .get(&key)
                .map(|(name, _)| name.clone())
                .unwrap_or_default()
        };
        let decorate = |row: &Value| {
            let mut value = row.clone();
            if let Some(keys) = value
                .as_object_mut()
                .and_then(|o| o.remove("feishuImageKeys"))
            {
                value["feishuImageCount"] = json!(keys.as_array().map_or(0, Vec::len));
            }
            value["senderName"] = json!(sender_name(row));
            if let Some(store) = box_ {
                store.decorate_message_action(&channel, &mut value);
            }
            value
        };
        let mut chat_names = HashMap::new();
        if channel == "feishu" {
            for row in messages {
                if let (Some(key), Some(name)) =
                    (row["conversation"].as_str(), row["chatName"].as_str())
                {
                    chat_names.insert(key, name);
                }
            }
        }
        let name_for = |key: &str, peer: Option<&Value>| {
            if let Some(name) = peer.map(sender_name).filter(|s| !s.is_empty()) {
                return name;
            }
            let name = Self::inbox_name(&inner, &groups, id, key);
            if name == key {
                if let Some(label) = chat_names.get(key) {
                    return (*label).to_owned();
                }
            }
            name
        };
        let direct_in = |row: &Value| row["kind"] == "direct" && row["direction"] == "in";
        let paused: HashSet<&str> = box_
            .map(|box_| box_.paused.iter().map(String::as_str).collect())
            .unwrap_or_default();
        if !conversation.is_empty() {
            // Select the requested page before cloning or decorating message bodies.
            let messages = if let Some(anchor) = before_id {
                let end = messages
                    .iter()
                    .rposition(|row| row["conversation"] == conversation && row["id"] == anchor)
                    .ok_or_else(|| MessageError::bad("消息位置已变化，请重新打开会话"))?;
                &messages[..end]
            } else {
                messages
            };
            let mut rows: Vec<Value> = messages
                .iter()
                .rev()
                .filter(|row| {
                    row["conversation"].as_str() == Some(conversation)
                        && row["time"]
                            .as_i64()
                            .map(|time| time < before)
                            .unwrap_or(true)
                })
                .take(50)
                .map(decorate)
                .collect();
            // A provider may return fewer than 50 messages while another
            // page is available. Don't jump across that gap into older cache.
            let boundary = rows.iter().position(|m| {
                m["id"].as_str().is_some_and(|key| {
                    inner
                        .older_pages
                        .get(&(id.into(), conversation.into(), key.into()))
                        .is_some_and(|next| !next.is_empty() && next != "-")
                })
            });
            if let Some(index) = boundary {
                rows.truncate(index + 1);
            }
            rows.reverse();
            let mut result = json!({
                "name": name_for(conversation, messages.iter().rev().find(|row| row["conversation"] == conversation && direct_in(row))),
                "messages": rows,
                "before": if rows.len() == 50 || boundary.is_some() { rows.first().and_then(|row| row["time"].as_i64()) } else { None },
                "paused": paused.contains(conversation),
            });
            if channel == "dingtalk" {
                result["replyImage"] = super::image_reply::capability();
                result["dingtalkInboxAiTagVersion"] = json!(1);
            }
            return Ok(result);
        }
        // Preserve first-seen conversation order while aggregating in one pass.
        // Keep references until the result is built: only each last body is cloned.
        let mut positions: HashMap<&str, usize> = HashMap::new();
        let mut peers = HashMap::new();
        let mut summaries: Vec<(&str, &Value, usize)> = Vec::new();
        for row in messages {
            let key = row["conversation"].as_str().unwrap_or("");
            if key.is_empty() {
                continue;
            }
            let index = if let Some(index) = positions.get(key) {
                *index
            } else {
                let index = summaries.len();
                positions.insert(key, index);
                summaries.push((key, row, 0));
                index
            };
            if direct_in(row) {
                peers.insert(key, row);
            }
            summaries[index].1 = row;
            summaries[index].2 += usize::from(inbox_unread(box_, key, row));
        }
        let conversations: Vec<Value> = summaries
            .into_iter()
            .map(|(key, last, unread)| {
                json!({
                    "id": key,
                    "name": name_for(key, peers.get(key).copied()),
                    "last": decorate(last),
                    "unread": unread,
                    "paused": paused.contains(key),
                })
            })
            .collect();
        Ok(json!({ "conversations": conversations }))
    }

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
        let box_ = inner.inbox.entry(id.to_string()).or_default();
        match action {
            "read" => {
                let now = now_ms();
                let current = box_.read.get(conversation).copied().unwrap_or(0);
                let read = std::cmp::max(current, now);
                box_.read.insert(conversation.to_string(), read);
                let future_ids: Vec<String> = box_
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
                box_.read_future
                    .insert(conversation.to_string(), future_ids);
            }
            "clear" => {
                if !conversation.is_empty() {
                    box_.messages
                        .retain(|row| row["conversation"].as_str() != Some(conversation));
                }
            }
            "pause" => {
                if !box_.paused.iter().any(|item| *item == conversation) {
                    box_.paused.push(conversation.to_string());
                }
                if let Some(run) = inner.runs.get_mut(id) {
                    Self::cancel_pending_replies(run, conversation);
                }
            }
            "resume" => {
                box_.paused.retain(|item| *item != conversation);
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
            let box_ = inner.inbox.entry(id.to_string()).or_default();
            if let Some(previous) = box_.messages.iter().find(|row| {
                row["id"].as_str() == Some(request_id) && row["direction"].as_str() == Some("out")
            }) {
                return Ok(previous.clone());
            }
            if let Some(state) = box_.sends.get(request_id) {
                return Ok(json!({ "id": request_id, "state": state }));
            }
            let Some(target) = box_.messages.iter().rev().find(|row| {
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
            if !box_.paused.iter().any(|item| *item == conversation) {
                box_.paused.push(conversation.to_string());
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
            box_.messages.push(row.clone());
            box_.sends.insert(request_id.to_string(), "unknown".into());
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
                failure.error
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
        let box_ = inner.inbox.entry(id.to_string()).or_default();
        box_.sends.insert(request_id.to_string(), state.into());
        // A live message can arrive while the CLI is waiting for a receipt.
        if let Some(row) = box_.messages.iter_mut().find(|row| {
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
            .and_then(|box_| {
                box_.messages.iter().find(|row| {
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

    pub(crate) fn feishu_preview_config(
        &self,
        owner: &str,
        agent_id: &str,
        binding_id: &str,
    ) -> Result<FeishuPreviewConfig, PersonaError> {
        self.with_feishu_binding(owner, agent_id, binding_id, |inner, binding, _| {
            let dir = super::feishu_settings::checked_feishu_rules_dir(inner, binding)?;
            let (config, prompt) = read_rules(&binding.root, Some(dir))?;
            Ok(FeishuPreviewConfig {
                root: binding.root.clone(),
                config,
                prompt,
                profile: binding.profile.clone(),
                rules_dir: dir.to_owned(),
            })
        })
        .map_err(MessageError::into_persona_error)
    }

    // This read-only endpoint cannot follow a matching root into another
    // persona's organization. It never starts a listener or reads the inbox.
    pub(crate) fn dingtalk_preview_config(
        &self,
        owner: &str,
        agent_id: &str,
        binding_id: &str,
        root: &str,
    ) -> Result<(MessageConfig, String), PersonaError> {
        let rules_dir = {
            let inner = self.lock();
            let binding = &inner
                .runs
                .get(binding_id)
                .filter(|run| {
                    run.binding.channel == "dingtalk"
                        && run.binding.root == root
                        && run.binding.agent_owner.as_deref() == Some(owner)
                        && run.binding.agent_id.as_deref() == Some(agent_id)
                })
                .ok_or_else(|| PersonaError::bad("钉钉账号不属于此分身"))?
                .binding;
            binding.rules_dir.clone()
        };
        read_rules(root, rules_dir.as_deref()).map_err(|error| error.into_persona_error())
    }

    pub(crate) fn dingtalk_preview_rules(
        &self,
        owner: &str,
        agent_id: &str,
        binding_id: &str,
        root: &str,
        saved_prompt: &str,
    ) -> Result<(DingScope, auto_reply::DingGuidance, Option<String>), PersonaError> {
        if binding_id.is_empty() {
            return Ok(Default::default());
        }
        let (rules, prompt) = self.dingtalk_preview_config(owner, agent_id, binding_id, root)?;
        // Only the persisted persona may refer to brain files. A temporary
        // prompt can change advice, never which files are read.
        let brain = agent_brain_instructions(root, saved_prompt).map_err(PersonaError::bad)?;
        let model = rules.dingtalk_model().map(str::to_owned);
        Ok((
            rules.dingtalk_scope(false),
            ding_guidance(&brain, &prompt),
            model,
        ))
    }

    pub fn messaging_options(&self, owner: &str, agent_id: &str) -> Value {
        json!({
            "version": 1,
            "nicknameVersion": 1,
            "nicknameRoutingVersion": 1,
            "roleWriteVersion": 1,
            "feishuSettingsVersion": 1,
            "feishuResponderVersion": 1,
            "feishuGroupDeliveryVersion": 1,
            "feishuBotMentionVersion": 1,
            "feishuPreviewVersion": 1,
            "feishuPublicBrainVersion": 1,
            "dingtalkAutoReplyPreviewVersion": 1,
            "dingtalkPreviewWikiVersion": 1,
            "dingtalkBrainSearchVersion": 1,
            "dingtalkResponderVersion": 1,
            "dingtalkMultiAccountVersion": 1,
            "dingtalkBrainMigrationVersion": 1,
            "dingtalkBrainConflict": self.dingtalk_brain_conflict(owner, agent_id,
                &self.personas.agent_root(owner, agent_id).unwrap_or_default()),
            "dingtalkNewAccountDefaults": { "config": default_config(), "prompt": DING_DEFAULT_PROMPT },
            "channels": agent_bindings_views(self, owner, agent_id),
        })
    }

    pub async fn agent_groups(
        &self,
        owner: &str,
        agent_id: &str,
        binding: &str,
        query: &str,
    ) -> Result<Value, MessageError> {
        self.assert_agent_binding(owner, agent_id, binding)?;
        let (channel, root, profile) = {
            let inner = self.lock();
            let run = inner
                .runs
                .get(binding)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            (
                run.binding.channel.clone(),
                run.binding.root.clone(),
                run.binding.profile.clone(),
            )
        };
        let mut groups = if channel == "feishu" {
            feishu_groups(&root, &profile, query, &self.metadata_gate).await?
        } else {
            dingtalk_groups(&root, &profile, query).await?
        };
        if let Some(rows) = groups["groups"].as_array_mut() {
            rows.truncate(50);
            let mut inner = self.lock();
            for row in rows {
                if let Some(key) = row["id"].as_str() {
                    let name = row["name"].as_str().unwrap_or(key).to_string();
                    // An unresolved Feishu row still carries name=id for older
                    // clients. Do not overwrite a real cached name with it.
                    if !name.is_empty() && (channel != "feishu" || name != key) {
                        inner
                            .group_names
                            .insert(format!("{binding}\0{key}"), (name, now_ms()));
                        if inner.group_names.len() > 1000 {
                            let first = inner.group_names.keys().next().cloned();
                            if let Some(first) = first {
                                inner.group_names.remove(&first);
                            }
                        }
                    }
                }
            }
        }
        Ok(groups)
    }
}

fn unclassified_denial(row: &Value) -> bool {
    row["direction"] == "out" && row["kind"] != "direct" && row["state"] == "failed"
        && row["error"] == FEISHU_DENIED && row["feishuExternalDenied"].is_null()
}

/// Up to four concurrent readers share the queue. Failed lookups keep saved names.
pub(crate) async fn warm_group_names(
    service: Arc<MessagingService>,
    binding_id: String,
    channel: String,
    root: String,
    profile: String,
    targets: Vec<String>,
) {
    let queue = Arc::new(Mutex::new(VecDeque::from(targets)));
    let mut workers = Vec::new();
    for _ in 0..4 {
        let queue = Arc::clone(&queue);
        let service = Arc::clone(&service);
        let (binding_id, channel, root, profile) = (
            binding_id.clone(),
            channel.clone(),
            root.clone(),
            profile.clone(),
        );
        workers.push(tokio::spawn(async move {
            loop {
                if service.lock().closed {
                    return;
                }
                let group = match queue
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .pop_front()
                {
                    Some(group) => group,
                    None => return,
                };
                let key = format!("{binding_id}\0{group}");
                let pending = format!("group\0{key}");
                let Ok(_permit) = service.metadata_gate.acquire().await else {
                    return;
                };
                let valid = {
                    let inner = service.lock();
                    !inner.closed
                        && inner.runs.get(&binding_id).is_some_and(|run| {
                            run.binding.channel == channel
                                && run.binding.profile == profile
                                && run.binding.root == root
                        })
                };
                if !valid {
                    service.lock().metadata_reads.remove(&pending);
                    continue;
                }
                let (read, external) = if channel == "feishu" {
                    feishu_group_metadata(&root, &profile, &group).await.unwrap_or_default()
                } else {
                    (dingtalk_group_name(&root, &profile, &group).await.ok(), false)
                };
                let mut inner = service.lock();
                inner.metadata_reads.remove(&pending);
                if inner.closed
                    || !inner.runs.get(&binding_id).is_some_and(|run| {
                        run.binding.channel == channel
                            && run.binding.profile == profile
                            && run.binding.root == root
                    })
                {
                    continue;
                }
                // Enrich receipts from older clients during the existing name lookup.
                // Reading history must never re-pause a conversation the owner resumed.
                if external {
                    if let Some(store) = inner.inbox.get_mut(&binding_id) {
                        for row in &mut store.messages {
                            if row["conversation"] == group && unclassified_denial(row) {
                                row["feishuExternalDenied"] = json!(true);
                            }
                        }
                    }
                }
                let name = read
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| {
                        inner
                            .group_names
                            .get(&key)
                            .map(|(name, _)| name.clone())
                            .unwrap_or_default()
                    });
                inner.group_names.insert(key, (name, now_ms()));
                if inner.group_names.len() > 1000 {
                    if let Some(first) = inner.group_names.keys().next().cloned() {
                        inner.group_names.remove(&first);
                    }
                }
            }
        }));
    }
    for worker in workers {
        let _ = worker.await;
    }
}

/// Node-style bounded warm for sender display names: resolved names stay valid
/// for this process, failed lookups cache an empty name and retry after 30
/// seconds so contact permission gaps never hide history.
pub(crate) async fn warm_sender_names(
    service: Arc<MessagingService>,
    channel: String,
    root: String,
    profile: String,
    targets: Vec<(String, Value)>,
) {
    let queue = Arc::new(Mutex::new(VecDeque::from(targets)));
    let mut workers = Vec::new();
    for _ in 0..4 {
        let queue = Arc::clone(&queue);
        let service = Arc::clone(&service);
        let (channel, root, profile) = (channel.clone(), root.clone(), profile.clone());
        workers.push(tokio::spawn(async move {
            loop {
                if service.lock().closed {
                    return;
                }
                let (key, row) = match queue
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .pop_front()
                {
                    Some(item) => item,
                    None => return,
                };
                let pending = format!("sender\0{key}");
                let binding_id = key.split('\0').next().unwrap_or("");
                let Ok(_permit) = service.metadata_gate.acquire().await else {
                    return;
                };
                let valid = {
                    let inner = service.lock();
                    !inner.closed
                        && inner.runs.get(binding_id).is_some_and(|run| {
                            run.binding.channel == channel
                                && run.binding.profile == profile
                                && run.binding.root == root
                        })
                };
                if !valid {
                    service.lock().metadata_reads.remove(&pending);
                    continue;
                }
                let sender = row["sender"].as_str().unwrap_or("").to_string();
                let read = if channel == "feishu" {
                    feishu_sender_name(&root, &profile, &sender).await
                } else {
                    dingtalk_sender_name(&root, &profile, &row).await
                };
                let mut inner = service.lock();
                inner.metadata_reads.remove(&pending);
                if inner.closed
                    || !inner.runs.get(binding_id).is_some_and(|run| {
                        run.binding.channel == channel
                            && run.binding.profile == profile
                            && run.binding.root == root
                    })
                {
                    continue;
                }
                let name = read
                    .ok()
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| {
                        inner
                            .sender_names
                            .get(&key)
                            .map(|(name, _)| name.clone())
                            .unwrap_or_default()
                    });
                let notify = channel == "dingtalk" && row["kind"] == "direct" && !name.is_empty();
                let owners = if notify {
                    binding_owners(&inner, binding_id)
                } else {
                    Vec::new()
                };
                inner.sender_names.insert(key, (name, now_ms()));
                if inner.sender_names.len() > 1000 {
                    if let Some(first) = inner.sender_names.keys().next().cloned() {
                        inner.sender_names.remove(&first);
                    }
                }
                drop(inner);
                service.bump_owners(owners);
            }
        }));
    }
    for worker in workers {
        let _ = worker.await;
    }
}

pub(crate) fn role_user() -> String {
    "user".to_string()
}

pub(super) fn binding_responder(binding: &Value, owner: &str, agent_id: &str) -> &'static str {
    if binding["agentId"].is_null() && binding["agentOwner"].is_null() {
        "unbound"
    } else if binding["agentId"] != agent_id {
        "other"
    } else if binding["agentOwner"] == owner {
        "current"
    } else if binding["peers"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|peer| peer["owner"] == owner && peer["agentId"] == agent_id)
    }) {
        "peer"
    } else {
        "other"
    }
}

pub(crate) fn agent_bindings_views(
    service: &MessagingService,
    owner: &str,
    agent_id: &str,
) -> Vec<Value> {
    service
        .agent_bindings(owner, agent_id)
        .iter()
        .map(|binding| {
            let responder = binding_responder(binding, owner, agent_id);
            json!({
                "responder": responder,
                "binding": binding["id"],
                "channel": binding["channel"],
                "account": binding["profile"],
                "status": binding["status"],
                "error": binding["error"],
                "nicknameErrors": binding["nicknameErrors"],
                "listening": binding["listening"],
            })
        })
        .collect()
}

/// Node keeps per-owner read cursors; this slice stores them per conversation
/// because multi-agent scope routing is out of slice.
pub(crate) fn inbox_unread(box_: Option<&InboxStore>, conversation: &str, row: &Value) -> bool {
    let Some(box_) = box_ else { return false };
    let key = conversation;
    let direction_in = row["direction"].as_str() == Some("in");
    let automated = row["automated"].as_bool() == Some(true);
    let time = row["time"].as_i64().unwrap_or(0);
    let id = row["id"].as_str().unwrap_or("");
    let read = box_.read.get(key).copied().unwrap_or(0);
    let claimed = box_
        .read_future
        .get(key)
        .map(|rows| rows.iter().any(|claimed| claimed == id))
        .unwrap_or(false);
    direction_in && !automated && !claimed && time > read
}
