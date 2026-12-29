#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn background_tick_replies_once_for_new_inbound_and_never_replays_history() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    f.action(json!({"action":"set-auto-reply","settings":{
        "enabled":true,"contacts":["合成私聊"],"groups":[],"knowledge":["public"],
        "backgroundDrafts":true,"backgroundSend":true,"stopAfterSend":true
    }}))
    .await
    .unwrap();
    assert_eq!(f.service.background_targets().unwrap().2, ["合成私聊"]);
    let no_answer =
        |_| async { panic!("history or already processed message must not call the model") };
    assert!(
        !f.service
            .background_tick("owner", "persona", "合成私聊", || true, no_answer)
            .await
    );
    f.mock.lock().unwrap().receipt = Some(json!({
        "verified":true,"recipient":"合成私聊","transcriptId":[1],
        "bubbleIds":[[1,2,3],[2]],"directions":["incoming","incoming"],"questions":["旧问题","合成新问题"],
        "latestSender":"私聊联系人"
    }));
    f.mock.lock().unwrap().send_receipt =
        Some(json!({"verified":true,"recipient":"合成私聊","text":"合成回复"}));
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "合成私聊",
                || true,
                |question| async move {
                    assert_eq!(question, "合成新问题");
                    Ok(json!({"status":"draft","text":"合成回复"}))
                }
            )
            .await
    );
    assert!(
        !f.service
            .background_tick("owner", "persona", "合成私聊", || true, no_answer)
            .await
    );
    let view = f.service.view("owner", "persona");
    assert_eq!(view["backgroundDrafts"]["合成私聊"]["status"], "sent");
    assert_eq!(view["autoReply"]["backgroundSend"], true);
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| call["action"] == "send")
            .count(),
        1
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn group_background_reply_requires_new_system_mention_and_exact_incoming_bubble() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    f.mock.lock().unwrap().group_notice =
        Some(json!({"verified":true,"recipient":"测试群","groupOpen":false}));
    f.action(json!({"action":"set-auto-reply","settings":{
        "enabled":true,"contacts":[],"groups":["测试群"],"groupNicknames":{"测试群":"我"},"knowledge":["public"],
        "backgroundDrafts":true,"backgroundSend":true,"stopAfterSend":true
    }}))
    .await
    .unwrap();
    assert_eq!(f.service.background_targets().unwrap().2, ["测试群"]);
    let unexpected =
        |_| async { panic!("model cannot be called for a non-matching group notification") };
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(json!({
            "verified":true,"recipient":"测试群","groupMentionBadge":2,"mentionPreview":"@我 另一个问题",
            "mentionSender":"SZ-测试成员"
        }));
        mock.receipt = Some(json!({
            "verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[2],
            "bubbleIds":[[1],[2]],"directions":["incoming","incoming"],"questions":["@其他人 普通群消息","@我 另一个问题"]
        }));
        mock.send_receipt = Some(
            json!({"verified":true,"recipient":"测试群","text":format!("@SZ-测试成员 {OWNER_NEEDED_REPLY}")}),
        );
    }
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |question| async move {
                    assert_eq!(question, "@我 另一个问题");
                    Ok(json!({"status":"needs-owner"}))
                }
            )
            .await
    );
    assert_eq!(
        f.service.view("owner", "persona")["backgroundDrafts"]["测试群"]["status"],
        "sent"
    );
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| call["action"] == "send")
            .count(),
        1
    );
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(json!({
            "verified":true,"recipient":"测试群","groupMentionBadge":3,"mentionPreview":"@我 新问题"
        }));
        mock.receipt = Some(json!({
            "verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[2],"latestSender":"小周",
            "bubbleIds":[[3],[4],[5]],"directions":["incoming","incoming","incoming"],"questions":["普通群消息","@我\u{2005}前一个问题","@我\u{2005}新问题"]
        }));
        mock.send_receipt = Some(
            json!({"verified":true,"recipient":"测试群","text":"【分身代答】模拟群回复","quotedBubbleId":[5]}),
        );
    }
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |question| async move {
                    assert_eq!(question, "@我\u{2005}新问题");
                    Ok(json!({"status":"draft","text":"【分身代答】模拟群回复"}))
                }
            )
            .await
    );
    assert!(
        !f.service
            .background_tick("owner", "persona", "测试群", || true, unexpected)
            .await
    );
    let view = f.service.view("owner", "persona");
    assert_eq!(view["backgroundDrafts"]["测试群"]["status"], "sent");
    assert_eq!(
        view["backgroundDrafts"]["测试群"]["text"],
        "【分身代答】模拟群回复"
    );
    assert_eq!(view["autoReply"]["backgroundSend"], true);
    let mock = f.mock.lock().unwrap();
    assert_eq!(
        mock.calls
            .iter()
            .filter(
                |call| call["action"] == "restore-group-chat" && call["returnTo"] == "之前的会话"
            )
            .count(),
        0
    );
    assert_eq!(
        mock.calls
            .iter()
            .filter(|call| call["action"] == "open-group-chat" && call["recipient"] == "测试群")
            .count(),
        2
    );
    let last = mock
        .calls
        .iter()
        .rev()
        .find(|call| call["action"] == "send")
        .unwrap();
    assert_eq!(
        last["quote"],
        json!({
            "transcriptId":[2], "bubbleId":[5], "sender":"小周",
            "question":"@我\u{2005}新问题", "body":"【分身代答】模拟群回复"
        })
    );
    let sent: Vec<_> = mock
        .calls
        .iter()
        .filter(|call| call["action"] == "send")
        .map(|call| call["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        sent,
        [
            format!("@SZ-测试成员 {OWNER_NEEDED_REPLY}"),
            "@小周 【分身代答】模拟群回复".to_owned()
        ]
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn closed_group_recognizes_only_fresh_nickname_previews_and_verifies_the_bubble() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let configure = || {
        json!({"action":"set-auto-reply","settings":{"enabled":true,
        "contacts":[],"groups":["群"],"groupNicknames":{"群":"我的昵称"},"knowledge":["public"],
        "backgroundDrafts":true,"backgroundSend":true}})
    };
    let unexpected = |_| async { panic!("old, unrelated or superseded mention reached the model") };
    let closed = |row: &str| {
        f.mock.lock().unwrap().group_notice = Some(json!(row));
    };
    closed("群\n甲: @我的昵称 旧问题\n22:30");
    f.action(configure()).await.unwrap();
    for row in [
        "群\n甲: @我的昵称 旧问题\n昨天",
        "群\n[1条]\n@我的昵称乙 问题",
    ] {
        closed(row);
        assert!(
            !f.service
                .background_tick("owner", "persona", "群", || true, unexpected)
                .await
        );
    }
    assert!(!f
        .mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|call| call["action"] == "open-group-chat"));
    let snap = |id, text| {
        json!({"verified":true,"recipient":"群","isGroup":true,"transcriptId":[1],
        "bubbleIds":[[id]],"directions":["incoming"],"questions":[text]})
    };
    let send_text = "@甲 【分身代答】答复";
    let generate = |_| async { Ok(json!({"status":"draft","text":"【分身代答】答复"})) };
    for (id, row, question) in [
        (
            1,
            "群\n[1条]\n甲: @我的昵称 新问题\n22:32",
            "@我的昵称\u{2005}新问题",
        ),
        (2, "群\n甲: 后续问题 @我的昵称\n22:33", "后续问题 @我的昵称"),
    ] {
        closed(row);
        if id == 1 {
            f.action(configure()).await.unwrap();
            let checked = f
                .action(json!({"action":"check-group-notice","recipient":"群"}))
                .await
                .unwrap();
            assert_eq!(checked["nicknameMention"], true);
            assert!(checked["groupMentionBadge"].is_null());
        }
        {
            let mut mock = f.mock.lock().unwrap();
            mock.receipt = Some(snap(id, question));
            mock.send_receipt = Some(json!({"verified":true,"recipient":"群","text":send_text}));
        }
        assert!(
            f.service
                .background_tick("owner", "persona", "群", || true, generate)
                .await
        );
        assert_eq!(
            f.service.view("owner", "persona")["backgroundDrafts"]["群"]["status"],
            "sent"
        );
        assert!(
            !f.service
                .background_tick("owner", "persona", "群", || true, unexpected)
                .await
        );
    }
    for (text, sender, direction) in [
        ("插入的消息", "乙", "incoming"),
        ("@我的昵称 变动", "乙", "incoming"),
        ("@我的昵称 变动", "甲", "outgoing"),
    ] {
        closed("群\n甲: 普通消息");
        assert!(
            !f.service
                .background_tick("owner", "persona", "群", || true, unexpected)
                .await
        );
        closed("群\n[1条]\n甲: @我的昵称 变动");
        let mut observed = snap(3, text);
        observed["latestSender"] = json!(sender);
        observed["directions"] = json!([direction]);
        f.mock.lock().unwrap().receipt = Some(observed);
        assert!(
            !f.service
                .background_tick("owner", "persona", "群", || true, unexpected)
                .await
        );
        f.mock.lock().unwrap().group_notice =
            Some(json!({"verified":true,"recipient":"群","groupOpen":true}));
        assert!(
            !f.service
                .background_tick("owner", "persona", "群", || true, unexpected)
                .await
        );
    }
    let mock = f.mock.lock().unwrap();
    let sends: Vec<_> = mock
        .calls
        .iter()
        .filter(|p| p["action"] == "send")
        .collect();
    assert_eq!(sends.len(), 2);
    assert!(sends
        .iter()
        .all(|p| p["text"] == send_text && p["recipient"] == "群"));
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn group_reply_requires_a_sender_bound_to_the_same_incoming_bubble() {
    let question = "@我 开会啦";
    for (preview, preview_sender, replace_bubble) in [
        (question, None, false),
        ("@我 上一条通知", Some("旧发言人"), false),
        (question, Some("原发言人"), true),
    ] {
        let f = Fixture::new();
        f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
        f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
            .await
            .unwrap();
        f.action(json!({"action":"set-auto-reply","settings":{
            "enabled":true,"contacts":[],"groups":["测试群"],"knowledge":["public"],
            "backgroundDrafts":true,"backgroundSend":true
        }}))
        .await
        .unwrap();
        {
            let mut mock = f.mock.lock().unwrap();
            mock.group_notice = Some(json!({
                "verified":true,"recipient":"测试群","groupMentionBadge":1,
                "mentionPreview":preview,"mentionSender":preview_sender,"noticeKey":"new"
            }));
            mock.receipt = Some(json!({
                "verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[1],
                "bubbleIds":[[1]],"directions":["incoming"],"questions":[question]
            }));
        }
        let mock = f.mock.clone();
        f.service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |_| async move {
                    if replace_bubble {
                        let mut mock = mock.lock().unwrap();
                        let snapshot = mock.receipt.as_mut().unwrap();
                        snapshot["bubbleIds"] = json!([[2]]);
                        snapshot["latestSender"] = json!("另一位群友");
                    }
                    Ok(json!({"status":"draft","text":"【分身代答】稍后开会"}))
                },
            )
            .await;
        let view = f.service.view("owner", "persona");
        let draft = &view["backgroundDrafts"]["测试群"];
        assert_eq!(draft["status"], "draft-not-sent");
        assert!(draft["text"]
            .as_str()
            .unwrap()
            .ends_with("【分身代答】稍后开会"));
        assert!(f
            .mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .all(|call| call["action"] != "send"));
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn tray_group_mention_wakes_the_window_and_parks_it_after_the_tick() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    f.mock.lock().unwrap().group_notice = Some(json!({
        "verified":true,"recipient":"测试群","wokenFromTray":true,
        "groupMentionBadge":1,"mentionPreview":"@我 托盘里的问题","noticeKey":"tray-1"
    }));
    f.mock.lock().unwrap().receipt = Some(json!({
        "verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[1],
        "bubbleIds":[[1]],"directions":["incoming"],"questions":["@我 托盘里的问题"]
    }));
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":[],"groups":["测试群"],
        "backgroundDrafts":true,"backgroundSend":false,"knowledge":["public"]}})).await.unwrap();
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
    let calls = f.mock.lock().unwrap().calls.clone();
    assert!(calls.iter().any(|call| call["action"] == "open-group-chat"));
    assert!(calls
        .iter()
        .all(|call| call["action"] != "park-wechat-window"));
    assert!(calls
        .iter()
        .all(|call| call["action"] != "restore-group-chat"));
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[test]
fn tray_observe_script_wakes_and_parks_the_authorized_window() {
    let source = include_str!(concat!(env!("OUT_DIR"), "/wechat-window.ps1"));
    let observe = source
        .split("elseif ($request.action -eq 'observe-window')")
        .nth(1)
        .and_then(|rest| rest.split("elseif").next())
        .unwrap_or("");
    assert!(observe.contains("windowHidden"));
    assert!(!observe.contains("Enter-SendWindow"));
    assert!(source.contains("action -eq 'wake-window'"));
    assert!(source.contains("Get-HiddenWindowProbe"));
    assert!(source.contains("leftOpen"));
    assert!(!source.contains("ShowWindowAsync($handle,0)"));
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn open_group_uses_new_incoming_native_mention_without_unread_badge() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let mut snapshot = json!({"verified":true,"recipient":"群","isGroup":true,"transcriptId":[1],"latestSender":"小林",
        "bubbleIds":[[1]],"directions":["incoming"],"questions":["@我的昵称\u{2005}旧问题"]});
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(json!({"verified":true,"recipient":"群","groupOpen":true}));
        mock.receipt = Some(snapshot.clone());
        mock.send_receipt = Some(
            json!({"verified":true,"recipient":"群","text":format!("@小林 {OWNER_NEEDED_REPLY}")}),
        );
    }
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":[],"groups":["群"],
        "groupNicknames":{"群":"我的昵称"},"backgroundDrafts":true,"backgroundSend":true,"knowledge":["public"]}})).await.unwrap();
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "群",
                || true,
                |q| async move {
                    assert_eq!(q, "@我的昵称\u{2005}旧问题");
                    Ok(json!({"status":"needs-owner"}))
                }
            )
            .await
    );
    let unexpected = |_| async { panic!("Repeated messages must be ignored") };
    for (id, question) in [(2, "@其他人\u{2005}问题"), (3, "新问题 @我的昵称\u{2005}")]
    {
        snapshot["bubbleIds"]
            .as_array_mut()
            .unwrap()
            .push(json!([id]));
        snapshot["directions"]
            .as_array_mut()
            .unwrap()
            .push(json!("incoming"));
        snapshot["questions"]
            .as_array_mut()
            .unwrap()
            .push(json!(question));
        f.mock.lock().unwrap().receipt = Some(snapshot.clone());
        if id == 2 {
            assert!(
                !f.service
                    .background_tick("owner", "persona", "群", || true, unexpected)
                    .await
            );
        } else {
            f.mock.lock().unwrap().send_receipt =
                Some(json!({"verified":true,"recipient":"群","text":"@小林 【分身代答】答复"}));
            assert!(
                f.service
                    .background_tick(
                        "owner",
                        "persona",
                        "群",
                        || true,
                        |q| async move {
                            assert_eq!(q, question);
                            Ok(json!({"status":"draft","text":"【分身代答】答复"}))
                        }
                    )
                    .await
            );
        }
    }
    assert_eq!(
        f.service.view("owner", "persona")["backgroundDrafts"]["群"]["status"],
        "sent"
    );
    assert!(
        !f.service
            .background_tick("owner", "persona", "群", || true, unexpected)
            .await
    );
    assert!(!f
        .mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|p| p["action"] == "open-group-chat"));
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn group_background_reply_sends_when_mention_follows_the_question() {
    let unexpected = |_| async { panic!("A consumed group question must not be replayed") };
    for (receipt, status) in [
        (
            json!({"verified":true,"recipient":"测试群","text":"@小陈 【分身代答】放在地面上"}),
            "sent",
        ),
        (
            json!({"verified":true,"recipient":"测试群","text":"【分身代答】放在地面上","quotedBubbleId":[9]}),
            "sent",
        ),
        (
            json!({"verified":true,"recipient":"测试群","text":"【分身代答】放在地面上","quotedBubbleId":[8]}),
            "send-unverified",
        ),
        (
            json!({"verified":true,"recipient":"测试群","text":"【分身代答】放在地面上"}),
            "send-unverified",
        ),
        (json!({"verified":false,"notSent":true}), "draft-not-sent"),
        (Value::Null, "draft-error"),
    ] {
        let f = Fixture::new();
        f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
        f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
            .await
            .unwrap();
        f.mock.lock().unwrap().group_notice = Some(json!({"verified":true,"recipient":"测试群"}));
        f.action(json!({"action":"set-auto-reply","settings":{
            "enabled":true,"contacts":[],"groups":["测试群"],"knowledge":["public"],
            "backgroundDrafts":true,"backgroundSend":true,"stopAfterSend":true
        }}))
        .await
        .unwrap();
        {
            let mut mock = f.mock.lock().unwrap();
            mock.group_notice = Some(json!({
                "verified":true,"recipient":"测试群","groupMentionBadge":1,
                "mentionPreview":"方块怎么放置？","noticeKey":"row-1"
            }));
            mock.receipt = Some(json!({
                "verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[9],"latestSender":"小陈",
                "bubbleIds":[[9]],"directions":["incoming"],
                "questions":["方块怎么放置？\u{2005}@独角戏"]
            }));
            mock.send_receipt = Some(receipt);
        }
        assert!(
            f.service
                .background_tick(
                    "owner",
                    "persona",
                    "测试群",
                    || true,
                    |question| async move {
                        assert_eq!(question, "方块怎么放置？\u{2005}@独角戏");
                        if status == "draft-error" {
                            return Err(PersonaError::bad("模型暂时无法连接"));
                        }
                        Ok(json!({"status":"draft","text":"【分身代答】放在地面上"}))
                    }
                )
                .await
        );
        assert_eq!(
            f.service.view("owner", "persona")["backgroundDrafts"]["测试群"]["status"],
            status
        );
        assert!(
            !f.service
                .background_tick("owner", "persona", "测试群", || true, unexpected)
                .await
        );
        assert_eq!(
            f.mock
                .lock()
                .unwrap()
                .calls
                .iter()
                .filter(|call| call["action"] == "send")
                .count(),
            usize::from(status != "draft-error")
        );
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn group_background_reply_answers_mention_already_visible_when_rules_are_saved() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    f.mock.lock().unwrap().group_notice = Some(json!({
        "verified":true,"recipient":"测试群","groupOpen":true,"groupMentionBadge":1,
        "mentionPreview":"今天星期几","noticeKey":"row-now"
    }));
    f.mock.lock().unwrap().receipt = Some(json!({
        "verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[1],"latestSender":"小陈",
        "bubbleIds":[[1]],"directions":["incoming"],
        "questions":["@独角戏\u{2005}今天星期几"]
    }));
    f.action(json!({"action":"set-auto-reply","settings":{
        "enabled":true,"contacts":[],"groups":["测试群"],
        "groupNicknames":{"测试群":"独角戏"},"knowledge":["public"],
        "backgroundDrafts":true,"backgroundSend":true,"stopAfterSend":true
    }}))
    .await
    .unwrap();
    assert!(f.service.view("owner", "persona")["backgroundDrafts"]
        .get("测试群")
        .is_none());
    f.mock.lock().unwrap().send_receipt =
        Some(json!({"verified":true,"recipient":"测试群","text":"@小陈 【分身代答】星期二"}));
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |question| async move {
                    assert_eq!(question, "@独角戏\u{2005}今天星期几");
                    Ok(json!({"status":"draft","text":"【分身代答】星期二"}))
                }
            )
            .await
    );
    assert_eq!(
        f.service.view("owner", "persona")["backgroundDrafts"]["测试群"]["status"],
        "sent"
    );
}

