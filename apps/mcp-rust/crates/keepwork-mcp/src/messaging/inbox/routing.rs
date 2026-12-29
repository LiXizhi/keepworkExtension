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

pub(crate) fn trim_inbox(inbox_store: &mut InboxStore) {
    // Match the listener's deduplication budget. A single live delivery after
    // a busy day's imports used to evict all but the latest 1,000 messages.
    const LIMIT: usize = 10_000;
    if inbox_store.messages.len() > LIMIT {
        let drop_from = inbox_store.messages.len() - LIMIT;
        inbox_store.messages.drain(0..drop_from);
    }
}

fn insert_delivery(inbox_store: &mut InboxStore, row: Value, time: i64) {
    // Search results can arrive newest first or lag behind an event.
    let index = inbox_store
        .messages
        .partition_point(|m| m["time"].as_i64().unwrap_or(0) <= time);
    inbox_store.messages.insert(index, row);
    trim_inbox(inbox_store);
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
    let inbox_store = inner.inbox.entry(binding_id.to_string()).or_default();
    if inbox_store.removed(&message.conversation, &message.id) {
        return IncomingDecision::Done;
    }
    if run.binding.channel == "dingtalk"
        && message.sender == run.self_id
        && inbox_store.messages.iter().any(|row| {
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
        if inbox_store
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
            inbox_store,
            message.to_row(direction, Some("synced")),
            message.time,
        );
        return IncomingDecision::Save;
    }
    if inbox_store.messages.iter().any(|row| {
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
    let inbox_store = inner.inbox.get_mut(binding_id).unwrap();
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
        if !inbox_store.messages.iter().any(|row| {
            row["direction"] == "out"
                && ((row["id"] == message.id && row["conversation"] == message.conversation)
                    || (row["state"] == "sent" && row["remoteMessageId"] == message.id
                        && (row["conversation"] == message.conversation
                            || row["remoteConversationId"] == message.conversation)))
        }) {
            let mut row = message.to_row("out", Some("sent"));
            row["remoteEvent"] = json!(true);
            insert_delivery(inbox_store, row, message.time);
        }
        return IncomingDecision::Save;
    }
    if reason != "echo"
        && !inbox_store.messages.iter().any(|row| {
            row["id"].as_str() == Some(message.id.as_str())
                && row["conversation"].as_str() == Some(message.conversation.as_str())
                && row["direction"].as_str() == Some("in")
        })
    {
        insert_delivery(inbox_store, message.to_row("in", None), message.time);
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
    if inbox_store.paused.contains(&message.conversation) {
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
    let times = inbox_store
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

