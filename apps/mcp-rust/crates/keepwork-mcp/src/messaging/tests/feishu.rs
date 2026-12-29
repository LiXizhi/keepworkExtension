//! Isolated messaging feishu regressions.
use super::*;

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
    assert_eq!(
        feishu_bot_mention("@CLI denied").await,
        "【小明 · AI 代答】你好！"
    );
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
        run.binding
            .feishu_bot_mentions
            .insert("oc_group".into(), bot);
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
            if matches!(
                messages[2]["content"].as_str(),
                Some("@CLI hi" | "@CLI denied")
            ) {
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
    super::cli::LARK_FIXTURE
        .scope(fake, async {
            for group in ["oc_internal", "oc_other", "oc_missing", "oc_direct"] {
                let kind = if group == "oc_direct" {
                    "direct"
                } else {
                    "group"
                };
                let target = message("om_target", group, "incoming", kind);
                let denial = super::feishu::feishu_send(
                    "",
                    "corp:user",
                    &target,
                    "key",
                    "reply",
                    super::feishu::FeishuSender::User,
                )
                .await
                .unwrap_err();
                assert!(denial.external_draft.is_none());
                assert_eq!(denial.error.message, super::feishu::FEISHU_DENIED);
            }
        })
        .await;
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
