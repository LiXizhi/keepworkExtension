//! Isolated messaging dingtalk quotes regressions.
use super::*;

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
    {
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
    }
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
