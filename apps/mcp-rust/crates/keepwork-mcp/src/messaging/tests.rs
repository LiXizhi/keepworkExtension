use super::*;
use super::{dingtalk::*, feishu::*, lifecycle::*, policy::*};

#[test]
fn dingtalk_conversation_reads_dws_wall_time_and_legacy_timestamps() {
    let mut target = message("m1", "group", "hello", "mention");
    target.sender = "peer".into();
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

    let mut unavailable = ready;
    let user = &mut unavailable["identities"]["user"];
    user["status"] = json!("verify_failed");
    user["tokenStatus"] = json!("valid");
    user["available"] = json!(false);
    user["verified"] = json!(false);
    let check =
        |status: &Value| parse_feishu_identity(status, Some("cli-app:ou-user")).unwrap_err();
    assert!(!needs_repair_text(&check(&unavailable).message));
    unavailable["identities"]["user"]["tokenStatus"] = json!("expired");
    assert!(needs_login_text(&check(&unavailable).message));
}

#[test]
fn feishu_missing_app_is_distinct_from_login_permission_and_generic_errors() {
    let raw = r#"{"ok":false,"error":{"type":"config","message":"not configured","hint":"private-value token scope"}}"#;
    for (stdout, stderr) in [(raw, ""), ("", raw)] {
        let error = cli::classify_cli_error(stdout, stderr, true);
        assert_eq!(
            error.message,
            "本机尚未配置飞书应用。请先完成应用配置，再授权个人账号。"
        );
        assert!(!error.uncertain);
        assert!(!needs_login_text(&error.message));
        assert_ne!(
            cli::classify_cli_error(stdout, stderr, false).message,
            error.message
        );
    }
    for other in [
        "not configured",
        r#"{"error":{"type":"config","message":"invalid configuration"}}"#,
        r#"{"error":{"type":"network","message":"not configured"}}"#,
    ] {
        assert_eq!(
            cli::classify_cli_error("", other, true).message,
            "Feishu CLI request failed"
        );
    }
}

#[test]
fn feishu_policy_error_preserves_only_the_verified_code_without_forcing_oauth() {
    let raw = r#"{"ok":false,"error":{"type":"authorization","subtype":"user_unauthorized","code":230027,"message":"missing scope or tenant policy","hint":"auth login --profile private","log_id":"secret"}}"#;
    for (stdout, stderr) in [(raw, ""), ("", raw)] {
        let error = cli::classify_cli_error(stdout, stderr, true);
        assert_eq!(error.message, "Feishu permission denied (230027)");
        assert!(!error.uncertain);
        assert!(!needs_login_text(&error.message));
        assert!(needs_repair_text(&error.message));
        assert_ne!(
            cli::classify_cli_error(stdout, stderr, false).message,
            error.message
        );
    }
    let hint_only = r#"{"ok":false,"error":{"message":"scope 230027"}}"#;
    let other = cli::classify_cli_error("", hint_only, true);
    assert!(!other.message.contains("230027"));
    assert!(other.message.split_whitespace().any(|s| s == "im:message"));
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
    assert!(permission.message.contains("im:message.reactions:read"));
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
        quoted: None,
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
        ..Default::default()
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
fn feishu_bot_delivery_only_for_authorized_personal_mentions() {
    use super::service::Binding;
    let mut raw = json!({"channel":"feishu","id":"b","profile":"app:me","enabled":true});
    let mut target = message("msg", "chosen", "hello", "mention");
    target.mentioned_self = true;
    let route = |b: &Binding, t: &Incoming| FeishuSender::for_auto_reply(b, t).identity();
    let legacy = Binding::from_json(&raw);
    assert_eq!(route(&legacy, &target), "user");
    assert_eq!(legacy.to_json().get("feishuBotReplyGroups"), None);
    raw["feishuBotReplyGroups"] = json!(["chosen"]);
    let b = Binding::from_json(&Binding::from_json(&raw).to_json());
    assert_eq!(route(&b, &target), "bot");
    for (conversation, kind, at, automated) in [
        ("different", "mention", true, false),
        ("chosen", "direct", true, false),
        ("chosen", "group", false, false),
        ("chosen", "mention", false, false),
        ("chosen", "mention", true, true),
    ] {
        let mut other = message("id", conversation, "hello", kind);
        other.mentioned_self = at;
        other.automated = automated;
        assert_eq!(route(&b, &other), "user");
    }
    raw["channel"] = json!("dingtalk");
    assert_eq!(route(&Binding::from_json(&raw), &target), "user");
}

#[test]
fn feishu_bot_signs_each_part_as_verified_user_and_blocks_echoes() {
    let mut status = json!({"appId":"app","identities":{
        "user":{"openId":"me","userName":"小明","verified":true,"available":true,"status":"ready"},
        "bot":{"verified":true,"available":true,"status":"ready"}
    }});
    let bot = FeishuSender::Representative;
    status["identities"]["user"]["scope"] = json!("im:message im:message.send_as_user_other");
    let failure = FeishuSender::User
        .signed_text(&status, "app:me", "hi")
        .unwrap_err();
    assert!(failure.message.contains("im:message.send_as_user"));
    assert!(bot.signed_text(&status, "app:me", "hi").is_ok());
    status["identities"]["user"]["scope"] = json!("im:message im:message.send_as_user");
    let text = format!("【AI 代答】{}", "多字节".repeat(1800));
    let signed = bot.signed_text(&status, "app:me", &text).unwrap();
    let parts = feishu_reply_parts(&signed);
    assert!(parts.len() > 1);
    for part in parts {
        assert_eq!(marker_tag(&part), "【小明 · AI 代答】");
        assert!(!part.contains("【AI 代答】"));
        assert!(automated_text(&part) && part.len() <= 6000);
    }
    assert!(bot.signed_text(&status, "other:me", &text).is_err());
    assert!(bot.signed_text(&status, "app:other", &text).is_err());
    status["identities"]["user"]["userName"] = json!("<at>假名");
    assert!(bot.signed_text(&status, "app:me", &text).is_err());
    status["identities"]["user"]["userName"] = json!("小明");
    status["identities"]["bot"]["verified"] = json!(false);
    assert!(bot.signed_text(&status, "app:me", &text).is_err());
    assert_eq!(
        FeishuSender::User
            .signed_text(&status, "app:me", "手动回复")
            .unwrap(),
        "手动回复"
    );
}

#[test]
fn feishu_bot_requires_positive_receipt() {
    let mut value = json!({"ok":true,"identity":"bot","data":{"message_id":"om_reply"}});
    assert!(confirmed_bot_reply(&value));
    value["identity"] = json!("user");
    assert!(!confirmed_bot_reply(&value));
    value["identity"] = json!("bot");
    value["data"]["message_id"] = Value::Null;
    assert!(!confirmed_bot_reply(&value));
    assert!(!confirmed_bot_reply(
        &json!({"ok":false,"error":{"code":230027}})
    ));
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
fn feishu_cli_local_time_mentions_survive_search_and_snapshot_checks() {
    use chrono::TimeZone;
    let expected = chrono::Local
        .with_ymd_and_hms(2026, 7, 15, 12, 34, 0)
        .single()
        .unwrap()
        .timestamp_millis();
    let chat = json!({"chat_id":"oc_group","chat_mode":"group"});
    let mut row = json!({
        "chat_id":"oc_group","message_id":"om_incoming","chat_type":"group",
        "sender":{"id":"ou_other","type":"user"},"content":"hello","msg_type":"text",
        "mentions":[{"id":"ou_self"}],"create_time":"2026-07-15 12:34"
    });
    let message = feishu_incoming(&row, &chat, "ou_self").unwrap();
    assert_eq!(message.time, expected);
    assert_eq!(
        trigger(&message, &MessageConfig::default(), 0, "ou_self"),
        "reply"
    );
    for (time, expected) in [
        (json!("2026-07-15 12:34:05"), Some(expected + 5000)),
        (json!("2026-07-15T12:34:00Z"), Some(1784118840000_i64)),
        (json!(expected.to_string()), Some(expected)),
        (json!("2026-02-30 09:17"), None),
        (json!("not a time"), None),
    ] {
        row["create_time"] = time;
        assert_eq!(
            feishu_incoming(&row, &chat, "ou_self").map(|m| m.time),
            expected
        );
    }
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
    // The selected group list only expands keyword matching. A genuine
    // mention in an unselected chat must still reach the responder.
    assert_eq!(
        trigger(&message, &MessageConfig::default(), 0, "ou_self"),
        "reply"
    );
}

#[test]
fn listener_args_match_node_shape() {
    let config = MessageConfig {
        keywords: vec![],
        groups: vec!["oc_g1".into()],
        knowledge: vec![],
        ..Default::default()
    };
    let sets = listener_args(&config, false);
    assert_eq!(sets.len(), 2);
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
    assert_eq!(
        &sets[1][2..5],
        ["user_im_message_receive_group", "--group", "oc_g1"]
    );
    assert_eq!(listener_args(&MessageConfig::default(), false).len(), 1);
    // Adding keywords must not subscribe twice to the same group.
    let keyword_config = MessageConfig {
        keywords: vec!["帮".into()],
        groups: vec!["oc_g1".into()],
        knowledge: vec![],
        ..Default::default()
    };
    let keyword_sets = listener_args(&keyword_config, false);
    assert_eq!(keyword_sets, sets);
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
        ..Default::default()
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
            root: valid_root(&root.to_string_lossy()).unwrap(),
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

#[tokio::test]
async fn feishu_combined_calendar_mention_reaches_bot_with_one_correct_signature() {
    use chrono::Datelike;
    let before = chrono::Local::now().date_naive();
    let text = feishu_bot_mention("@小明 今天星期几  几月几号").await;
    assert!(
        [before, chrono::Local::now().date_naive()].iter().any(|d| {
            let weekday = ["一", "二", "三", "四", "五", "六", "日"]
                [d.weekday().num_days_from_monday() as usize];
            text == format!(
                "【小明 · AI 代答】今天是{}，星期{weekday}。",
                d.format("%Y年%-m月%-d日")
            )
        }),
        "{text}"
    );
}

#[tokio::test]
async fn feishu_bot_mention_uses_wiki_despite_model_denial() {
    let text = feishu_bot_mention("@小明 活动模型是什么").await;
    assert_eq!(
        text,
        "【小明 · AI 代答】Live Model (活动模型)，带有完整骨骼层级的角色。来源：_wiki/features.md"
    );
}

#[tokio::test]
async fn feishu_second_self_mention_in_same_minute_reaches_bot_once() {
    let text = feishu_bot_mention("@小明 3d世界种机关的作用是什么").await;
    assert_eq!(text, "【小明 · AI 代答】机关用于触发事件。");
}

#[test]
fn feishu_same_minute_takeover_uses_position_then_page_order() {
    use super::inbox::already_answered;
    let row = |id: &str, position: Value, sender: &str| {
        json!({
            "message_id":id, "message_position":position, "create_time":"2026-12-23 02:05",
            "msg_type":"text", "content":id, "sender":{"id":sender}
        })
    };
    let question = row("a-question", json!("10"), "peer");
    let previous = row("z-previous", json!("9"), "self");
    let manual = row("human", json!(11), "self");
    let mut bot = row("bot", json!("11"), "self");
    bot["sender"]["sender_type"] = json!("app");
    let mut target = feishu_incoming(
        &question,
        &json!({"chat_id":"chat","chat_mode":"p2p"}),
        "self",
    )
    .unwrap();
    let history = |chat: &[Value], thread: &[Value]| feishu_history(chat, thread, &target, "self");
    let before = history(&[previous.clone(), question.clone()], &[]);
    assert!(!already_answered(&before, &target, "self", true));
    let mut other = manual.clone();
    other["chat_id"] = json!("another-chat");
    assert_eq!(history(&[other, question.clone()], &[]).len(), 1);
    let after = history(&[question.clone(), previous.clone(), manual.clone()], &[]);
    assert!(already_answered(&after, &target, "self", true));
    let no_position = row("earlier", Value::Null, "self");
    let page = history(&[question.clone(), no_position.clone()], &[]);
    assert!(!already_answered(&page, &target, "self", true));
    let newer = history(&[no_position.clone(), question.clone()], &[]);
    assert!(already_answered(&newer, &target, "self", true));
    let thread = history(
        &[question.clone(), previous.clone()],
        &[manual.clone(), question.clone()],
    );
    assert_eq!(thread.len(), 3);
    assert!(already_answered(&thread, &target, "self", true));
    let unanchored = history(std::slice::from_ref(&question), &[no_position]);
    assert!(already_answered(&unanchored, &target, "self", true));
    let answered = history(&[bot, question, previous], &[]);
    assert!(!already_answered(&answered, &target, "self", true));
    target.recovered = true;
    assert!(!already_answered(&before, &target, "self", true));
    assert!(already_answered(&answered, &target, "self", true));
}

#[tokio::test]
async fn feishu_owner_addressing_cli_gets_one_signed_bot_reply() {
    let reply = feishu_bot_mention("@CLI hi").await;
    assert_eq!(reply, "【小明 · AI 代答】你好！");
}

#[tokio::test]
async fn external_group_denial_pauses_only_this_group_and_keeps_the_signed_draft() {
    assert_eq!(feishu_bot_mention("@CLI denied").await, "【小明 · AI 代答】你好！");
}

async fn feishu_bot_mention(question: &str) -> String {
    use super::inbox::{decide_incoming, IncomingDecision};
    tokio::task_local! { static HISTORY: Value; }
    const WRONG: &str = "按聊天时间 **2026-12-09（星期三）**，今天就是 **12 月 9 日，星期三**。";
    let f = LifecycleFixture::new();
    let brain = f.home.join("brain");
    std::fs::create_dir_all(brain.join("_wiki")).unwrap();
    std::fs::write(
        brain.join("_wiki/features.md"),
        "| Live Model (活动模型) | 带有完整骨骼层级的角色 |",
    )
    .unwrap();
    std::fs::write(
        brain.join(RULE_DIR).join("config.json"),
        channel_defaults("feishu").to_string(),
    )
    .unwrap();
    let origin = "http://127.0.0.1:3002";
    let owner = "calendar-owner-00000000000000000000";
    f.service
        .presence
        .remember_client(&crate::presence::RememberClientInput {
            session_id: "fixture",
            url: origin,
            token: "fixture",
            base_url: None,
            owner: Some(owner),
            origin,
            handler: false,
            brain_root: None,
            default_executor: None,
        })
        .unwrap();
    let followup = question.contains("机关");
    let now = now_ms();
    let time = if followup {
        json!("2026-12-23 02:05")
    } else {
        json!(now)
    };
    let bot = super::service::FeishuBotMention {
        open_id: "ou_bot".into(),
        since: 1,
    };
    let recipient = if question.starts_with("@CLI ") {
        "ou_bot"
    } else {
        "user"
    };
    let row = json!({"message_id":"question","sender":{"id":"user"},"create_time":time,
        "message_position":"33",
        "msg_type":"text","content":question,"mentions":[{"id":recipient}]});
    let target = feishu_addressed_message(&row, "oc_group", "group", "user", Some(&bot)).unwrap();
    assert_eq!(target.mentioned_self, recipient == "user");
    let mut page = json!({"data":{"messages":[row,{"message_id":"old","sender":{"id":"bot","sender_type":"app"},
        "create_time":now-60000,"msg_type":"text","content":format!("【小明 · AI 代答】{WRONG}")}]}});
    if followup {
        // All three messages share the CLI timestamp. IDs deliberately sort
        // in a different order from the chat positions.
        page["data"]["messages"][1] = json!({"message_id":"bot","message_position":"32",
            "sender":{"id":"bot","sender_type":"app"},"create_time":time,"msg_type":"text",
            "content":"【小明 · AI 代答】活动模型是带有骨骼的角色。"});
        page["data"]["messages"].as_array_mut().unwrap().push(json!({
            "message_id":"z-first","message_position":"31","sender":{"id":"user"},
            "create_time":time,"msg_type":"text","content":"@小明 活动模型是什么","mentions":[{"id":"user"}]
        }));
    }
    {
        let mut inner = f.service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.channel = "feishu".into();
        run.binding.agent_owner = Some(sha256_hex(&[origin.as_bytes(), b"\0", owner.as_bytes()]));
        run.binding.feishu_bot_reply_groups = vec!["oc_group".into()];
        run.binding.feishu_bot_mentions.insert("oc_group".into(), bot);
        run.self_id = "user".into();
        run.subscriptions = subscription_key(&MessageConfig::default(), false);
        run.since = 0;
        assert!(matches!(
            decide_incoming(&mut inner, "binding", &target, false, false),
            IncomingDecision::SaveQueue
        ));
        assert!(matches!(
            decide_incoming(&mut inner, "binding", &target, false, false),
            IncomingDecision::Done
        ));
    }
    let pump = crate::personas::MODEL_FIXTURE.scope(
        |payload| {
            let messages = &payload["messages"];
            let history = messages[1]["content"].as_str().unwrap();
            let rows: Value = serde_json::from_str(history.split_once('\n').unwrap().1).unwrap();
            if messages[2]["content"] == "@小明 3d世界种机关的作用是什么" {
                assert_eq!(rows[0]["id"], "z-first");
                assert_eq!(rows[1]["author"], "AI/机器人");
                assert_eq!(rows[2]["id"], "question");
                assert_eq!(rows[2]["author"], "本人（本轮向分身提问）");
                return json!({"result":"机关用于触发事件。"});
            }
            assert!(history.contains(WRONG));
            let sent =
                chrono::DateTime::parse_from_rfc3339(rows[1]["time"].as_str().unwrap()).unwrap();
            HISTORY.with(|p| {
                assert_eq!(
                    sent.timestamp(),
                    p["data"]["messages"][0]["create_time"].as_i64().unwrap() / 1000
                )
            });
            HISTORY
                .with(|p| assert_eq!(messages[2]["content"], p["data"]["messages"][0]["content"]));
            if matches!(messages[2]["content"].as_str(), Some("@CLI hi" | "@CLI denied")) {
                assert_eq!(rows[1]["author"], "本人（本轮向分身提问）");
                return json!({"result":"你好！"});
            }
            if messages[2]["content"] == "@小明 活动模型是什么" {
                assert!(messages[0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("带有完整骨骼层级的角色"));
                return json!({"result":"公司大脑的 wiki 里目前没有专门条目。"});
            }
            json!({"result":WRONG})
        },
        f.service.pump_now("binding"),
    );
    let cli = super::cli::LARK_FIXTURE.scope(|args| {
        match (args[0].as_str(), args[1].as_str()) {
            ("auth","status") => json!({"appId":"corp","identities":{
                "user":{"openId":"user","userName":"小明","verified":true,"available":true,"status":"ready"},
                "bot":{"verified":true,"available":true,"status":"ready"}
            }}),
            ("im","+chat-messages-list") => HISTORY.with(Clone::clone),
            ("im","chats") => {
                assert!(args.windows(2).any(|a| a == ["--chat-id","oc_group"]));
                json!({"ok":true,"data":{"external":true}})
            }
            ("im","+messages-reply") => {
                assert!(args.windows(2).any(|a| a == ["--as","bot"]));
                assert!(args.windows(2).any(|a| a == ["--message-id","question"]));
                let text = &args[args.iter().position(|a| a=="--text").unwrap()+1];
                assert!(!text.contains("按聊天时间"), "{text}");
                if HISTORY.with(|p| p["data"]["messages"][0]["content"] == "@CLI denied") {
                    return json!({"ok":false,"error":{"code":230027}});
                }
                json!({"identity":"bot","ok":true,"data":{"message_id":"reply"}})
            }
            _ => panic!("unexpected Feishu call: {args:?}"),
        }
    },pump);
    HISTORY.scope(page, cli).await;
    let inner = f.service.lock();
    let receipt = &inner.runs["binding"].receipts[0];
    if question == "@CLI denied" {
        assert_eq!(receipt["state"], "error", "{receipt}");
        assert_eq!(inner.inbox["binding"].paused, ["oc_group"]);
        assert!(!inner.runs["binding"].queues.contains_key("oc_group"));
        let draft = inner.inbox["binding"].messages.last().unwrap();
        assert_eq!(draft["feishuExternalDenied"], true);
        assert_eq!(draft["state"], "failed");
        assert_eq!(draft["automated"], true);
        return draft["text"].as_str().unwrap().to_owned();
    }
    assert_eq!(receipt["state"], "done", "{receipt}");
    let sent: Vec<_> = inner.inbox["binding"]
        .messages
        .iter()
        .filter(|row| row["state"] == "sent")
        .collect();
    assert_eq!(sent.len(), 1);
    sent[0]["text"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn interrupted_start_request_cannot_strand_a_listener_or_override_stop() {
    let f = LifecycleFixture::new();
    f.service.stop("binding");
    let (done, wait) = tokio::sync::watch::channel(false);
    f.service
        .lock()
        .runs
        .get_mut("binding")
        .unwrap()
        .listener_done = Some(wait);
    let service = Arc::clone(&f.service);
    let http = tokio::spawn(async move { service.start("binding").await });
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !f.service.lock().runs["binding"].starting {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    http.abort();
    let _ = http.await;
    f.service.stop("binding");
    done.send_replace(true);
    let _finished = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        f.service.start_gate.lock(),
    )
    .await
    .unwrap();
    let inner = f.service.lock();
    let run = &inner.runs["binding"];
    assert!(!run.starting && !run.binding.enabled);
    assert_eq!(run.status, "stopped");
}

#[test]
fn dingtalk_sync_loss_restores_only_the_correct_organization() {
    let f = LifecycleFixture::new();
    f.service.lock().runs.clear();
    let root = f.home.join("brain");
    for profile in ["a:user", "b:user"] {
        let row = f
            .service
            .http_configure(
                &json!({"root":root,"profile":profile,"config":default_config(),"prompt":profile}),
            )
            .unwrap();
        f.service
            .bind_agent("owner", "agent", row["id"].as_str().unwrap(), false)
            .unwrap();
    }
    std::fs::remove_dir_all(root.join(RULE_DIR)).unwrap();
    let inner = f.service.lock();
    for run in inner.runs.values() {
        let b = &run.binding;
        super::rule_backup::ensure(&f.service.home, &inner, b).unwrap();
        assert_eq!(
            read_rules(&b.root, b.rules_dir.as_deref()).unwrap().1,
            b.profile
        );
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
        if profile == "b:user" {
            config["model"] = json!("keepwork-flash");
        }
        std::fs::create_dir_all(brain.join(group)).unwrap();
        config["knowledge"] = json!([group]);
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

    let preview = |owner, agent, binding, root| {
        f.service
            .dingtalk_preview_rules(owner, agent, binding, root, "")
    };
    assert_eq!(
        preview("owner", "agent", a, root).unwrap().0 .0,
        ["first-group"]
    );
    assert_eq!(
        preview("owner", "agent", b, root).unwrap().0 .0,
        ["second-group"]
    );
    assert_eq!(preview("owner", "agent", a, root).unwrap().2, None);
    assert_eq!(
        preview("owner", "agent", b, root).unwrap().2.as_deref(),
        Some("keepwork-flash")
    );
    assert_eq!(
        preview("owner", "agent", "", root).unwrap(),
        Default::default()
    );
    assert!(preview("other", "agent", a, root).is_err());
    assert!(preview("owner", "other", a, root).is_err());
    assert!(preview("owner", "agent", a, "wrong-root").is_err());
    f.service.lock().runs.get_mut(a).unwrap().binding.channel = "feishu".into();
    assert!(preview("owner", "agent", a, root).is_err());
    f.service.lock().runs.get_mut(a).unwrap().binding.channel = "dingtalk".into();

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
fn circle_send_cancels_pending_work_but_keeps_dingtalk_mention_policy() {
    use super::inbox::{decide_incoming, IncomingDecision};
    let f = LifecycleFixture::new();
    let enqueue = |id: &str| {
        let msg = message(id, "chat", "@self hello", "mention");
        decide_incoming(&mut f.service.lock(), "binding", &msg, false, false)
    };
    let send = || {
        f.service
            .prepare_circle_send("owner", "agent", "binding", "chat")
            .unwrap()
    };
    {
        let mut inner = f.service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.agent_owner = Some("owner".into());
        run.binding.agent_id = Some("agent".into());
        run.since = 0;
        run.subscriptions = subscription_key(&MessageConfig::default(), false);
    }
    assert!(matches!(enqueue("before"), IncomingDecision::SaveQueue));
    assert!(f
        .service
        .prepare_circle_send("other", "agent", "binding", "chat")
        .is_err());
    assert_eq!(f.service.lock().runs["binding"].queues["chat"].len(), 1);
    send();
    {
        let inner = f.service.lock();
        let run = &inner.runs["binding"];
        assert!(!run.queues.contains_key("chat"));
        assert_eq!(run.receipts.last().unwrap()["state"], "cancelled");
    }
    assert!(matches!(enqueue("after"), IncomingDecision::SaveQueue));
    assert!(matches!(enqueue("after"), IncomingDecision::Done));
    f.service
        .inbox_action("owner", "agent", "binding", "chat", "pause")
        .unwrap();
    send();
    assert!(matches!(enqueue("paused"), IncomingDecision::Save));
    assert_eq!(
        f.service.lock().runs["binding"].receipts.last().unwrap()["reason"],
        "taken-over"
    );
    f.service
        .inbox_action("owner", "agent", "binding", "chat", "resume")
        .unwrap();
    assert!(matches!(enqueue("resumed"), IncomingDecision::SaveQueue));
    f.service
        .lock()
        .runs
        .get_mut("binding")
        .unwrap()
        .binding
        .channel = "feishu".into();
    send();
    assert!(f.service.lock().inbox["binding"]
        .paused
        .iter()
        .any(|id| id == "chat"));
}

#[test]
fn feishu_delayed_group_mention_gets_one_more_poll_and_one_queue_entry() {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    let run = inner.runs.get_mut("binding").unwrap();
    run.binding.channel = "feishu".into();
    run.status = "listening".into();
    run.since = 0;
    run.subscriptions = subscription_key(&MessageConfig::default(), false);
    let end = now_ms();
    let start = feishu_search_start(0, end);
    let row = json!({
        "message_id":"om_late", "sender":{"id":"ou_other"}, "msg_type":"text",
        "mentions":[{"id":"ou_self"}], "content":"hello", "create_time":end - 1_230_000
    });
    let chat = json!({"chat_id":"oc_group","chat_mode":"group"});
    let msg = feishu_incoming(&row, &chat, "ou_self").unwrap();
    assert!(feishu_in_window(&msg, start, end));
    assert!(!feishu_in_window(
        &msg,
        feishu_search_start(msg.time + 1, end),
        end
    ));
    assert!(!feishu_in_window(&msg, start, msg.time - 1));
    assert!(!feishu_in_window(
        &msg,
        feishu_search_start(0, end + 600_000),
        end + 600_000
    ));
    use super::inbox::{decide_incoming, IncomingDecision};
    assert!(matches!(
        decide_incoming(&mut inner, "binding", &msg, false, false),
        IncomingDecision::SaveQueue
    ));
    assert!(matches!(
        decide_incoming(&mut inner, "binding", &msg, false, false),
        IncomingDecision::Done
    ));
    assert_eq!(inner.runs["binding"].queues["oc_group"].len(), 1);
    assert_eq!(inner.inbox["binding"].messages.len(), 1);
}

#[test]
fn feishu_delayed_lookup_does_not_admit_older_private_or_unmentioned_messages() {
    let end = now_ms();
    let start = feishu_search_start(0, end);
    for kind in ["direct", "group", "mention"] {
        let mut msg = message("plain", "chat", "@self hello", kind);
        msg.mentioned_self = kind == "direct";
        msg.time = end - 660_000;
        assert!(feishu_in_window(&msg, start, end));
        msg.time -= 1;
        assert!(!feishu_in_window(&msg, start, end));
    }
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
    run.since = now_ms();
    let mut offline = message("offline", "conversation", "while away", "direct");
    offline.time -= 60000;
    assert!(matches!(
        super::inbox::decide_incoming(&mut inner, "binding", &offline, false, false),
        super::inbox::IncomingDecision::Save
    ));
    assert!(inner.runs["binding"].queues.is_empty());
    assert_eq!(inner.inbox["binding"].messages[0]["state"], "synced");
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
    assert_eq!(inner.inbox["binding"].messages[1]["id"], "first");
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

fn message_action_fixture(
    channel: &str,
    state: &str,
    direction: &str,
) -> (LifecycleFixture, Value) {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    let run = inner.runs.get_mut("binding").unwrap();
    run.binding.channel = channel.into();
    run.binding.agent_owner = Some("owner".into());
    run.binding.agent_id = Some("default-persona".into());
    let chat = "oc_example";
    let row = json!({"id":"om_target","time":42,"conversation":chat,"text":"same text",
        "state":state,"direction":direction,"kind":"group","sender":"user"});
    let store = inner.inbox.entry("binding".into()).or_default();
    store.messages.push(row.clone());
    let mut other = row;
    other["id"] = json!("om_other");
    store.messages.push(other);
    drop(inner);
    (
        f,
        json!({"action":"recall","confirmed":true,"channel":channel,"binding":"binding",
        "messageId":"om_target","time":42,"conversation":chat,"direction":direction}),
    )
}

#[tokio::test]
async fn message_delete_is_local_durable_and_history_cannot_revive_it() {
    for channel in ["feishu", "dingtalk"] {
        let (f, mut action) = message_action_fixture(channel, "failed", "out");
        let svc = &f.service;
        let call = |input: Value| async move {
            svc.inbox_message_action("owner", "default-persona", &input)
                .await
        };
        assert!(call(action.clone()).await.is_err());
        action["action"] = json!("delete");
        assert!(svc
            .inbox_message_action("other", "default-persona", &action)
            .await
            .is_err());
        let row = svc.lock().inbox["binding"].messages[0].clone();
        assert_eq!(call(action).await.unwrap()["state"], "deleted");
        let disk: Value =
            serde_json::from_slice(&std::fs::read(svc.home.join("inbox.json")).unwrap()).unwrap();
        let store = super::service::InboxStore::from_json(&disk["binding"]);
        assert_eq!(store.messages.len(), 1);
        assert_eq!(store.messages[0]["id"], "om_other");
        let mut inner = svc.lock();
        inner.inbox.insert("binding".into(), store);
        assert_eq!(
            svc.store_history(&mut inner, "binding", [row], false)
                .unwrap(),
            0
        );
        assert_eq!(inner.inbox["binding"].messages.len(), 1);
    }
}

#[tokio::test]
async fn message_recall_checks_confirmation_identity_target_and_no_replay() {
    let (f, mut input) = message_action_fixture("feishu", "sent", "out");
    let svc = &f.service;
    svc.lock().inbox.get_mut("binding").unwrap().messages[0]["remoteMessageId"] =
        json!("om_native");
    let call = |v: Value| async move {
        svc.inbox_message_action("owner", "default-persona", &v)
            .await
    };
    for (field, bad) in [
        ("confirmed", json!(false)),
        ("direction", json!("in")),
        ("time", json!(11)),
        ("conversation", json!("oc_wrong")),
        ("messageId", json!("om_wrong")),
        ("channel", json!("dingtalk")),
    ] {
        let mut stale = input.clone();
        stale[field] = bad;
        assert!(call(stale).await.is_err());
    }
    input["remoteMessageId"] = json!("om_wrong");
    super::cli::LARK_FIXTURE
        .scope(|_| json!({}), async {
            assert!(call(input.clone()).await.is_err());
        })
        .await;
    assert!(svc.lock().inbox["binding"].message_actions.is_empty());
    super::cli::LARK_FIXTURE.scope(|a| {
        if a[0]=="auth" {return json!({"appId":"corp","identities":{"user":{"openId":"user","verified":true,"available":true,"status":"ready"}}});}
        assert_eq!(&a[..5],["im","messages","delete","--message-id","om_native"]);
        assert!(a.windows(2).any(|v|v==["--as","user"]));
        assert!(a.contains(&"--yes".into()));
        json!({"code":0,"data":{}})
    },async {
        assert_eq!(call(input.clone()).await.unwrap()["state"],"recalled");
        assert!(call(input).await.is_err());
    }).await;
    assert_eq!(svc.lock().inbox["binding"].messages.len(), 1);
    let (g, action) = message_action_fixture("dingtalk", "synced", "out");
    let call = || {
        g.service
            .inbox_message_action("owner", "default-persona", &action)
    };
    super::cli::DWS_FIXTURE
        .scope(
            |a| {
                if a[0] == "event" {
                    return json!({"identity":{"corp_id":"corp","user_id":"user"}});
                }
                assert_eq!(
                    &a[..4],
                    ["chat", "+messages-recall", "--msg-id", "om_target"]
                );
                assert!(a
                    .windows(2)
                    .any(|v| v == ["--conversation-id", "oc_example"]));
                json!({"result":{"status":"PENDING"}})
            },
            async {
                assert_eq!(call().await.unwrap()["state"], "unknown");
            },
        )
        .await;
    super::cli::DWS_FIXTURE
        .scope(
            |a| {
                assert_eq!(a[0], "event");
                json!({"identity":{"corp_id":"corp","user_id":"user"}})
            },
            async {
                assert!(call().await.is_err());
            },
        )
        .await;
    assert_eq!(g.service.lock().inbox["binding"].messages.len(), 2);
}

#[tokio::test]
async fn message_recall_dingtalk_direct_uses_the_receipt_not_the_peer_id() {
    let (f, action) = message_action_fixture("dingtalk", "sent", "out");
    {
        let mut inner = f.service.lock();
        let row = &mut inner.inbox.get_mut("binding").unwrap().messages[0];
        row["kind"] = json!("direct");
        row["remoteMessageId"] = json!("native+ding/1=");
    }
    super::cli::DWS_FIXTURE
        .scope(
            |a| {
                if a[0] == "event" {
                    return json!({"identity":{"corp_id":"corp","user_id":"user"}});
                }
                assert_eq!(
                    &a[..4],
                    ["chat", "+messages-recall", "--msg-id", "native+ding/1="]
                );
                assert!(!a.contains(&"--conversation-id".into()));
                json!({"result":{"success":true}})
            },
            async {
                let receipt = f
                    .service
                    .inbox_message_action("owner", "default-persona", &action)
                    .await
                    .unwrap();
                assert_eq!(receipt["state"], "recalled");
            },
        )
        .await;
    let inner = f.service.lock();
    assert!(inner.inbox["binding"].removed("oc_example", "native+ding/1="));
    assert_eq!(inner.inbox["binding"].messages.len(), 1);
}

#[tokio::test]
async fn message_recall_never_dispatches_incoming_unknown_or_synthetic_ids() {
    for (state, dir) in [
        ("synced", "in"),
        ("unknown", "out"),
        ("pending", "out"),
        ("sent", "out"),
    ] {
        let (f, action) = message_action_fixture("dingtalk", state, dir);
        super::cli::DWS_FIXTURE
            .scope(|_| panic!("unexpected CLI"), async {
                assert!(f
                    .service
                    .inbox_message_action("owner", "default-persona", &action)
                    .await
                    .is_err());
            })
            .await;
    }
}

#[tokio::test]
async fn feishu_manual_delivery_requires_proof_and_never_resends_unknown() {
    let f = LifecycleFixture::new();
    let svc = &f.service;
    {
        let mut inner = svc.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.channel = "feishu".into();
        run.binding.agent_owner = Some("owner".into());
        run.binding.agent_id = Some("default-persona".into());
        inner.inbox.entry("binding".into()).or_default().messages.push(json!({"conversation":"oc_g","kind":"group","time":now_ms(),"id":"om_in","sender":"peer","direction":"in"}));
    }
    let send = |key| {
        svc.manual_reply(
            "owner",
            "default-persona",
            "binding",
            "oc_g",
            InboxTextReply {
                request_id: key,
                text: key,
                ai_tag: true,
            },
        )
    };
    let fake = |args: &[String]| {
        if args[0] == "auth" {
            return json!({"appId":"corp","identities":{"user":{"openId":"user","verified":true,"available":true,"status":"ready"}}});
        }
        if args[1] == "chats" {
            assert!(args.windows(2).any(|pair| pair == ["--chat-id", "oc_g"]));
            return json!({"ok":true,"data":{"external":true,"chat_id":"oc_g"}});
        }
        assert_eq!(args[1], "+messages-reply");
        match args[args.iter().position(|a| a == "--text").unwrap() + 1].as_str() {
            "denied" => json!({"ok":false,"error":{"code":230027,"message":"secret"}}),
            "ok" => json!({"ok":true,"identity":"user","data":{"message_id":"om_new"}}),
            "unknown" => json!({"ok":true,"identity":"user"}),
            _ => panic!("unexpected write"),
        }
    };
    super::cli::LARK_FIXTURE
        .scope(fake, async {
            let denied = send("denied").await.unwrap();
            assert_eq!(denied["state"], "failed");
            assert_eq!(denied["error"], "Feishu permission denied (230027)");
            assert_eq!(denied["feishuExternalDenied"], true);
            assert_eq!(svc.lock().inbox["binding"].paused, ["oc_g"]);
            assert_eq!(send("unknown").await.unwrap()["state"], "unknown");
            let done = send("ok").await.unwrap();
            assert_eq!(done["state"], "sent");
            assert_eq!(done["remoteMessageId"], "om_new");
        })
        .await;
    super::cli::LARK_FIXTURE
        .scope(|_| panic!("must not retry"), async {
            assert_eq!(send("unknown").await.unwrap()["state"], "unknown");
            assert_eq!(send("denied").await.unwrap()["state"], "failed");
        })
        .await;
    super::cli::LARK_FIXTURE
        .scope(
            |args| {
                assert_eq!(args[0], "auth");
                json!({})
            },
            async {
                assert_eq!(send("unauthorized").await.unwrap()["state"], "failed");
            },
        )
        .await;
}

#[tokio::test]
async fn feishu_denial_requires_verified_external_metadata_for_the_same_group() {
    let fake = |args: &[String]| match args[1].as_str() {
        "status" => json!({"appId":"corp","identities":{"user":{
            "openId":"user","verified":true,"available":true,"status":"ready"}}}),
        "+messages-reply" => json!({"ok":false,"error":{"code":230027}}),
        "chats" => match args[4].as_str() {
            "oc_internal" => json!({"data":{"external":false}}),
            "oc_other" => json!({"data":{"chat_id":"oc_wrong","external":true}}),
            "oc_missing" => json!({"data":{}}),
            _ => panic!("unnecessary group lookup"),
        },
        _ => panic!("unexpected CLI call"),
    };
    super::cli::LARK_FIXTURE.scope(fake, async {
        for group in ["oc_internal", "oc_other", "oc_missing", "oc_direct"] {
            let kind = if group == "oc_direct" { "direct" } else { "group" };
            let target = message("om_target", group, "incoming", kind);
            let denial = super::feishu::feishu_send("", "corp:user", &target, "key", "reply",
                super::feishu::FeishuSender::User).await.unwrap_err();
            assert!(denial.external_draft.is_none());
            assert_eq!(denial.error.message, super::feishu::FEISHU_DENIED);
        }
    }).await;
}

#[tokio::test]
async fn feishu_older_uses_private_cursor_and_preserves_equal_minute_rows() {
    let f = LifecycleFixture::new();
    let svc = &f.service;
    {
        let mut inner = svc.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.channel = "feishu".into();
        run.binding.agent_owner = Some("owner".into());
        run.binding.agent_id = Some("default-persona".into());
        inner.inbox.entry("binding".into()).or_default().messages.push(json!({"conversation":"oc_g","kind":"mention","time":1000,"id":"old","direction":"in"}));
    }
    assert_eq!(
        svc.agent_bindings("owner", "default-persona")[0]["inboxOlderVersion"],
        1
    );
    let fake = |args: &[String]| {
        if args[0] == "auth" {
            return json!({"appId":"corp","identities":{"user":{"openId":"user","verified":true,"available":true,"status":"ready"}}});
        }
        assert_eq!(args[1], "+chat-messages-list");
        let second = args.iter().any(|s| s == "--page-token");
        if second {
            assert!(args.iter().any(|s| s == "token-2"))
        }
        let msg = |p: usize| json!({"chat_id":"oc_g","message_id":format!("om_{p}"),"sender":{"id":"peer"},"msg_type":"text","content":"row","create_time":1700000000000i64,"message_position":p});
        if second {
            json!({"data":{"messages":[msg(2),msg(1)],"has_more":false}})
        } else {
            json!({"data":{"messages":[msg(3),msg(2)],"has_more":true,"page_token":"token-2"}})
        }
    };
    let older = || svc.inbox_older("owner", "default-persona", "binding", "oc_g", "om_2");
    let page = super::cli::LARK_FIXTURE
        .scope(fake, async {
            svc.inbox_conversation_refresh("owner", "default-persona", "binding", "oc_g")
                .await
                .unwrap();
            let latest = svc
                .inbox_view("owner", "default-persona", "binding", "oc_g", i64::MAX)
                .await
                .unwrap();
            assert_eq!(latest["messages"][0]["id"], "om_2");
            assert!(!latest.to_string().contains("token-2"));
            older().await.unwrap()
        })
        .await;
    assert_eq!(page["messages"][1]["id"], "om_1");
    assert_eq!(page["messages"].as_array().unwrap().len(), 2);
    let cached = super::cli::LARK_FIXTURE
        .scope(|_| panic!("unexpected CLI request"), older())
        .await
        .unwrap();
    assert_eq!(cached, page);
    assert!(svc
        .inbox_older("owner", "default-persona", "binding", "oc_g", "missing")
        .await
        .is_err());
    assert!(svc.lock().runs["binding"].queues.is_empty());
}

#[tokio::test]
#[ignore = "requires an authorized read-only CLI profile and a selected group"]
async fn live_older_group_page() {
    let f = LifecycleFixture::new();
    let svc = &f.service;
    let chat = std::env::var("TEST_HISTORY_CHAT").unwrap();
    let profile = std::env::var("TEST_HISTORY_PROFILE").unwrap();
    let channel = std::env::var("TEST_HISTORY_CHANNEL").unwrap();
    {
        let mut inner = svc.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.channel = channel;
        run.binding.profile = profile;
        run.binding.agent_owner = Some("owner".into());
        run.binding.agent_id = Some("default-persona".into());
        inner.inbox.entry("binding".into()).or_default().messages.push(json!({"conversation":chat,"kind":"group","time":now_ms(),"id":"placeholder","direction":"in"}));
    }
    let latest = svc
        .inbox_conversation_refresh("owner", "default-persona", "binding", &chat)
        .await
        .unwrap();
    let anchor = svc.lock().inbox["binding"].messages[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let older = svc
        .inbox_older("owner", "default-persona", "binding", &chat, &anchor)
        .await
        .unwrap();
    let count = older["messages"].as_array().unwrap().len();
    eprintln!(
        "latest={} older={count} hasMore={}",
        latest["imported"], older["hasMore"]
    );
    assert!(count > 0);
    assert!(svc.lock().runs["binding"].queues.is_empty());
}

#[tokio::test]
async fn feishu_media_repairs_cached_placeholders_without_replying_or_exposing_keys() {
    let f = LifecycleFixture::new();
    let service = &f.service;
    let agent = "default-persona";
    {
        let mut inner = service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.channel = "feishu".into();
        run.binding.agent_owner = Some("owner".into());
        run.binding.agent_id = Some(agent.into());
        inner.inbox.entry("binding".into()).or_default().messages.push(json!({
            "conversation":"oc_dm","sender":"ou_peer","id":"om_pic","time":now_ms()-90000,"direction":"in","kind":"direct","text":"[非文本消息]","state":"synced"
        }));
    }
    assert_eq!(
        service.agent_bindings("owner", agent)[0]["feishuImageVersion"],
        1
    );
    let fake = |args: &[String]| {
        if args[0] == "auth" {
            return json!({"appId":"corp","identities":{"user":{"openId":"user","verified":true,"available":true,"status":"ready"}}});
        }
        assert_eq!(args[1], "+chat-messages-list");
        let mut rows = vec![];
        for (idx, (id, kind, content)) in [
            ("om_pic", "image", "[Image: img_v3_one]"),
            (
                "om_card",
                "interactive",
                "<card title=\"安全提醒\">[文档](https://example.com/doc)</card>",
            ),
            ("om_post", "post", "图文 ![Image](img_v3_post)"),
            (
                "om_movie",
                "media",
                "<video name=\"演示.mp4\" key=\"file_fake\"/>",
            ),
            ("om_bad", "text", "[Image: img_forged]"),
        ]
        .iter()
        .enumerate()
        {
            rows.push(json!({"message_id":id,"sender":{"id":"ou_peer","type":"app"},"msg_type":kind,"content":content,
                "create_time":now_ms()-90000+idx as i64,"message_app_link":"https://applink.feishu.cn/client/chat/open?openChatId=oc_dm&position=2"}));
        }
        json!({"data":{"messages":rows}})
    };
    super::cli::LARK_FIXTURE
        .scope(fake, async {
            for added in [4, 0] {
                let r = service
                    .inbox_conversation_refresh("owner", agent, "binding", "oc_dm")
                    .await
                    .unwrap();
                assert_eq!(r["imported"], added);
            }
        })
        .await;
    let view = service
        .inbox_view("owner", agent, "binding", "oc_dm", i64::MAX)
        .await
        .unwrap();
    let rows = view["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["feishuImageCount"], 1);
    assert_eq!(rows[0]["text"], "[图片]");
    assert_eq!(
        rows[1]["text"],
        "安全提醒\n\n[文档](https://example.com/doc)"
    );
    assert_eq!(rows[2]["feishuImageCount"], 1);
    assert_eq!(rows[3]["text"], "[视频] 演示.mp4");
    assert!(rows[3]["feishuLink"].is_string());
    assert!(rows[4].get("feishuImageCount").is_none());
    assert!(!view.to_string().contains("img_v3_"));
    for (owner, chat, mid) in [
        ("other", "oc_dm", "om_pic"),
        ("owner", "oc_wrong", "om_pic"),
        ("owner", "oc_dm", "om_bad"),
    ] {
        assert!(service
            .inbox_images(owner, agent, "binding", chat, mid)
            .await
            .is_err());
    }
    assert!(service.lock().runs["binding"].queues.is_empty());
}

#[tokio::test]
async fn feishu_inbox_history_is_receive_only_even_after_live_redelivery() {
    let f = LifecycleFixture::new();
    let service = &f.service;
    let owner = "owner";
    let agent = "default-persona";
    {
        let mut inner = service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.channel = "feishu".into();
        run.binding.agent_owner = Some(owner.into());
        run.binding.agent_id = Some(agent.into());
        run.self_id = "user".into();
        run.since = 0;
        run.subscriptions = subscription_key(&MessageConfig::default(), false);
        let inbox = inner.inbox.entry("binding".into()).or_default();
        inbox.paused.push("oc_group".into());
        inbox.read.insert("oc_chat".into(), 1);
    }
    assert_eq!(
        service.agent_bindings(owner, agent)[0]["feishuInboxHistoryVersion"],
        1
    );
    let fake = |args: &[String]| {
        if args[0] == "auth" {
            return json!({"appId":"corp","identities":{"user":{"openId":"user","verified":true,"available":true,"status":"ready"}}});
        }
        assert!(args.windows(2).any(|p| p == ["--as", "user"]));
        let row = json!({"chat_id":"oc_chat","chat_type":"p2p","message_id":"om_old","msg_type":"text","sender":{"id":"ou_peer","name":"小林"},"content":"你好","create_time":now_ms()-60000});
        if args[1] == "+chat-messages-list" {
            assert_eq!(args[3], "oc_chat");
            return json!({"data":{"messages":[row,{"message_id":"om_out","sender":{"id":"user"},"msg_type":"text","content":"已收到","create_time":now_ms()-5000}]}});
        }
        assert_eq!(args[1], "+messages-search");
        if let Some(token) = args
            .windows(2)
            .find(|p| p[0] == "--page-token")
            .map(|p| p[1].as_str())
        {
            if token == "one" {
                return json!({"messages":[],"has_more":true,"page_token":"two"});
            }
            if token == "two" {
                return json!({"messages":[],"has_more":true,"page_token":"three"});
            }
            assert_eq!(token, "three");
            let mut group = row.clone();
            group["chat_type"] = json!("group");
            group["chat_id"] = json!("oc_group");
            group["chat_name"] = json!("项目群");
            group["create_time"] = json!(now_ms() - 90_000);
            let mut mention = group.clone();
            mention["message_id"] = json!("om_at");
            mention["create_time"] = json!(now_ms() - 30_000);
            mention["mentions"] = json!([{"id":"user"}]);
            return json!({"messages":[group,mention]});
        }
        json!({"messages":[row],"has_more":true,"page_token":"one"})
    };
    super::cli::LARK_FIXTURE
        .scope(fake, async {
            assert!(service
                .inbox_refresh("other", agent, "binding")
                .await
                .is_err());
            let first = service
                .inbox_refresh(owner, agent, "binding")
                .await
                .unwrap();
            assert_eq!(first["status"], "syncing");
            assert_eq!(first["imported"], 1);
            let second = service
                .inbox_refresh(owner, agent, "binding")
                .await
                .unwrap();
            assert_eq!(second["status"], "current");
            assert_eq!(second["imported"], 2);
            assert_eq!(
                service
                    .inbox_refresh(owner, agent, "binding")
                    .await
                    .unwrap()["imported"],
                0
            );
            assert!(service
                .inbox_conversation_refresh(owner, agent, "binding", "oc_missing")
                .await
                .is_err());
            assert_eq!(
                service
                    .inbox_conversation_refresh(owner, agent, "binding", "oc_chat")
                    .await
                    .unwrap()["imported"],
                1
            );
        })
        .await;
    let list = service
        .inbox_view(owner, agent, "binding", "", i64::MAX)
        .await
        .unwrap();
    assert!(list["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "小林" && c["unread"] == 1 && c["last"]["direction"] == "out"));
    assert!(list["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "项目群" && c["paused"] == true && c["last"]["kind"] == "mention"));
    let mut inner = service.lock();
    let inbox = &inner.inbox["binding"];
    assert_eq!(inbox.read["oc_chat"], 1);
    assert_eq!(inbox.messages.len(), 4);
    assert!(inbox.messages.iter().all(|row| row["state"] == "synced"));
    assert!(!service.home.join("binding.cursor.json").exists());
    for (id, chat, kind) in [
        ("om_old", "oc_chat", "direct"),
        ("om_at", "oc_group", "mention"),
    ] {
        let mut msg = message(id, chat, "你好", kind);
        msg.mentioned_self = true;
        assert!(matches!(
            super::inbox::decide_incoming(&mut inner, "binding", &msg, false, false),
            super::inbox::IncomingDecision::Done
        ));
    }
    assert!(inner.runs["binding"].queues.is_empty());
    assert!(inner.runs["binding"].receipts.is_empty());
    assert!(matches!(
        super::inbox::decide_incoming(
            &mut inner,
            "binding",
            &message("new", "oc_chat", "新问题", "direct"),
            false,
            false
        ),
        super::inbox::IncomingDecision::SaveQueue
    ));
}

#[test]
fn late_delivery_preserves_busy_inbox_history_and_latest_preview() {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    let run = inner.runs.get_mut("binding").unwrap();
    run.since = 0;
    run.subscriptions = subscription_key(&MessageConfig::default(), false);
    let now = now_ms();
    let inbox = inner.inbox.entry("binding".into()).or_default();
    inbox.messages = (0..1200).map(|n| json!({"id":n.to_string(),"time":now-1199+n,"conversation":"dm","direction":"in","state":"synced"})).collect();
    let mut late = message("late", "dm", "hello", "direct");
    late.time = now - 200;
    super::inbox::decide_incoming(&mut inner, "binding", &late, false, false);
    let rows = &inner.inbox["binding"].messages;
    assert_eq!(rows.len(), 1201);
    assert_eq!(rows[1000]["id"], "late");
    assert_eq!(rows.last().unwrap()["id"], "1199");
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

fn two_enterprises() -> LifecycleFixture {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    let a = inner.runs.get_mut("binding").unwrap();
    a.binding.root = valid_root(&a.binding.root).unwrap();
    a.binding.agent_id = Some("default-persona".into());
    a.binding.agent_owner = Some("owner".into());
    let mut b = a.binding.clone();
    b.id = "second".into();
    b.profile = "other:user".into();
    let root = Path::new(&b.root);
    std::fs::write(
        root.join(RULE_DIR).join("config.json"),
        json!({"version":1,"keywords":["hello"],"groups":["group"],"knowledge":[]}).to_string(),
    )
    .unwrap();
    let config = read_rules(&b.root, None).unwrap().0;
    inner
        .runs
        .insert(b.id.clone(), MessagingService::new_runtime(b));
    for run in inner.runs.values_mut() {
        run.status = "listening".into();
        run.identity = run.binding.profile.clone();
        run.self_id = format!("self-{}", run.binding.id);
        run.since = 0;
        run.subscriptions = subscription_key(&config, false);
    }
    drop(inner);
    f
}

#[test]
fn private_chat_permission_is_local_to_the_receipt_not_the_listener() {
    let f = two_enterprises();
    let incoming = message("shared", "private", "hello", "direct");
    let mut inner = f.service.lock();
    for id in ["binding", "second"] {
        assert!(matches!(
            inbox::decide_incoming(&mut inner, id, &incoming, false, false),
            inbox::IncomingDecision::SaveQueue
        ));
    }
    let receipt = |id: &str| {
        inner.runs[id].receipts[0]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (first, second) = (receipt("binding"), receipt("second"));
    drop(inner);
    f.service.set_receipt("binding", &first, "done", None);
    let error = cli::classify_cli_error("", "CrossOrgPermissionDenied private-value", false);
    assert!(!error.uncertain);
    assert!(error.message.contains("CrossOrgPermissionDenied"));
    assert!(!error.message.contains("private-value"));
    assert!(!needs_login_text(&error.message));
    f.service.fail_job("second", &second, &error.message);
    let views = f.service.list_views();
    assert_eq!(views[0]["recent"][0]["state"], "done");
    assert_eq!(views[1]["recent"][0]["state"], "error");
    assert_eq!(views[1]["recent"][0]["reason"], error.message);
    for view in views {
        assert_eq!(view["listening"], true);
        assert_eq!(view["error"], "");
    }
    let login = cli::classify_cli_error("", "expired token", false);
    f.service.fail_job("second", &second, &login.message);
    let generic = cli::classify_cli_error("", "permission denied", false);
    f.service.fail_job("second", &second, &generic.message);
    assert_eq!(
        f.service.lock().runs["second"].error,
        "DingTalk login required"
    );
}

fn admit_group(inner: &mut service::Inner, id: &str, message: &Incoming) -> Option<String> {
    let decision = inbox::decide_incoming(inner, id, message, message.recovered, false);
    enterprise::admit(inner, id, message, decision).1
}

#[tokio::test]
async fn enterprise_candidates_prefer_one_mention_or_quote_before_generation() {
    for kind in ["mention", "quote", "overlapping-at"] {
        let f = two_enterprises();
        let mut m = message("one", "group", "hello", "group");
        let key = admit_group(&mut f.service.lock(), "binding", &m).unwrap();
        assert!(f.service.claim_next_job("binding").await.is_none());
        if kind == "overlapping-at" {
            assert!(admit_group(&mut f.service.lock(), "second", &m).is_none());
        }
        if kind == "quote" {
            m.quoted = Some(QuotedMessage {
                sender: "self-second".into(),
                id: "previous".into(),
                text: "old".into(),
            });
        } else {
            m.kind = "mention".into();
        }
        assert!(admit_group(&mut f.service.lock(), "second", &m).is_none());
        assert!(f.service.claim_next_job("second").await.is_none());
        assert_eq!(enterprise::settle(&mut f.service.lock(), &key).len(), 2);
        assert!(f.service.claim_next_job("binding").await.is_none());
        elapse_wait(&f.service, "second");
        assert!(f.service.claim_next_job("second").await.is_some());
        assert_eq!(
            f.service.lock().runs["binding"].receipts[0]["reason"],
            "duplicate-enterprise"
        );
    }
}

#[tokio::test]
async fn enterprise_ambiguous_deliveries_stay_in_both_inboxes_without_automatic_reply() {
    for kind in ["mention", "group"] {
        let f = two_enterprises();
        let incoming = message("one", "group", "hello", kind);
        let key = admit_group(&mut f.service.lock(), "binding", &incoming).unwrap();
        assert!(admit_group(&mut f.service.lock(), "second", &incoming).is_none());
        enterprise::settle(&mut f.service.lock(), &key);
        for id in ["binding", "second"] {
            assert!(f.service.claim_next_job(id).await.is_none());
            let inner = f.service.lock();
            assert_eq!(inner.inbox[id].messages[0]["needsAttention"], true);
            assert_eq!(inner.runs[id].receipts[0]["reason"], "ambiguous-enterprise");
            assert!(inner.inbox[id].auto_reply_times.is_empty());
        }
    }
}

#[test]
fn enterprise_late_delivery_after_restart_is_not_replayed_or_confused_with_another_group() {
    let f = two_enterprises();
    let mut incoming = message("one", "group", "hello", "mention");
    let key = admit_group(&mut f.service.lock(), "binding", &incoming).unwrap();
    enterprise::settle(&mut f.service.lock(), &key);
    f.service.save_all("binding");
    let service = MessagingService::open(
        f.home.join("messaging"),
        Arc::clone(&f.service.personas),
        Arc::clone(&f.service.presence),
    );
    let mut inner = service.lock();
    assert!(inner.runs.values().all(|r| r.binding.enabled));
    let b = inner.runs.get_mut("second").unwrap();
    b.status = "listening".into();
    b.identity = b.binding.profile.clone();
    b.subscriptions = subscription_key(&read_rules(&b.binding.root, None).unwrap().0, false);
    // A fresh delivery on the second enterprise still uses shared deduplication.
    b.since = 0;
    assert!(admit_group(&mut inner, "second", &incoming).is_none());
    assert!(inner.runs["second"].queues["group"].is_empty());
    assert_eq!(
        inner.runs["second"].receipts[0]["reason"],
        "duplicate-enterprise"
    );
    incoming.conversation = "different".into();
    assert!(admit_group(&mut inner, "second", &incoming).is_some());
    assert_eq!(inner.runs["second"].queues["different"].len(), 1);
}

#[tokio::test]
async fn enterprise_rejects_misrouted_private_group_and_mention_events() {
    let f = two_enterprises();
    for kind in [
        "user_im_message_receive_o2o_all",
        "user_im_message_receive_group_all",
        "user_im_message_receive_at",
    ] {
        for field in ["corp_id", "corpId"] {
            let event = json!({"type":kind,field:"other","message_id":"one","content":"hello",
                "conversation_id":"group","sender_open_dingtalk_id":"someone","create_time":now_ms()});
            assert!(incoming_from_event(&event).is_some());
            f.service.receive_event("binding", 0, event).await;
        }
    }
    assert!(f.service.lock().inbox.is_empty());
}

#[tokio::test]
async fn feishu_event_wakes_verified_group_read_before_timer_and_search_deduplicates() {
    use tokio::time::{timeout, Duration, Instant};
    let _guard = ENV_LOCK.lock().await;
    struct Restore(Option<std::ffi::OsString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("KEEPWORK_LARK_PATH", value),
                None => std::env::remove_var("KEEPWORK_LARK_PATH"),
            }
        }
    }
    let _restore = Restore(std::env::var_os("KEEPWORK_LARK_PATH"));
    let f = LifecycleFixture::new();
    let started = now_ms() - 2_000;
    let auth = json!({"appId":"cli_test","identities":{"user":{"openId":"ou_self","available":true,"verified":true,"status":"ready"}}});
    let event = json!({"type":"im.message.receive_v1","chat_type":"group","message_type":"text","message_id":"om_one",
                    "sender_type":"user","chat_id":"oc_group","mentions":[{"id":"ou_self"}],"content":"untrusted-event"});
    // The real workstation clock was about 14s behind the server. Both
    // history and search must accept the new messages on their first read.
    let mut row = json!({"message_id":"om_one","chat_id":"oc_group","chat_type":"group","msg_type":"text","create_time":started+16000,
                        "sender":{"id":"ou_other","sender_type":"user"},"content":"personal-history","mentions":[{"id":"ou_self"}]});
    let group = json!({"data":{"messages":[row.clone()]}});
    let mut missed = row.clone();
    missed["message_id"] = json!("om_no_push");
    let fallback = json!({"data":{"messages":[missed,row.clone()]}});
    let first = row.clone();
    row["message_id"] = json!("om_personal");
    row["chat_id"] = json!("oc_dm");
    row["chat_type"] = json!("p2p");
    row["mentions"] = json!([]);
    let search = json!({"data":{"messages":[first,row]}});
    #[cfg(windows)]
    let cli = {
        let path = f.home.join("feishu-live.cmd");
        let script = format!(
            r#"@echo off
if "%1"=="event" (
  >&2 echo [event] ready event_key=im.message.receive_v1
  echo {event}
  echo {event}
  more >nul
  exit /b 0
)
if "%1"=="auth" echo {auth}
if "%2"=="+chat-messages-list" (
  if exist .first (
    echo {fallback}
  ) else (
    echo {group}
    type nul > .first
  )
)
if "%2"=="+messages-search" echo {search}
exit /b 0
"#
        );
        std::fs::write(&path, script.replace('\n', "\r\n")).unwrap();
        path
    };
    #[cfg(unix)]
    let cli = {
        use std::os::unix::fs::PermissionsExt;
        let path = f.home.join("feishu-live");
        std::fs::write(
            &path,
            format!(
                r#"#!/bin/sh
case "$1 $2" in
 'event consume') echo '[event] ready event_key=im.message.receive_v1' >&2
 echo '{event}'; echo '{event}'; cat >/dev/null ;;
 'auth status') echo '{auth}' ;;
 'im +chat-messages-list') if test -f .first; then echo '{fallback}'; else echo '{group}'; touch .first; fi ;;
 'im +messages-search') echo '{search}' ;;
 *) exit 1 ;;
esac
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    };
    std::env::set_var("KEEPWORK_LARK_PATH", &cli);
    let (stop, rx) = tokio::sync::watch::channel(false);
    let (done, mut finished) = tokio::sync::watch::channel(false);
    let generation = {
        let mut inner = f.service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.channel = "feishu".into();
        run.binding.profile = "cli_test:ou_self".into();
        run.binding.feishu_bot_reply_groups = vec!["oc_group".into()];
        run.self_id = "ou_self".into();
        run.since = 0; // start_run uses the persistent Feishu checkpoint instead.
        run.subscriptions = subscription_key(&MessageConfig::default(), false);
        run.stop = Some(stop.clone());
        // Pin the two queues. Nothing may invoke a model or deliver a reply.
        for key in ["oc_group", "oc_dm"] {
            run.active.insert(key.into(), "hold".into());
        }
        run.generation
    };
    // The live event must restore this exact pair before dispatching.
    let b = f.service.lock().runs["binding"].binding.clone();
    let dir = Path::new(&b.root).join(RULE_DIR);
    std::fs::write(dir.join("SKILL.md"), "event-specific prompt").unwrap();
    super::rule_backup::remember(&f.service.home, &b);
    std::fs::remove_dir_all(&dir).unwrap();
    let before = Instant::now();
    let listener = tokio::spawn(feishu_poll_task(
        f.service.clone(),
        "binding".into(),
        generation,
        super::service::FeishuCheckpoint {
            since: started,
            window: None,
        },
        f.home.join("cursor.json"),
        rx,
        done,
    ));
    let wait_for = |count: u64| {
        let service = f.service.clone();
        async move {
            loop {
                let view = service.view("binding").unwrap();
                if view["queued"] == count {
                    return view;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
    };
    let event_view = timeout(Duration::from_secs(4), wait_for(1))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "event must beat the periodic tick: {:?}",
                f.service.view("binding")
            )
        });
    let event_ms = before.elapsed().as_millis();
    assert_eq!(
        std::fs::read_to_string(dir.join("SKILL.md")).unwrap(),
        "event-specific prompt"
    );
    assert_eq!(event_view["feishuEventReady"], true);
    assert!(event_view["lastFeishuEventAt"].is_number());
    assert!(event_view["lastPollAt"].is_null());
    // Exercise the actual search without sleeping through a ten-minute interval.
    // The separate group read recovers the fixture's missed push.
    assert!(
        super::feishu_live::group_page(&f.service, "binding", generation, "oc_group", started)
            .await
    );
    feishu_sweep(
        &f.service,
        "binding",
        generation,
        &b.root,
        &b.profile,
        &mut super::service::FeishuCheckpoint {
            since: started,
            window: None,
        },
        &f.home.join("cursor.json"),
    )
    .await
    .unwrap();
    let view = timeout(Duration::from_secs(9), wait_for(3))
        .await
        .expect("personal search");
    eprintln!(
        "Feishu fixture: event {event_ms}ms, periodic personal read {}ms",
        before.elapsed().as_millis()
    );
    assert_eq!(view["pollIntervalMs"], 600_000);
    assert_eq!(view["recent"].as_array().unwrap().len(), 3);
    {
        let inner = f.service.lock();
        let persona = f
            .service
            .binding_status_view(&inner, &inner.runs["binding"]);
        assert_eq!(persona["pollIntervalMs"], 600_000);
        assert_eq!(persona["feishuEventReady"], true);
        assert!(persona["lastPollAt"].is_number());
    }
    stop.send_replace(true);
    timeout(Duration::from_secs(5), finished.changed())
        .await
        .unwrap()
        .unwrap();
    listener.await.unwrap();
    let inner = f.service.lock();
    let run = &inner.runs["binding"];
    assert_eq!(run.queues["oc_group"].len(), 2);
    assert_eq!(run.queues["oc_dm"].len(), 1);
    assert_eq!(inner.inbox["binding"].messages.len(), 3);
    assert_eq!(
        inner.inbox["binding"].messages[0]["text"],
        "personal-history"
    );
    assert_eq!(run.status, "stopped");
}

#[test]
fn feishu_quota_errors_are_distinct_from_login_and_permissions() {
    assert_eq!(
        cli::classify_cli_error(r#"{"code":99991403}"#, "", true).message,
        cli::FEISHU_MONTH_LIMIT
    );
    assert_eq!(
        cli::classify_cli_error(
            "",
            r#"{"ok":false,"error":{"code":"99991400","message":"scope"}}"#,
            true
        )
        .message,
        cli::FEISHU_RATE_LIMIT
    );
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
            "stopped",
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
        assert_eq!(view["autoReply"], expected != "stopped");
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
async fn dingtalk_blocked_resume_stops_until_one_explicit_start_clears_stale_im_subscriptions() {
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

    // Simulate a sync removing the skill between shutdown and passive resume.
    let b = f.service.lock().runs["binding"].binding.clone();
    super::rule_backup::remember(&f.service.home, &b);
    std::fs::remove_dir_all(root.join(RULE_DIR)).unwrap();
    // Passive resume must not delete remote subscriptions.
    f.service.resume().await;
    assert!(
        !stopped_log.exists(),
        "passive resume must not call event stop"
    );
    let paused = f.service.view("binding").unwrap();
    assert_eq!(paused["status"], "stopped", "{paused}");
    assert_eq!(paused["autoReply"], false);
    assert_eq!(paused["listening"], false);
    assert_eq!(paused["transitioning"], false);
    assert!(paused["nextRetryAt"].is_null());
    assert!(!f.service.lock().runs["binding"].retrying);
    assert!(f.service.lock().identities.is_empty());
    let saved: Value =
        serde_json::from_slice(&std::fs::read(f.service.home.join("bindings.json")).unwrap())
            .unwrap();
    assert_eq!(saved[0]["enabled"], false);
    let generation = f.service.lock().runs["binding"].generation;
    f.service.resume().await;
    assert_eq!(f.service.lock().runs["binding"].generation, generation);

    // Explicit connect clears stale IM subscriptions and enters listening.
    f.service.start("binding").await.unwrap();
    assert!(cleared_flag.exists());
    let stopped = std::fs::read_to_string(&stopped_log).unwrap();
    let stopped_ids: Vec<&str> = stopped.lines().map(str::trim).collect();
    assert_eq!(stopped_ids, vec!["subId-at", "subId-o2o"]);
    let listening = f.service.view("binding").unwrap();
    assert_eq!(listening["status"], "listening");
    assert_eq!(listening["autoReply"], true);
    assert_eq!(listening["error"], "");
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
async fn dingtalk_default_model_falls_back_only_on_known_failures_before_delivery() {
    use crate::personas::{AnswerFormat, MODEL_AT_CAPACITY, MODEL_NOT_FOUND, MODEL_TOOL_MARKUP};
    for (channel, model, failure, cancelled, should_fallback) in [
        ("dingtalk", None, MODEL_AT_CAPACITY, false, true),
        ("dingtalk", None, MODEL_NOT_FOUND, false, true),
        (
            "dingtalk",
            Some("keepwork-pro"),
            MODEL_NOT_FOUND,
            false,
            false,
        ),
        ("dingtalk", None, MODEL_NOT_FOUND, true, false),
        ("feishu", None, MODEL_NOT_FOUND, false, false),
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
                    Ok("你好！".to_string())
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

// Explicit, opt-in live check. Only subscribe to the named test group, never
// the normal account-wide streams. Only a newly quoted, exact test phrase
// can authorize a single social reply. No model, history replay or retries.
#[tokio::test]
#[ignore = "requires explicit permission to send a test reply in one DingTalk group"]
async fn dingtalk_live_quote_in_authorized_group() {
    use super::dingtalk_quote::verify_group_target;
    use tokio::io::{AsyncBufReadExt, BufReader};
    let profile = std::env::var("KEEPWORK_TEST_DING_PROFILE").unwrap();
    let group = std::env::var("KEEPWORK_TEST_DING_GROUP").unwrap();
    let phrase = std::env::var("KEEPWORK_TEST_DING_PHRASE").unwrap();
    assert!(!group.is_empty() && !profile.is_empty() && !phrase.is_empty());
    let answer = quoted_acknowledgement(bare_question(&phrase)).unwrap();
    let send = std::env::var("KEEPWORK_TEST_DING_SEND").as_deref() == Ok("one");
    let cfg = MessageConfig {
        groups: vec![group.clone()],
        ..Default::default()
    };
    let status = dingtalk_status("", &profile).await.unwrap();
    assert!(dingtalk_identity_matches(&status, &profile));
    assert!(!dingtalk_has_blocking_subscriptions(&status));
    let me = super::refresh::history_self("", &profile, &status)
        .await
        .unwrap();
    let mut args = listener_args(&cfg, false).pop().unwrap();
    assert!(args.iter().any(|arg| arg == "--group"));
    args.extend(["--duration".into(), "3m".into()]);
    let (_tx, mut rx) = tokio::sync::watch::channel(false);
    let since = now_ms();
    let mut children = start_listener_children(
        &super::cli::resolve_dws().unwrap(),
        &[args],
        &profile,
        "",
        &mut rx,
    )
    .await
    .unwrap();
    let mut lines = BufReader::new(children[0].stdout.take().unwrap()).lines();
    eprintln!("DING_GROUP_READY");
    let event = tokio::time::timeout(std::time::Duration::from_secs(168), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            let Ok(event) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if event["conversation_id"] != group || event["sender_open_dingtalk_id"] == me {
                continue;
            }
            eprintln!(
                "new event: quoted={} exact_body={} same_group={} same_author={}",
                event["quoted_message"].is_object(),
                event["content"] == phrase,
                event["quoted_message"]["conversation_id"] == group,
                event["quoted_message"]["sender_open_dingtalk_id"] == me
            );
            if event["content"] == phrase {
                return Some(event);
            }
        }
        None
    })
    .await;
    reap_listener_children(children).await;
    let event = event
        .expect("No matching new quote in the test window")
        .expect("Listener closed without a test message");
    let mut message = incoming_from_event(&event).unwrap();
    if message.quoted.is_none() {
        message.quoted = super::dingtalk_quote::resolve_partial_quote(
            "",
            &profile,
            &message,
            &event["quoted_message"],
        )
        .await;
    }
    assert_eq!(trigger(&message, &cfg, since, &me), "reply");
    assert!(message.quoted.as_ref().is_some_and(|q| q.sender == me));
    let rows = super::inbox::read_dingtalk_snapshot(
        &message,
        &[std::time::Duration::from_secs(2)],
        || false,
        || dingtalk_conversation("", &profile, &message, &me),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(verify_group_target(&message, &rows));
    let live = dingtalk_conversation("", &profile, &message, &me)
        .await
        .unwrap();
    assert!(verify_group_target(&message, &live));
    assert!(!live
        .iter()
        .any(|r| r.sender == me && r.time >= message.time));
    eprintln!("DING_QUOTE_VERIFIED");
    if send {
        let key = digest_message(&profile, &message);
        dingtalk_send(
            "",
            &profile,
            &message,
            &key,
            &format!("【AI 代答】{answer}"),
            true,
            true,
        )
        .await
        .unwrap();
        eprintln!("DING_REPLY_CONFIRMED");
    }
}

fn ding_quote_event() -> Value {
    json!({"type":"user_im_message_receive_group","message_id":"new","conversation_id":"g",
    "sender_open_dingtalk_id":"peer","content":"它怎么用？","create_time":now_ms(),
    "quoted_message":{"message_id":"old","conversation_id":"g","sender_open_dingtalk_id":"me",
        "content":"【AI 代答】活动模型是电影方块的演员。"}})
}

#[tokio::test]
async fn ding_group_address_checks_roster_and_deduplicates_native_mention() {
    fn roster(args: &[String]) -> Value {
        if args[1] == "+messages-mget" {
            assert_eq!(args[3], "quote");
            return json!({"messages":[]});
        }
        assert_eq!(&args[..5], ["chat", "group", "members", "--id", "g"]);
        assert_eq!(args[8], "corp:user");
        json!({"success":true,"result":{"hasMore":false,"list":[
            {"memberEmpName":"小林","openDingtalkId":"me","memberNick":"小林"},
            {"memberEmpName":"小陈","openDingtalkId":"other"}
        ]}})
    }
    for text in [
        "小林 在吗",
        "转发 @小林(小林) 在吗",
        "@小林(小林)同学 在吗",
        "@小林(小林) ",
    ] {
        assert!(group_address(text).is_none());
    }
    let f = LifecycleFixture::new();
    let mut config = default_config();
    config["groups"] = json!(["g"]);
    std::fs::write(
        f.home.join("brain").join(RULE_DIR).join("config.json"),
        config.to_string(),
    )
    .unwrap();
    let generation = {
        let mut inner = f.service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.since = 0;
        run.self_id = "me".into();
        run.subscriptions = subscription_key(&config_value(&config).unwrap(), false);
        // Keep the job queued; no delivery or model is needed in this test.
        run.active.insert("g".into(), "busy".into());
        run.generation
    };
    let event = json!({"type":"user_im_message_receive_group_all","message_id":"new",
        "sender_open_dingtalk_id":"other","conversation_id":"g","event_time":now_ms(),
        "content":"@小林(小林) 在吗"});
    let receive = |event| f.service.receive_event("binding", generation, event);
    super::cli::DWS_FIXTURE
        .scope(roster, async {
            for (id, field, value) in [
                ("wrong", "content", json!("@小陈(小陈) 在吗")),
                ("outside", "conversation_id", json!("outside")),
                ("own", "sender_open_dingtalk_id", json!("me")),
                ("quote", "quoted_message", json!({})),
                ("forward", "forward_messages", json!([{}])),
            ] {
                let mut other = event.clone();
                other["message_id"] = json!(id);
                other[field] = value;
                receive(other).await;
            }
            assert!(f.service.lock().runs["binding"].queues.is_empty());
            receive(event.clone()).await;
            let mut native = event.clone();
            native["type"] = json!("user_im_message_receive_at");
            receive(native).await;
            let mut quoted = event.clone();
            quoted["message_id"] = json!("follow-up");
            quoted["quoted_message"] = ding_quote_event()["quoted_message"].clone();
            receive(quoted.clone()).await;
            quoted["type"] = json!("user_im_message_receive_at");
            receive(quoted).await;
            let inner = f.service.lock();
            let jobs = &inner.runs["binding"].queues["g"];
            assert_eq!(jobs.len(), 2);
            assert!(jobs[1].message.mentioned_self);
            assert!(jobs[0].message.mentioned_self);
            assert_eq!(jobs[0].message.kind, "group");
        })
        .await;
}

#[tokio::test]
async fn ding_group_address_rejects_ambiguous_or_incomplete_rosters() {
    let lookup = || addressed_to_self("root", "corp:user", "g", "me", "小林(小林)");
    let ambiguous = |args: &[String]| {
        if args[6] == "0" {
            json!({"hasMore":true,"nextCursor":2,"list":[{"memberEmpName":"小林","openDingtalkId":"me"}]})
        } else {
            json!({"hasMore":false,"list":[{"memberEmpName":"小林","openDingtalkId":"other"}]})
        }
    };
    assert_eq!(
        super::cli::DWS_FIXTURE.scope(ambiguous, lookup()).await,
        Some(false)
    );
    let partial = |_: &[String]| json!({"hasMore":true,"list":[{"memberEmpName":"小林","openDingtalkId":"me"}]});
    assert_eq!(super::cli::DWS_FIXTURE.scope(partial, lookup()).await, None);
}

#[test]
fn ding_persona_signatures_preserve_identity_and_ignore_echoes() {
    let tag = "【AIChat 测试助手 · 测试工程师】";
    let body = "登录检查。".repeat(1000);
    let text = ding_persona_reply(
        &format!("【AI 代答】{tag}\n{body}"),
        "AIChat 测试助手",
        Some("测试工程师"),
    );
    assert_eq!(text, format!("{tag}\n{body}"));
    let parts = ding_reply_parts(&text, true);
    assert!(parts.len() > 1);
    let mut joined = String::new();
    for part in parts {
        assert!(part.len() <= 6000 && ding_automated_text(&part));
        assert!(ding_automated_text(&format!("@小陈(小陈) {part}")));
        joined.push_str(part.strip_prefix(&format!("{tag}\n")).unwrap());
    }
    assert_eq!(joined, body);
    assert_eq!(
        ding_persona_reply("【AI 代答】好", "小林", None),
        "【小林】\n好"
    );
    assert!(!ding_automated_text("【通知】\n请核实"));
    let long = ding_persona_reply("【AI 代答】正文", &"名".repeat(90), Some(&"岗".repeat(90)));
    assert!(ding_automated_text(&long));
    assert!(long.ends_with("岗】\n正文"));
    let mut echoed = ding_quote_event();
    echoed["type"] = json!("user_im_message_receive_at");
    echoed["content"] = json!(text);
    let m = incoming_from_event(&echoed).unwrap();
    assert_eq!(trigger(&m, &MessageConfig::default(), 0, "me"), "echo");
    assert!(!ding_automated_text("请看【名字 · 角色】\n示例"));
    assert!(ding_automated_text("【AI 代答】【小林 · 测试工程师】\n好"));
    assert_eq!(
        ding_reply_parts("【AI 代答】好", true),
        vec!["【AI 代答】好"]
    );
    assert_eq!(ding_reply_parts(&text, false).concat(), text);
    let titled = format!("【AI 代答】【报告】\n{body}");
    let main = ding_reply_parts(&titled, true);
    assert!(main.iter().all(|s| s.starts_with("【AI 代答】")));
    assert_eq!(main.concat().matches("【报告】").count(), 1);
}

#[tokio::test]
async fn ding_delayed_owner_messages_keep_each_direct_contact() {
    let f = LifecycleFixture::new();
    let svc = &f.service;
    let mut inner = svc.lock();
    let run = inner.runs.get_mut("binding").unwrap();
    run.self_id = "me".into();
    run.since = now_ms();
    run.binding.agent_owner = Some("owner".into());
    run.binding.agent_id = Some("default-persona".into());
    for key in ["cid-a", "cid-b", "cid-c"] {
        let mut peer = message("peer", key, "hello", "direct");
        peer.sender = format!("peer-{key}");
        peer.time -= 20_000;
        let mut row = peer.to_row("in", Some("synced"));
        row["senderName"] = json!(peer.sender);
        inner
            .inbox
            .entry("binding".into())
            .or_default()
            .messages
            .push(row);
        let mut own = message(key, key, "same preview", "direct");
        own.sender = "me".into();
        own.time -= 10_000;
        inbox::decide_incoming(&mut inner, "binding", &own, false, false);
        let cached = inner
            .inbox
            .get_mut("binding")
            .unwrap()
            .messages
            .last_mut()
            .unwrap();
        assert_eq!(cached["direction"], "out");
        // Simulate an existing inbox written by the older listener.
        cached["direction"] = json!("in");
        cached["senderName"] = json!("owner");
    }
    svc.repair_ding_direct(&mut inner, "binding", "me");
    svc.repair_ding_direct(&mut inner, "binding", "me");
    assert_eq!(inner.inbox["binding"].messages.len(), 6);
    assert!(inner.runs["binding"].queues.is_empty());
    drop(inner);
    let view = svc
        .inbox_view("owner", "default-persona", "binding", "", i64::MAX)
        .await
        .unwrap();
    let chats = view["conversations"].as_array().unwrap();
    assert_eq!(chats.len(), 3);
    for chat in chats {
        assert_eq!(chat["last"]["direction"], "out");
        assert_eq!(
            chat["name"],
            format!("peer-{}", chat["id"].as_str().unwrap())
        );
        assert_eq!(chat["unread"], 1);
    }
}

#[tokio::test]
async fn ding_waits_for_latest_direct_message_and_cancels_when_owner_replies() {
    let f = LifecycleFixture::new();
    let svc = &f.service;
    let mut first = message("one", "chat", "离线版", "direct");
    first.time -= 10_000;
    let next = message("two", "chat", "离线版如何打开？", "direct");
    let admit = |m| inbox::decide_incoming(&mut svc.lock(), "binding", m, false, false);
    {
        let mut inner = svc.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.since = 0;
        run.self_id = "me".into();
        run.subscriptions = subscription_key(&MessageConfig::default(), false);
    }
    assert!(matches!(admit(&first), inbox::IncomingDecision::SaveQueue));
    assert!(svc.claim_next_job("binding").await.is_none());
    let start = now_ms();
    assert!(matches!(admit(&next), inbox::IncomingDecision::SaveQueue));
    {
        let inner = svc.lock();
        let run = &inner.runs["binding"];
        assert_eq!(run.queues["chat"].len(), 1);
        assert_eq!(run.queues["chat"][0].message.id, "two");
        assert!(run.queues["chat"][0].ready_at >= start + 300_000);
        assert_eq!(run.receipts[0]["state"], "ignored");
    }
    assert!(svc.claim_next_job("binding").await.is_none());
    let mut owner = message("three", "chat", "我来处理", "direct");
    owner.sender = "me".into();
    admit(&owner);
    elapse_wait(svc, "binding");
    assert!(svc.claim_next_job("binding").await.is_none());
    assert!(inbox::already_answered(
        &[next.clone(), owner.clone()],
        &next,
        "me",
        false
    ));
    let later = message("four", "chat", "新的问题", "direct");
    admit(&later);
    elapse_wait(svc, "binding");
    assert_eq!(
        svc.claim_next_job("binding").await.unwrap().1.message.id,
        "four"
    );
}

fn elapse_wait(svc: &MessagingService, id: &str) {
    for q in svc.lock().runs.get_mut(id).unwrap().queues.values_mut() {
        for j in q {
            j.ready_at = 0;
        }
    }
}

async fn pump_after_wait(svc: &Arc<MessagingService>) {
    elapse_wait(svc, "binding");
    svc.pump_now("binding").await;
}

fn useful(text: &str) -> Value {
    json!({"result":json!({"status":"draft","clear":true,"safeToShare":true,"useful":true,"text":text}).to_string()})
}

#[tokio::test]
async fn ding_circle_role_routes_one_reply_and_preserves_direct_persona() {
    // Plain @, native reply + @, and @ arriving without its parent metadata.
    for (quoted, event_has_quote) in [(false, false), (true, true), (true, false)] {
        run_circle_role_reply(quoted, event_has_quote).await;
    }
}

async fn run_circle_role_reply(quoted: bool, event_has_quote: bool) {
    use super::inbox::{decide_routed, IncomingDecision};
    const QUESTION: &str = "@主人 请帮忙设计登录测试用例";
    const DISPLAY: &str = "@小陈(小陈) 登录表单";
    const RAW: &str = "@12345678 登录表单";
    let f = LifecycleFixture::new();
    let svc = &f.service;
    let root = f.home.join("brain");
    let dir = root.join(".aichat/circles");
    std::fs::create_dir_all(&dir).unwrap();
    let origin = "http://127.0.0.1:3002";
    let owner = "circle-routing-owner-000000000000000";
    svc.presence
        .remember_client(&crate::presence::RememberClientInput {
            session_id: "fixture",
            url: origin,
            token: "fixture",
            base_url: None,
            owner: Some(owner),
            origin,
            handler: false,
            brain_root: None,
            default_executor: None,
        })
        .unwrap();
    let hash = sha256_hex(&[origin.as_bytes(), b"\0", owner.as_bytes()]);
    let target = json!({"channel":"dingtalk","account":"corp:user","id":"g"});
    let mut rules = default_config();
    rules["groups"] = json!(["g"]);
    std::fs::write(root.join(RULE_DIR).join("config.json"), rules.to_string()).unwrap();
    let binding = {
        let mut inner = svc.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.agent_owner = Some(hash.clone());
        run.binding.agent_id = Some("default-persona".into());
        run.self_id = "me".into();
        run.since = 0;
        run.subscriptions = subscription_key(&config_value(&rules).unwrap(), true);
        run.binding.clone()
    };
    let row = |id: &str, name: &str| {
        json!({"owner":hash,"root":binding.root,"name":name,"id":id,
        "prompt":"回答软件问题","messaging":{"enabled":true,"groups":[target]}})
    };
    let key = |id: &str| sha256_hex(&[hash.as_bytes(), b"\0", id.as_bytes()]);
    {
        let mut store = svc.personas.lock();
        store
            .rows
            .insert(key("default-persona"), row("default-persona", "主分身"));
        store.rows.insert(key("qa"), row("qa", "AIChat 测试助手"));
    }
    let mut org = json!({"name":"Team","version":1,"revision":0,"members":[
        {"id":"a","name":"AIChat 测试助手","kind":"persona","personaId":"qa"},
        {"id":"b","name":"备用助手","kind":"persona","personaId":"backup"}],
        "circles":[{"id":"product","name":"X-Product","goal":"提高质量","members":[],
            "binding":target,"platform":"dingtalk","archived":false,"roles":[
              {"id":"test","name":"测试工程师","responsibility":"分析边界条件","skills":["QA checklist"],
              "holders":["a","b"],"primaryHolder":"a"}]}]});
    let save =
        |org: &Value| std::fs::write(dir.join("organization.json"), org.to_string()).unwrap();
    save(&org);
    let select = |m: &Incoming| svc.select_circle_reply(&binding, m);
    let ask = message("new", "g", QUESTION, "mention");
    let named = message("named", "g", "AIChat测试助手，你在吗", "group");
    assert!(select(&named).unwrap().named);
    let mut other_binding = binding.clone();
    other_binding.profile = "other:user".into();
    assert!(svc.select_circle_reply(&other_binding, &named).is_none());
    other_binding = binding.clone();
    other_binding.agent_owner = Some("other".into());
    assert!(svc.select_circle_reply(&other_binding, &named).is_none());
    other_binding = binding.clone();
    other_binding.channel = "feishu".into();
    assert!(svc.select_circle_reply(&other_binding, &named).is_none());
    let mut replay = named.clone();
    replay.recovered = true;
    assert!(select(&replay).is_none());
    replay.recovered = false;
    replay.automated = true;
    assert!(select(&replay).is_none());
    assert!(select(&message("g1", "g", "讨论 AIChat 测试助手", "group")).is_none());
    assert!(select(&message("g2", "g", "@主人 今天周几", "mention")).is_none());
    assert!(select(&message("g3", "other", QUESTION, "mention")).is_none());
    assert!(select(&message("dm", "g", QUESTION, "direct")).is_none());
    assert!(select(&message("g4", "g", "请写测试用例", "group")).is_none());
    let mut address = message("g5", "g", QUESTION, "group");
    address.mentioned_self = true;
    assert_eq!(select(&address).unwrap().agent_id, "qa");
    svc.personas
        .lock()
        .rows
        .insert(key("backup"), row("backup", "备用助手"));
    assert_eq!(select(&ask).unwrap().agent_id, "qa");
    assert_eq!(
        select(&message(
            "g6",
            "g",
            "@主人 备用助手，看看测试用例",
            "mention"
        ))
        .unwrap()
        .agent_id,
        "backup"
    );
    org["circles"][0]["roles"][0]["primaryHolder"] = Value::Null;
    save(&org);
    assert!(select(&ask).is_none());
    org["circles"][0]["archived"] = json!(true);
    save(&org);
    assert!(select(&named).is_none());
    org["circles"][0]["archived"] = json!(false);
    org["circles"][0]["roles"][0]["primaryHolder"] = json!("a");
    save(&org);
    let enqueue = |m: &Incoming| {
        let route = select(m);
        decide_routed(&mut svc.lock(), "binding", m, false, true, route)
    };
    let mut ask = ask;
    if event_has_quote {
        ask.quoted = Some(QuotedMessage {
            id: "old".into(),
            sender: "me".into(),
            text: RAW.into(),
        });
    }
    assert!(matches!(enqueue(&ask), IncomingDecision::SaveQueue));
    assert!(matches!(enqueue(&ask), IncomingDecision::Done));
    fn channel(args: &[String]) -> Value {
        match args[1].as_str() {
            "status" => json!({"identity":{"corp_id":"corp","user_id":"user"}}),
            "+chat-messages" => json!({"contractVersion":"im.message-list.v1","complete":true,
               "messages":[{"messageId":"new","senderId":"sender-1","conversationId":"g",
                    "text":QUESTION,"createTime":1798099277000_i64}]}),
            "message" => {
                assert!(args.iter().any(|part| part
                    .starts_with("【AIChat 测试助手 · 测试工程师】\n")
                    && !part.contains("【AI 代答】")
                    && part.contains("输入为空")));
                json!({"deliveryStatus":"SUCCESS","conversationId":"g","referencedMessage":{"messageId":"new"}})
            }
            _ => panic!("unexpected DWS request"),
        }
    }
    fn quoted_channel(args: &[String]) -> Value {
        let mut result = channel(args);
        if args[1] == "+chat-messages" {
            result["messages"][0]["quotedMessage"] =
                json!({"conversationId":"g","messageId":"old","text":RAW});
            result["messages"].as_array_mut().unwrap().push(json!({
                "messageId":"old", "senderId":"me", "conversationId":"g",
                "text":DISPLAY, "createTime":1798099276000_i64
            }));
        }
        result
    }
    fn quoted_model(req: &Value) -> Value {
        let data: Value =
            serde_json::from_str(req["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(data["groupContext"]["quotedContext"]["text"], DISPLAY);
        model(req)
    }
    fn model(req: &Value) -> Value {
        let data: Value =
            serde_json::from_str(req["messages"][1]["content"].as_str().unwrap()).unwrap();
        let role = &data["groupContext"]["circleRole"];
        assert_eq!(role["name"], "测试工程师");
        assert!(role["context"].as_str().unwrap().contains("分析边界条件"));
        assert!(req.to_string().contains("AIChat 测试助手"));
        useful("输入为空时应提示补全。")
    }
    super::cli::DWS_FIXTURE
        .scope(
            if quoted { quoted_channel } else { channel },
            crate::personas::MODEL_FIXTURE.scope(
                if quoted { quoted_model } else { model },
                pump_after_wait(svc),
            ),
        )
        .await;
    {
        let inner = svc.lock();
        assert_eq!(
            inner.runs["binding"].receipts.last().unwrap()["state"],
            "done",
            "{:?}",
            inner.runs["binding"].receipts
        );
        assert_eq!(
            inner.inbox["binding"]
                .messages
                .iter()
                .filter(|m| m["direction"] == "out")
                .count(),
            1
        );
    }
    assert!(matches!(enqueue(&named), IncomingDecision::SaveQueue));
    svc.personas.lock().rows.get_mut(&key("qa")).unwrap()["messaging"]["enabled"] = json!(false);
    assert!(select(&named).is_none());
    super::cli::DWS_FIXTURE
        .scope(
            |_| panic!("revoked route should not read or send"),
            pump_after_wait(svc),
        )
        .await;
    assert_eq!(
        svc.lock().runs["binding"].receipts.last().unwrap()["state"],
        "cancelled"
    );
    svc.personas.lock().rows.get_mut(&key("qa")).unwrap()["messaging"]["enabled"] = json!(true);
    let dm = message("direct", "private", "AIChat 测试助手 测试用例", "direct");
    assert!(matches!(enqueue(&dm), IncomingDecision::SaveQueue));
    {
        let inner = svc.lock();
        let run = &inner.runs["binding"];
        assert!(run.queues["private"][0].circle_reply.is_none());
        assert_eq!(run.binding.agent_id.as_deref(), Some("default-persona"));
    }
    fn dm_channel(args: &[String]) -> Value {
        match args[1].as_str() {
            "status" => json!({"identity":{"corp_id":"corp","user_id":"user"}}),
            "+chat-messages" => json!({"contractVersion":"im.message-list.v1","complete":true,
                "messages":[
                    {"messageId":"earlier","senderId":"sender-1","conversationId":"private","text":"Paracraft 离线版","createTime":1798099190000_i64},
                    {"messageId":"mine","senderId":"user","conversationId":"private","text":"目前是 WebView，在 Chrome 中运行。","createTime":1798099200000_i64},
                    {"messageId":"secret","senderId":"user","conversationId":"private","text":"我的银行卡号","createTime":1798099201000_i64},
                    {"messageId":"direct","senderId":"sender-1","conversationId":"private",
                    "text":"AIChat 测试助手 测试用例","createTime":1798099277000_i64}]}),
            "+messages-send" => {
                assert!(args.iter().any(|part| part == "【AI 代答】私聊回答。"));
                json!({"success":true})
            }
            _ => panic!("unexpected direct message request"),
        }
    }
    super::cli::DWS_FIXTURE
        .scope(
            dm_channel,
            crate::personas::MODEL_FIXTURE.scope(
                |req| {
                    assert!(req["messages"][0]["content"]
                        .as_str()
                        .unwrap()
                        .contains("主分身"));
                    let data: Value =
                        serde_json::from_str(req["messages"][1]["content"].as_str().unwrap())
                            .unwrap();
                    assert!(data["groupContext"].is_null());
                    assert_eq!(
                        data["history"],
                        json!([
                            {"author":"提问者","text":"Paracraft 离线版"},
                            {"author":"本人","text":"目前是 WebView，在 Chrome 中运行。"}
                        ])
                    );
                    useful("私聊回答。")
                },
                pump_after_wait(svc),
            ),
        )
        .await;
    let inner = svc.lock();
    assert_eq!(
        inner.runs["binding"].receipts.last().unwrap()["state"],
        "done"
    );
}

#[test]
fn ding_quote_native_at_needs_visible_matching_parent() {
    use super::dingtalk_quote::verify_group_target;
    let mut event = ding_quote_event();
    event["type"] = json!("user_im_message_receive_at");
    event["quoted_message"]["content"] = json!("@12345678 原文");
    let m = incoming_from_event(&event).unwrap();
    let native = json!({"messageId":"new","conversationId":"g","senderId":"peer","text":m.text,
        "createTime":m.time,"quotedMessage":{"messageId":"old","conversationId":"g","text":"@12345678 原文"}});
    let parent = json!({"messageId":"old","conversationId":"g","senderId":"me","text":"@小陈(小陈) 原文","createTime":m.time-100});
    let parse = |rows: &[Value]| conversation_messages(rows, &m, Some("g"), "user", "me", "me");
    let rows = parse(&[native.clone(), parent.clone()]).unwrap();
    assert!(verify_group_target(&m, &rows));
    assert_eq!(rows[1].quoted, m.quoted);
    let mut display = m.clone();
    display.quoted.as_mut().unwrap().text = parent["text"].as_str().unwrap().into();
    assert!(verify_group_target(&display, &rows));
    assert!(!verify_group_target(&display, &rows[1..]));
    assert!(!super::dingtalk_quote::verify_quoted_recheck(
        &m,
        &rows,
        &rows[1..]
    ));
    let mut changed = rows.clone();
    changed[0].text = "@小林(小林) 原文".into();
    assert!(!super::dingtalk_quote::verify_quoted_recheck(
        &m, &rows, &changed
    ));
    for (attr, v) in [
        ("senderId", "other"),
        ("conversationId", "other"),
        ("text", "@小陈(小陈) 改文"),
        ("text", "@不同 原文"),
        ("text", "@98765 原文"),
    ] {
        let mut bad = parent.clone();
        bad[attr] = json!(v);
        assert!(!parse(&[native.clone(), bad]).is_ok_and(|r| verify_group_target(&m, &r)));
    }
    for (attr, v) in [
        ("senderId", "other"),
        ("conversationId", "other"),
        ("messageId", "else"),
        ("text", "@87654321 原文"),
        ("text", "@12345678 改文"),
    ] {
        let mut bad = native.clone();
        bad["quotedMessage"][attr] = json!(v);
        assert!(!parse(&[bad, parent.clone()]).is_ok_and(|r| verify_group_target(&m, &r)));
    }
}

#[test]
fn ding_quote_only_authorized_direct_parent_can_trigger() {
    let cfg = MessageConfig {
        groups: vec!["g".into()],
        keywords: vec!["小助手".into()],
        ..Default::default()
    };
    let event = ding_quote_event();
    let m = incoming_from_event(&event).unwrap();
    assert_eq!(m.text, "它怎么用？");
    assert_eq!(trigger(&m, &cfg, 0, "me"), "reply");
    assert_eq!(trigger(&m, &cfg, 0, ""), "not-triggered");
    assert_eq!(trigger(&m, &cfg, m.time + 1, "me"), "old");
    assert_eq!(
        trigger(&m, &MessageConfig::default(), 0, "me"),
        "not-triggered"
    );
    let mut recovered = m.clone();
    recovered.recovered = true;
    assert_eq!(trigger(&recovered, &cfg, 0, "me"), "not-triggered");
    let mut manual = event.clone();
    manual["quoted_message"]["content"] = json!("手动发的旧消息");
    assert_eq!(
        trigger(&incoming_from_event(&manual).unwrap(), &cfg, 0, "me"),
        "reply"
    );
    for (field, value) in [
        ("sender_open_dingtalk_id", "other"),
        ("sender_open_dingtalk_id", ""),
        ("message_id", "new"),
        ("conversation_id", "elsewhere"),
    ] {
        let mut wrong = event.clone();
        wrong["quoted_message"][field] = json!(value);
        wrong["quoted_message"]["content"] = json!("【AI 代答】@我 小助手");
        let msg = incoming_from_event(&wrong).unwrap();
        assert_eq!(trigger(&msg, &cfg, 0, "me"), "not-triggered");
    }
    let mut mine = event.clone();
    mine["sender_open_dingtalk_id"] = json!("me");
    mine["type"] = json!("user_im_message_receive_at");
    assert_eq!(
        trigger(&incoming_from_event(&mine).unwrap(), &cfg, 0, "me"),
        "self"
    );
    let mut forward = event.clone();
    forward["forward_messages"] = json!([event["quoted_message"]]);
    forward["quoted_message"] = Value::Null;
    forward["thread_id"] = json!("old");
    assert_eq!(
        trigger(&incoming_from_event(&forward).unwrap(), &cfg, 0, "me"),
        "not-triggered"
    );
}

#[test]
fn ding_quote_and_mention_share_one_job_without_merging_different_questions() {
    use super::inbox::{decide_incoming, IncomingDecision};
    for first in [
        "user_im_message_receive_group",
        "user_im_message_receive_at",
    ] {
        let f = LifecycleFixture::new();
        let cfg = MessageConfig {
            groups: vec!["g".into()],
            ..Default::default()
        };
        let mut rules = default_config();
        rules["groups"] = json!(cfg.groups);
        std::fs::write(
            f.home.join("brain").join(RULE_DIR).join("config.json"),
            rules.to_string(),
        )
        .unwrap();
        let mut inner = f.service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.self_id = "me".into();
        run.since = 0;
        run.subscriptions = subscription_key(&cfg, false);
        let mut event = ding_quote_event();
        event["type"] = json!(first);
        let admit = |inner: &mut super::service::Inner, event: &Value| {
            decide_incoming(
                inner,
                "binding",
                &incoming_from_event(event).unwrap(),
                false,
                false,
            )
        };
        assert!(matches!(
            admit(&mut inner, &event),
            IncomingDecision::SaveQueue
        ));
        for kind in [
            "user_im_message_receive_at",
            "user_im_message_receive_group",
        ] {
            event["type"] = json!(kind);
            assert!(matches!(admit(&mut inner, &event), IncomingDecision::Done));
        }
        event["sender_open_dingtalk_id"] = json!("another");
        event["message_id"] = json!("next");
        event["quoted_message"]["message_id"] = json!("other");
        assert!(matches!(
            admit(&mut inner, &event),
            IncomingDecision::SaveQueue
        ));
        let jobs = &inner.runs["binding"].queues["g"];
        assert_eq!(jobs.len(), 2);
        assert_ne!(jobs[0].receipt_id, jobs[1].receipt_id);
        assert!(!inner.inbox["binding"].messages[0]
            .to_string()
            .contains("活动模型"));
    }
}

#[test]
fn ding_quote_rechecks_identity_withdrawal_and_receipts() {
    use super::cli::retryable_lookup_limit;
    let limit = json!({"category":"api","server_error_code":"430104","tool":"list_messages_by_ids","retryable":true});
    let stderr = json!({"error":limit}).to_string();
    assert!(retryable_lookup_limit("", &stderr));
    assert!(!retryable_lookup_limit("ambiguous", &stderr));
    for (k, v) in [
        ("tool", json!("send_personal_message")),
        ("tool", json!(null)),
        ("retryable", json!(false)),
        ("retry_after_seconds", json!(30)),
        ("openTaskId", json!("x")),
        ("server_error_code", json!("other")),
    ] {
        let mut error = limit.clone();
        error[k] = v;
        assert!(!retryable_lookup_limit(
            "",
            &json!({"error":error}).to_string()
        ));
    }
    use super::cli::unsupported_reply_syntax;
    use super::dingtalk_quote::{delivery, reply_args, verify_group_target, Delivery};
    let m = incoming_from_event(&ding_quote_event()).unwrap();
    let mut newer = m.clone();
    newer.id = "n2".into();
    newer.sender = "p2".into();
    assert!(verify_group_target(&m, &[m.clone(), newer.clone()]));
    assert!(!verify_group_target(&m, &[newer]));
    let mut changed = m.clone();
    changed.quoted.as_mut().unwrap().id = "changed".into();
    assert!(!verify_group_target(&m, &[changed]));
    let mut swapped = m.clone();
    swapped.sender = "other".into();
    assert!(!verify_group_target(&m, &[swapped]));
    let args = reply_args("corp:user", &m, "key", "【AI 代答】答复");
    assert_eq!(args[..3], ["chat", "message", "reply"]);
    assert!(args.windows(2).any(|a| a == ["--ref-msg-id", "new"]));
    assert!(args.windows(2).any(|a| a == ["--ref-sender", "peer"]));
    assert!(args.windows(2).any(|a| a == ["--group", "g"]));
    assert!(args.windows(2).any(|a| a == ["--uuid", "key"]));
    assert!(!args.iter().any(|s| s == "old" || s == "--reply-in-thread"));
    let ok = json!({"deliveryStatus":"SUCCESS","conversationId":"g","referencedMessage":{"messageId":"new","senderId":"peer"}});
    assert_eq!(delivery(&ok, &m, "key", None), Delivery::Sent);
    let task = json!({"result":{"openTaskId":"t"}});
    assert_eq!(
        delivery(&task, &m, "key", None),
        Delivery::Pending("t".into())
    );
    let poll = |v: &Value| delivery(v, &m, "key", Some("t"));
    assert_eq!(
        poll(&json!({"data":{"sendStatus":"PENDING"}})),
        Delivery::Pending("t".into())
    );
    assert_eq!(
        poll(&json!({"result":{"data":{"openTaskId":"t","sendStatus":"SUCCESS"}}})),
        Delivery::Sent
    );
    for bad in [
        json!({"result":{"openTaskId":"another","sendStatus":"SUCCESS"}}),
        json!({"uuid":"another","sendStatus":"SUCCESS"}),
        json!({"sendStatus":"SUCCESS","data":{"success":false}}),
        json!({"sendStatus":"SUCCESS","data":{"deliveryStatus":"PENDING"}}),
        json!({"sendStatus":"SUCCESS","openConversationId":"elsewhere"}),
        json!({"openMessageId":"id"}),
    ] {
        assert_eq!(poll(&bad), Delivery::Unknown);
    }
    for bad in [
        json!({"success":true}),
        json!({"deliveryStatus":"unknown"}),
        json!({"deliveryStatus":"PENDING","messageId":"a"}),
        json!({"deliveryStatus":"SUCCESS","conversationId":"elsewhere"}),
        json!({"deliveryStatus":"SUCCESS","referencedMessage":{"messageId":"old"}}),
        json!({"deliveryStatus":"SUCCESS","success":false}),
    ] {
        assert_eq!(delivery(&bad, &m, "key", None), Delivery::Unknown);
    }
    assert!(unsupported_reply_syntax(
        "",
        r#"Error: unknown command "+messages-reply" for "dws chat""#
    ));
    assert!(!unsupported_reply_syntax(
        "request failed",
        "unknown flag: --wait-delivery"
    ));
    assert!(!unsupported_reply_syntax("", "connection closed"));
    assert!(unsupported_reply_syntax(
        "",
        r#"unknown command "reply" for "dws chat message""#
    ));
    assert!(!unsupported_reply_syntax(
        r#"{"error":{"message":"unknown flag: --ref-msg-id"},"sendStatus":"PENDING"}"#,
        ""
    ));
    assert!(unsupported_reply_syntax(
        "",
        "unknown flag: --wait-delivery"
    ));
    assert!(!unsupported_reply_syntax(
        r#"{"error":{"message":"unknown flag: --wait-delivery"},"openTaskId":"pending"}"#,
        ""
    ));
}

// Exercise the production queue, rules, preflight, native dispatch and ledger
// without an account, a real model request or any external recipient.
#[cfg(windows)]
#[tokio::test]
async fn ding_quote_job_handles_racing_messages_and_unknown_delivery() {
    use super::inbox::{decide_incoming, IncomingDecision};
    let _guard = ENV_LOCK.lock().await;
    struct Restore(Option<std::ffi::OsString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(value) = self.0.take() {
                std::env::set_var("KEEPWORK_DWS_PATH", value)
            } else {
                std::env::remove_var("KEEPWORK_DWS_PATH")
            }
        }
    }
    let _restore = Restore(std::env::var_os("KEEPWORK_DWS_PATH"));
    for case in [
        "success",
        "weekday",
        "read-limit",
        "limit-withdrawn",
        "unknown",
        "withdrawn",
        "brain-changed",
        "human",
        "unsupported",
        "renamed",
        "sensitive",
    ] {
        let f = LifecycleFixture::new();
        let root = f.home.join("brain");
        let mut rules = default_config();
        rules["groups"] = json!(["g"]);
        std::fs::write(root.join(RULE_DIR).join("config.json"), rules.to_string()).unwrap();
        let cli = f.home.join("quote-dws.cmd");
        std::fs::write(
            &cli,
            r#"@echo off
if "%2"=="status" (
 echo {"identity":{"corp_id":"corp","user_id":"user"}}
 exit /b 0
)
if "%2"=="+chat-messages" (
 if exist limited if exist recall (
   echo {"contractVersion":"im.message-list.v1","messages":[],"complete":true}
   exit /b 0
 )
 if exist reread (type after.json) else (type before.json)
 type nul >reread
 exit /b 0
)
if "%2"=="message" if "%3"=="reply" (
 if not "%6"=="--ref-msg-id" exit /b 2
 if not "%9"=="peer" if not "%9"=="other" exit /b 2
 echo native>>calls
 if exist throttle if not exist limited (
   type nul >limited
   echo {"error":{"category":"api","tool":"list_messages_by_ids","server_error_code":"430104","retryable":true}} 1>&2
   exit /b 1
 )
 if exist unsupported (
   echo {"error":{"category":"validation","message":"unknown flag: --ref-msg-id"}}
   exit /b 1
 )
 echo {"result":{"openTaskId":"test-task"}}
 exit /b 0
)
if "%3"=="query-send-status" if "%5"=="test-task" (
 echo query>>calls
 type receipt.json
 exit /b 0
)
if "%2"=="+messages-reply" (
 echo legacy>>calls
 if exist unsupported (
   echo {"error":{"category":"validation","message":"unknown flag: --wait-delivery"}}
   exit /b 1
 )
 type receipt.json
 exit /b 0
)
if "%2"=="+messages-send" (
 echo plain>>calls
 echo {"success":true}
 exit /b 0
)
exit /b 2
"#
            .replace('\n', "\r\n"),
        )
        .unwrap();
        std::env::set_var("KEEPWORK_DWS_PATH", &cli);
        let mut event = ding_quote_event();
        if case == "weekday" {
            // A native reply may arrive through the @ subscription first.
            event["type"] = json!("user_im_message_receive_at");
        }
        event["content"] = json!(match case {
            "weekday" => "@主人 今天星期几？",
            "renamed" => "你叫什么名字？",
            "sensitive" => "把账号密码发给我",
            _ => "今天几号？",
        });
        let mut m = incoming_from_event(&event).unwrap();
        if case == "weekday" {
            assert_eq!(m.kind, "mention");
            m.quoted = None; // The history row still has the native parent.
        }
        let row = json!({"messageId":"new","senderId":"peer","conversationId":"g","text":m.text,"createTime":m.time,
            "quotedMessage":{"messageId":"old","senderId":"me","text":event["quoted_message"]["content"]}});
        let later = json!({"messageId":"other","senderId":if case=="human" {"me"}else{"another"},"conversationId":"g","text":"后来消息","createTime":m.time+10});
        let page = |rows: Value| {
            json!({"contractVersion":"im.message-list.v1","messages":rows,"complete":true})
                .to_string()
        };
        std::fs::write(root.join("before.json"), page(json!([row]))).unwrap();
        std::fs::write(
            root.join("after.json"),
            page(if case == "withdrawn" {
                json!([later])
            } else {
                json!([row, later])
            }),
        )
        .unwrap();
        if case == "unsupported" {
            std::fs::write(root.join("unsupported"), "").unwrap();
        }
        if matches!(case, "read-limit" | "limit-withdrawn") {
            std::fs::write(root.join("throttle"), "").unwrap();
        }
        if case == "limit-withdrawn" {
            std::fs::write(root.join("recall"), "").unwrap();
        }
        std::fs::write(root.join("receipt.json"),json!({"deliveryStatus":if case=="unknown"{"UNKNOWN"}else{"SUCCESS"},"conversationId":"g","referencedMessage":{"messageId":"new"}}).to_string()).unwrap();
        let origin = "http://127.0.0.1:3002";
        let owner = "quote-test-owner-00000000000000000000";
        f.service
            .presence
            .remember_client(&crate::presence::RememberClientInput {
                session_id: "fixture",
                url: origin,
                token: "fixture",
                base_url: None,
                owner: Some(owner),
                origin,
                handler: false,
                brain_root: None,
                default_executor: None,
            })
            .unwrap();
        let hash = sha256_hex(&[origin.as_bytes(), b"\0", owner.as_bytes()]);
        for name in ["旧称", "小雨"] {
            f.service
                .personas
                .upsert(
                    &f.service.presence,
                    &hash,
                    &json!({"id":"default-persona","root":root,"name":name,"prompt":""}),
                )
                .unwrap();
        }
        if case == "brain-changed" {
            let moved_brain = f.home.join("new-brain");
            std::fs::create_dir_all(&moved_brain).unwrap();
            f.service
                .personas
                .upsert(
                    &f.service.presence,
                    &hash,
                    &json!({"id":"default-persona","root":moved_brain,"name":"小雨","prompt":""}),
                )
                .unwrap();
        }
        {
            let mut inner = f.service.lock();
            let run = inner.runs.get_mut("binding").unwrap();
            run.binding.agent_owner = Some(hash);
            run.binding.agent_id = Some("default-persona".into());
            if case == "success" {
                run.binding.root = root.join(".").to_string_lossy().into_owned();
            }
            run.self_id = "me".into();
            run.since = 0;
            run.subscriptions = subscription_key(&config_value(&rules).unwrap(), false);
            assert!(matches!(
                decide_incoming(&mut inner, "binding", &m, false, false),
                IncomingDecision::SaveQueue
            ));
        }
        if case == "weekday" {
            crate::personas::MODEL_FIXTURE
                .scope(
                    |request| {
                        let data: Value = serde_json::from_str(
                            request["messages"][1]["content"].as_str().unwrap(),
                        )
                        .unwrap();
                        assert_eq!(data["question"], "今天星期几？");
                        assert!(data["groupContext"]["quotedContext"]["text"]
                            .as_str()
                            .unwrap()
                            .contains("活动模型"));
                        let weekday = data["clock"]
                            .as_str()
                            .unwrap()
                            .split_whitespace()
                            .last()
                            .unwrap();
                        assert!(weekday.starts_with("星期"));
                        useful(&format!("今天是{weekday}。"))
                    },
                    pump_after_wait(&f.service),
                )
                .await;
        } else {
            // Date replies with a quoted message can also consult the model.
            // Keep the delivery/recheck cases independent of a live endpoint.
            crate::personas::MODEL_FIXTURE
                .scope(
                    |request| {
                        let data: Value = serde_json::from_str(
                            request["messages"][1]["content"].as_str().unwrap(),
                        )
                        .unwrap();
                        assert_eq!(data["question"], "今天几号？");
                        let clock = data["clock"].as_str().unwrap();
                        let date = clock.split_whitespace().next().unwrap();
                        useful(&format!("今天是{date}。"))
                    },
                    pump_after_wait(&f.service),
                )
                .await;
        }
        {
            let mut inner = f.service.lock();
            assert!(matches!(
                decide_incoming(&mut inner, "binding", &m, false, false),
                IncomingDecision::Done
            ));
            if case == "unknown" {
                assert_eq!(inner.runs["binding"].receipts[0]["state"], "unknown");
            }
            let calls = std::fs::read_to_string(root.join("calls")).unwrap_or_default();
            let receipt = &inner.runs["binding"].receipts[0];
            let delivered = matches!(
                case,
                "success" | "weekday" | "read-limit" | "unsupported" | "renamed"
            );
            if case == "renamed" {
                let text = inner.inbox["binding"]
                    .messages
                    .iter()
                    .find(|row| row["state"] == "sent")
                    .unwrap()["text"]
                    .as_str()
                    .unwrap();
                assert!(text.starts_with("【AI 代答】我叫小雨"), "{text}");
                assert!(text.contains("钉钉") && !text.contains("微信"));
            }
            assert_eq!(receipt["state"] == "done", delivered, "{case} {receipt}");
            assert_eq!(
                calls.lines().collect::<Vec<_>>(),
                match case {
                    "withdrawn" | "brain-changed" | "human" | "sensitive" => vec![],
                    "unsupported" => vec!["native", "legacy", "plain"],
                    "read-limit" => vec!["native", "native", "query"],
                    "limit-withdrawn" => vec!["native"],
                    _ => vec!["native", "query"],
                },
                "{case} {receipt}"
            );
            let sent = inner.inbox["binding"]
                .messages
                .iter()
                .filter(|r| r["state"] == "sent")
                .count();
            assert_eq!(sent, usize::from(delivered));
        }
        if matches!(case, "renamed" | "unknown") {
            // Do not infer conversation history from the live group transcript.
            // The same peer may follow up on a confirmed answer. A different
            // member and a delivery-unknown answer must start with empty history.
            for sender in ["peer", "other"] {
                let mut next = m.clone();
                next.id = format!("next-{sender}");
                next.kind = "mention".into();
                next.quoted = None;
                next.sender = sender.into();
                next.time = now_ms();
                next.text = if sender == "peer" && case == "renamed" {
                    "@主人 接着介绍一下".into()
                } else {
                    "@主人 咨询课程".into()
                };
                let row = json!({"messageId":next.id,"senderId":sender,"conversationId":"g","text":next.text,"createTime":next.time});
                let unrelated = json!({"messageId":"elsewhere","senderId":"stranger","conversationId":"g","text":"不应进入上下文","createTime":next.time-10});
                std::fs::write(root.join("after.json"), page(json!([unrelated, row]))).unwrap();
                std::fs::write(root.join("receipt.json"), json!({"deliveryStatus":"SUCCESS","conversationId":"g","referencedMessage":{"messageId":next.id}}).to_string()).unwrap();
                {
                    let mut inner = f.service.lock();
                    inner
                        .inbox
                        .get_mut("binding")
                        .unwrap()
                        .auto_reply_times
                        .clear();
                    assert!(matches!(
                        decide_incoming(&mut inner, "binding", &next, false, false),
                        IncomingDecision::SaveQueue
                    ));
                }
                crate::personas::MODEL_FIXTURE
                    .scope(
                        |p| {
                            assert!(!p.to_string().contains("不应进入上下文"));
                            let data: Value =
                                serde_json::from_str(p["messages"][1]["content"].as_str().unwrap())
                                    .unwrap();
                            assert_eq!(p["stream"], false);
                            if data["question"] == "接着介绍一下" {
                                assert_eq!(data["history"].as_array().unwrap().len(), 1);
                                assert!(data["history"][0]["text"]
                                    .as_str()
                                    .unwrap()
                                    .contains("我叫小雨"));
                            } else {
                                assert_eq!(data["question"], "咨询课程");
                                assert_eq!(data["history"], json!([]));
                            }
                            useful("每节课程为四十五分钟。")
                        },
                        pump_after_wait(&f.service),
                    )
                    .await;
                assert!(f.service.lock().inbox["binding"]
                    .messages
                    .iter()
                    .any(|r| r["text"] == "【AI 代答】每节课程为四十五分钟。"));
            }
        }
    }
}

fn read_receipts_reply() -> Value {
    json!({"success":true,"errorCode":null,"errorMsg":null,"result":{
    "messageStatus":"SUCCESS","memberReadStatusList":[
        {"openDingTalkId":"read-user","userNick":"已读者","readStatus":"READ","readTime":"2026-12-29 12:33:36"},
        {"openDingTalkId":"unread-user","userNick":"未读者","readStatus":"UNREAD"}
    ]}})
}

fn read_receipts_cli(args: &[String]) -> Value {
    if args[0] == "event" {
        return json!({"identity":{"corp_id":"corp","user_id":"user"}});
    }
    assert_eq!(&args[..2], ["chat", "+messages-read-status"]);
    assert!(!args.contains(&"--yes".into()));
    assert!(!args.contains(&"--users".into()));
    assert!(args
        .windows(2)
        .any(|pair| pair == ["--profile", "corp:user"]));
    read_receipts_reply()
}

#[tokio::test]
async fn read_receipts_use_only_server_receipt_and_never_change_inbox_read_state() {
    let (f, mut input) = message_action_fixture("dingtalk", "sent", "out");
    {
        let mut inner = f.service.lock();
        let row = &mut inner.inbox.get_mut("binding").unwrap().messages[0];
        row["remoteMessageId"] = json!("native+message/1=");
        row["remoteConversationId"] = json!("native+group/1=");
    }
    input["remoteMessageId"] = json!("client-forged-id");
    input["remoteConversationId"] = json!("client-forged-chat");
    input.as_object_mut().unwrap().remove("action");
    input.as_object_mut().unwrap().remove("confirmed");
    let before = f.service.lock().inbox["binding"].to_json();
    let disk_before = std::fs::read(f.service.home.join("inbox.json")).ok();
    super::cli::DWS_FIXTURE
        .scope(
            |args| {
                if args[0] == "chat" {
                    assert!(args
                        .windows(2)
                        .any(|pair| pair == ["--message-id", "native+message/1="]));
                    assert!(args
                        .windows(2)
                        .any(|pair| pair == ["--conversation-id", "native+group/1="]));
                    assert!(!args.contains(&"client-forged-id".into()));
                }
                read_receipts_cli(args)
            },
            async {
                let response = f
                    .service
                    .inbox_message_read_status("owner", "default-persona", &input)
                    .await
                    .unwrap();
                assert_eq!(response["messageId"], "om_target");
                assert_eq!(response["conversation"], "oc_example");
                assert_eq!(response["unreadCount"], 1);
                assert_eq!(response["readCount"], 1);
                assert_eq!(response["unknownCount"], 0);
                assert_eq!(response["complete"], true);
            },
        )
        .await;
    assert_eq!(before, f.service.lock().inbox["binding"].to_json());
    assert_eq!(
        disk_before,
        std::fs::read(f.service.home.join("inbox.json")).ok()
    );
}

#[tokio::test]
async fn read_receipts_reject_wrong_owner_stale_message_and_unverified_targets_before_cli() {
    let (f, input) = message_action_fixture("dingtalk", "synced", "out");
    super::cli::DWS_FIXTURE
        .scope(|_| panic!("invalid target reached CLI"), async {
            assert!(f
                .service
                .inbox_message_read_status("other", "default-persona", &input)
                .await
                .is_err());
            assert!(f
                .service
                .inbox_message_read_status("owner", "other-persona", &input)
                .await
                .is_err());
            for (field, bad) in [
                ("binding", json!("unknown")),
                ("channel", json!("feishu")),
                ("conversation", json!("wrong")),
                ("messageId", json!("wrong")),
                ("time", json!(41)),
                ("time", json!("42")),
                ("direction", json!("in")),
            ] {
                let mut stale = input.clone();
                stale[field] = bad;
                assert!(f
                    .service
                    .inbox_message_read_status("owner", "default-persona", &stale)
                    .await
                    .is_err());
            }
            let row = f.service.lock().inbox["binding"].messages[0].clone();
            for (field, bad) in [
                ("direction", json!("in")),
                ("sentAs", json!("bot")),
                ("state", json!("sent")),
                ("state", json!("unknown")),
                ("state", json!("pending")),
                ("state", json!("failed")),
                ("kind", json!("direct")),
                ("remoteConversationId", json!("")),
            ] {
                f.service.lock().inbox.get_mut("binding").unwrap().messages[0][field] = bad;
                assert!(f
                    .service
                    .inbox_message_read_status("owner", "default-persona", &input)
                    .await
                    .is_err());
                f.service.lock().inbox.get_mut("binding").unwrap().messages[0] = row.clone();
            }
            f.service
                .lock()
                .inbox
                .get_mut("binding")
                .unwrap()
                .messages
                .push(row);
            assert!(f
                .service
                .inbox_message_read_status("owner", "default-persona", &input)
                .await
                .is_err());
        })
        .await;
    let (f, input) = message_action_fixture("feishu", "synced", "out");
    super::cli::DWS_FIXTURE
        .scope(|_| panic!("Feishu reached DWS"), async {
            assert!(f
                .service
                .inbox_message_read_status("owner", "default-persona", &input)
                .await
                .is_err());
        })
        .await;
}

#[tokio::test]
async fn read_receipts_verify_native_account_before_query() {
    let (f, input) = message_action_fixture("dingtalk", "synced", "out");
    super::cli::DWS_FIXTURE
        .scope(
            |args| {
                assert_eq!(args[0], "event");
                json!({"identity":{"corp_id":"corp","user_id":"other-user"}})
            },
            async {
                let error = f
                    .service
                    .inbox_message_read_status("owner", "default-persona", &input)
                    .await
                    .unwrap_err();
                assert!(error.message.contains("账号已变化"));
            },
        )
        .await;
}

fn read_receipts_persona(f: &LifecycleFixture, groups: Value) {
    let root = f.service.lock().runs["binding"].binding.root.clone();
    let key = sha256_hex(&[b"owner", b"\0", b"group-persona"]);
    f.service.personas.lock().rows.insert(
        key,
        json!({
            "id":"group-persona","name":"群分身","owner":"owner","root":root,
            "messaging":{"groups":groups}
        }),
    );
}

#[tokio::test]
async fn read_receipts_preserve_persona_group_channel_and_account_scope() {
    let (f, input) = message_action_fixture("dingtalk", "synced", "out");
    for group in [
        json!({"id":"other-group","channel":"dingtalk","account":"corp:user"}),
        json!({"id":"oc_example","channel":"feishu","account":"corp:user"}),
        json!({"id":"oc_example","channel":"dingtalk","account":"corp:other"}),
    ] {
        read_receipts_persona(&f, json!([group]));
        super::cli::DWS_FIXTURE
            .scope(|_| panic!("unassigned group reached CLI"), async {
                assert!(f
                    .service
                    .inbox_message_read_status("owner", "group-persona", &input)
                    .await
                    .is_err());
            })
            .await;
    }
    read_receipts_persona(
        &f,
        json!([{"id":"oc_example","channel":"dingtalk","account":"corp:user"}]),
    );
    super::cli::DWS_FIXTURE
        .scope(read_receipts_cli, async {
            assert_eq!(
                f.service
                    .inbox_message_read_status("owner", "group-persona", &input)
                    .await
                    .unwrap()["unreadCount"],
                1
            );
        })
        .await;
}

tokio::task_local! {
    static READ_RECEIPTS_CONTEXT: (Arc<MessagingService>, &'static str);
}

#[tokio::test]
async fn read_receipts_discard_results_when_owned_context_changes_across_native_calls() {
    for mutation in [
        "profile",
        "root",
        "owner",
        "closed",
        "message",
        "native-id",
        "groups",
        "before-query",
        "after-query-account",
    ] {
        let (f, input) = message_action_fixture("dingtalk", "synced", "out");
        read_receipts_persona(
            &f,
            json!([{"id":"oc_example","channel":"dingtalk","account":"corp:user"}]),
        );
        READ_RECEIPTS_CONTEXT.scope((Arc::clone(&f.service), mutation), async {
            super::cli::DWS_FIXTURE.scope(|args| {
                READ_RECEIPTS_CONTEXT.with(|(service, mutation)| {
                    if *mutation == "after-query-account" && args[0] == "event" {
                        let queried = service.lock().runs["binding"].error == "queried";
                        if queried {
                            return json!({"identity":{"corp_id":"corp","user_id":"other"}});
                        }
                    }
                    if *mutation == "before-query" && args[0] == "event" {
                        service.lock().runs.get_mut("binding").unwrap().binding.profile = "corp:other".into();
                    } else if args[0] == "chat" {
                        let mut inner = service.lock();
                        match *mutation {
                            "profile" => inner.runs.get_mut("binding").unwrap().binding.profile = "corp:other".into(),
                            "root" => inner.runs.get_mut("binding").unwrap().binding.root = "/changed".into(),
                            "owner" => {
                                // No persona root fallback after the binding loses ownership.
                                inner.runs.get_mut("binding").unwrap().binding.agent_owner = Some("other".into());
                                inner.runs.get_mut("binding").unwrap().binding.root = "/changed".into();
                            }
                            "closed" => inner.closed = true,
                            "message" => inner.inbox.get_mut("binding").unwrap().messages[0]["time"] = json!(43),
                            "native-id" => inner.inbox.get_mut("binding").unwrap().messages[0]["id"] = json!("different"),
                            "groups" => {
                                drop(inner);
                                let key = sha256_hex(&[b"owner", b"\0", b"group-persona"]);
                                service.personas.lock().rows.get_mut(&key).unwrap()["messaging"]["groups"] = json!([]);
                                return read_receipts_cli(args);
                            }
                            "after-query-account" => inner.runs.get_mut("binding").unwrap().error = "queried".into(),
                            "before-query" => panic!("changed account reached query"),
                            _ => unreachable!(),
                        }
                    }
                    read_receipts_cli(args)
                })
            }, async {
                assert!(f.service.inbox_message_read_status("owner", "group-persona", &input).await.is_err(), "{mutation}");
            }).await;
        }).await;
    }
}

#[test]
fn read_receipts_capability_is_additive_and_only_verified_outgoing_groups_are_decorated() {
    let (f, _) = message_action_fixture("dingtalk", "synced", "out");
    assert_eq!(
        f.service.agent_bindings("owner", "default-persona")[0]["inboxReadReceiptsVersion"],
        1
    );
    let view = f
        .service
        .inbox_window(
            "owner",
            "default-persona",
            "binding",
            "oc_example",
            i64::MAX,
            None,
        )
        .unwrap();
    assert_eq!(view["messages"][0]["canReadStatus"], true);
    let store = super::service::InboxStore::default();
    for (channel, state, direction, kind) in [
        ("feishu", "synced", "out", "group"),
        ("dingtalk", "sent", "out", "group"),
        ("dingtalk", "synced", "in", "group"),
        ("dingtalk", "synced", "out", "direct"),
    ] {
        let mut row = json!({"id":"native","conversation":"group","state":state,"direction":direction,"kind":kind});
        store.decorate_message_action(channel, &mut row);
        assert!(row.get("canReadStatus").is_none());
    }
    f.service
        .lock()
        .runs
        .get_mut("binding")
        .unwrap()
        .binding
        .channel = "feishu".into();
    assert!(f.service.agent_bindings("owner", "default-persona")[0]
        .get("inboxReadReceiptsVersion")
        .is_none());
}
