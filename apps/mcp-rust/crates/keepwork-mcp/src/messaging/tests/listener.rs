//! Isolated messaging listener regressions.
use super::*;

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
