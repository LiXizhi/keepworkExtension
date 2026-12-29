#[cfg(all(windows, not(target_vendor = "win7")))]
#[test]
fn wechat_group_quote_only_uses_the_direct_author_or_new_mention() {
    for (raw, expected) in [
        ("你好", false),
        ("你真棒啊\n引用 独角戏 的消息 : 我手动发的", true),
        (
            "你真棒啊\r\n引用 独角戏 的消息 : 【分身代答】活动模型",
            true,
        ),
        (
            "你真棒啊\n引用 独角戏乙 的消息 : 【分身代答】@独角戏 旧问题",
            false,
        ),
        ("引用 独角戏 的消息 : 我手动发的", false),
        ("@独角戏 你真棒啊\n引用 乙 的消息 : 旧文", true),
        (
            "你真棒啊\n引用 乙 的消息 : 旧文\n引用 独角戏 的消息 : 另一个问题",
            false,
        ),
        ("你好\n引用 独角戏 的消息 : ", false),
        ("你好\n引用 @独角戏 错误格式", false),
    ] {
        assert_eq!(
            GroupMessage::parse(raw).is_some_and(|m| m.addressed_to(Some("独角戏"), 0)),
            expected
        );
    }
    let m = GroupMessage::parse("你真棒啊\n引用 独角戏 的消息 : @独角戏 旧问题").unwrap();
    assert!(!m.addressed_to(None, 0));
    assert!(!m.addressed_to(None, 1));
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_open_group_quotes_bind_the_original_context_and_the_new_reply_target() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let mut snap = json!({"verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[77],
        "latestSender":"甲","bubbleIds":[[1]],"directions":["incoming"],
        "questions":["启动前的旧消息\n引用 独角戏 的消息 : 原文"]});
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(json!({"verified":true,"recipient":"测试群","groupOpen":true}));
        mock.receipt = Some(snap.clone());
    }
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":[],"groups":["测试群"],
        "groupNicknames":{"测试群":"独角戏"},"backgroundDrafts":true,"backgroundSend":true,"knowledge":["public"]}})).await.unwrap();
    let unexpected = |_| async { panic!("unaddressed, historical or duplicate message") };
    assert!(
        !f.service
            .background_tick("owner", "persona", "测试群", || true, unexpected)
            .await
    );
    for (id, sender, body, author, context, reply) in [
        (
            2,
            "甲",
            "普通消息",
            "乙",
            "【分身代答】@独角戏 旧问题",
            false,
        ),
        (
            3,
            "乙",
            "你真棒啊",
            "独角戏",
            "【分身代答】Live Model (活动模型)",
            true,
        ),
        (4, "甲", "它怎么用", "独角戏", "活动模型", true),
        (5, "甲", "它怎么用", "独角戏", "机关", true),
        (6, "乙", "@独角戏 好啊", "独角戏", "原文", true),
        (7, "乙", "它怎么用", "独角戏", "待撤回", true),
        (8, "独角戏", "自己发的", "独角戏", "原文", false),
    ] {
        let raw = format!("{body}\n引用 {author} 的消息 : {context}");
        snap["latestSender"] = json!(sender);
        snap["bubbleIds"].as_array_mut().unwrap().push(json!([id]));
        snap["questions"].as_array_mut().unwrap().push(json!(raw));
        snap["directions"]
            .as_array_mut()
            .unwrap()
            .push(json!(if id == 8 { "outgoing" } else { "incoming" }));
        {
            let mut mock = f.mock.lock().unwrap();
            mock.receipt = Some(snap.clone());
            mock.send_receipt = Some(
                json!({"verified":true,"recipient":"测试群","text":"【分身代答】答复","quotedBubbleId":[id]}),
            );
        }
        let fixture = &f;
        let result = f
            .service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |question| async move {
                    assert!(reply);
                    assert_eq!(question, body);
                    let inputs = fixture
                        .service
                        .draft_inputs("owner", "persona", "测试群", true)
                        .unwrap();
                    assert_eq!(
                        inputs.quoted_context,
                        Some(json!({"author":author,"text":context}))
                    );
                    if id == 7 {
                        // Same bubble ID and same body, but a revoked/changed reference.
                        let mut mock = fixture.mock.lock().unwrap();
                        mock.receipt.as_mut().unwrap()["questions"][6] =
                            json!("它怎么用\n引用 独角戏 的消息 : 已撤回");
                    }
                    Ok(json!({"status":"draft","text":"【分身代答】答复"}))
                },
            )
            .await;
        assert_eq!(result, reply);
        assert!(
            !f.service
                .background_tick("owner", "persona", "测试群", || true, unexpected)
                .await
        );
        let mock = f.mock.lock().unwrap();
        let sent = mock
            .calls
            .iter()
            .find(|p| p["action"] == "send" && p["quote"]["bubbleId"] == json!([id]));
        if reply && id != 7 {
            let packet = sent.unwrap();
            assert_eq!(packet["quote"]["rawBubbleText"], raw);
            assert_eq!(packet["quote"]["sender"], sender);
            assert_eq!(packet["quote"]["question"], body);
        } else {
            assert!(sent.is_none());
        }
    }
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|p| p["action"] == "send")
            .count(),
        4
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_closed_group_checks_fresh_quotes_after_tray_wake_once() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    f.mock.lock().unwrap().group_notice = Some(json!("群\n[1条]\n甲: 原先的引用"));
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":[],"groups":["群"],
        "groupNicknames":{"群":"独角戏"},"backgroundDrafts":true,"backgroundSend":true,"knowledge":["public"]}})).await.unwrap();
    let unexpected = |_| async { panic!("old quote, ordinary line or uncertain send replayed") };
    assert!(
        !f.service
            .background_tick("owner", "persona", "群", || true, unexpected)
            .await
    );
    {
        let mut mock = f.mock.lock().unwrap();
        mock.hidden_probe = Some(json!({"verified":false,"windowHidden":true,"title":"微信",
            "notifications":[{"conversation":"群","kind":"group","mention":"unknown","key":"new-quote"}]}));
        mock.group_notice = Some(json!("群\n[2条]\n甲: 你真棒啊"));
        mock.receipt = Some(
            json!({"verified":true,"recipient":"群","isGroup":true,"transcriptId":[1],
            "bubbleIds":[[1],[2]],"directions":["incoming","incoming"],"questions":["普通文字","你真棒啊\n引用 独角戏 的消息 : 【分身代答】活动模型"]}),
        );
        mock.send_receipt = Some(json!({"verified":false}));
    }
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "群",
                || true,
                |question| async move {
                    assert_eq!(question, "你真棒啊");
                    Ok(json!({"status":"draft","text":"【分身代答】谢谢夸奖！😊"}))
                }
            )
            .await
    );
    assert_eq!(
        f.service.view("owner", "persona")["backgroundDrafts"]["群"]["status"],
        "send-unverified"
    );
    assert!(
        !f.service
            .background_tick("owner", "persona", "群", || true, unexpected)
            .await
    );
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(json!("群\n[1条]\n甲: 闲聊"));
        mock.receipt = Some(
            json!({"verified":true,"recipient":"群","isGroup":true,"transcriptId":[1],
            "bubbleIds":[[3]],"directions":["incoming"],"questions":["闲聊"]}),
        );
    }
    assert!(
        !f.service
            .background_tick("owner", "persona", "群", || true, unexpected)
            .await
    );
    let mock = f.mock.lock().unwrap();
    for (action, count) in [("wake-window", 1), ("open-group-chat", 2), ("send", 1)] {
        assert_eq!(
            mock.calls.iter().filter(|p| p["action"] == action).count(),
            count
        );
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
async fn open_group_after_long_answer() -> Fixture {
    let f = Fixture::new();
    {
        let mut mock = f.mock.lock().unwrap();
        mock.selection["chatReadVersion"] = json!(1);
        mock.group_notice = Some(
            json!({"verified":true,"recipient":"测试群","groupOpen":true,
            "quoteCandidate":{"sender":"甲","text":"然后要怎么控制"}}),
        );
        mock.receipt = Some(
            json!({"verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[77],
            "latestSender":"甲","bubbleIds":[[1]],"directions":["incoming"],
            "questions":["然后要怎么控制\n引用 独角戏 的消息 : 活动模型"]}),
        );
    }
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":[],"groups":["测试群"],
        "groupNicknames":{"测试群":"独角戏"},"backgroundDrafts":true,"backgroundSend":true,"knowledge":["public"]}})).await.unwrap();
    assert_eq!(
        f.service.focused_group("owner", "persona").as_deref(),
        Some("测试群")
    );
    let raw = format!(
        "好棒啊，这些都知道\n引用 独角戏 的消息 : 【分身代答】{}",
        "活动模型".repeat(70)
    );
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice.as_mut().unwrap()["quoteCandidate"] =
            json!({"sender":"乙","text":"好棒啊，这些都知道"});
        mock.receipt = Some(
            json!({"verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[77],
            "latestSender":"乙","bubbleIds":[[2],[3]],"directions":[null,"incoming"],
            "questions":[null,raw]}),
        );
        mock.send_receipt = Some(
            json!({"verified":true,"recipient":"测试群","text":"【分身代答】谢谢夸奖！😊","quotedBubbleId":[3]}),
        );
    }
    f
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_open_group_long_reply_handles_rebuilt_list_and_delayed_sender_once() {
    for overlap in [true, false] {
        let f = open_group_after_long_answer().await;
        let unexpected = |_| async { panic!("unverified or repeated quote") };
        {
            let mut mock = f.mock.lock().unwrap();
            let snap = mock.receipt.as_mut().unwrap();
            if overlap {
                snap["bubbleIds"] = json!([[1], [2], [3]]);
                snap["directions"] = json!(["incoming", null, "incoming"]);
                snap["questions"]
                    .as_array_mut()
                    .unwrap()
                    .insert(0, json!("上一条"));
            }
            snap["latestSender"] = Value::Null;
        }
        assert!(
            !f.service
                .background_tick("owner", "persona", "测试群", || true, unexpected)
                .await
        );
        f.mock.lock().unwrap().receipt.as_mut().unwrap()["latestSender"] = json!("乙");
        assert!(
            f.service
                .background_tick(
                    "owner",
                    "persona",
                    "测试群",
                    || true,
                    |q| async move {
                        assert_eq!(q, "好棒啊，这些都知道");
                        Ok(json!({"status":"draft","text":"【分身代答】谢谢夸奖！😊"}))
                    }
                )
                .await
        );
        {
            let mut mock = f.mock.lock().unwrap();
            let packet = mock.calls.iter().find(|c| c["action"] == "send").unwrap();
            assert_eq!(packet["quote"]["bubbleId"], json!([3]));
            assert_eq!(packet["quote"]["sender"], "乙");
            let snap = mock.receipt.as_mut().unwrap();
            snap["transcriptId"] = json!([88]);
            snap["bubbleIds"] = if overlap {
                json!([[4], [5], [6]])
            } else {
                json!([[5], [6]])
            };
        }
        assert!(
            !f.service
                .background_tick("owner", "persona", "测试群", || true, unexpected)
                .await
        );
        f.mock.lock().unwrap().group_notice.as_mut().unwrap()["groupOpen"] = json!(false);
        assert!(
            !f.service
                .background_tick("owner", "persona", "测试群", || true, unexpected)
                .await
        );
        assert!(f.service.focused_group("owner", "persona").is_none());
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_open_group_covered_quote_requires_same_visible_incoming_bubble() {
    for change in [
        "none",
        "sender",
        "id",
        "quote",
        "covered",
        "self",
        "other-author",
        "during-generation",
    ] {
        let f = open_group_after_long_answer().await;
        let during = change == "during-generation";
        {
            let mut mock = f.mock.lock().unwrap();
            let mut visible = mock.receipt.clone().unwrap();
            let snap = mock.receipt.as_mut().unwrap();
            if !during {
                snap["directions"][1] = Value::Null;
            }
            match change {
                "sender" => visible["latestSender"] = json!("丙"),
                "id" => visible["bubbleIds"][1] = json!([4]),
                "quote" => {
                    visible["questions"][1] =
                        json!("好棒啊，这些都知道\n引用 独角戏 的消息 : 不同消息")
                }
                "covered" => visible["directions"][1] = Value::Null,
                "self" => visible["directions"][1] = json!("outgoing"),
                "other-author" => {
                    snap["questions"][1] =
                        json!("好棒啊，这些都知道\n引用 丙 的消息 : 【分身代答】活动模型")
                }
                _ => {}
            }
            mock.after_focus = Some(visible);
        }
        let should_send = change == "none" || during;
        let fixture = &f;
        let result = f
            .service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |_| async move {
                    assert!(should_send, "{change}");
                    if during {
                        fixture.mock.lock().unwrap().receipt.as_mut().unwrap()["directions"][1] =
                            Value::Null;
                    }
                    Ok(json!({"status":"draft","text":"【分身代答】谢谢夸奖！😊"}))
                },
            )
            .await;
        assert_eq!(result, should_send, "{change}");
        if should_send || change == "covered" {
            assert!(
                !f.service
                    .background_tick(
                        "owner",
                        "persona",
                        "测试群",
                        || true,
                        |_| async { panic!("duplicate") }
                    )
                    .await
            );
        }
        let mock = f.mock.lock().unwrap();
        let opened = mock
            .calls
            .iter()
            .filter(|p| p["action"] == "open-group-chat")
            .collect::<Vec<_>>();
        assert_eq!(
            opened.len(),
            usize::from(change != "other-author"),
            "{change}"
        );
        assert!(opened.iter().all(|p| p["ifCurrent"] == "测试群"));
        assert_eq!(
            mock.calls.iter().filter(|p| p["action"] == "send").count(),
            usize::from(should_send),
            "{change}"
        );
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
#[ignore = "uses real Open-Meteo, simulated WeChat window and receipts"]
async fn wechat_forecast_live_three_native_quotes() {
    let answers = replay_wechat_quotes(&[
        "明天东莞的天气怎么样",
        "你联网查一下",
        "告诉我明天东莞的天气",
    ])
    .await;
    for answer in &answers {
        eprintln!("{answer}");
        assert!(
            answer.starts_with("【分身代答】")
                && answer.contains("东莞")
                && answer.contains("Open-Meteo")
        );
    }
    assert!(answers[1].contains("重新查了"));
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_quoted_web_request_replans_from_new_question_only() {
    use super::super::{http::SEARCH_FIXTURE, model::MODEL_FIXTURE};
    let answers = SEARCH_FIXTURE
        .scope(
            |terms| {
                assert_eq!(terms, "东莞科技馆 今日开放时间");
                "场馆公告：今天 9:30 开馆".into()
            },
            MODEL_FIXTURE.scope(
                |payload| {
                    let data: Value =
                        serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap())
                            .unwrap();
                    assert_eq!(data["question"], "东莞科技馆今天几点开门");
                    let result = if data.get("web").is_some() {
                        assert!(data["groupContext"]["quotedContext"].is_object());
                        if data["web"] == "" {
                            json!({"status":"search","query":"绝不能发出的引用指令"})
                        } else {
                            assert!(data["web"].as_str().unwrap().contains("9:30"));
                            json!({"status":"draft","text":"据场馆公告，今天 9:30 开馆。"})
                        }
                    } else {
                        assert!(
                            data.get("sources").is_none()
                                && data.get("groupContext").is_none()
                                && data.get("persona").is_none()
                        );
                        if data["requested"] == true {
                            json!({"lookup":true,"query":"东莞科技馆 今日开放时间"})
                        } else {
                            json!({"lookup":false})
                        }
                    };
                    json!({"result":result.to_string()})
                },
                replay_wechat_quotes(&["东莞科技馆今天几点开门"]),
            ),
        )
        .await;
    assert_eq!(answers, ["【分身代答】据场馆公告，今天 9:30 开馆。"]);
}

#[cfg(all(windows, not(target_vendor = "win7")))]
async fn replay_wechat_quotes(questions: &[&str]) -> Vec<String> {
    use super::super::{http::generate_wechat_draft, AppState, PersonaStore};
    use crate::identity::Identity;
    use crate::presence::RememberClientInput;
    use sha2::{Digest, Sha256};
    let dir = std::env::temp_dir().join(format!("wx-forecast-{}", uuid::Uuid::new_v4()));
    let brain = dir.join("brain");
    std::fs::create_dir_all(brain.join("public")).unwrap();
    let mut state = AppState::new_at(
        8089,
        brain.clone(),
        false,
        String::new(),
        Identity::from_env(Some("standalone".into()), None),
        dir.join("state"),
    );
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let mut snap = json!({"verified":true,"recipient":"测试群","isGroup":true,"transcriptId":[77],
        "latestSender":"甲","bubbleIds":[[1]],"directions":["incoming"],"questions":["历史消息"]});
    {
        let mut mock = f.mock.lock().unwrap();
        mock.group_notice = Some(json!({"verified":true,"recipient":"测试群","groupOpen":true}));
        mock.receipt = Some(snap.clone());
    }
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":[],"groups":["测试群"],
        "groupNicknames":{"测试群":"独角戏"},"backgroundDrafts":true,"backgroundSend":true,"knowledge":["public"]}})).await.unwrap();
    let mut personas = PersonaStore::open(dir.join("personas"));
    Arc::get_mut(&mut personas).unwrap().wechat = Arc::try_unwrap(f.service).ok().unwrap();
    state.personas = personas;
    let key = "b".repeat(32);
    let origin = "https://keepwork.com";
    let owner = format!("{:x}", Sha256::digest(format!("{origin}\0{key}")));
    let owner = owner.as_str();
    state
        .presence
        .remember_client(&RememberClientInput {
            session_id: "test",
            url: "https://keepwork.com/chat",
            token: "fixture",
            base_url: None,
            owner: Some(&key),
            origin,
            handler: false,
            brain_root: None,
            default_executor: None,
        })
        .unwrap();
    state.personas.wechat.lock().binding.as_mut().unwrap().owner = owner.into();
    state
        .personas
        .upsert(
            &state.presence,
            owner,
            &json!({"id":"persona","name":"我的分身","prompt":"","root":brain}),
        )
        .unwrap();
    let service = &state.personas.wechat;
    let mut answer = "【分身代答】谢谢夸奖！😊".to_string();
    let mut answers = Vec::new();
    for (index, body) in questions.iter().enumerate() {
        let id = index + 2;
        let raw = format!("{body}\n引用 独角戏 的消息 : {answer}");
        snap["bubbleIds"].as_array_mut().unwrap().push(json!([id]));
        snap["questions"].as_array_mut().unwrap().push(json!(raw));
        snap["directions"]
            .as_array_mut()
            .unwrap()
            .push(json!("incoming"));
        f.mock.lock().unwrap().receipt = Some(snap.clone());
        let app = &state;
        let mock = &f.mock;
        assert!(service.background_tick(owner,"persona","测试群",||true,|question|async move {
            assert_eq!(&question,body);
            let result=generate_wechat_draft(app,owner,"persona",&json!({"recipient":"测试群","background":true,"expectedQuestion":question})).await?;
            assert_eq!(result["status"],"draft");
            mock.lock().unwrap().send_receipt=Some(json!({"verified":true,"recipient":"测试群","text":result["text"],"quotedBubbleId":[id]}));
            Ok(result)
        }).await);
        let saved = &service.view(owner, "persona")["backgroundDrafts"]["测试群"];
        assert_eq!(saved["status"], "sent", "{saved}");
        answer = saved["text"].as_str().unwrap().to_owned();
        answers.push(answer.clone());
        assert!(
            !service
                .background_tick(
                    owner,
                    "persona",
                    "测试群",
                    || true,
                    |_| async { panic!("duplicate") }
                )
                .await
        );
        let mock = f.mock.lock().unwrap();
        let sends = mock
            .calls
            .iter()
            .filter(|p| p["action"] == "send")
            .collect::<Vec<_>>();
        assert_eq!(sends.len(), index + 1);
        assert_eq!(sends[index]["quote"]["bubbleId"], json!([id]));
        assert_eq!(sends[index]["quote"]["rawBubbleText"], raw);
    }
    drop(state);
    std::fs::remove_dir_all(dir).unwrap();
    answers
}

