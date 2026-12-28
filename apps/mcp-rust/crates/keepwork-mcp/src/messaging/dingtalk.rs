//! DingTalk side: `dws` login, the ndjson event listener child, subscription args and DingTalk data calls.

use super::dingtalk_quote::{
    confirm_delivery, event_quote, history_quote, legacy_reply_args, reply_args,
};
use super::*;
use super::{cli::*, feishu::*, policy::*};

/// Explicit interactive authorization; output (credentials) is discarded.
pub(crate) async fn login_dws(root: &str, profile: Option<&str>) -> Result<(), MessageError> {
    let program = resolve_dws().map_err(|error| MessageError::bad(error.message.clone()))?;
    let mut args = vec!["auth".to_string(), "login".to_string()];
    if let Some(profile) = profile {
        args.push("--profile".into());
        args.push(profile.to_string());
    }
    let mut command = Command::new(&program);
    command
        .args(&args)
        .current_dir(if root.is_empty() { "." } else { root })
        .env(path_env_key(), cli_child_path(Some(&program)))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW; authorization opens its own browser.
    let mut child = command
        .spawn()
        .map_err(|_| MessageError::bad("DingTalk authorization could not start"))?;
    let outcome = tokio::time::timeout(
        std::time::Duration::from_millis(LOGIN_TIMEOUT_MS),
        child.wait(),
    )
    .await;
    match outcome {
        Ok(Ok(status)) if status.code() == Some(0) => Ok(()),
        Ok(_) => Err(MessageError::bad(
            "DingTalk authorization was cancelled or failed",
        )),
        Err(_) => {
            let _ = child.kill().await;
            Err(MessageError::bad(
                "DingTalk authorization timed out; retry authorization",
            ))
        }
    }
}

/// Per-key `event consume` argument sets (`listenerArgs`).
/// Per-key `event consume` argument sets (`listenerArgs`). Group subscriptions
/// A configured group needs quote events even without nickname keywords.
/// Do not widen the existing all-groups subscription for agents.
pub fn listener_args(config: &MessageConfig, all_groups: bool) -> Vec<Vec<String>> {
    let mut sets: Vec<Vec<String>> = vec![vec![
        "event".into(),
        "consume".into(),
        "user_im_message_receive_at".into(),
        "user_im_message_receive_o2o_all".into(),
    ]];
    if all_groups {
        sets.push(vec![
            "event".into(),
            "consume".into(),
            "user_im_message_receive_group_all".into(),
        ]);
    } else {
        for group in &config.groups {
            sets.push(vec![
                "event".into(),
                "consume".into(),
                "user_im_message_receive_group".into(),
                "--group".into(),
                group.clone(),
            ]);
        }
    }
    for set in &mut sets {
        set.push("--flatten".into());
        set.push("-f".into());
        set.push("ndjson".into());
    }
    sets
}

pub(crate) fn subscription_key(config: &MessageConfig, all_groups: bool) -> String {
    json!([config.groups, !config.keywords.is_empty(), all_groups]).to_string()
}

// ---------------------------------------------------------------------------
// DingTalk listener
// ---------------------------------------------------------------------------

pub(crate) async fn wait_listener_ready(
    stderr: &mut (impl AsyncReadExt + Unpin),
) -> Result<(), DwsError> {
    let mut diagnostics = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(CLI_TIMEOUT_MS);
    let mut buffer = [0u8; 8192];
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(DwsError::rejected("DWS listener not ready"));
        }
        let read = tokio::select! {
            chunk = stderr.read(&mut buffer) => chunk,
            _ = tokio::time::sleep(remaining) => {
                return Err(DwsError::rejected("DWS listener not ready"));
            }
        };
        match read {
            Ok(0) => {
                if diagnostics.contains("[event] ready") {
                    return Ok(());
                }
                return Err(DwsError::rejected(
                    dws_setup_failure(&diagnostics).unwrap_or("DWS listener exited before ready"),
                ));
            }
            Ok(size) => {
                diagnostics.push_str(&String::from_utf8_lossy(&buffer[..size]));
                // A single read can contain ready followed by a full log burst.
                // Observe the marker before bounding the diagnostic tail.
                if diagnostics.contains("[event] ready") {
                    return Ok(());
                }
                let mut keep_from = diagnostics.len().saturating_sub(4000);
                while !diagnostics.is_char_boundary(keep_from) {
                    keep_from += 1;
                }
                diagnostics = diagnostics.split_off(keep_from);
            }
            Err(_) => {
                return Err(DwsError::rejected("DWS listener could not start"));
            }
        }
    }
}

pub(crate) async fn discard_stream(stream: impl AsyncReadExt + Unpin) {
    let mut stream = stream;
    let mut buffer = [0u8; 8192];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

pub(crate) fn spawn_listener_child(
    program: &Path,
    args: &[String],
    profile: &str,
    root: &str,
) -> Result<Child, MessageError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .arg("--profile")
        .arg(profile)
        .current_dir(if root.is_empty() { "." } else { root })
        .env(path_env_key(), cli_child_path(Some(program)))
        // DWS treats EOF on a held pipe as host shutdown. A null stdin cannot
        // convey parent death and leaves consumers behind after a daemon crash.
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW for the background event listener.
    command
        .spawn()
        .map_err(|_| MessageError::bad("DWS listener could not start"))
}

pub(crate) async fn listener_stopped(stop: &mut tokio::sync::watch::Receiver<bool>) {
    while !*stop.borrow() {
        if stop.changed().await.is_err() {
            break;
        }
    }
}

async fn close_listener_child(child: &mut Child) {
    drop(child.stdin.take());
    // Give DWS time to unregister its consumers and cancel its own subscriptions.
    // Only this Child handle may be force-reaped if graceful exit is unresponsive.
    if !matches!(
        tokio::time::timeout(std::time::Duration::from_secs(3), child.wait()).await,
        Ok(Ok(_))
    ) {
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
}

pub(crate) async fn reap_listener_children(mut children: Vec<Child>) {
    // Close every pipe before waiting so sibling subscriptions shut down together.
    for child in &mut children {
        drop(child.stdin.take());
    }
    let mut cleanup = tokio::task::JoinSet::new();
    for mut child in children {
        cleanup.spawn(async move { close_listener_child(&mut child).await });
    }
    while cleanup.join_next().await.is_some() {}
}

/// Every child stays owned through ready and is reaped on partial failure.
pub(crate) async fn start_listener_children(
    program: &Path,
    sets: &[Vec<String>],
    profile: &str,
    root: &str,
    stop: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<Vec<Child>, MessageError> {
    let mut children = Vec::new();
    let outcome = async {
        for args in sets {
            if *stop.borrow() {
                return Err(MessageError::bad("Start cancelled"));
            }
            children.push(spawn_listener_child(program, args, profile, root)?);
            let child = children.last_mut().unwrap();
            let mut stderr = child
                .stderr
                .take()
                .ok_or_else(|| MessageError::bad("DWS listener could not start"))?;
            let ready = tokio::select! {
                biased;
                _ = listener_stopped(stop) => Err(DwsError::rejected("Start cancelled")),
                ready = wait_listener_ready(&mut stderr) => ready,
            };
            // Keep draining the same pipe after ready; taking it a second time
            // would lose it and eventually block the CLI on its own logs.
            child.stderr = Some(stderr);
            ready.map_err(|error| MessageError::bad(error.message))?;
        }
        Ok(())
    }
    .await;
    if let Err(error) = outcome {
        reap_listener_children(children).await;
        return Err(error);
    }
    Ok(children)
}

async fn read_listener_events(
    service: &Arc<MessagingService>,
    id: &str,
    generation: u64,
    mut stdout: tokio::process::ChildStdout,
) {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stdout.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(size) => {
                buffer.extend_from_slice(&chunk[..size]);
                if buffer.len() > 1_000_000 {
                    break;
                }
                while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = buffer.drain(..=end).collect();
                    if let Ok(event) = serde_json::from_slice::<Value>(&line) {
                        service.receive_event(id, generation, event).await;
                    }
                }
            }
        }
    }
}

pub(crate) async fn supervise_listeners(
    service: Arc<MessagingService>,
    id: String,
    generation: u64,
    children: Vec<Child>,
    stop: tokio::sync::watch::Sender<bool>,
    done: tokio::sync::watch::Sender<bool>,
) {
    let mut tasks = tokio::task::JoinSet::new();
    for mut child in children {
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let mut cancelled = stop.subscribe();
        let service = Arc::clone(&service);
        let id = id.clone();
        tasks.spawn(async move {
            let events = async {
                if let Some(stdout) = stdout {
                    read_listener_events(&service, &id, generation, stdout).await;
                }
            };
            let diagnostics = async {
                if let Some(stderr) = stderr {
                    discard_stream(stderr).await;
                }
                std::future::pending::<()>().await;
            };
            // Child::wait closes stdin itself. Keep the host-lifetime pipe out
            // of Child while supervising, otherwise a ready CLI sees EOF at once.
            let lifetime_stdin = child.stdin.take();
            let unexpected = tokio::select! {
                biased;
                _ = listener_stopped(&mut cancelled) => false,
                _ = child.wait() => true,
                _ = events => true,
                _ = diagnostics => unreachable!(),
            };
            drop(lifetime_stdin);
            close_listener_child(&mut child).await;
            unexpected
        });
    }
    let mut unexpected = false;
    while let Some(result) = tasks.join_next().await {
        if !matches!(result, Ok(false)) {
            unexpected = true;
            stop.send_replace(true);
        }
    }
    // Waiters may create the replacement only after every owned PID is gone.
    let _ = done.send(true);
    if unexpected {
        service
            .disconnected_generation(&id, "Listener disconnected", Some(generation))
            .await;
    }
}

// ---------------------------------------------------------------------------
// Feishu helpers
// ---------------------------------------------------------------------------

pub(crate) async fn dingtalk_call_checked(
    root: &str,
    args: &[String],
) -> Result<Value, MessageError> {
    dws_call(args, root)
        .await
        .map_err(|error| MessageError::bad(error.message))
}

pub(crate) const DINGTALK_IM_EVENT_KEYS: &[&str] = &[
    "user_im_message_receive_at",
    "user_im_message_receive_o2o_all",
    "user_im_message_receive_group_all",
    "user_im_message_receive_group",
];

fn dingtalk_subscription_id_safe(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && !id.starts_with('-')
        && id.bytes().all(|byte| byte.is_ascii_graphic())
}

pub(crate) fn dingtalk_has_local_bus_conflict(status: &Value) -> bool {
    if let Some(consumers) = status
        .pointer("/bus/live/consumers")
        .and_then(Value::as_array)
    {
        return !consumers.is_empty();
    }
    let state = status
        .pointer("/bus/entry/state")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if state.eq_ignore_ascii_case("running") {
        return true;
    }
    if !state.is_empty() {
        // Explicit non-running states reported by DWS (e.g. "not_running", "orphan",
        // "stopped") mean no live local bus is holding consumers, even when holder_pid
        // still records the dead process ID.
        return false;
    }
    let holder_pid = status
        .pointer("/bus/entry/holder_pid")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    holder_pid > 0
}

fn dingtalk_subscription_is_blocking(row: &Value) -> bool {
    if row
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| status.eq_ignore_ascii_case("deleted"))
    {
        return false;
    }
    match row
        .get("event_key")
        .or_else(|| row.get("eventKey"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        Some(event_key) => {
            DINGTALK_IM_EVENT_KEYS.contains(&event_key)
                || event_key.starts_with("user_im_message_receive_")
        }
        None => true,
    }
}

pub(crate) fn dingtalk_has_blocking_subscriptions(status: &Value) -> bool {
    status["subscriptions"]
        .as_array()
        .map(|rows| rows.iter().any(dingtalk_subscription_is_blocking))
        .unwrap_or(false)
}

pub(crate) fn dingtalk_stale_im_subscription_ids(status: &Value) -> Vec<String> {
    let Some(rows) = status["subscriptions"].as_array() else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    for row in rows {
        if row
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|status| status.eq_ignore_ascii_case("deleted"))
        {
            continue;
        }
        let Some(event_key) = row
            .get("event_key")
            .or_else(|| row.get("eventKey"))
            .and_then(Value::as_str)
            .map(str::trim)
        else {
            continue;
        };
        if !DINGTALK_IM_EVENT_KEYS.contains(&event_key) {
            continue;
        }
        let Some(sub_id) = row
            .get("subscribe_id")
            .or_else(|| row.get("subscribeId"))
            .and_then(Value::as_str)
            .map(str::trim)
        else {
            continue;
        };
        if !dingtalk_subscription_id_safe(sub_id) || !seen.insert(sub_id.to_string()) {
            continue;
        }
        ids.push(sub_id.to_string());
        if ids.len() >= 32 {
            break;
        }
    }
    ids
}

pub(crate) async fn dingtalk_stop_subscription(
    root: &str,
    profile: &str,
    subscribe_id: &str,
) -> Result<Value, MessageError> {
    if !dingtalk_subscription_id_safe(subscribe_id) {
        return Err(MessageError::bad("Invalid DingTalk subscription ID"));
    }
    let args = vec![
        "event".to_string(),
        "stop".to_string(),
        subscribe_id.to_string(),
        "--profile".into(),
        profile.to_string(),
        "--yes".into(),
        "-f".into(),
        "json".into(),
    ];
    dingtalk_call_checked(root, &args).await
}

pub(crate) async fn dingtalk_status(root: &str, profile: &str) -> Result<Value, MessageError> {
    let args = vec![
        "event".to_string(),
        "status".to_string(),
        "--profile".into(),
        profile.to_string(),
        "-f".into(),
        "json".into(),
    ];
    dingtalk_call_checked(root, &args).await
}

pub(crate) fn dingtalk_identity_matches(value: &Value, profile: &str) -> bool {
    let corp = value
        .pointer("/identity/corp_id")
        .or_else(|| value.pointer("/identity/corpId"));
    let user = value
        .pointer("/identity/user_id")
        .or_else(|| value.pointer("/identity/userId"));
    match (corp.and_then(Value::as_str), user.and_then(Value::as_str)) {
        (Some(corp), Some(user)) => format!("{corp}:{user}") == profile,
        _ => false,
    }
}

pub(super) fn ding_display_name(value: &Value, sender: &str) -> Option<String> {
    let name = value.as_str()?.trim();
    (!name.is_empty() && name != sender && !name.chars().any(char::is_control))
        .then(|| name.chars().take(128).collect())
}

// External peers may not appear in the organization's directory. Use the
// display label on the original message, never a name parsed from its body.
fn direct_message_name(result: &Value, local: &Value, corp: &str) -> Option<String> {
    validate_message_list(result).ok()?;
    let [row] = result["messages"].as_array()?.as_slice() else {
        return None;
    };
    if result["complete"] != true
        || result["success"] == false
        || result["ok"] == false
        || !result["error"].is_null()
        || !belongs_to_organization(result, corp)
        || !belongs_to_organization(row, corp)
        || row["messageId"] != local["id"]
        || row["conversationId"] != local["conversation"]
        || row["senderId"] != local["sender"]
    {
        return None;
    }
    ding_display_name(&row["sender"], local["sender"].as_str()?)
}

#[test]
fn direct_label_requires_the_exact_message_and_organization() {
    let local = json!({"conversation":"cid","id":"mid","sender":"peer"});
    let data = json!({"contractVersion":"im.message-list.v1","complete":true,
        "messages":[{"conversationId":"cid","senderId":"peer","messageId":"mid","sender":"张明"}]});
    let lookup = |result: &Value| direct_message_name(result, &local, "corp");
    assert_eq!(lookup(&data).as_deref(), Some("张明"));
    for field in ["conversationId", "senderId", "messageId", "corpId"] {
        let mut wrong = data.clone();
        wrong["messages"][0][field] = json!("wrong");
        assert!(lookup(&wrong).is_none());
    }
    let mut partial = data;
    partial["partial"] = json!(true);
    assert!(lookup(&partial).is_none());
}

pub(crate) async fn dingtalk_sender_name(
    root: &str,
    profile: &str,
    local: &Value,
) -> Result<String, MessageError> {
    let conversation = local["conversation"].as_str().unwrap_or("");
    let sender = local["sender"].as_str().unwrap_or("");
    let kind = local["kind"].as_str().unwrap_or("group");
    let status = dingtalk_status(root, profile).await?;
    if !dingtalk_identity_matches(&status, profile) {
        return Err(MessageError::bad(
            "DWS identity does not match configured profile",
        ));
    }
    let name = if kind == "direct" {
        if let Some(id) = local["id"].as_str().filter(|id| {
            local["direction"] == "in"
                && conversation != sender
                && super::dingtalk_quote::valid_id(id)
                && !id.starts_with('-')
        }) {
            let args = [
                "chat".into(),
                "+messages-mget".into(),
                "--msg-ids".into(),
                id.into(),
                "--no-reactions".into(),
                "--profile".into(),
                profile.into(),
                "-f".into(),
                "json".into(),
            ];
            if let Ok(result) = dingtalk_call_checked(root, &args).await {
                if let Some(name) =
                    direct_message_name(&result, local, profile.split(':').next().unwrap_or(""))
                {
                    return Ok(name);
                }
            }
        }
        let result = dingtalk_call_checked(
            root,
            &[
                "chat".to_string(),
                "+conversation-info".to_string(),
                "--open-dingtalk-id".into(),
                sender.to_string(),
                "--profile".into(),
                profile.to_string(),
                "-f".into(),
                "json".into(),
            ],
        )
        .await?;
        let data = unwrap_envelope(&result);
        let info = &data["conversationInfo"];
        // Only the single-chat title for this exact sender can supply their name.
        let title = if info["singleChat"].as_bool() == Some(true) {
            info["title"].as_str()
        } else {
            None
        };
        match title {
            Some(title) if title.trim() != sender => title.trim().chars().take(256).collect(),
            _ => String::new(),
        }
    } else {
        let result = dingtalk_call_checked(
            root,
            &[
                "chat".to_string(),
                "+chat-members-get".to_string(),
                "--id".into(),
                conversation.to_string(),
                "--users".into(),
                sender.to_string(),
                "--profile".into(),
                profile.to_string(),
                "-f".into(),
                "json".into(),
            ],
        )
        .await?;
        let data = unwrap_envelope(&result);
        let rows = data
            .as_array()
            .or_else(|| data["members"].as_array())
            .or_else(|| data["list"].as_array());
        let member = rows.and_then(|rows| {
            rows.iter()
                .find(|row| row["openDingtalkId"].as_str() == Some(sender))
        });
        let name = member.and_then(|member| {
            [
                "memberEmpName",
                "nick",
                "memberNick",
                "groupNick",
                "memberGroupNick",
            ]
            .iter()
            .find_map(|key| member[*key].as_str().filter(|name| !name.is_empty()))
        });
        match name {
            Some(name) if name.trim() != sender => name.trim().chars().take(256).collect(),
            _ => String::new(),
        }
    };
    Ok(name)
}

pub(crate) async fn dingtalk_conversation(
    root: &str,
    profile: &str,
    target: &Incoming,
    self_open_id: &str,
) -> Result<Vec<Incoming>, MessageError> {
    let status = dingtalk_status(root, profile).await?;
    if !dingtalk_identity_matches(&status, profile) {
        return Err(MessageError::bad(
            "DWS identity does not match configured profile",
        ));
    }
    let identity = status["identity"].clone();
    let user_id = identity["user_id"]
        .as_str()
        .or(identity["userId"].as_str())
        .unwrap_or("");
    let open_id = identity["open_dingtalk_id"]
        .as_str()
        .or_else(|| identity["openDingTalkId"].as_str())
        .filter(|id| !id.is_empty())
        .unwrap_or(self_open_id);
    if !self_open_id.is_empty() && open_id != self_open_id {
        return Err(MessageError::bad("钉钉账号身份已变化"));
    }
    let read = |selector: Vec<String>| {
        let mut args = vec!["chat".to_string()];
        args.extend(selector);
        args.extend(vec![
            "--limit".into(),
            "50".into(),
            "--order".into(),
            "desc".into(),
            "--no-reactions".into(),
            "--profile".into(),
            profile.to_string(),
            "--format".into(),
            "json".into(),
        ]);
        args
    };
    let mut base = if target.kind == "direct" {
        vec![
            "+chat-messages".to_string(),
            "--open-dingtalk-id".to_string(),
            target.sender.clone(),
        ]
    } else {
        vec![
            "+chat-messages".to_string(),
            "--group".to_string(),
            target.conversation.clone(),
        ]
    };
    // Include new events even when the DingTalk clock leads the computer.
    // Recompute this bound for the pre-send read to include later replies.
    let end =
        chrono::DateTime::from_timestamp_millis(now_ms().max(target.time).saturating_add(60_000))
            .ok_or_else(|| MessageError::bad("Invalid DingTalk message time"))?;
    base.extend([
        "--end".into(),
        end.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    ]);
    let mut rows = {
        let result = dingtalk_call_checked(root, &read(base)).await?;
        validate_message_list(&result)?;
        result["messages"].as_array().cloned().unwrap_or_default()
    };
    let corp = profile.split(':').next().unwrap_or_default();
    rows.retain(|row| belongs_to_organization(row, corp));
    let thread = target.thread.clone().or_else(|| {
        rows.iter()
            .find(|row| row["messageId"].as_str() == Some(target.id.as_str()))
            .and_then(|row| row["threadId"].as_str().map(str::to_string))
    });
    let conversation = rows
        .iter()
        .find(|row| row["messageId"].as_str() == Some(target.id.as_str()))
        .and_then(|row| row["conversationId"].as_str().map(str::to_string));
    if let Some(thread) = thread {
        let group = conversation
            .clone()
            .unwrap_or_else(|| target.conversation.clone());
        let result = dingtalk_call_checked(
            root,
            &read(vec![
                "+thread-replies".to_string(),
                "--group".to_string(),
                group,
                "--thread-id".to_string(),
                thread,
            ]),
        )
        .await?;
        validate_message_list(&result)?;
        if let Some(messages) = result["messages"].as_array() {
            rows.extend(
                messages
                    .iter()
                    .filter(|row| belongs_to_organization(row, corp))
                    .cloned(),
            );
        }
    }
    conversation_messages(
        &rows,
        target,
        conversation.as_deref(),
        user_id,
        open_id,
        self_open_id,
    )
}

pub(super) fn conversation_messages(
    rows: &[Value],
    target: &Incoming,
    conversation: Option<&str>,
    user_id: &str,
    open_id: &str,
    self_open_id: &str,
) -> Result<Vec<Incoming>, MessageError> {
    let mut messages: HashMap<String, Incoming> = HashMap::new();
    for row in rows {
        let time = super::refresh::message_time(&row["createTime"])
            .ok_or_else(|| MessageError::bad("钉钉消息缺少身份或时间"))?;
        let (Some(message_id), Some(sender_id)) = (
            row["messageId"].as_str().map(str::to_string),
            row["senderId"].as_str().map(str::to_string),
        ) else {
            return Err(MessageError::bad("钉钉消息缺少身份或时间"));
        };
        if let Some(row_conversation) = row["conversationId"].as_str() {
            if conversation.is_some_and(|conversation| row_conversation != conversation) {
                return Err(MessageError::bad("钉钉会话上下文不匹配"));
            }
        }
        let text = row["text"].as_str().unwrap_or("[非文本消息]").to_string();
        let automated = automated_sender(row) || ding_automated_text(&text);
        let sender = if sender_id == user_id {
            if open_id.is_empty() && self_open_id.is_empty() {
                sender_id.clone()
            } else {
                open_id.to_string()
            }
        } else {
            sender_id.clone()
        };
        if target.kind != "direct"
            && message_id == target.id
            && (row["conversationId"] != target.conversation || sender != target.sender)
        {
            return Err(MessageError::bad("钉钉群消息身份不匹配"));
        }
        messages.insert(
            message_id.clone(),
            Incoming {
                id: message_id,
                conversation: target.conversation.clone(),
                sender,
                text,
                time,
                kind: target.kind.clone(),
                thread: row["threadId"].as_str().map(str::to_string),
                automated,
                mentioned_self: false,
                quoted: if target.kind == "direct" {
                    None
                } else if row["messageId"] == target.id {
                    super::dingtalk_quote::target_history_quote(row, rows, target)?
                } else {
                    history_quote(row, &target.conversation)
                },
                recovered: false,
            },
        );
    }
    let mut rows: Vec<Incoming> = messages.into_values().collect();
    rows.sort_by(|a, b| a.time.cmp(&b.time).then_with(|| a.id.cmp(&b.id)));
    Ok(rows)
}

pub(crate) fn validate_message_list(result: &Value) -> Result<(), MessageError> {
    let complete_ok =
        result["complete"].as_bool() != Some(false) || result["hasMore"].as_bool() == Some(true);
    if result["contractVersion"].as_str() != Some("im.message-list.v1")
        || !result["messages"].is_array()
        || result["partial"].as_bool() == Some(true)
        || result["failedCount"].as_i64().unwrap_or(0) != 0
        || result["failures"]
            .as_array()
            .map(|rows| !rows.is_empty())
            .unwrap_or(false)
        || !complete_ok
    {
        return Err(MessageError::bad("钉钉会话上下文读取不完整"));
    }
    Ok(())
}

pub(crate) fn parse_message_time(raw: i64) -> i64 {
    if raw > 0 && raw < 1_000_000_000_000 {
        raw * 1000
    } else {
        raw
    }
}

fn unknown_delivery() -> MessageError {
    MessageError {
        code: Some("DELIVERY_UNKNOWN"),
        ..MessageError::bad("钉钉引用回复投递状态未确认，未重发")
    }
}

// Use one public identity for a group reply. The generator still returns
// the generic marker for the default persona and direct conversations.
pub(super) fn ding_persona_tag(alias: &str, role: Option<&str>) -> String {
    fn label(value: &str) -> String {
        value
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '【' | '】' | '\u{2028}' | '\u{2029}'))
            .take(80)
            .collect::<String>()
            .trim()
            .to_owned()
    }
    let name = label(alias);
    let name = if name.is_empty() { "分身" } else { &name };
    match role.map(label).filter(|s| !s.is_empty()) {
        Some(role) => format!("【{name} · {role}】"),
        None => format!("【{name}】"),
    }
}

pub(super) fn ding_persona_reply(text: &str, alias: &str, role: Option<&str>) -> String {
    let tag = ding_persona_tag(alias, role);
    let mut body = text.trim_start();
    while let Some(rest) = body
        .strip_prefix("【AI 代答】")
        .or_else(|| body.strip_prefix(&tag))
    {
        body = rest.trim_start();
    }
    format!("{tag}\n{body}")
}

// Native replies can have a platform-added @recipient before the signature.
// Don't classify ordinary bracketed titles as automated messages.
pub(super) fn ding_automated_text(text: &str) -> bool {
    automated_text(text)
        || regex_is_match(
            r"^\s*(?:[@＠][^\s【】]+\s*)?【[^【】\r\n]{1,80} · [^【】\r\n]{1,80}】\r?\n",
            text,
        )
}

pub(super) fn ding_reply_parts(text: &str, auto_reply: bool) -> Vec<String> {
    // A persona signature occupies the first line, including its newline.
    // Repeat it on every part, without interpreting manual messages as signatures.
    let legacy = marker_tag(text);
    let marker = if auto_reply && legacy.is_empty() && text.starts_with('【') {
        text.split_once("】\n")
            .filter(|(label, _)| label.chars().count() <= 1 + 80 + 3 + 80)
            .map_or("", |(_, body)| &text[..text.len() - body.len()])
    } else {
        &legacy
    };
    if marker.is_empty() {
        return split_reply(text, 6000);
    }
    let body = &text.trim_start()[marker.len()..];
    split_reply(body, 6000 - marker.len())
        .into_iter()
        .map(|part| format!("{marker}{part}"))
        .collect()
}

pub(crate) async fn dingtalk_send(
    root: &str,
    profile: &str,
    target: &Incoming,
    id: &str,
    text: &str,
    auto_reply: bool,
) -> Result<Option<String>, MessageError> {
    let parts = ding_reply_parts(text, auto_reply);
    let mut native_reply = auto_reply && target.kind != "direct";
    for (index, part) in parts.iter().enumerate() {
        if native_reply {
            let key = format!("{id}-{index}");
            let args = reply_args(profile, target, &key, part);
            let result = match dws_call(&args, root).await {
                Err(e) if !e.uncertain && e.message == REPLY_UNSUPPORTED => {
                    dws_call(&legacy_reply_args(profile, target, &key, part), root).await
                }
                other => other,
            };
            match result {
                Ok(receipt) if confirm_delivery(root, profile, &receipt, target, &key).await => {
                    continue
                }
                Ok(_) => return Err(unknown_delivery()),
                Err(error) if !error.uncertain && error.message == REPLY_UNSUPPORTED => {
                    // The command parser refused the invocation before dispatch.
                    native_reply = false;
                }
                Err(error) if !error.uncertain && error.message == REPLY_LOOKUP_BUSY => {
                    if index != 0 {
                        return Err(unknown_delivery());
                    }
                    return Err(MessageError {
                        code: Some("REPLY_LOOKUP_BUSY"),
                        ..MessageError::bad(error.message)
                    });
                }
                Err(error) if error.uncertain => return Err(unknown_delivery()),
                Err(error) => return Err(MessageError::bad(error.message)),
            }
        }
        let args = if target.kind == "direct" {
            vec![
                "chat".to_string(),
                "+messages-send".to_string(),
                "--as".into(),
                "user".into(),
                "--open-dingtalk-id".into(),
                target.sender.clone(),
                "--text".into(),
                part.clone(),
                "--idempotency-key".into(),
                format!("{id}-{index}"),
                "--profile".into(),
                profile.to_string(),
                "-f".into(),
                "json".into(),
                "--yes".into(),
            ]
        } else {
            vec![
                "chat".to_string(),
                "+messages-send".to_string(),
                "--as".into(),
                "user".into(),
                "--group".into(),
                target.conversation.clone(),
                "--text".into(),
                part.clone(),
                "--idempotency-key".into(),
                format!("{id}-{index}"),
                "--profile".into(),
                profile.to_string(),
                "-f".into(),
                "json".into(),
                "--yes".into(),
            ]
        };
        let receipt = dingtalk_call_checked(root, &args).await?;
        if parts.len() == 1 {
            let (task, mut remote, _) = super::image_reply::receipt_ids(
                &receipt, &target.conversation, false, 0, false,
            );
            if !auto_reply && remote.is_none() {
                if let Some(task) = task.filter(|t| !t.starts_with('-') && super::dingtalk_quote::valid_id(t)) {
                    remote = super::image_reply::task_message_id(
                        root, profile, &task, &target.conversation, target.kind == "direct",
                    ).await.map(|(id, _)| id);
                }
            }
            return Ok(remote.filter(|id| id != &target.id));
        }
    }
    Ok(None)
}

pub(crate) async fn dingtalk_groups(
    root: &str,
    profile: &str,
    query: &str,
) -> Result<Value, MessageError> {
    if query.chars().count() > 200 {
        return Err(MessageError::bad("Group query too long"));
    }
    let args = if query.is_empty() {
        vec![
            "chat".to_string(),
            "+my-groups".into(),
            "--page-all".into(),
            "--profile".into(),
            profile.to_string(),
            "-f".into(),
            "json".into(),
        ]
    } else {
        vec![
            "chat".to_string(),
            "+chat-search".to_string(),
            "--query".into(),
            query.to_string(),
            "--limit".into(),
            "50".into(),
            "--profile".into(),
            profile.to_string(),
            "-f".into(),
            "json".into(),
        ]
    };
    let result = dingtalk_call_checked(root, &args).await?;
    let mut groups: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if query.is_empty() {
        let rows = result["groups"]
            .as_array()
            .filter(|_| result["complete"] != false && result["hasMore"] != true)
            .ok_or_else(|| {
                MessageError::bad(
                    "Could not load the full DingTalk group list. Search by group name.",
                )
            })?;
        for row in rows {
            let id = row["conversationId"]
                .as_str()
                .or_else(|| row["openConversationId"].as_str());
            if let Some(id) = id.filter(|id| !id.is_empty() && seen.insert((*id).to_string())) {
                let name = row["name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(id);
                groups.push(json!({ "id": id, "name": name }));
            }
        }
    } else {
        walk_group_ids(&result, &mut groups, &mut seen);
        groups.truncate(50);
    }
    Ok(json!({ "groups": groups }))
}

pub(crate) fn walk_group_ids(value: &Value, groups: &mut Vec<Value>, seen: &mut HashSet<String>) {
    match value {
        Value::Object(map) => {
            let id = map
                .get("openConversationId")
                .or_else(|| map.get("open_conversation_id"))
                .or_else(|| map.get("conversation_id"))
                .and_then(Value::as_str);
            if let Some(id) = id {
                if seen.insert(id.to_string()) {
                    let name = map
                        .get("name")
                        .or_else(|| map.get("title"))
                        .or_else(|| map.get("conversationName"))
                        .and_then(Value::as_str)
                        .unwrap_or(id);
                    groups.push(json!({ "id": id, "name": name }));
                }
            }
            for child in map.values() {
                walk_group_ids(child, groups, seen);
            }
        }
        Value::Array(rows) => {
            for row in rows {
                walk_group_ids(row, groups, seen);
            }
        }
        _ => {}
    }
}

pub(crate) async fn dingtalk_profiles(root: &str) -> Result<Value, MessageError> {
    let args = vec![
        "profile".to_string(),
        "list".to_string(),
        "-f".into(),
        "json".into(),
    ];
    let mut attempt = 0u32;
    let result = loop {
        match dws_call(&args, root).await {
            Ok(value) => break value,
            Err(error) => {
                let message_error = MessageError::bad(error.message);
                if needs_repair_text(&message_error.message)
                    || MessageError::needs_login(&message_error)
                    || attempt >= 2
                {
                    return Err(message_error);
                }
                let delay_ms = 1000u64 << attempt;
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }
        }
    };
    let mut found: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let current = result["currentProfile"].as_str().unwrap_or("").to_string();
    walk_profiles(&result, &current, &mut found, &mut seen);
    Ok(json!({ "profiles": found }))
}

pub(crate) fn walk_profiles(
    value: &Value,
    current: &str,
    found: &mut Vec<Value>,
    seen: &mut HashSet<String>,
) {
    match value {
        Value::Object(map) => {
            let corp = map
                .get("corpId")
                .or_else(|| map.get("corp_id"))
                .and_then(Value::as_str);
            let user = map
                .get("userId")
                .or_else(|| map.get("user_id"))
                .and_then(Value::as_str);
            if let (Some(corp), Some(user)) = (corp, user) {
                let id = format!("{corp}:{user}");
                if seen.insert(id.clone()) {
                    let corp_name = map
                        .get("corpName")
                        .or_else(|| map.get("corp_name"))
                        .and_then(Value::as_str)
                        .unwrap_or(corp);
                    let user_name = map
                        .get("userName")
                        .or_else(|| map.get("user_name"))
                        .and_then(Value::as_str)
                        .unwrap_or(user);
                    found.push(json!({
                        "id": id,
                        "name": format!("{corp_name} / {user_name}"),
                        "current": map.get("isCurrent").and_then(Value::as_bool).unwrap_or(false) || current == id,
                    }));
                }
            }
            for child in map.values() {
                walk_profiles(child, current, found, seen);
            }
        }
        Value::Array(rows) => {
            for row in rows {
                walk_profiles(row, current, found, seen);
            }
        }
        _ => {}
    }
}

pub(crate) async fn dingtalk_group_name(
    root: &str,
    profile: &str,
    group: &str,
) -> Result<String, MessageError> {
    if !dingtalk_identity_matches(&dingtalk_status(root, profile).await?, profile) {
        return Err(MessageError::bad(
            "DWS identity does not match configured profile",
        ));
    }
    let result = dingtalk_call_checked(
        root,
        &[
            "chat".to_string(),
            "+conversation-info".to_string(),
            "--group".into(),
            group.to_string(),
            "--profile".into(),
            profile.to_string(),
            "-f".into(),
            "json".into(),
        ],
    )
    .await?;
    let names: Vec<String> = Vec::new();
    let mut collected = names;
    collect_conversation_name(&result, group, &mut collected, 0);
    if collected.len() != 1 {
        return Err(MessageError::bad("Group name unavailable"));
    }
    Ok(collected
        .into_iter()
        .next()
        .unwrap_or_else(|| group.to_string()))
}

pub(crate) fn collect_conversation_name(
    value: &Value,
    group: &str,
    names: &mut Vec<String>,
    depth: usize,
) {
    if depth > 5 {
        return;
    }
    match value {
        Value::Object(map) => {
            let id = map
                .get("openConversationId")
                .or_else(|| map.get("open_conversation_id"))
                .or_else(|| map.get("conversationId"))
                .or_else(|| map.get("conversation_id"))
                .and_then(Value::as_str);
            if id.map(|id| id != group).unwrap_or(false) {
                return;
            }
            let name = map
                .get("title")
                .or_else(|| map.get("name"))
                .or_else(|| map.get("conversationName"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty());
            if let Some(name) = name {
                names.push(name.chars().take(256).collect());
            } else {
                for child in map.values() {
                    collect_conversation_name(child, group, names, depth + 1);
                }
            }
        }
        Value::Array(rows) => {
            for row in rows {
                collect_conversation_name(row, group, names, depth + 1);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Incoming message model and trigger policy
// ---------------------------------------------------------------------------

/// Older DWS payloads can omit the organization. Never accept an explicit
/// mismatch, including when only one of the two spellings matches.
pub(super) fn belongs_to_organization(row: &Value, corp: &str) -> bool {
    ["corp_id", "corpId"].iter().all(|field| {
        row.get(*field)
            .is_none_or(|value| value.is_null() || value.as_str() == Some(corp))
    })
}

// A copied DingTalk address can arrive only on the ordinary group stream.
// Treat it as a form of address, never as a native mention or identity proof.
pub(super) fn group_address(text: &str) -> Option<&str> {
    let (token, body) = text.trim_start().split_once(char::is_whitespace)?;
    let token = token.strip_prefix(['@', '＠'])?;
    (!body.trim().is_empty() && regex_is_match(r"^[^@＠()\s]{1,64}\([^@＠()\s]{1,64}\)$", token))
        .then_some(token)
}

pub(super) fn addressed_member<'a>(row: &'a Value, token: &str) -> Option<(&'a str, bool)> {
    let id = row["openDingtalkId"].as_str().filter(|id| !id.is_empty())?;
    let name = row["memberEmpName"]
        .as_str()
        .filter(|name| !name.is_empty())?;
    let matches = ["memberEmpName", "memberNick", "memberGroupNick"]
        .iter()
        .filter_map(|key| row[*key].as_str())
        .any(|nick| !nick.is_empty() && token == format!("{nick}({name})"));
    Some((id, matches))
}

pub(super) async fn addressed_to_self(
    root: &str,
    profile: &str,
    group: &str,
    self_id: &str,
    token: &str,
) -> Option<bool> {
    let mut found = false;
    let mut cursor = "0".to_owned();
    for _ in 0..5 {
        let raw = dingtalk_call_checked(
            root,
            &[
                "chat".into(),
                "group".into(),
                "members".into(),
                "--id".into(),
                group.into(),
                "--cursor".into(),
                cursor.clone(),
                "--profile".into(),
                profile.into(),
                "-f".into(),
                "json".into(),
            ],
        )
        .await
        .ok()?;
        let data = unwrap_envelope(&raw);
        if raw["success"] == false || raw["partial"] == true || data["partial"] == true {
            return None;
        }
        let rows = data["list"]
            .as_array()
            .or_else(|| data["members"].as_array())?;
        for row in rows {
            let (id, matches) = addressed_member(row, token)?;
            if matches {
                if found || id != self_id {
                    return Some(false);
                }
                found = true;
            }
        }
        if !data["hasMore"].as_bool()? {
            return Some(found);
        }
        let next = match &data["nextCursor"] {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return None,
        };
        if next.is_empty() || next == "0" || next == cursor {
            return None;
        }
        cursor = next;
    }
    None
}

/// ndjson event → Incoming for DingTalk listeners.
pub fn incoming_from_event(event: &Value) -> Option<Incoming> {
    let event_type = event["type"]
        .as_str()
        .or_else(|| event["event_type"].as_str())
        .unwrap_or("");
    let kind = if event_type == "user_im_message_receive_at" {
        "mention"
    } else if event_type == "user_im_message_receive_o2o_all"
        || event_type == "user_im_message_receive_o2o"
    {
        "direct"
    } else if event_type == "user_im_message_receive_group_all"
        || event_type == "user_im_message_receive_group"
    {
        "group"
    } else {
        return None;
    };
    let content = event["content"].as_str()?;
    if content.trim().is_empty() {
        return None;
    }
    let time = ["create_time", "event_time", "timestamp"]
        .iter()
        .find_map(|key| super::refresh::message_time(&event[*key]))?;
    let id = event["message_id"]
        .as_str()
        .or_else(|| event["event_id"].as_str())?;
    let sender = event["sender_open_dingtalk_id"].as_str()?;
    if kind != "direct" && event["conversation_id"].as_str().is_none() {
        return None;
    }
    let conversation = event["conversation_id"].as_str().unwrap_or(sender);
    if kind != "direct"
        && ![event["message_id"].as_str()?, sender, conversation]
            .into_iter()
            .all(super::dingtalk_quote::valid_id)
    {
        return None;
    }
    Some(Incoming {
        id: id.to_string(),
        conversation: conversation.to_string(),
        sender: sender.to_string(),
        text: content.chars().take(16_000).collect(),
        time,
        kind: kind.to_string(),
        thread: event["thread_id"].as_str().map(str::to_string),
        automated: automated_sender(event)
            || ding_automated_text(content)
            || regex_is_match(
                r"(?i)^(interactivecard|card)$",
                event["msg_type"]
                    .as_str()
                    .unwrap_or(event["message_type"].as_str().unwrap_or("")),
            ),
        mentioned_self: false,
        quoted: (kind != "direct")
            .then(|| event_quote(event, conversation))
            .flatten(),
        recovered: false,
    })
}
