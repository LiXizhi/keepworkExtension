#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn identity_drafts_use_the_selected_profile_and_only_search_for_the_other_subject() {
    use super::super::{http::generate_wechat_draft, model::MODEL_FIXTURE, AppState, PersonaStore};
    use crate::identity::Identity;
    use crate::presence::RememberClientInput;
    use sha2::{Digest, Sha256};

    let dir = std::env::temp_dir().join(format!("wx-identity-{}", uuid::Uuid::new_v4()));
    let brain = dir.join("brain");
    std::fs::create_dir_all(brain.join("public")).unwrap();
    std::fs::write(brain.join("public/papa.md"), "帕帕是帕拉卡的 AI 对话助手。").unwrap();
    let mut state = AppState::new_at(
        8089,
        brain.clone(),
        false,
        String::new(),
        Identity::from_env(Some("standalone".into()), None),
        dir.join("state"),
    );
    let f = Fixture::hidden_poll_fixture().await;
    let mut personas = PersonaStore::open(dir.join("personas"));
    Arc::get_mut(&mut personas).unwrap().wechat = Arc::try_unwrap(f.service).ok().unwrap();
    state.personas = personas;
    let origin = "https://keepwork.com";
    let owner_key = "a".repeat(32);
    let owner = format!("{:x}", Sha256::digest(format!("{origin}\0{owner_key}")));
    state
        .presence
        .remember_client(&RememberClientInput {
            session_id: "fixture",
            url: "https://keepwork.com/chat",
            token: "fixture",
            base_url: None,
            owner: Some(&owner_key),
            origin,
            handler: false,
            brain_root: None,
            default_executor: None,
        })
        .unwrap();
    let recipient = "测试联系人";
    for (id, display_name, portrait, expected_name) in [
        (
            "one",
            "小青",
            "你叫小禾。",
            "我叫小禾，是这个微信号主人的 AI 分身。",
        ),
        ("two", "小白", "", "我叫小白，是这个微信号主人的 AI 分身。"),
        (
            "one",
            "我的分身",
            "",
            "你可以叫我「分身」。我是这个微信号主人的 AI 分身。",
        ),
    ] {
        state
            .personas
            .upsert(
                &state.presence,
                &owner,
                &json!({"id":id,"name":display_name,"prompt":portrait,"root":brain}),
            )
            .unwrap();
        for question in [
            "你叫什么名字？",
            "帕帕是谁？",
            "你知道帕帕叫什么名字吗？",
            "你是谁，顺便介绍一下帕帕",
        ] {
            {
                let mut wx = state.personas.wechat.lock();
                let binding = wx.binding.as_mut().unwrap();
                binding.id = id.to_string();
                binding.owner = owner.clone();
                binding
                    .reply_questions
                    .insert(recipient.into(), question.into());
            }
            let input = json!({"recipient":recipient,"expectedQuestion":question});
            let draft = MODEL_FIXTURE.scope(|payload| {
                let data: Value = serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap()).unwrap();
                assert!(matches!(data["question"].as_str().unwrap().trim_end_matches('？'), "帕帕是谁" | "你知道帕帕叫什么名字吗" | "介绍一下帕帕"));
                let result = if data.get("web").is_some() {
                    assert!(data["sources"].as_str().unwrap().contains("帕帕是帕拉卡的 AI 对话助手"));
                    json!({"status":"draft","text":"【AI 代答】帕帕是帕拉卡的 AI 对话助手。来源：public/papa.md"})
                } else {
                    assert!(data.get("sources").is_none() && data.get("persona").is_none() && data.get("groupContext").is_none());
                    json!({"lookup":false})
                };
                json!({"result":result.to_string()})
            }, generate_wechat_draft(&state, &owner, id, &input)).await.unwrap();
            assert_eq!(draft["status"], "draft");
            let text = draft["text"].as_str().unwrap();
            let wiki = "帕帕是帕拉卡的 AI 对话助手。来源：public/papa.md";
            let expected = match question {
                "你叫什么名字？" => expected_name.to_owned(),
                "你是谁，顺便介绍一下帕帕" => {
                    let lead = match display_name {
                        "小青" => "我叫小禾，是",
                        "小白" => "我叫小白，是",
                        _ => "我是",
                    };
                    format!("{lead}这个微信号主人的 AI 分身，平时帮忙整理信息、回复消息。\n{wiki}")
                }
                _ => wiki.to_owned(),
            };
            assert_eq!(text, format!("【分身代答】{expected}"));
        }
    }
    drop(state);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn manual_wechat_model_tools_reach_only_the_authorized_conversation() {
    use super::super::{model::MODEL_FIXTURE, store::RunSpec, wechat_tools::Task, AichatClient};
    let f = Fixture::new();
    {
        let mut m = f.mock.lock().unwrap();
        m.selection["chatReadVersion"] = json!(1);
        m.snapshot["rows"][0]["name"] = json!("SZ-合成联系人");
    }
    f.connect().await;
    assert!(f
        .service
        .read_chat("owner", "persona", "合成联系人")
        .await
        .is_err());
    let state = f
        .action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    assert_eq!(state["windowsChatReadGranted"], true);
    assert!(f
        .service
        .read_chat("owner", "another", "合成联系人")
        .await
        .is_err());
    for (text, expected) in [
        (
            "发消息给微信联系人sz-合成联系人说 第二大脑可以用微信了",
            "微信「SZ-合成联系人」中已核实",
        ),
        (
            "看一下微信联系人合成联系人给我回复的消息",
            "发送方未标明：收到，下周见",
        ),
    ] {
        let input =
            json!({"text":text,"ownerComposer":true,"chatReadVersion":1,"sendGrantVersion":1});
        let Some(Task::Model(turn)) = Task::from_input(&input) else {
            panic!("missing model tool")
        };
        assert!(Task::from_input(&json!({"text":text,"ownerComposer":true})).is_none());
        assert!(
            Task::from_input(&json!({"text":text,"chatReadVersion":1,"sendGrantVersion":1}))
                .is_none()
        );
        let spec = RunSpec {
            key: "key".into(),
            owner: "owner".into(),
            id: "persona".into(),
            request_id: "test".into(),
            text: text.into(),
            context_mode: "conversation".into(),
        };
        let client: AichatClient =
            serde_json::from_value(json!({"url":"","token":"fixture","baseURL":"","seenAt":0}))
                .unwrap();
        let (_tx, mut cancel) = tokio::sync::watch::channel(false);
        let (answer,requested,returned)=MODEL_FIXTURE.scope(|payload| {
            let name=payload["localTools"][0]["function"]["name"].as_str().unwrap();
            assert_eq!(payload["localTools"].as_array().unwrap().len(),1);
            let args=match name {
                "wechat_read_chat"=>json!({"recipient":"合成联系人"}),
                "wechat_send_message"=>json!({"recipient":"sz-合成联系人","text":"第二大脑可以用微信了"}),
                other=>panic!("unexpected tool {other}"),
            };
            json!({"choices":[{"message":{"tool_calls":[{"id":"wx","function":{"name":name,"arguments":args.to_string()}}]}}]})
        },turn.run(&f.service,&spec,Some(client),"keepwork".into(),&mut cancel)).await;
        assert!(answer.unwrap().contains(expected));
        assert_eq!((requested, returned), (1, 1));
    }
    {
        let m = f.mock.lock().unwrap();
        let sent: Vec<_> = m.calls.iter().filter(|c| c["action"] == "send").collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["recipient"], "SZ-合成联系人");
        assert_eq!(sent[0]["window"]["sendMode"], "session");
        assert_eq!(
            m.calls
                .iter()
                .filter(|c| c["action"] == "read-chat")
                .count(),
            1
        );
    }
    f.mock.lock().unwrap().receipt =
        Some(json!({"verified":true,"recipient":"其他会话","messages":[{"text":"不应返回"}]}));
    assert!(f
        .service
        .read_chat("owner", "persona", "合成联系人")
        .await
        .is_err());
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn wechat_preview_api_does_not_touch_the_live_window_or_saved_profile() {
    use super::super::{http, model::MODEL_FIXTURE, AppState, PersonaStore};
    use crate::identity::Identity;
    use crate::presence::RememberClientInput;
    use axum::{
        body::{to_bytes, Body},
        http::{HeaderMap, HeaderValue, Request},
    };
    let dir = std::env::temp_dir().join(format!("wx-trial-{}", uuid::Uuid::new_v4()));
    let brain = dir.join("brain");
    std::fs::create_dir_all(brain.join("public")).unwrap();
    std::fs::create_dir_all(brain.join("private")).unwrap();
    std::fs::write(brain.join("public/product.md"), "产品说明：课程每周两节。").unwrap();
    std::fs::write(brain.join("private/secret.md"), "产品说明：隐藏金额 599。").unwrap();
    let mut app = AppState::new_at(
        8089,
        brain.clone(),
        false,
        String::new(),
        Identity::from_env(Some("standalone".into()), None),
        dir.join("state"),
    );
    let f = Fixture::hidden_poll_fixture().await;
    let mut store = PersonaStore::open(dir.join("personas"));
    Arc::get_mut(&mut store).unwrap().wechat = Arc::try_unwrap(f.service).ok().unwrap();
    app.personas = store;
    let origin = "https://keepwork.com";
    let key = "c".repeat(32);
    let mut headers = HeaderMap::new();
    headers.insert("origin", HeaderValue::from_static(origin));
    headers.insert("x-agent-owner", HeaderValue::from_str(&key).unwrap());
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    let owner = http::owner_hash(&headers).unwrap();
    app.presence
        .remember_client(&RememberClientInput {
            session_id: "preview",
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
    app.personas.wechat.lock().binding.as_mut().unwrap().owner = owner.clone();
    app.personas
        .upsert(
            &app.presence,
            &owner,
            &json!({"name":"测试分身","id":"persona","prompt":"原画像","root":brain}),
        )
        .unwrap();
    let app = Arc::new(app);
    let start = app.personas.wechat.view(&owner, "persona");
    assert_eq!(start["windowsAutoReplyPreviewVersion"], 1);
    assert_eq!(start["windowsAutoReplyPreviewNameVersion"], 1);
    let prior = f.mock.lock().unwrap().calls.len();
    for (changes, expected) in [
        (json!({}), "测试分身"),
        (json!({"name":" 爱妃 "}), "爱妃"),
        (json!({"name":"爱妃","prompt":"对外称呼：小禾。"}), "小禾"),
    ] {
        let mut body = changes;
        body["action"] = json!("preview-auto-reply");
        body["question"] = json!("你叫什么？");
        let req = Request::post("/agents/personas/persona/wechat")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = http::handle_inner(
            app.clone(),
            "POST",
            "/agents/personas/persona/wechat",
            &Default::default(),
            &headers,
            req,
        )
        .await
        .unwrap();
        let answer: Value =
            serde_json::from_slice(&to_bytes(res.into_body(), 65536).await.unwrap()).unwrap();
        assert!(answer["text"]
            .as_str()
            .unwrap()
            .contains(&format!("我叫{expected}")));
    }
    assert_eq!(
        app.personas
            .persona_reply_profile(&owner, "persona")
            .unwrap()
            .name,
        "测试分身"
    );
    for mode in ["rules", "answer"] {
        let body = json!({"action":"preview-auto-reply","mode":mode,"prompt":"身份：课程顾问。\n公开信息：支持试听。","question":"产品说明","recipient":"任意人","background":true,"knowledgeMode":"exclude","knowledge":[],"history":[{"at":now_ms(),"question":"如何试听","text":"试答专用上下文"}]});
        let req = Request::post("/agents/personas/persona/wechat")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res=MODEL_FIXTURE.scope(|p|{
            let data:Value=serde_json::from_str(p["messages"][1]["content"].as_str().unwrap()).unwrap();
            assert!(data["sources"].as_str().unwrap().contains("每周两节"));
            assert!(!p.to_string().contains("隐藏金额")&&!p.to_string().contains("原画像"));
            assert_eq!(data["history"][0]["text"],"试答专用上下文");
            assert_eq!(data["publicFacts"][0],"支持试听。");
            json!({"result":json!({"status":"draft","text":"课程每周两节，支持试听。","matchedRuleIds":[0],"publicFactIds":[0]}).to_string()})
        },http::handle_inner(app.clone(),"POST","/agents/personas/persona/wechat",&Default::default(),&headers,req)).await.unwrap();
        let response: Value =
            serde_json::from_slice(&to_bytes(res.into_body(), 65536).await.unwrap()).unwrap();
        if mode == "rules" {
            assert_eq!(response["publicFacts"][0], "支持试听。");
            assert_eq!(response["publicName"], "测试分身");
        } else {
            assert_eq!(response["text"], "【分身代答】课程每周两节，支持试听。");
            assert_eq!(response["tools"], json!(["knowledge"]));
        }
    }
    assert_eq!(start, app.personas.wechat.view(&owner, "persona"));
    assert_eq!(
        app.personas.persona_prompt(&owner, "persona").unwrap(),
        "原画像"
    );
    assert_eq!(prior, f.mock.lock().unwrap().calls.len());
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
