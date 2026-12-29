#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn hidden_poll_without_a_message_stays_quiet_until_manual_check() {
    let f = Fixture::hidden_poll_fixture().await;
    for (target, title) in [
        ("测试群", "微信"),
        ("测试联系人", "WeChat"),
        ("测试群", "文件传输助手"),
        ("测试联系人", ""),
    ] {
        let probe = json!({"title":title,"popupText":"","attentionId":0});
        assert_eq!(f.poll_hidden_without_question(target, probe).await, 0);
    }
    let result = f
        .action(json!({"action":"check-group-notice","recipient":"测试群"}))
        .await
        .unwrap();
    assert_eq!(result["verified"], true);
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|c| c["action"] == "wake-window")
            .count(),
        1
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn hidden_group_popup_wakes_once_then_generates_a_draft() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    f.action(json!({"action":"set-auto-reply","settings":{
        "enabled":true,"contacts":[],"groups":["测试群"],"knowledge":["public"],
        "backgroundDrafts":true,"backgroundSend":false
    }}))
    .await
    .unwrap();
    {
        let mut mock = f.mock.lock().unwrap();
        mock.hidden_probe = Some(json!({
            "verified":false,"windowHidden":true,"title":"微信",
            "notifications":[{"conversation":"测试群","kind":"group","mention":"self","text":"托盘里的问题"}]
        }));
        mock.group_notice = Some(json!({
            "verified":true,"recipient":"测试群","groupMentionBadge":1,
            "mentionPreview":"托盘里的问题","noticeKey":"popup-1"
        }));
        mock.receipt = Some(json!({
            "verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[1],
            "bubbleIds":[[1]],"directions":["incoming"],"questions":["托盘里的问题"]
        }));
    }
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |question| async move {
                    assert!(question.contains("托盘里的问题"));
                    Ok(json!({"status":"draft","text":"稍后回复"}))
                }
            )
            .await
    );
    f.mock.lock().unwrap().woken = false;
    assert!(
        !f.service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |_| async { panic!("a persistent popup must not generate another draft") },
            )
            .await
    );
    let calls = f.mock.lock().unwrap().calls.clone();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call["action"] == "wake-window")
            .count(),
        1
    );
    assert!(calls.iter().any(|call| call["action"] == "open-group-chat"));
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn hidden_attention_is_consumed_once_across_all_background_targets() {
    let f = Fixture::hidden_poll_fixture().await;
    for (target, alert, wakes) in [
        ("测试群", 1, 1),
        ("测试联系人", 1, 1),
        ("测试群", 0, 1),
        ("测试群", 2, 2),
        ("测试联系人", 2, 2),
    ] {
        assert_eq!(
            f.poll_hidden_without_question(target, json!({"attentionId":alert}))
                .await,
            wakes
        );
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn hidden_notifications_use_all_rules_and_suppress_only_proven_unrelated_alerts() {
    let f = Fixture::hidden_poll_fixture().await;
    let unrelated = json!({"conversation":"其他会话","kind":"private","mention":"none"});
    let group_without_mention = json!({"conversation":"测试群","kind":"group","mention":"none"});
    let known_contact = json!({"conversation":"测试联系人","kind":"private","mention":"none"});
    let unknown = json!({"kind":"unknown","mention":"unknown"});
    for (sequence, notices, wakes) in [
        (1, json!([unrelated, group_without_mention]), 0),
        (2, json!([unrelated, unknown]), 1),
        (3, json!([unrelated, known_contact]), 2),
    ] {
        let probe = json!({"attentionId":sequence,"notifications":notices});
        assert_eq!(f.poll_hidden_without_question("测试群", probe).await, wakes);
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn hidden_hover_history_neither_wakes_alone_nor_suppresses_an_anonymous_flash() {
    let f = Fixture::hidden_poll_fixture().await;
    let known = json!({"conversation":"测试联系人","kind":"private","requiresAttention":true});
    let unrelated = json!({"conversation":"其他会话","kind":"private","requiresAttention":true});
    for (alert, history, wakes) in [
        (0, json!([known]), 0),
        (0, json!([unrelated]), 0),
        (1, json!([unrelated]), 1),
        (1, json!([unrelated]), 1),
    ] {
        let probe = json!({"attentionId":alert,"notifications":history});
        assert_eq!(f.poll_hidden_without_question("测试群", probe).await, wakes);
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn hidden_flash_and_popup_for_the_same_message_wake_once_in_either_order() {
    let popup =
        json!({"key":"message-1","conversation":"测试联系人","kind":"private","mention":"none"});
    for first in [json!({"attentionId":1}), json!({"notifications":[popup]})] {
        let f = Fixture::hidden_poll_fixture().await;
        assert_eq!(f.poll_hidden_without_question("测试群", first).await, 1);
        let both = json!({"attentionId":1,"notifications":[popup]});
        assert_eq!(f.poll_hidden_without_question("测试联系人", both).await, 1);
    }
}

