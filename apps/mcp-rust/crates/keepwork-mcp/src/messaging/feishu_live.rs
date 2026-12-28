//! A bot subscription cannot see the user's inbox. Only use verified group
//! events as wake-ups. Personal CLI reads remain authoritative for all input.
use super::{cli::*, dingtalk::*, feishu::*, lifecycle::binding_owners, policy::*, service::*, *};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::{mpsc, watch},
    time::Instant,
};

const EVENT: &str = "im.message.receive_v1";
pub(super) const RECENT_MS: i64 = POLL_INTERVAL + 60_000;
// API timestamps are server time. With a slow workstation clock, --end now
// hides genuinely new messages even after their WebSocket event arrives.
// Extend only the upper bound, never the history or the activation boundary.
pub(super) fn server_end(local_end: i64) -> i64 {
    local_end.saturating_add(60_000)
}
const RECONNECT: Duration = Duration::from_secs(60);
const MAX_LINE: usize = 512 * 1024;

#[derive(Default)]
pub(crate) struct LiveStatus {
    ready: bool,
    last_hint: Option<i64>,
    last_group_read: Option<i64>,
    retry_ms: u64,
}

impl LiveStatus {
    pub(super) fn describe(&self, run: &Runtime, view: &mut Value) {
        let active = run.status == "listening" && run.binding.enabled;
        let groups = !run.binding.feishu_bot_reply_groups.is_empty();
        view["pollIntervalMs"] = json!(POLL_INTERVAL);
        view["feishuEventReady"] = json!(active && groups && self.ready);
        view["lastFeishuEventAt"] = json!(self.last_hint);
        view["lastFeishuGroupCheckAt"] = json!(self.last_group_read);
        view["feishuReadBackoffMs"] = json!(self.retry_ms);
    }
}

fn current<'a>(inner: &'a Inner, id: &str, generation: u64) -> Option<&'a Runtime> {
    inner.runs.get(id).filter(|r| {
        !inner.closed
            && r.generation == generation
            && r.binding.enabled
            && r.status == "listening"
            && r.owns_identity
            && r.binding.channel == "feishu"
    })
}

fn hint(event: &Value, binding: &Binding, user: &str) -> Option<String> {
    let chat = event["chat_id"].as_str()?;
    let bot = binding.feishu_bot_mentions.get(chat);
    if event["type"] != EVENT
        || event["chat_type"] != "group"
        || event["sender_type"] != "user"
        || !matches!(event["message_type"].as_str(), Some("text" | "post"))
        || !event["message_id"].as_str()?.starts_with("om_")
        || user.is_empty()
        || !(mentions_id(event, user) || bot.is_some_and(|b| mentions_id(event, &b.open_id)))
    {
        return None;
    }
    binding
        .feishu_bot_reply_groups
        .iter()
        .find(|s| s.as_str() == chat)
        .cloned()
}

fn ready(service: &MessagingService, id: &str, generation: u64, value: bool) {
    update(service, id, generation, |state| state.ready = value);
}

pub(super) fn backoff(service: &MessagingService, id: &str, generation: u64, delay_ms: u64) {
    update(service, id, generation, |state| state.retry_ms = delay_ms);
}

// Page tokens continue only the existing window. Do not speed up normal
// polling on activity: overlapping searches often return the same rows.
pub(super) fn poll_delay(pending: bool, completed_at: Option<i64>, now: i64) -> Duration {
    let remaining = POLL_INTERVAL - now.saturating_sub(completed_at.unwrap_or(now)).max(0);
    Duration::from_millis(if pending {
        30_000
    } else {
        remaining.clamp(30_000, POLL_INTERVAL) as u64
    })
}

fn update(
    service: &MessagingService,
    id: &str,
    generation: u64,
    change: impl FnOnce(&mut LiveStatus),
) {
    let owners = {
        let mut inner = service.lock();
        let Some(run) = inner.runs.get_mut(id) else {
            return;
        };
        if run.generation != generation {
            return;
        }
        let live = &mut run.feishu_live;
        let previous = (live.ready, live.retry_ms);
        change(live);
        if previous == (live.ready, live.retry_ms) {
            return;
        }
        service.bump_events();
        binding_owners(&inner, id)
    };
    service.bump_owners(owners);
}

// read_until is cancellation safe in select!. Limit each stream independently
// and reconnect on oversized/invalid framing instead of logging any payload.
async fn line<R: tokio::io::AsyncBufRead + Unpin>(input: &mut R, buf: &mut Vec<u8>) -> bool {
    let room = MAX_LINE.saturating_sub(buf.len());
    let mut limited = input.take(room as u64);
    matches!(limited.read_until(b'\n', buf).await, Ok(n) if n>0) && buf.ends_with(b"\n")
}

pub(super) async fn events(
    service: Arc<MessagingService>,
    id: String,
    generation: u64,
    hints: mpsc::Sender<String>,
    mut stop: watch::Receiver<bool>,
) {
    while !*stop.borrow() {
        let binding = {
            let inner = service.lock();
            let Some(run) = current(&inner, &id, generation) else {
                break;
            };
            run.binding.clone()
        };
        let mut retry = RECONNECT;
        if binding.feishu_bot_reply_groups.is_empty() {
            retry = Duration::from_secs(5);
        } else if let Ok(program) = resolve_lark() {
            let args = ["event", "consume", EVENT, "--as", "bot"].map(String::from);
            let app = binding.profile.split(':').next().unwrap_or("");
            if let Ok(mut child) = spawn_listener_child(&program, &args, app, &binding.root) {
                let mut out = BufReader::new(child.stdout.take().unwrap());
                let mut err = BufReader::new(child.stderr.take().unwrap());
                let (mut data, mut notice) = (Vec::new(), Vec::new());
                let mut check = tokio::time::interval(Duration::from_secs(3));
                let started = Instant::now();
                let mut listening = false;
                loop {
                    tokio::select! {
                        biased;
                        _ = listener_stopped(&mut stop) => break,
                        _ = check.tick() => {
                            let inner = service.lock();
                            let Some(run) = current(&inner,&id,generation) else {break};
                            if run.binding.feishu_bot_reply_groups.is_empty() {
                                retry = Duration::from_secs(1);
                                break;
                            }
                            if !listening && started.elapsed()>Duration::from_secs(25) {break;}
                        }
                        ok = line(&mut err, &mut notice) => {
                            if !ok {break;}
                            let status = String::from_utf8_lossy(&notice);
                            if status.trim() == "[event] ready event_key=im.message.receive_v1" {
                                listening = true;
                                ready(&service,&id,generation,true);
                            }
                            if status.contains("feishu-websocket: disconnected") {
                                ready(&service,&id,generation,false);
                            } else if listening && status.contains("feishu-websocket: connected") {
                                ready(&service,&id,generation,true);
                            }
                            notice.clear();
                        }
                        ok = line(&mut out, &mut data) => {
                            if !ok {break;}
                            if let Ok(event) = serde_json::from_slice::<Value>(&data) {
                                let mut inner = service.lock();
                                let Some(run) = current(&inner,&id,generation) else {break};
                                if let Some(group) = hint(&event,&run.binding,&run.self_id) {
                                    inner.runs.get_mut(&id).unwrap().feishu_live.last_hint = Some(now_ms());
                                    // Coalesce bursts. Each wake reads the latest page as the owner.
                                    let _ = hints.try_send(group);
                                }
                            }
                            data.clear();
                        }
                    }
                }
                ready(&service, &id, generation, false);
                reap_listener_children(vec![child]).await;
            }
        }
        tokio::select! {
            _ = listener_stopped(&mut stop) => break,
            _ = tokio::time::sleep(retry) => {}
        }
    }
}

// Do not scan the contact list. One explicitly approved group per tick, in
// rotation, also covers missed pushes and a bot that can only hear @bot.
pub(super) fn next_group(groups: &[String], cursor: &mut usize) -> Option<String> {
    if groups.is_empty() {
        return None;
    }
    let next = groups[*cursor % groups.len()].clone();
    *cursor = cursor.wrapping_add(1);
    Some(next)
}

fn personal_mention(
    row: &Value,
    group: &str,
    user: &str,
    bot: Option<&FeishuBotMention>,
    start: i64,
    end: i64,
) -> Option<Incoming> {
    if row["chat_id"] != group || row["message_id"].as_str()?.is_empty() {
        return None;
    }
    let msg = feishu_addressed_message(row, group, "group", user, bot)?;
    (msg.kind == "mention" && !msg.automated && (start..=end).contains(&msg.time)).then_some(msg)
}

pub(super) async fn group_page(
    service: &Arc<MessagingService>,
    id: &str,
    generation: u64,
    group: &str,
    since: i64,
) -> bool {
    let (root, profile, user) = {
        let inner = service.lock();
        let Some(run) = current(&inner, id, generation) else {
            return false;
        };
        if !run
            .binding
            .feishu_bot_reply_groups
            .iter()
            .any(|g| g == group)
        {
            return false;
        }
        (
            run.binding.root.clone(),
            run.binding.profile.clone(),
            run.self_id.clone(),
        )
    };
    let now = now_ms();
    let end = server_end(now);
    let start = (now - RECENT_MS).max(since);
    let app = profile.split(':').next().unwrap_or("");
    let args = [
        "im",
        "+chat-messages-list",
        "--chat-id",
        group,
        "--start",
        &iso_ms(start),
        "--end",
        &iso_ms(end),
        "--order",
        "desc",
        "--page-size",
        "50",
        "--no-reactions",
        "--as",
        "user",
        "--profile",
        app,
        "--format",
        "json",
    ]
    .map(String::from);
    let Ok(result) = lark_call(&args, &root).await else {
        return false;
    };
    let data = feishu_page(&result);
    let Some(rows) = data["messages"].as_array() else {
        return false;
    };
    let bot = {
        let mut inner = service.lock();
        let Some(run) = current(&inner, id, generation) else {
            return false;
        };
        if !run
            .binding
            .feishu_bot_reply_groups
            .iter()
            .any(|g| g == group)
        {
            return false;
        }
        let bot = run.binding.feishu_bot_mentions.get(group).cloned();
        inner.runs.get_mut(id).unwrap().feishu_live.last_group_read = Some(now_ms());
        bot
    };
    for row in rows.iter().rev() {
        if let Some(msg) = personal_mention(row, group, &user, bot.as_ref(), start, end) {
            service
                .handle_incoming_generation(id, msg, false, Some(generation))
                .await;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regular_polling_preserves_overlap_and_only_pages_continue_early() {
        let now = 1_000_000;
        assert_eq!(poll_delay(false, None, now), Duration::from_secs(600));
        assert_eq!(poll_delay(true, None, now), Duration::from_secs(30));
        assert_eq!(
            poll_delay(false, Some(now - 90_000), now),
            Duration::from_secs(510)
        );
        assert_eq!(poll_delay(false, Some(0), now), Duration::from_secs(30));
        assert_eq!(RECENT_MS - POLL_INTERVAL, 60_000);
    }
    #[test]
    fn only_confirmed_group_mentions_wake_the_user_read() {
        let mut groups = Binding {
            feishu_bot_reply_groups: vec!["oc_group".to_string()],
            ..Default::default()
        };
        let event = json!({"type":EVENT,"chat_id":"oc_group","chat_type":"group","message_id":"om_1","sender_type":"user",
            "message_type":"text","mentions":[{"id":"ou_me"}]});
        assert_eq!(hint(&event, &groups, "ou_me").as_deref(), Some("oc_group"));
        assert!(hint(&event, &Binding::default(), "ou_me").is_none());
        for (field, invalid) in [
            ("type", json!("other")),
            ("chat_type", json!("p2p")),
            ("message_id", Value::Null),
            ("sender_type", json!("bot")),
            ("mentions", json!([{"id":"ou_bot"}])),
            ("message_type", json!("image")),
        ] {
            let mut bad = event.clone();
            bad[field] = invalid;
            assert!(hint(&bad, &groups, "ou_me").is_none(), "{field}");
        }
        groups.feishu_bot_mentions.insert(
            "oc_group".into(),
            FeishuBotMention {
                open_id: "ou_bot".into(),
                since: 1,
            },
        );
        let mut app_event = event;
        app_event["mentions"] = json!([{"id":{"open_id":"ou_bot"}}]);
        assert_eq!(
            hint(&app_event, &groups, "ou_me").as_deref(),
            Some("oc_group")
        );
        app_event["chat_id"] = json!("oc_other");
        assert!(hint(&app_event, &groups, "ou_me").is_none());
    }

    #[test]
    fn personal_group_fallback_requires_recent_verified_mention() {
        let t = now_ms();
        let row = json!({"chat_id":"oc_a","message_id":"om_1","msg_type":"text","sender":{"id":"ou_me","sender_type":"user"},
            "content":"ping","create_time":t,"mentions":[{"id":"ou_me"}]});
        let read = |r: &Value| personal_mention(r, "oc_a", "ou_me", None, t - 10000, t);
        assert_eq!(read(&row).unwrap().kind, "mention");
        let mut ahead = row.clone();
        ahead["create_time"] = json!(t + 14_000);
        assert!(read(&ahead).is_none());
        assert!(
            personal_mention(&ahead, "oc_a", "ou_me", None, t - 10000, server_end(t)).is_some()
        );
        ahead["create_time"] = json!(t + 61_000);
        assert!(
            personal_mention(&ahead, "oc_a", "ou_me", None, t - 10000, server_end(t)).is_none()
        );
        for (field, invalid) in [
            ("deleted", json!(true)),
            ("chat_id", json!("oc_b")),
            ("sender", json!({"id":"bot","sender_type":"app"})),
            ("content", json!("【AI 代答】测试")),
            ("mentions", json!([])),
            ("create_time", json!(t - 20000)),
        ] {
            let mut bad = row.clone();
            bad[field] = invalid;
            assert!(read(&bad).is_none(), "{field}");
        }
        let bot = FeishuBotMention {
            open_id: "ou_bot".into(),
            since: t,
        };
        let read_bot = |r: &Value| personal_mention(r, "oc_a", "ou_me", Some(&bot), t - 10000, t);
        let mut app = row.clone();
        app["content"] = json!("@CLI hi");
        app["mentions"] = json!([{"id":"ou_other","name":"CLI"}]);
        assert!(read_bot(&app).is_none());
        app["mentions"] = json!([{"id":"ou_bot"}]);
        assert!(read(&app).is_none());
        assert!(!read_bot(&app).unwrap().mentioned_self);
        app["create_time"] = json!(t - 1);
        assert!(read_bot(&app).is_none());
        app["create_time"] = json!(t);
        app["mentions"] = json!([{"id":"ou_bot"},{"id":"ou_me"}]);
        assert!(read_bot(&app).unwrap().mentioned_self);
        let mut cursor = 0;
        let names = vec!["a".into(), "b".into()];
        assert!(next_group(&[], &mut cursor).is_none());
        for want in ["a", "b", "a"] {
            assert_eq!(next_group(&names, &mut cursor).unwrap(), want);
        }
    }

    #[tokio::test]
    async fn event_lines_are_bounded_and_require_a_complete_record() {
        for (bytes, want) in [
            (b"{}\n".to_vec(), true),
            (b"{}".to_vec(), false),
            (vec![b'a'; MAX_LINE + 1], false),
        ] {
            let mut buf = Vec::new();
            assert_eq!(line(&mut bytes.as_slice(), &mut buf).await, want);
            assert!(buf.len() <= MAX_LINE);
        }
    }
}
