//! Feishu event hints, polling windows and durable read checkpoints.
use super::*;

pub(crate) async fn feishu_poll_task(
    service: Arc<MessagingService>,
    binding_id: String,
    generation: u64,
    mut checkpoint: FeishuCheckpoint,
    cursor_path: PathBuf,
    mut stop: tokio::sync::watch::Receiver<bool>,
    done: tokio::sync::watch::Sender<bool>,
) {
    use crate::messaging::feishu_live as live;
    use std::time::Duration;
    use tokio::time::Instant;
    let (hint_tx, mut hints) = tokio::sync::mpsc::channel(1);
    let (end_events, event_stop) = tokio::sync::watch::channel(false);
    let events = tokio::spawn(live::events(
        service.clone(),
        binding_id.clone(),
        generation,
        hint_tx,
        event_stop,
    ));
    let mut next = Instant::now() + live::poll_delay(checkpoint.window.is_some(), None, now_ms());
    let mut group_cursor = 0;
    let mut group_retry = HashMap::<String, Instant>::new();
    let mut failures = 0u32;
    loop {
        let hint = tokio::select! {
            biased;
            _ = listener_stopped(&mut stop) => break,
            _ = tokio::time::sleep_until(next) => None,
            Some(group) = hints.recv(), if failures == 0 => Some(group),
        };
        if *stop.borrow() {
            break;
        }
        let (root, profile, group) = {
            let inner = service.lock();
            match inner.runs.get(&binding_id) {
                Some(run)
                    if run.generation == generation && run.binding.enabled && !inner.closed =>
                {
                    let group = hint.clone().or_else(|| {
                        if checkpoint.window.is_some() {
                            return None;
                        }
                        live::next_group(&run.binding.feishu_bot_reply_groups, &mut group_cursor)
                    });
                    (run.binding.root.clone(), run.binding.profile.clone(), group)
                }
                _ => break,
            }
        };
        let wake = hint.is_some();
        group_retry.retain(|_, until| *until > Instant::now());
        let group = group.filter(|group_id| !group_retry.contains_key(group_id));
        if wake && group.is_none() {
            continue;
        }
        let window_end = checkpoint
            .window
            .as_ref()
            .and_then(|window| window["end"].as_i64());
        let work = async {
            let (_, user) = feishu_identity(&root, Some(&profile))
                .await
                .map_err(|error| error.message)?;
            let since = checkpoint.since;
            let search = async {
                if wake {
                    return Ok(());
                }
                feishu_search_page(
                    &service,
                    &binding_id,
                    generation,
                    &root,
                    &profile,
                    &user,
                    &mut checkpoint,
                    &cursor_path,
                )
                .await
            };
            let groups = async {
                if let Some(group_id) = group {
                    let success = tokio::time::timeout(
                        Duration::from_secs(5),
                        live::group_page(&service, &binding_id, generation, &group_id, since),
                    )
                    .await
                    .unwrap_or(false);
                    group_retry.insert(
                        group_id,
                        Instant::now() + Duration::from_secs(if success { 1 } else { 60 }),
                    );
                }
            };
            let (result, ()) = tokio::join!(search, groups);
            result
        };
        let outcome: Result<(), String> = tokio::select! {
            biased;
            _ = listener_stopped(&mut stop) => break,
            result = work => result,
        };
        match outcome {
            Ok(()) => {
                if !wake {
                    next = Instant::now()
                        + live::poll_delay(checkpoint.window.is_some(), window_end, now_ms());
                }
                if failures > 0 {
                    failures = 0;
                    live::backoff(&service, &binding_id, generation, 0);
                }
            }
            Err(message) => {
                if *stop.borrow() {
                    break;
                }
                let retry = if message == FEISHU_MONTH_LIMIT {
                    None
                } else if message == FEISHU_RATE_LIMIT {
                    Some(600u64 << failures.min(2))
                } else if message == "Feishu login required" && failures == 0 {
                    Some(5)
                } else if !needs_repair_text(&message) && failures < 3 {
                    Some([10, 30, 60][failures as usize])
                } else {
                    None
                };
                if let Some(seconds) = retry {
                    failures += 1;
                    next = Instant::now() + Duration::from_secs(seconds);
                    live::backoff(&service, &binding_id, generation, seconds * 1000);
                    continue;
                }
                if message == FEISHU_MONTH_LIMIT || needs_repair_text(&message) {
                    let mut guard = service.lock();
                    let inner: &mut Inner = &mut guard;
                    if inner.closed
                        || inner
                            .runs
                            .get(&binding_id)
                            .is_none_or(|run| run.generation != generation || !run.binding.enabled)
                    {
                        break;
                    }
                    let (identity, owns) = match inner.runs.get(&binding_id) {
                        Some(run) => (run.identity.clone(), run.owns_identity),
                        None => break,
                    };
                    if let Some(run) = inner.runs.get_mut(&binding_id) {
                        run.status = "error".into();
                        run.error = message.clone();
                        run.owns_identity = false;
                        run.identity = String::new();
                    }
                    if owns {
                        inner.identities.remove(&identity);
                    }
                    let owners = service.persist_run_and_notify(&mut guard, &binding_id);
                    drop(guard);
                    service.bump_owners(owners);
                    break;
                }
                {
                    let mut inner = service.lock();
                    if let Some(run) = inner.runs.get_mut(&binding_id) {
                        if run.generation != generation || !run.binding.enabled {
                            break;
                        }
                        run.status = "listening-tick".into();
                    }
                }
                service
                    .disconnected_generation(&binding_id, "Listener disconnected", Some(generation))
                    .await;
                break;
            }
        }
    }
    end_events.send_replace(true);
    let _ = events.await;
    finish_feishu_poll(&service, &binding_id, generation);
    let _ = done.send(true);
}

pub(super) fn finish_feishu_poll(service: &MessagingService, binding_id: &str, generation: u64) {
    let mut inner = service.lock();
    if let Some(run) = inner.runs.get_mut(binding_id) {
        if run.generation != generation {
            return;
        }
        run.stop = None;
        if run.status == "listening" || run.status == "listening-tick" {
            run.status = "stopped".into();
        }
    }
}

pub(super) fn read_feishu_checkpoint(cursor_path: &Path) -> FeishuCheckpoint {
    let mut parsed = FeishuCheckpoint {
        since: now_ms(),
        window: None,
    };
    if let Ok(text) = std::fs::read_to_string(cursor_path) {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            if let Some(since) = value["since"].as_i64() {
                parsed.since = since;
            }
            parsed.window = value.get("window").cloned().filter(Value::is_object);
        }
    }
    parsed
}

fn save_feishu_checkpoint(
    service: &MessagingService,
    binding_id: &str,
    generation: u64,
    checkpoint: &FeishuCheckpoint,
    cursor_path: &Path,
) -> Result<(), String> {
    let inner = service.lock();
    if inner.closed
        || inner
            .runs
            .get(binding_id)
            .is_none_or(|run| run.generation != generation || !run.binding.enabled)
    {
        return Err("Cancelled".into());
    }
    write_json_private(
        cursor_path,
        &json!({ "since": checkpoint.since, "window": checkpoint.window }),
    );
    Ok(())
}

// Search indexing can lag behind group history. Preserve the legacy 11/22
// minute recovery windows regardless of how often we check for new messages.
const FEISHU_RECENT_MS: i64 = super::feishu_live::RECENT_MS;

pub(in crate::messaging) fn feishu_search_start(since: i64, end: i64) -> i64 {
    since.max(end.saturating_sub(2 * FEISHU_RECENT_MS))
}

pub(in crate::messaging) fn feishu_in_window(message: &Incoming, start: i64, end: i64) -> bool {
    let cutoff = if message.kind == "mention" && message.mentioned_self {
        start
    } else {
        start.max(end.saturating_sub(FEISHU_RECENT_MS))
    };
    (cutoff..=end).contains(&message.time)
}

/// One full startup sweep. Subsequent reads share verified identity with
/// the optional group history query and never overlap another sweep.
pub(crate) async fn feishu_sweep(
    service: &Arc<MessagingService>,
    binding_id: &str,
    generation: u64,
    root: &str,
    profile: &str,
    checkpoint: &mut FeishuCheckpoint,
    cursor_path: &Path,
) -> Result<(), String> {
    let identity = feishu_identity(root, Some(profile))
        .await
        .map_err(|error| error.message)?;
    feishu_search_page(
        service,
        binding_id,
        generation,
        root,
        profile,
        &identity.1,
        checkpoint,
        cursor_path,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn feishu_search_page(
    service: &Arc<MessagingService>,
    binding_id: &str,
    generation: u64,
    root: &str,
    profile: &str,
    user: &str,
    checkpoint: &mut FeishuCheckpoint,
    cursor_path: &Path,
) -> Result<(), String> {
    let end = now_ms();
    let window = match checkpoint.window.take() {
        Some(window) => window,
        None => {
            let start = feishu_search_start(checkpoint.since, end);
            json!({ "start": start, "end": end, "queryEnd": super::feishu_live::server_end(end), "token": "" })
        }
    };
    checkpoint.window = Some(window.clone());
    save_feishu_checkpoint(service, binding_id, generation, checkpoint, cursor_path)?;
    let start = window["start"].as_i64().unwrap_or(0);
    let end_at = window["end"].as_i64().unwrap_or(end);
    // Older in-flight page tokens must keep the original query bounds.
    let query_end = window["queryEnd"]
        .as_i64()
        .unwrap_or(end_at)
        .clamp(end_at, super::feishu_live::server_end(end_at));
    let mut args = vec![
        "im".to_string(),
        "+messages-search".to_string(),
        "--start".to_string(),
        iso_ms(start),
        "--end".to_string(),
        iso_ms(query_end),
        "--page-size".to_string(),
        "50".to_string(),
        "--no-reactions".to_string(),
        "--as".to_string(),
        "user".to_string(),
        "--profile".to_string(),
        profile.split(':').next().unwrap_or(profile).to_string(),
        "--format".to_string(),
        "json".to_string(),
    ];
    let saved_token = window["token"].as_str().unwrap_or("").to_string();
    if !saved_token.is_empty() {
        args.push("--page-token".into());
        args.push(saved_token.clone());
    }
    let result = lark_call(&args, root)
        .await
        .map_err(|error| error.message)?;
    let data = feishu_page(&result);
    let rows = data["messages"]
        .as_array()
        .cloned()
        .ok_or_else(|| "Unexpected Feishu search response".to_string())?;
    let has_more = data["has_more"].as_bool() == Some(true);
    let token = data["page_token"].as_str().unwrap_or("").to_string();
    if has_more && (token.is_empty() || token == saved_token) {
        return Err("Feishu pagination incomplete".into());
    }
    let mut display_rows = Vec::new();
    for row in &rows {
        let chat_id = row["chat_id"].as_str().unwrap_or("");
        let chat_type = row["chat_type"].as_str().unwrap_or("");
        if chat_id.is_empty() || !matches!(chat_type, "p2p" | "group") {
            continue;
        }
        // Preserve native cards, attachments and rich posts in the inbox.
        // Only the original live adapter below may admit a reply.
        if row["msg_type"] != "text" || automated_sender(row) {
            if let Some(item) = super::feishu_media::inbox_row(row, chat_id, chat_type, user) {
                if item["time"]
                    .as_i64()
                    .is_some_and(|time| (start..=query_end).contains(&time))
                {
                    display_rows.push(item);
                }
            }
        }
        let bot = service
            .lock()
            .runs
            .get(binding_id)
            .and_then(|run| run.binding.feishu_bot_mentions.get(chat_id).cloned());
        let Some(message) = feishu_addressed_message(row, chat_id, chat_type, user, bot.as_ref())
        else {
            continue;
        };
        if message.time > query_end || !feishu_in_window(&message, start, end_at.max(message.time))
        {
            continue;
        }
        service
            .handle_incoming_generation(binding_id, message, false, Some(generation))
            .await;
    }
    if !display_rows.is_empty() {
        let owners = {
            let mut inner = service.lock();
            if inner.closed
                || !inner.runs.get(binding_id).is_some_and(|run| {
                    run.binding.enabled
                        && run.generation == generation
                        && run.self_id == user
                        && run.binding.profile == profile
                })
            {
                return Err("Cancelled".into());
            }
            let count = service
                .store_history(&mut inner, binding_id, display_rows, false)
                .map_err(|error| error.message)?;
            (count > 0).then(|| binding_owners(&inner, binding_id))
        };
        if let Some(owners) = owners {
            service.bump_events();
            service.bump_owners(owners);
        }
    }
    if has_more {
        let Some(window) = checkpoint.window.as_mut() else {
            return Ok(());
        };
        window["token"] = json!(token);
    } else {
        checkpoint.window = None;
    }
    save_feishu_checkpoint(service, binding_id, generation, checkpoint, cursor_path)?;
    let mut inner = service.lock();
    if let Some(run) = inner.runs.get_mut(binding_id) {
        if run.generation == generation && run.binding.enabled {
            run.last_poll_at = Some(end);
        }
    }
    Ok(())
}
