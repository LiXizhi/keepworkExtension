#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_two_private_contacts_receive_separate_replies_without_replaying_history() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let configure = |contacts: Value| json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":contacts,"groups":[],"knowledge":["public"],"backgroundDrafts":true,"backgroundSend":true}});
    let transcript = |name: &str, ids: Value, questions: Value, directions: Value| json!({"verified":true,"recipient":name,"transcriptId":[1],"bubbleIds":ids,"directions":directions,"questions":questions});
    let state = |a: &str, b: &str, opened: &str, snap: Value, unread: bool| json!({"verified":true,"opened":opened,"rows":{"甲":{"preview":a,"unread":false},"乙":{"preview":b,"unread":unread}},"snapshot":snap});
    let a0 = transcript("甲", json!([[1]]), json!(["旧甲"]), json!(["incoming"]));
    f.mock.lock().unwrap().private_state = Some(state("旧甲", "旧乙", "甲", a0, false));
    f.action(configure(json!(["甲"]))).await.unwrap();
    f.action(configure(json!(["甲", "乙"]))).await.unwrap();
    assert_eq!(f.service.background_targets().unwrap().2, ["甲", "乙"]);
    let never =
        |_| async { panic!("history, mismatch or a repeated observation should not generate") };
    assert!(
        !f.service
            .background_tick("owner", "persona", "乙", || true, never)
            .await
    );
    assert!(!f
        .mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|p| p["action"] == "open-private-chat"));

    // A burst from the second person changes the preview before any transcript for B exists.
    // The old chat can still be rendered immediately after the click.
    {
        let mut m = f.mock.lock().unwrap();
        m.private_state = Some(state("旧甲", "乙的第二条", "甲", Value::Null, false));
        m.receipt = Some(transcript(
            "甲",
            json!([[1]]),
            json!(["乙的第二条"]),
            json!(["incoming"]),
        ));
    }
    assert!(
        !f.service
            .background_tick("owner", "persona", "乙", || true, never)
            .await
    );
    let b1 = transcript(
        "乙",
        json!([[10], [11]]),
        json!(["乙的第一条", "乙的第二条"]),
        json!(["incoming", "incoming"]),
    );
    {
        let mut m = f.mock.lock().unwrap();
        m.private_state = Some(state("旧甲", "乙的第二条", "乙", b1.clone(), false));
        m.receipt = Some(b1);
        m.send_receipt = Some(json!({"verified":true,"recipient":"乙","text":"答乙"}));
    }
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "乙",
                || true,
                |q| async move {
                    assert_eq!(q, "乙的第二条");
                    Ok(json!({"status":"draft","text":"答乙"}))
                }
            )
            .await
    );
    assert!(
        !f.service
            .background_tick("owner", "persona", "乙", || true, never)
            .await
    );
    {
        let mut m = f.mock.lock().unwrap();
        m.private_state = Some(state("甲的新问题", "乙的第二条", "乙", Value::Null, false));
        m.receipt = Some(transcript(
            "甲",
            json!([[1], [2]]),
            json!(["旧甲", "甲的新问题"]),
            json!(["incoming", "incoming"]),
        ));
        m.send_receipt = Some(json!({"verified":true,"recipient":"甲","text":"答甲"}));
    }
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "甲",
                || true,
                |q| async move {
                    assert_eq!(q, "甲的新问题");
                    Ok(json!({"status":"draft","text":"答甲"}))
                }
            )
            .await
    );
    let calls = &f.mock.lock().unwrap().calls;
    let sends: Vec<_> = calls
        .iter()
        .filter(|p| p["action"] == "send")
        .map(|p| (&p["recipient"], &p["text"]))
        .collect();
    assert_eq!(
        sends,
        vec![
            (&json!("乙"), &json!("答乙")),
            (&json!("甲"), &json!("答甲"))
        ]
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_private_unread_requires_latest_verified_incoming_text() {
    for (direction, text, group, generate) in [
        (Some("incoming"), "不同正文", false, false),
        (Some("outgoing"), "新问题", false, false),
        (None, "新问题", false, false),
        (Some("incoming"), "新问题", true, false),
        (Some("incoming"), "新问题", false, true),
    ] {
        let f = Fixture::new();
        f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
        f.action(json!({"action":"connect-windows","chatReadVersion":1}))
            .await
            .unwrap();
        f.mock.lock().unwrap().private_state = Some(
            json!({"verified":true,"opened":null,"rows":{"乙":{"unread":true,"preview":"新问题"}}}),
        );
        f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":["乙"],"groups":[],"knowledge":["public"],"backgroundDrafts":true}})).await.unwrap();
        let snap = json!({"verified":true,"recipient":"乙","transcriptId":[1],"bubbleIds":[[1]],"directions":[direction],"questions":[text],"isGroup":group});
        f.mock.lock().unwrap().receipt = Some(snap);
        assert_eq!(
            f.service
                .background_tick(
                    "owner",
                    "persona",
                    "乙",
                    || true,
                    |q| async move {
                        assert!(generate);
                        assert_eq!(q, "新问题");
                        Ok(json!({"status":"draft","text":"草稿"}))
                    }
                )
                .await,
            generate
        );
        assert!(!f
            .mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|p| p["action"] == "send"));
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn open_private_chat_answers_a_new_line_without_a_fresh_row() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let old = json!({"verified":true,"recipient":"甲","transcriptId":[9],"bubbleIds":[[1]],"directions":["incoming"],"questions":["旧问题"],"isGroup":false});
    f.mock.lock().unwrap().private_state = Some(json!({
        "verified": true,
        "opened": "甲",
        "rows": {"甲": {"preview": "旧问题", "unread": false}},
        "snapshot": old
    }));
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":["甲"],"groups":[],"knowledge":["public"],"backgroundDrafts":true,"backgroundSend":true}})).await.unwrap();
    let snap = json!({"verified":true,"recipient":"甲","transcriptId":[10],"bubbleIds":[[8]],"directions":[null],"questions":["你叫什么名字？"],"isGroup":false});
    {
        let mut m = f.mock.lock().unwrap();
        m.private_state = Some(json!({
            "verified": true,
            "opened": "甲",
            "rows": {"甲": {"preview": "旧问题", "unread": false}},
            "snapshot": snap
        }));
        m.send_receipt = Some(json!({"verified":true,"recipient":"甲","text":"答"}));
    }
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "甲",
                || true,
                |q| async move {
                    assert_eq!(q, "你叫什么名字？");
                    Ok(json!({"status":"draft","text":"答"}))
                }
            )
            .await
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_private_contact_bumped_to_the_top_is_not_swallowed_as_history() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let transcript = |name: &str, text: &str| json!({"verified":true,"recipient":name,"transcriptId":[1],"bubbleIds":[[1]],"directions":["incoming"],"questions":[text],"isGroup":false});
    f.mock.lock().unwrap().private_state = Some(json!({
        "verified": true,
        "opened": "甲",
        "rows": {"甲": {"preview": "旧甲", "unread": false, "nearTop": true}},
        "snapshot": transcript("甲", "旧甲")
    }));
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":["甲","乙"],"groups":[],"knowledge":["public"],"backgroundDrafts":true,"backgroundSend":true}})).await.unwrap();
    let never = |_| async { panic!("a lower or already seen private row must not generate") };
    assert!(
        !f.service
            .background_tick("owner", "persona", "乙", || true, never)
            .await
    );

    let snap = transcript("乙", "新问题");
    {
        let mut m = f.mock.lock().unwrap();
        m.private_state = Some(json!({
            "verified": true,
            "opened": null,
            "rows": {"乙": {"preview": "新问题", "unread": false, "nearTop": true}}
        }));
        m.receipt = Some(snap);
        m.send_receipt = Some(json!({"verified":true,"recipient":"乙","text":"答乙"}));
    }
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "乙",
                || true,
                |q| async move {
                    assert_eq!(q, "新问题");
                    Ok(json!({"status":"draft","text":"答乙"}))
                }
            )
            .await
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_private_contact_revealed_below_the_top_is_not_replayed() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1}))
        .await
        .unwrap();
    f.mock.lock().unwrap().private_state = Some(json!({
        "verified": true,
        "opened": null,
        "rows": {"甲": {"preview": "旧甲", "unread": false, "nearTop": true}}
    }));
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":["甲","乙"],"groups":[],"knowledge":["public"],"backgroundDrafts":true}})).await.unwrap();
    f.mock.lock().unwrap().private_state = Some(json!({
        "verified": true,
        "opened": null,
        "rows": {"乙": {"preview": "旧乙", "unread": false, "nearTop": false}}
    }));
    let never = |_| async { panic!("scrolling an old private row into view must not generate") };
    assert!(
        !f.service
            .background_tick("owner", "persona", "乙", || true, never)
            .await
    );
}

