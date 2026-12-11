use super::*;
use super::{dingtalk::*, feishu::*, lifecycle::*, policy::*};

#[test]
fn dingtalk_conversation_reads_dws_wall_time_and_legacy_timestamps() {
    let target = message("m1", "group", "hello", "mention");
    let expected = 1_704_164_645_000_i64;
    let mut row =
        json!({"messageId":"m1","senderId":"peer","conversationId":"group","text":"hello"});
    for time in [
        json!("2024-01-02 11:04:05"),
        json!("2024-01-02T03:04:05Z"),
        json!(expected),
        json!("1704164645"),
    ] {
        row["createTime"] = time;
        let result = conversation_messages(
            std::slice::from_ref(&row),
            &target,
            Some("group"),
            "me",
            "",
            "",
        )
        .unwrap();
        assert_eq!(result[0].id, target.id);
        assert_eq!(result[0].time, expected);
    }
    row["createTime"] = json!("invalid");
    assert!(conversation_messages(&[row], &target, Some("group"), "me", "", "").is_err());
}

#[test]
fn dingtalk_mention_uses_first_valid_dws_event_time() {
    let mut event = json!({
        "type": "user_im_message_receive_at", "message_id": "m1", "conversation_id": "group",
        "sender_open_dingtalk_id": "peer", "content": "hello",
        "create_time": "2024-01-02 11:04:05", "event_time": "1704164646", "timestamp": 1704164647
    });
    assert_eq!(incoming_from_event(&event).unwrap().time, 1_704_164_645_000);
    event["create_time"] = json!("invalid");
    assert_eq!(incoming_from_event(&event).unwrap().time, 1_704_164_646_000);
    event["event_time"] = json!(0);
    assert_eq!(incoming_from_event(&event).unwrap().time, 1_704_164_647_000);
    event["timestamp"] = Value::Null;
    assert!(incoming_from_event(&event).is_none());
}

#[tokio::test]
async fn listener_ready_survives_a_large_stderr_read() {
    let burst = format!("[event] ready\n{}", "diagnostic output\n".repeat(600));
    let mut stderr = burst.as_bytes();
    wait_listener_ready(&mut stderr).await.unwrap();
}

#[tokio::test]
async fn dingtalk_visibility_retry_only_rechecks_successful_missing_live_messages() {
    use std::{cell::Cell, future::ready, time::Duration};
    let delays = [Duration::ZERO; 2];
    let mut target = message("new-event", "group", "question", "group");
    let mut reads = 0;
    let visible = super::inbox::read_dingtalk_snapshot(
        &target,
        &delays,
        || false,
        || {
            reads += 1;
            ready(Ok(if reads == 3 {
                vec![target.clone()]
            } else {
                vec![]
            }))
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(visible[0].id, target.id);
    assert_eq!(reads, 3);

    reads = 0;
    let checks = Cell::new(0);
    let cancelled = super::inbox::read_dingtalk_snapshot(
        &target,
        &delays,
        || {
            checks.set(checks.get() + 1);
            checks.get() == 2
        },
        || {
            reads += 1;
            ready(Ok(vec![]))
        },
    )
    .await
    .unwrap();
    assert!(cancelled.is_none());
    assert_eq!(reads, 1);

    reads = 0;
    let failed = super::inbox::read_dingtalk_snapshot(
        &target,
        &delays,
        || false,
        || {
            reads += 1;
            ready(Err(MessageError::bad("incomplete history")))
        },
    )
    .await;
    assert!(failed.is_err());
    assert_eq!(reads, 1);

    target.recovered = true;
    reads = 0;
    let missing = super::inbox::read_dingtalk_snapshot(
        &target,
        &delays,
        || false,
        || {
            reads += 1;
            ready(Ok(vec![]))
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert!(missing.is_empty());
    assert_eq!(reads, 1);
}

#[tokio::test]
async fn listener_ready_recognizes_a_marker_split_between_reads() {
    let first = format!("{}[event] re", "x".repeat(5000));
    let mut stderr = first.as_bytes().chain(&b"ady\n"[..]);
    wait_listener_ready(&mut stderr).await.unwrap();
}

#[tokio::test]
async fn listener_ready_handles_multibyte_and_invalid_diagnostics() {
    let first = "日".repeat(2000);
    let mut stderr = first
        .as_bytes()
        .chain(&b"\xff\xfe"[..])
        .chain(&b"[event] ready\n"[..]);
    wait_listener_ready(&mut stderr).await.unwrap();
}

#[tokio::test]
async fn listener_ready_classifies_eof_without_exposing_diagnostics() {
    for (diagnostic, reason) in [
        ("", "DWS listener exited before ready"),
        (
            "unsupported event rule private-value",
            "DWS CLI update required for message subscriptions",
        ),
        ("未登录 private-value", "DingTalk login required"),
    ] {
        let mut stderr = diagnostic.as_bytes();
        let error = wait_listener_ready(&mut stderr).await.unwrap_err();
        assert_eq!(
            error.message,
            format!("DWS rejected the operation ({reason})")
        );
        assert!(!error.uncertain);
    }
}

#[test]
fn feishu_identity_requires_verified_personal_login() {
    let ready = json!({
        "appId": "cli-app",
        "identities": { "user": {
            "status": "ready", "available": true, "verified": true, "openId": "ou-user"
        }, "bot": { "status": "ready" } }
    });
    assert_eq!(
        parse_feishu_identity(&ready, Some("cli-app:ou-user")).unwrap(),
        ("cli-app:ou-user".into(), "ou-user".into())
    );
    for pointer in [
        "/identities/user",
        "/identities/user/status",
        "/identities/user/available",
        "/identities/user/verified",
        "/identities/user/openId",
        "/appId",
    ] {
        let mut invalid = ready.clone();
        *invalid.pointer_mut(pointer).unwrap() = Value::Null;
        let error = parse_feishu_identity(&invalid, None).unwrap_err();
        assert_eq!(error.message, "Feishu login required", "{pointer}");
        assert!(!error.uncertain);
        assert!(needs_login_text(&error.message));
    }
    let mismatch = parse_feishu_identity(&ready, Some("other-app:ou-user")).unwrap_err();
    assert_eq!(
        mismatch.message,
        "Feishu identity does not match configured profile"
    );
    assert!(!needs_login_text(&mismatch.message));
}

#[test]
fn channel_cli_login_errors_keep_their_platform_and_hide_diagnostics() {
    for diagnostic in ["expired token: private-value", "run auth login", "未登录"] {
        let feishu = cli::classify_cli_error("", diagnostic, true);
        assert_eq!(feishu.message, "Feishu login required");
        assert!(!feishu.uncertain);
        assert!(needs_login_text(&feishu.message));
        let dingtalk = cli::classify_cli_error("", diagnostic, false);
        assert_eq!(dingtalk.message, "DingTalk login required");
        assert!(!dingtalk.uncertain);
    }
    let permission = cli::classify_cli_error("", "missing scope for private-value", true);
    assert!(permission.message.starts_with("Feishu permission denied;"));
    assert!(!needs_login_text(&permission.message));
    assert!(!permission.message.contains("private-value"));
}

fn message(id: &str, conversation: &str, text: &str, kind: &str) -> Incoming {
    Incoming {
        id: id.into(),
        conversation: conversation.into(),
        sender: "sender-1".into(),
        text: text.into(),
        time: now_ms(),
        kind: kind.into(),
        thread: None,
        automated: false,
        mentioned_self: false,
        recovered: false,
    }
}

#[test]
fn config_rejects_wrong_version() {
    assert!(config_value(&json!({"version": 2})).is_err());
}

#[test]
fn config_accepts_v1_and_dedupes() {
    let value = json!({"version": 1, "keywords": ["a", "a"], "groups": [], "knowledge": ["docs"], "executor": "auto", "model": ""});
    let config = config_value(&value).unwrap();
    assert_eq!(config.keywords, vec!["a".to_string()]);
    assert_eq!(config.knowledge, vec!["docs".to_string()]);
}

#[test]
fn config_rejects_unknown_executor() {
    let value = json!({"version": 1, "keywords": [], "groups": [], "knowledge": [], "executor": "evil", "model": ""});
    assert!(config_value(&value).is_err());
}

#[test]
fn safe_relative_rejects_escape() {
    assert!(safe_relative("docs/a").is_ok());
    assert!(safe_relative("docs/../account").is_err());
    assert!(safe_relative("/abs").is_err());
    assert!(safe_relative(".").is_err());
}

#[test]
fn split_reply_respects_char_boundaries() {
    let text = "您好，这是一段较长的中文回复，用于验证按字符切分不会切进多字节符号里。".repeat(200);
    for part in split_reply(&text, 6000) {
        assert!(part.len() <= 6000);
    }
    let total: String = split_reply(&text, 6000).concat();
    assert_eq!(total, text);
}

#[test]
fn next_auto_reply_at_bootstraps_from_empty() {
    let now = now_ms();
    assert_eq!(next_auto_reply_at(&[], now), now);
}

#[test]
fn next_auto_reply_at_spreads_bursts() {
    let now = 10_000_000_000i64;
    let times: Vec<i64> = (0..12)
        .map(|index| now - 120_000 + index * 10_000)
        .collect();
    let wake = next_auto_reply_at(&times, now);
    assert!(wake > now);
}

#[test]
fn trigger_follows_groups_and_keywords() {
    let config = MessageConfig {
        keywords: vec!["发布".into()],
        groups: vec!["oc_group".into()],
        knowledge: vec![],
    };
    let _now = now_ms();
    assert_eq!(
        trigger(
            &message("m1", "oc_group", "版本发布了吗", "group"),
            &config,
            0,
            "self-1"
        ),
        "reply"
    );
    assert_eq!(
        trigger(
            &message("m2", "oc_group", "随便聊聊", "group"),
            &config,
            0,
            "self-1"
        ),
        "not-triggered"
    );
    assert_eq!(
        trigger(
            &message("m3", "other", "版本发布了吗", "group"),
            &config,
            0,
            "self-1"
        ),
        "not-triggered"
    );
    assert_eq!(
        trigger(&message("m4", "c", "hi", "direct"), &config, 0, "self-1"),
        "reply"
    );
    let mut mine = message("m5", "c", "hi", "direct");
    mine.sender = "self-1".into();
    assert_eq!(trigger(&mine, &config, 0, "self-1"), "self");
    let mut echo = message("m6", "c", "【AI 代答】hi", "direct");
    echo.automated = true;
    assert_eq!(trigger(&echo, &config, 0, "self-1"), "echo");
    assert_eq!(
        trigger(
            &message("m7", "c", "hi", "direct"),
            &config,
            now_ms() + 1_000,
            "self-1"
        ),
        "old"
    );
}

#[test]
fn marker_tag_matches_node_markers() {
    assert_eq!(marker_tag("【小助手 · AI】你好"), "【小助手 · AI】");
    assert_eq!(marker_tag("【AI 代答】你好"), "【AI 代答】");
    assert_eq!(marker_tag("你好"), "");
    assert_eq!(marker_tag("【其他】你好"), "");
}

#[test]
fn dingtalk_ndjson_event_normalizes() {
    let event = json!({
        "type": "user_im_message_receive_o2o_all",
        "message_id": "mid-1",
        "conversation_id": "cid-1",
        "sender_open_dingtalk_id": "sender-1",
        "content": "你好",
        "create_time": 1_700_000_000_000i64,
    });
    let message = incoming_from_event(&event).unwrap();
    assert_eq!(message.kind, "direct");
    assert_eq!(message.id, "mid-1");
    assert_eq!(message.conversation, "cid-1");
    assert_eq!(message.time, 1_700_000_000_000);
}

#[test]
fn feishu_row_normalizes_mentions() {
    let run_row = json!({
        "message_id": "om-1",
        "sender": { "id": "ou_sender" },
        "create_time": 1_700_000_000_000i64,
        "msg_type": "text",
        "content": "{\"text\":\"帮我看看\"}",
        "mentions": [{"id": {"open_id": "ou_self"}}],
        "chat_type": "group",
    });
    let message = feishu_incoming(
        &run_row,
        &json!({ "chat_id": "oc_1", "chat_mode": "group" }),
        "ou_self",
    )
    .unwrap();
    assert_eq!(message.kind, "mention");
    assert!(message.mentioned_self);
    assert_eq!(message.text, "帮我看看");
}

#[test]
fn listener_args_match_node_shape() {
    let config = MessageConfig {
        keywords: vec![],
        groups: vec!["oc_g1".into()],
        knowledge: vec![],
    };
    let sets = listener_args(&config, false);
    assert_eq!(sets.len(), 1);
    assert_eq!(
        sets[0],
        vec![
            "event".to_string(),
            "consume".to_string(),
            "user_im_message_receive_at".to_string(),
            "user_im_message_receive_o2o_all".to_string(),
            "--flatten".to_string(),
            "-f".to_string(),
            "ndjson".to_string(),
        ]
    );
    // Keywords drive per-group subscriptions; group lists alone do not.
    let keyword_config = MessageConfig {
        keywords: vec!["帮".into()],
        groups: vec!["oc_g1".into()],
        knowledge: vec![],
    };
    let keyword_sets = listener_args(&keyword_config, false);
    assert_eq!(keyword_sets.len(), 2);
    assert!(keyword_sets[1].contains(&"--group".to_string()));
    assert!(keyword_sets[1].contains(&"oc_g1".to_string()));
    assert!(keyword_sets[1].contains(&"user_im_message_receive_group".to_string()));
    // An available agent subscribes to every group instead.
    let all_sets = listener_args(&config, true);
    assert_eq!(all_sets.len(), 2);
    assert!(all_sets[1].contains(&"user_im_message_receive_group_all".to_string()));
}

#[test]
fn subscription_key_captures_groups_and_keywords() {
    let config = MessageConfig {
        keywords: vec!["k".into()],
        groups: vec!["g".into()],
        knowledge: vec![],
    };
    assert_eq!(
        subscription_key(&config, false),
        json!([["g"], true, false]).to_string()
    );
    assert_eq!(
        subscription_key(&config, true),
        json!([["g"], true, true]).to_string()
    );
    assert_ne!(
        subscription_key(&config, false),
        subscription_key(&MessageConfig::default(), false)
    );
}

#[test]
fn conflict_message_matches_node_wording() {
    let conflict = channel_conflict("dingtalk", "/root/a", "/root/b".into());
    assert_eq!(conflict["code"], "CHANNEL_OCCUPIED");
    assert_eq!(
        conflict["error"],
        "DingTalk CLI is already occupied by /root/a. Switch to /root/b?"
    );
    let same = channel_conflict("feishu", "/root/a", "/root/a".into());
    assert_eq!(
            same["error"],
            "Feishu CLI is already occupied by /root/a. Stop its current listener before connecting another account."
        );
    assert_eq!(same["confirmationRequired"], false);
}

struct LifecycleFixture {
    home: PathBuf,
    service: Arc<MessagingService>,
}

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

impl LifecycleFixture {
    fn new() -> Self {
        let home = std::env::temp_dir().join(format!("kp-messaging-{}", uuid::Uuid::new_v4()));
        let root = home.join("brain");
        std::fs::create_dir_all(&root).unwrap();
        let rules = root.join(RULE_DIR);
        std::fs::create_dir_all(&rules).unwrap();
        std::fs::write(rules.join("config.json"), default_config().to_string()).unwrap();
        std::fs::write(rules.join("SKILL.md"), DEFAULT_PROMPT).unwrap();
        let service = MessagingService::open(
            home.join("messaging"),
            PersonaStore::open(home.join("personas")),
            Arc::new(PresenceState::new()),
        );
        let mut run = MessagingService::new_runtime(super::service::Binding {
            id: "binding".into(),
            channel: "dingtalk".into(),
            root: root.to_string_lossy().into_owned(),
            profile: "corp:user".into(),
            enabled: true,
            ..Default::default()
        });
        run.status = "listening".into();
        run.identity = "corp:user".into();
        run.owns_identity = true;
        {
            let mut inner = service.lock();
            inner.identities.insert(run.identity.clone());
            inner.runs.insert("binding".into(), run);
        }
        Self { home, service }
    }
}

impl Drop for LifecycleFixture {
    fn drop(&mut self) {
        self.service.lock().closed = true;
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn dingtalk_org_rules_remain_separate_when_bound_to_one_persona() {
    let f = LifecycleFixture::new();
    f.service.lock().runs.clear();
    let brain = f.home.join("brain");
    let save = |profile: &str, group: &str| {
        let mut config = default_config();
        config["groups"] = json!([group]);
        f.service
            .http_configure(&json!({
                "root": brain, "profile": profile, "config": config, "prompt": group,
            }))
            .unwrap()
    };
    let first = save("a:user", "first-group");
    let second = save("b:user", "second-group");
    let root = first["root"].as_str().unwrap();
    let a = first["id"].as_str().unwrap();
    let b = second["id"].as_str().unwrap();
    assert_eq!(read_rules(root, None).unwrap().1, "first-group");
    let first = f.service.bind_agent("owner", "agent", a, false).unwrap();
    let second = f.service.bind_agent("owner", "agent", b, false).unwrap();
    assert_ne!(first["rulesDir"], second["rulesDir"]);
    assert_eq!(first["rulesDir"], format!("{RULE_DIR}/agents/agent"));
    assert_eq!(
        read_rules(root, second["rulesDir"].as_str())
            .unwrap()
            .0
            .groups,
        ["second-group"]
    );

    // Old versions persisted the same agent directory for several bindings.
    f.service.lock().runs.get_mut(b).unwrap().binding.rules_dir =
        first["rulesDir"].as_str().map(String::from);
    let saved = save("b:user", "edited-group");
    assert_ne!(saved["rulesDir"], first["rulesDir"]);
    assert_eq!(
        read_rules(root, saved["rulesDir"].as_str()).unwrap().1,
        "edited-group"
    );
    assert_eq!(
        read_rules(root, first["rulesDir"].as_str()).unwrap().1,
        "first-group"
    );
}

#[test]
fn first_verified_feishu_sweep_preserves_messages_while_connecting() {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    let run = inner.runs.get_mut("binding").unwrap();
    run.binding.channel = "feishu".into();
    run.starting = true;
    run.status = "connecting".into();
    run.subscriptions = subscription_key(&MessageConfig::default(), false);
    assert!(matches!(
        super::inbox::decide_incoming(
            &mut inner,
            "binding",
            &message("first", "conversation", "hello", "direct"),
            false,
            false
        ),
        super::inbox::IncomingDecision::SaveQueue
    ));
    assert_eq!(inner.inbox["binding"].messages[0]["id"], "first");
    let run = inner.runs.get_mut("binding").unwrap();
    run.owns_identity = false;
    assert!(matches!(
        super::inbox::decide_incoming(
            &mut inner,
            "binding",
            &message("unverified", "conversation", "hello", "direct"),
            false,
            false
        ),
        super::inbox::IncomingDecision::Done
    ));
}

#[test]
fn explicitly_synced_message_is_not_admitted_again_when_the_live_event_arrives_late() {
    let f = LifecycleFixture::new();
    let message = message("synced-id", "conversation", "hello", "direct");
    let mut inner = f.service.lock();
    inner
        .inbox
        .entry("binding".into())
        .or_default()
        .messages
        .push(message.to_row("in", Some("synced")));
    assert!(matches!(
        super::inbox::decide_incoming(&mut inner, "binding", &message, false, false),
        super::inbox::IncomingDecision::Done
    ));
    assert_eq!(inner.inbox["binding"].messages.len(), 1);
    assert!(inner.runs["binding"].receipts.is_empty());
    assert!(inner.runs["binding"].queues.is_empty());
}

#[test]
fn live_messages_with_the_same_id_in_different_conversations_are_kept_separately() {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    inner.runs.get_mut("binding").unwrap().since = 0;
    inner.runs.get_mut("binding").unwrap().subscriptions =
        subscription_key(&MessageConfig::default(), false);
    for conversation in ["first", "second"] {
        let incoming = message("shared-id", conversation, "hello", "direct");
        assert!(matches!(
            super::inbox::decide_incoming(&mut inner, "binding", &incoming, false, false),
            super::inbox::IncomingDecision::SaveQueue
        ));
    }
    assert_eq!(inner.inbox["binding"].messages.len(), 2);
    assert_eq!(inner.inbox["binding"].messages[0]["conversation"], "first");
    assert_eq!(inner.inbox["binding"].messages[1]["conversation"], "second");
}

#[tokio::test]
async fn stopped_feishu_poll_cannot_clear_a_replacement_connection() {
    let f = LifecycleFixture::new();
    let (replacement_stop, replacement_rx) = tokio::sync::watch::channel(false);
    {
        let mut inner = f.service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.generation = 2;
        run.stop = Some(replacement_stop);
    }
    let (old_stop, old_rx) = tokio::sync::watch::channel(false);
    old_stop.send_replace(true);
    let (done, done_rx) = tokio::sync::watch::channel(false);
    feishu_poll_task(
        Arc::clone(&f.service),
        "binding".into(),
        1,
        super::service::FeishuCheckpoint {
            since: now_ms(),
            window: None,
        },
        f.home.join("old-cursor.json"),
        old_rx,
        done,
    )
    .await;
    assert!(*done_rx.borrow());
    let inner = f.service.lock();
    let run = &inner.runs["binding"];
    assert!(run.stop.is_some());
    assert_eq!(run.status, "listening");
    assert!(!*replacement_rx.borrow());
    assert!(!f.home.join("old-cursor.json").exists());
}

#[tokio::test]
async fn disconnected_after_stop_preserves_the_stopped_state() {
    let f = LifecycleFixture::new();
    f.service.stop("binding");
    f.service
        .disconnected("binding", "Listener disconnected")
        .await;
    let view = f.service.view("binding").unwrap();
    assert_eq!(view["status"], "stopped");
    assert_eq!(view["autoReply"], false);
    assert_eq!(view["error"], "");
    assert_eq!(view["nextRetryAt"], Value::Null);
    assert!(f.service.lock().identities.is_empty());
}

#[tokio::test]
async fn disconnected_after_close_does_not_modify_runtime_state() {
    let f = LifecycleFixture::new();
    f.service.lock().closed = true;
    f.service
        .disconnected("binding", "Listener disconnected")
        .await;
    let inner = f.service.lock();
    let run = &inner.runs["binding"];
    assert_eq!(run.error, "");
    assert_eq!(run.identity, "corp:user");
    assert!(run.owns_identity);
    assert!(!run.retrying);
}

#[tokio::test]
async fn disconnected_while_listening_schedules_recovery() {
    let f = LifecycleFixture::new();
    f.service
        .disconnected("binding", "Listener disconnected")
        .await;
    let view = f.service.view("binding").unwrap();
    assert_eq!(view["status"], "reconnecting");
    assert_eq!(view["error"], "Listener disconnected");
    assert!(view["nextRetryAt"].as_i64().unwrap() > now_ms());
    assert!(f.service.lock().identities.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn start_failures_classify_occupied_and_invalid_identities_without_live_cli() {
    use std::os::unix::fs::PermissionsExt;

    let _env_lock = ENV_LOCK.lock().await;
    struct CliOverride(Option<std::ffi::OsString>);
    impl Drop for CliOverride {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("KEEPWORK_DWS_PATH", value),
                None => std::env::remove_var("KEEPWORK_DWS_PATH"),
            }
        }
    }
    let _restore = CliOverride(std::env::var_os("KEEPWORK_DWS_PATH"));
    for (name, response, expected) in [
        (
            "occupied",
            json!({"identity":{"corp_id":"corp","user_id":"user"},"bus":{"live":{"consumers":[{"id":"other-listener"}]}}}),
            "reconnecting",
        ),
        (
            "invalid-identity",
            json!({"identity":{"corp_id":"another-corp","user_id":"user"}}),
            "error",
        ),
        (
            "listener-subscription-failure",
            json!({"identity":{"corp_id":"corp","user_id":"user"}}),
            "error",
        ),
        (
            "listener-transient-failure",
            json!({"identity":{"corp_id":"corp","user_id":"user"}}),
            "reconnecting",
        ),
        (
            "invalid-rules",
            json!({"identity":{"corp_id":"corp","user_id":"user"}}),
            "error",
        ),
    ] {
        let f = LifecycleFixture::new();
        f.service.stop("binding");
        let cli = f.home.join(name);
        let diagnostics = if name == "listener-transient-failure" {
            "temporary connection loss"
        } else {
            "unsupported event"
        };
        std::fs::write(
            &cli,
            format!(
                "#!/bin/sh\nif [ \"$2\" != status ]; then printf '%s\\n' '{}' >&2; exit 1; fi\nprintf '%s\\n' '{}'\n",
                diagnostics, response
            ),
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("KEEPWORK_DWS_PATH", &cli);
        if name == "invalid-rules" {
            std::fs::write(f.home.join("brain").join(RULE_DIR).join("config.json"), "{").unwrap();
        }

        let error = f.service.start("binding").await.unwrap_err();
        assert!(!error.message.is_empty());
        let view = f.service.view("binding").unwrap();
        assert_eq!(view["status"], expected, "{name}: {view}");
        assert_eq!(view["autoReply"], true);
        assert_eq!(view["needsRepair"], expected == "error");
        assert_eq!(view["nextRetryAt"].is_number(), expected == "reconnecting");
        assert!(!view["error"].as_str().unwrap().is_empty());
        assert!(f.service.lock().identities.is_empty());
    }

    for stopped in [true, false] {
        let f = LifecycleFixture::new();
        f.service.stop("binding");
        let root = f.home.join("brain");
        let cli = f.home.join("delayed-status");
        std::fs::write(
            &cli,
            "#!/bin/sh\nprintf ready > ready\nwhile [ ! -f release ]; do sleep 0.01; done\nprintf '%s\\n' '{\"identity\":{\"corp_id\":\"another-corp\",\"user_id\":\"user\"}}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("KEEPWORK_DWS_PATH", &cli);
        let service = Arc::clone(&f.service);
        let pending = tokio::spawn(async move { service.start("binding").await });
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !root.join("ready").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if stopped {
            f.service.stop("binding");
        } else {
            f.service.lock().closed = true;
        }
        std::fs::write(root.join("release"), "").unwrap();
        pending.await.unwrap().unwrap();
        let view = f.service.view("binding").unwrap();
        assert_eq!(view["error"], "");
        assert_eq!(view["nextRetryAt"], Value::Null);
        if stopped {
            assert_eq!(view["status"], "stopped");
            assert_eq!(view["autoReply"], false);
        }
        assert!(f.service.lock().identities.is_empty());
    }
}

#[test]
fn dingtalk_stale_subscription_classification_guards_local_and_non_im_entries() {
    let stale_only = json!({
        "bus": { "entry": { "state": "not_running", "holder_pid": 0 } },
        "subscriptions": [
            { "subscribe_id": "subId-group-all", "event_key": "user_im_message_receive_group_all", "status": "active" },
            { "subscribe_id": "subId-o2o", "event_key": "user_im_message_receive_o2o_all", "status": "active" },
            { "subscribe_id": "subId-at", "event_key": "user_im_message_receive_at", "status": "active" },
            { "subscribe_id": "subId-cal", "event_key": "user_calendar_event_changed", "status": "active" },
            { "subscribe_id": "subId-deleted", "event_key": "user_im_message_receive_group", "status": "deleted" },
            { "subscribe_id": "--all", "event_key": "user_im_message_receive_at", "status": "active" }
        ]
    });
    assert!(!dingtalk_has_local_bus_conflict(&stale_only));
    assert!(dingtalk_has_blocking_subscriptions(&stale_only));
    assert_eq!(
        dingtalk_stale_im_subscription_ids(&stale_only),
        vec!["subId-group-all", "subId-o2o", "subId-at"]
    );

    let calendar_only = json!({
        "bus": { "entry": { "state": "not_running", "holder_pid": 0 } },
        "subscriptions": [
            { "subscribe_id": "subId-cal", "event_key": "user_calendar_event_changed", "status": "active" }
        ]
    });
    assert!(!dingtalk_has_blocking_subscriptions(&calendar_only));
    assert!(dingtalk_stale_im_subscription_ids(&calendar_only).is_empty());

    let unidentified = json!({
        "bus": { "live": { "consumers": [] } },
        "subscriptions": [{ "subscribe_id": "subId-unknown" }]
    });
    assert!(!dingtalk_has_local_bus_conflict(&unidentified));
    assert!(dingtalk_has_blocking_subscriptions(&unidentified));
    assert!(dingtalk_stale_im_subscription_ids(&unidentified).is_empty());

    let active_local = json!({
        "bus": { "live": { "consumers": [{ "id": "other" }] } },
        "subscriptions": []
    });
    assert!(dingtalk_has_local_bus_conflict(&active_local));

    let running_without_live = json!({
        "bus": { "entry": { "state": "running", "holder_pid": 1234 } },
        "subscriptions": []
    });
    assert!(dingtalk_has_local_bus_conflict(&running_without_live));

    let orphan_with_dead_pid = json!({
        "bus": { "entry": { "state": "orphan", "holder_pid": 21168 } },
        "subscriptions": [
            { "subscribe_id": "subId-at", "event_key": "user_im_message_receive_at", "status": "active" }
        ]
    });
    assert!(!dingtalk_has_local_bus_conflict(&orphan_with_dead_pid));
    assert_eq!(
        dingtalk_stale_im_subscription_ids(&orphan_with_dead_pid),
        vec!["subId-at"]
    );
}

#[tokio::test]
async fn dingtalk_explicit_start_clears_stale_im_subscriptions_while_passive_resume_waits() {
    let _env_lock = ENV_LOCK.lock().await;
    struct CliOverride(Option<std::ffi::OsString>);
    impl Drop for CliOverride {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("KEEPWORK_DWS_PATH", value),
                None => std::env::remove_var("KEEPWORK_DWS_PATH"),
            }
        }
    }
    let _restore = CliOverride(std::env::var_os("KEEPWORK_DWS_PATH"));

    let f = LifecycleFixture::new();
    let root = f.home.join("brain");
    let stopped_log = root.join(".stopped.log");
    let cleared_flag = root.join(".cleared");

    #[cfg(unix)]
    let cli = {
        use std::os::unix::fs::PermissionsExt;
        let path = f.home.join("fake-dws-stale");
        let script = r#"#!/bin/sh
case "$1:$2" in
  event:status)
    if [ -f .cleared ]; then
      printf '%s\n' '{"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"},"bus":{"entry":{"state":"not_running","holder_pid":0}},"subscriptions":[{"subscribe_id":"subId-cal","event_key":"user_calendar_event_changed","status":"active"}]}'
    else
      printf '%s\n' '{"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"},"bus":{"entry":{"state":"not_running","holder_pid":0}},"subscriptions":[{"subscribe_id":"subId-at","event_key":"user_im_message_receive_at","status":"active"},{"subscribe_id":"subId-o2o","event_key":"user_im_message_receive_o2o_all","status":"active"},{"subscribe_id":"subId-cal","event_key":"user_calendar_event_changed","status":"active"}]}'
    fi
    ;;
  event:stop)
    printf '%s\n' "$3" >> .stopped.log
    if grep -q '^subId-at$' .stopped.log && grep -q '^subId-o2o$' .stopped.log; then
      : > .cleared
    fi
    printf '%s\n' '{"ok":true}'
    ;;
  event:consume)
    printf '%s\n' '[event] ready' >&2
    /bin/cat >/dev/null
    ;;
  *)
    exit 1
    ;;
esac
"#;
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    };

    #[cfg(windows)]
    let cli = {
        let path = f.home.join("fake-dws-stale.cmd");
        let script = "@echo off\r\n\
if \"%1\"==\"event\" if \"%2\"==\"status\" (\r\n\
  if exist .cleared (\r\n\
    echo {\"identity\":{\"corp_id\":\"corp\",\"user_id\":\"user\",\"open_dingtalk_id\":\"oid\"},\"bus\":{\"entry\":{\"state\":\"not_running\",\"holder_pid\":0}},\"subscriptions\":[{\"subscribe_id\":\"subId-cal\",\"event_key\":\"user_calendar_event_changed\",\"status\":\"active\"}]}\r\n\
  ) else (\r\n\
    echo {\"identity\":{\"corp_id\":\"corp\",\"user_id\":\"user\",\"open_dingtalk_id\":\"oid\"},\"bus\":{\"entry\":{\"state\":\"not_running\",\"holder_pid\":0}},\"subscriptions\":[{\"subscribe_id\":\"subId-at\",\"event_key\":\"user_im_message_receive_at\",\"status\":\"active\"},{\"subscribe_id\":\"subId-o2o\",\"event_key\":\"user_im_message_receive_o2o_all\",\"status\":\"active\"},{\"subscribe_id\":\"subId-cal\",\"event_key\":\"user_calendar_event_changed\",\"status\":\"active\"}]}\r\n\
  )\r\n\
  exit /b 0\r\n\
)\r\n\
if \"%1\"==\"event\" if \"%2\"==\"stop\" (\r\n\
  echo %3>> .stopped.log\r\n\
  findstr /x \"subId-at\" .stopped.log >nul && findstr /x \"subId-o2o\" .stopped.log >nul && type nul > .cleared\r\n\
  echo {\"ok\":true}\r\n\
  exit /b 0\r\n\
)\r\n\
if \"%1\"==\"event\" if \"%2\"==\"consume\" (\r\n\
  >&2 echo [event] ready\r\n\
  more >nul\r\n\
  exit /b 0\r\n\
)\r\n\
exit /b 1\r\n";
        std::fs::write(&path, script).unwrap();
        path
    };

    std::env::set_var("KEEPWORK_DWS_PATH", &cli);
    {
        let mut inner = f.service.lock();
        inner.identities.clear();
        let run = inner.runs.get_mut("binding").unwrap();
        run.status = "stopped".into();
        run.identity.clear();
        run.owns_identity = false;
        run.binding.enabled = true;
    }

    // Passive resume must not delete remote subscriptions.
    f.service.resume().await;
    assert!(
        !stopped_log.exists(),
        "passive resume must not call event stop"
    );
    assert_eq!(f.service.view("binding").unwrap()["status"], "reconnecting");

    // Explicit connect clears stale IM subscriptions and enters listening.
    f.service.start("binding").await.unwrap();
    assert!(cleared_flag.exists());
    let stopped = std::fs::read_to_string(&stopped_log).unwrap();
    let stopped_ids: Vec<&str> = stopped.lines().map(str::trim).collect();
    assert_eq!(stopped_ids, vec!["subId-at", "subId-o2o"]);
    assert_eq!(f.service.view("binding").unwrap()["status"], "listening");
    f.service.close().await;
}

#[tokio::test]
async fn dingtalk_explicit_start_converges_after_transient_stop_and_listener_failures() {
    let _env_lock = ENV_LOCK.lock().await;
    struct CliOverride(Option<std::ffi::OsString>);
    impl Drop for CliOverride {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("KEEPWORK_DWS_PATH", value),
                None => std::env::remove_var("KEEPWORK_DWS_PATH"),
            }
        }
    }
    let _restore = CliOverride(std::env::var_os("KEEPWORK_DWS_PATH"));

    let f = LifecycleFixture::new();
    let root = f.home.join("brain");

    #[cfg(unix)]
    let cli = {
        use std::os::unix::fs::PermissionsExt;
        let path = f.home.join("fake-dws-converge");
        let script = r#"#!/bin/sh
case "$1:$2" in
  event:status)
    if [ -f .sub-cleared ]; then
      printf '%s\n' '{"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"},"bus":{"entry":{"state":"orphan","holder_pid":21168}},"subscriptions":[]}'
    else
      printf '%s\n' '{"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"},"bus":{"entry":{"state":"orphan","holder_pid":21168}},"subscriptions":[{"subscribe_id":"subId-at","event_key":"user_im_message_receive_at","status":"active"}]}'
    fi
    ;;
  event:stop)
    if [ ! -f .stop-failed-once ]; then
      : > .stop-failed-once
      printf '%s\n' 'temporary api hiccup' >&2
      exit 1
    fi
    : > .sub-cleared
    printf '%s\n' '{"ok":true}'
    ;;
  event:consume)
    if [ ! -f .consume-failed-once ]; then
      : > .consume-failed-once
      rm -f .sub-cleared
      printf '%s\n' 'transient bus handshake EOF' >&2
      exit 1
    fi
    printf '%s\n' '[event] ready' >&2
    /bin/cat >/dev/null
    ;;
  *)
    exit 1
    ;;
esac
"#;
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    };

    #[cfg(windows)]
    let cli = {
        let path = f.home.join("fake-dws-converge.cmd");
        let script = "@echo off\r\n\
if \"%1\"==\"event\" if \"%2\"==\"status\" (\r\n\
  if exist .sub-cleared (\r\n\
    echo {\"identity\":{\"corp_id\":\"corp\",\"user_id\":\"user\",\"open_dingtalk_id\":\"oid\"},\"bus\":{\"entry\":{\"state\":\"orphan\",\"holder_pid\":21168}},\"subscriptions\":[]}\r\n\
  ) else (\r\n\
    echo {\"identity\":{\"corp_id\":\"corp\",\"user_id\":\"user\",\"open_dingtalk_id\":\"oid\"},\"bus\":{\"entry\":{\"state\":\"orphan\",\"holder_pid\":21168}},\"subscriptions\":[{\"subscribe_id\":\"subId-at\",\"event_key\":\"user_im_message_receive_at\",\"status\":\"active\"}]}\r\n\
  )\r\n\
  exit /b 0\r\n\
)\r\n\
if \"%1\"==\"event\" if \"%2\"==\"stop\" (\r\n\
  if not exist .stop-failed-once (\r\n\
    type nul > .stop-failed-once\r\n\
    >&2 echo temporary api hiccup\r\n\
    exit /b 1\r\n\
  )\r\n\
  type nul > .sub-cleared\r\n\
  echo {\"ok\":true}\r\n\
  exit /b 0\r\n\
)\r\n\
if \"%1\"==\"event\" if \"%2\"==\"consume\" (\r\n\
  if not exist .consume-failed-once (\r\n\
    type nul > .consume-failed-once\r\n\
    del /q .sub-cleared 2>nul\r\n\
    >&2 echo transient bus handshake EOF\r\n\
    exit /b 1\r\n\
  )\r\n\
  >&2 echo [event] ready\r\n\
  more >nul\r\n\
  exit /b 0\r\n\
)\r\n\
exit /b 1\r\n";
        std::fs::write(&path, script).unwrap();
        path
    };

    std::env::set_var("KEEPWORK_DWS_PATH", &cli);
    {
        let mut inner = f.service.lock();
        inner.identities.clear();
        let run = inner.runs.get_mut("binding").unwrap();
        run.status = "stopped".into();
        run.identity.clear();
        run.owns_identity = false;
        run.binding.enabled = true;
    }

    f.service.start("binding").await.unwrap();
    assert!(root.join(".stop-failed-once").exists());
    assert!(root.join(".consume-failed-once").exists());
    assert!(root.join(".sub-cleared").exists());
    assert_eq!(f.service.view("binding").unwrap()["status"], "listening");
    f.service.close().await;
}
#[tokio::test]
async fn dingtalk_default_model_falls_back_only_on_capacity_before_delivery() {
    use crate::personas::{AnswerFormat, MODEL_AT_CAPACITY, MODEL_TOOL_MARKUP};
    for (channel, model, failure, cancelled, should_fallback) in [
        ("dingtalk", None, MODEL_AT_CAPACITY, false, true),
        ("dingtalk", None, MODEL_TOOL_MARKUP, false, true),
        (
            "dingtalk",
            Some("keepwork-pro"),
            MODEL_AT_CAPACITY,
            false,
            false,
        ),
        ("dingtalk", None, MODEL_AT_CAPACITY, true, false),
        ("dingtalk", None, "需要重新登录 AIChat", false, false),
        ("feishu", None, MODEL_AT_CAPACITY, false, false),
    ] {
        let mut attempts = Vec::new();
        let result = super::inbox::generate_reply(
            channel,
            model,
            || cancelled,
            |name, format| {
                assert_eq!(matches!(format, AnswerFormat::Json), channel == "dingtalk");
                let fallback = name == "keepwork-flash";
                attempts.push(name);
                std::future::ready(if fallback {
                    Ok("你好！".into())
                } else {
                    Err(failure.into())
                })
            },
        )
        .await;
        if should_fallback {
            assert_eq!(attempts, ["keepwork-pro", "keepwork-flash"]);
            assert_eq!(result.unwrap(), "你好！");
        } else {
            assert_eq!(attempts, ["keepwork-pro"]);
            assert_eq!(result.unwrap_err(), failure);
        }
    }
}
