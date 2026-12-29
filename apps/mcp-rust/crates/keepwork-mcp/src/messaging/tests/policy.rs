//! Isolated messaging policy regressions.
use super::*;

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
