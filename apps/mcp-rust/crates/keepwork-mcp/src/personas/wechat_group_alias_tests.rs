use super::*;

#[tokio::test]
async fn settings_validate_aliases_and_distinguish_legacy_edits_from_clearing() {
    let f = Fixture::new();
    let connected = f.connect().await;
    assert_eq!(connected["windowsGroupAliasesVersion"], 1);
    let legacy = json!({"action":"set-auto-reply","settings":{
        "enabled":true,"contacts":[],"groups":["项目群"]
    }});
    let set = |names: Value| {
        let mut request = legacy.clone();
        request["settings"]["groupAliases"] = names;
        request
    };
    let names = json!(["王老师", "小王"]);
    let saved = f.action(set(names.clone())).await.unwrap();
    assert_eq!(saved["autoReply"]["groupAliases"], names);
    for invalid in [
        json!("小王"),
        json!(["王老师", "王老师"]),
        json!([" "]),
        json!(["小\n王"]),
        json!(["王".repeat(101)]),
        json!((0..51).map(|i| format!("王{i}")).collect::<Vec<_>>()),
    ] {
        assert!(f.action(set(invalid)).await.is_err());
    }
    assert_eq!(
        f.action(legacy.clone()).await.unwrap()["autoReply"]["groupAliases"],
        names
    );
    let cleared = f.action(set(json!([]))).await.unwrap();
    let aliases = &cleared["autoReply"]["groupAliases"];
    assert!(aliases.is_null() || aliases == &json!([]));
}

const ANSWER: &str = "【分身代答】答复";

async fn configured(notice: Value, names: Value) -> Fixture {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(notice);
        mock.receipt = Some(snapshot(1, "王老师，旧问题"));
        mock.send_receipt =
            Some(json!({"verified":true,"recipient":"项目群","text":format!("@甲 {ANSWER}")}));
    }
    f.action(json!({"action":"set-auto-reply","settings":{
        "enabled":true,"contacts":[],"groups":["项目群"],"groupAliases":names,
        "backgroundDrafts":true,"backgroundSend":true,"knowledge":["public"]
    }}))
    .await
    .unwrap();
    f
}

fn snapshot(id: i32, text: &str) -> Value {
    json!({"verified":true,"recipient":"项目群","isGroup":true,"transcriptId":[1],
        "latestSender":"甲","bubbleIds":[[id]],"directions":["incoming"],"questions":[text]})
}

async fn expect_silent(f: &Fixture, group: &str) {
    assert!(
        !f.service
            .background_tick(
                "owner",
                "persona",
                group,
                || true,
                |_| async { panic!("ignored message reached the model") }
            )
            .await
    );
}

async fn expect_reply(f: &Fixture, text: &str) {
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "项目群",
                || true,
                |question| async move {
                    assert_eq!(question, text);
                    Ok(json!({"status":"draft","text":ANSWER}))
                }
            )
            .await
    );
    assert_eq!(
        f.service.view("owner", "persona")["backgroundDrafts"]["项目群"]["status"],
        "sent"
    );
    expect_silent(f, "项目群").await;
}

#[tokio::test]
async fn open_group_checks_only_new_incoming_body_without_a_nickname_or_badge() {
    let notice = json!({"verified":true,"recipient":"项目群","groupOpen":true});
    let f = configured(notice, json!(["王老师", "小王"])).await;
    expect_silent(&f, "项目群").await;
    let mut snap = f.mock.lock().unwrap().receipt.clone().unwrap();
    for (id, text, direction, reply) in [
        (2, "普通消息", "incoming", false),
        (
            3,
            "请看\n引用 王老师 的消息 : 小王，旧问题",
            "incoming",
            false,
        ),
        (4, "王老师，自己发送", "outgoing", false),
        (5, "小王，这个做好了吗？", "incoming", true),
        (6, "请帮忙看一下，王老师", "incoming", true),
    ] {
        snap["bubbleIds"].as_array_mut().unwrap().push(json!([id]));
        snap["directions"]
            .as_array_mut()
            .unwrap()
            .push(json!(direction));
        snap["questions"].as_array_mut().unwrap().push(json!(text));
        f.mock.lock().unwrap().receipt = Some(snap.clone());
        if reply {
            expect_reply(&f, text).await;
        } else {
            expect_silent(&f, "项目群").await;
        }
    }
    let mock = f.mock.lock().unwrap();
    assert!(!mock.calls.iter().any(|p| p["action"] == "open-group-chat"));
    let targets: Vec<_> = mock
        .calls
        .iter()
        .filter(|p| p["action"] == "send")
        .map(|p| p["quote"]["bubbleId"].clone())
        .collect();
    assert_eq!(targets, [json!([5]), json!([6])]);
}

#[tokio::test]
async fn open_group_quotes_the_alias_bubble_before_another_senders_message_in_the_same_poll() {
    let notice = json!({"verified":true,"recipient":"项目群","groupOpen":true});
    let f = configured(notice, json!(["老王"])).await;
    expect_silent(&f, "项目群").await;

    let question = "老王 今天星期几";
    f.mock.lock().unwrap().receipt = Some(burst());
    f.mock.lock().unwrap().send_receipt = Some(native_receipt());
    // The helper also polls the same transcript again and rejects a second draft.
    expect_reply(&f, question).await;
    let mock = f.mock.lock().unwrap();
    let sends: Vec<_> = mock
        .calls
        .iter()
        .filter(|p| p["action"] == "send")
        .collect();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0]["recipient"], "项目群");
    assert_eq!(sends[0]["text"], ANSWER);
    assert!(sends[0]["quote"]["sender"].is_null());
    assert_eq!(sends[0]["quote"]["requireNative"], true);
    assert_eq!(sends[0]["quote"]["tailBubbleId"], json!([3]));
    assert_eq!(sends[0]["quote"]["bubbleId"], json!([2]));
    assert_eq!(sends[0]["quote"]["question"], question);
}

fn burst() -> Value {
    json!({"verified":true,"recipient":"项目群","isGroup":true,"transcriptId":[1],
        "latestSender":"乙","bubbleIds":[[1],[2],[3]],"directions":["incoming","incoming","incoming"],
        "questions":["旧问题","老王 今天星期几","今天什么时候下班？"]})
}

fn native_receipt() -> Value {
    json!({"verified":true,"recipient":"项目群","text":ANSWER,"quotedBubbleId":[2],"quotedSender":"甲"})
}

#[tokio::test]
async fn covered_burst_rechecks_the_same_incoming_alias_and_ignores_own_or_changed_text() {
    for change in [
        "none",
        "self",
        "changed",
        "owner-replied",
        "unreadable",
        "other-list",
    ] {
        let notice = json!({"verified":true,"recipient":"项目群","groupOpen":true,
            "quoteCandidate":{"sender":"乙","text":"今天什么时候下班？"}});
        let f = configured(notice, json!(["老王"])).await;
        let mut hidden = burst();
        hidden["directions"] = json!([null, null, null]);
        let mut visible = burst();
        match change {
            "self" => visible["directions"][1] = json!("outgoing"),
            "changed" => visible["questions"][1] = json!("老王 其他问题"),
            "owner-replied" => visible["directions"][2] = json!("outgoing"),
            "unreadable" => visible["directions"][1] = Value::Null,
            "other-list" => visible["transcriptId"] = json!([9]),
            _ => {}
        }
        {
            let mut mock = f.mock.lock().unwrap();
            mock.receipt = Some(hidden);
            mock.after_focus = Some(visible);
            mock.send_receipt = Some(native_receipt());
        }
        if change == "none" {
            expect_reply(&f, "老王 今天星期几").await;
        } else {
            expect_silent(&f, "项目群").await;
        }
        let mock = f.mock.lock().unwrap();
        assert_eq!(
            mock.calls
                .iter()
                .filter(|c| c["action"] == "open-group-chat" && c["ifCurrent"] == "项目群")
                .count(),
            1
        );
        assert_eq!(
            mock.calls.iter().filter(|c| c["action"] == "send").count(),
            usize::from(change == "none")
        );
    }
}

#[tokio::test]
async fn a_newer_message_during_generation_must_not_inherit_the_mention() {
    for change in ["none", "own", "lost", "changed", "missing-receipt"] {
        let f = configured(
            json!({"verified":true,"recipient":"项目群","groupOpen":true}),
            json!(["老王"]),
        )
        .await;
        let mut first = burst();
        for k in ["bubbleIds", "directions", "questions"] {
            first[k].as_array_mut().unwrap().pop();
        }
        first["latestSender"] = json!("甲");
        f.mock.lock().unwrap().receipt = Some(first);
        assert!(
            f.service
                .background_tick(
                    "owner",
                    "persona",
                    "项目群",
                    || true,
                    |q| {
                        assert_eq!(q, "老王 今天星期几");
                        let mut now = burst();
                        match change {
                            "own" => now["directions"][2] = json!("outgoing"),
                            "lost" => now["bubbleIds"][1] = json!([9]),
                            "changed" => now["questions"][1] = json!("老王 再问一个"),
                            _ => {}
                        }
                        let mut mock = f.mock.lock().unwrap();
                        mock.receipt = Some(now);
                        mock.send_receipt = Some(if change == "missing-receipt" {
                            json!({"verified":true,"recipient":"项目群","text":ANSWER})
                        } else {
                            native_receipt()
                        });
                        async { Ok(json!({"status":"draft","text":ANSWER})) }
                    }
                )
                .await
        );
        let status = match change {
            "none" => "sent",
            "missing-receipt" => "send-unverified",
            _ => "draft-not-sent",
        };
        assert_eq!(
            f.service.view("owner", "persona")["backgroundDrafts"]["项目群"]["status"],
            status
        );
        let mock = f.mock.lock().unwrap();
        let packets: Vec<_> = mock
            .calls
            .iter()
            .filter(|c| c["action"] == "send")
            .collect();
        assert_eq!(packets.len(), usize::from(status != "draft-not-sent"));
        for packet in packets {
            assert_eq!(packet["quote"]["requireNative"], true);
            assert_eq!(packet["quote"]["sender"], "甲");
            assert_eq!(packet["quote"]["bubbleId"], json!([2]));
        }
    }
}

#[tokio::test]
async fn closed_group_needs_a_verified_unread_range_for_an_earlier_alias() {
    for (row, answer) in [
        ("项目群\n甲: 旧问题", true),
        ("项目群\n甲: 另一个起点", false),
        ("项目群\n[1条]\n甲: 老王 今天星期几", false),
    ] {
        let f = configured(json!(row), json!(["老王"])).await;
        {
            let mut mock = f.mock.lock().unwrap();
            mock.group_notice = Some(json!("项目群\n[2条]\n乙: 今天什么时候下班？"));
            mock.receipt = Some(burst());
            mock.send_receipt = Some(native_receipt());
        }
        if answer {
            expect_reply(&f, "老王 今天星期几").await;
        } else {
            expect_silent(&f, "项目群").await;
        }
    }
}

#[tokio::test]
async fn aliases_coexist_with_group_nicknames_and_are_checked_again_before_send() {
    let notice = json!({"verified":true,"recipient":"项目群","groupOpen":true});
    let f = configured(notice, json!(["小王"])).await;
    let mut settings = f.service.view("owner", "persona")["autoReply"].clone();
    settings["groupNicknames"] = json!({"项目群":"王老师"});
    f.action(json!({"action":"set-auto-reply","settings":settings}))
        .await
        .unwrap();
    let mut snap = f.mock.lock().unwrap().receipt.clone().unwrap();
    for (id, raw, body) in [
        (2, "@王老师 你好", "@王老师 你好"),
        (3, "几点？\n引用 王老师 的消息 : 开会", "几点？"),
        (4, "你好，小王", "你好，小王"),
        (5, "小王，几点？", "小王，几点？"),
    ] {
        snap["bubbleIds"].as_array_mut().unwrap().push(json!([id]));
        snap["directions"]
            .as_array_mut()
            .unwrap()
            .push(json!("incoming"));
        snap["questions"].as_array_mut().unwrap().push(json!(raw));
        f.mock.lock().unwrap().receipt = Some(snap.clone());
        if id < 5 {
            expect_reply(&f, body).await;
        } else {
            // A newer bubble with the same text cannot inherit permission to send.
            assert!(
                f.service
                    .background_tick(
                        "owner",
                        "persona",
                        "项目群",
                        || true,
                        |question| {
                            assert_eq!(question, body);
                            f.mock.lock().unwrap().receipt = Some(snapshot(6, body));
                            async { Ok(json!({"status":"draft","text":ANSWER})) }
                        }
                    )
                    .await
            );
            assert_eq!(
                f.service.view("owner", "persona")["backgroundDrafts"]["项目群"]["status"],
                "draft-not-sent"
            );
        }
    }
    let mock = f.mock.lock().unwrap();
    assert_eq!(
        mock.calls.iter().filter(|p| p["action"] == "send").count(),
        3
    );
}

#[tokio::test]
async fn closed_group_binds_alias_preview_to_selected_group_sender_and_bubble() {
    let f = configured(
        json!("项目群\n[1条]\n甲: 王老师，旧问题"),
        json!(["王老师"]),
    )
    .await;
    expect_silent(&f, "项目群").await;
    for row in [
        "项目群\n[1条]\n王老师: 普通消息",
        "项目群副本\n[1条]\n甲: 王老师，请看",
    ] {
        f.mock.lock().unwrap().group_notice = Some(json!(row));
        expect_silent(&f, "项目群").await;
    }
    assert!(!f
        .mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|p| p["action"] == "open-group-chat"));
    let question = "王老师，请看";
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(json!("项目群\n[1条]\n甲: 王老师，请看"));
        mock.receipt = Some(snapshot(2, question));
    }
    expect_silent(&f, "其他群").await;
    expect_reply(&f, question).await;
    let mut changed = snapshot(3, "王老师，另一个问题");
    changed["latestSender"] = json!("乙");
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(json!("项目群\n[1条]\n甲: 王老师，另一个问题"));
        mock.receipt = Some(changed);
    }
    expect_silent(&f, "项目群").await;
    let mock = f.mock.lock().unwrap();
    let sends: Vec<_> = mock
        .calls
        .iter()
        .filter(|p| p["action"] == "send")
        .collect();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0]["recipient"], "项目群");
    assert_eq!(sends[0]["quote"]["sender"], "甲");
    assert_eq!(sends[0]["quote"]["question"], question);
}

#[tokio::test]
async fn empty_aliases_do_not_turn_ordinary_previews_into_questions() {
    let f = configured(json!("项目群\n甲: 旧问题"), json!([])).await;
    f.mock.lock().unwrap().group_notice = Some(json!("项目群\n[1条]\n甲: 王老师，请看"));
    expect_silent(&f, "项目群").await;
    assert!(!f
        .mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|p| p["action"] == "open-group-chat"));
}
