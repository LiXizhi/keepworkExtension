use super::*;
use std::sync::Arc;
use tokio::sync::oneshot::{Receiver, Sender};

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_group_alias_tests.rs"]
mod group_aliases;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_typing_tests.rs"]
mod keyboard;

struct Gate {
    action: &'static str,
    started: Sender<()>,
    release: Receiver<()>,
}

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

struct Mock {
    calls: Vec<Value>,
    selection: Value,
    snapshot: Value,
    receipt: Option<Value>,
    send_receipt: Option<Value>,
    private_state: Option<Value>,
    group_notice: Option<Value>,
    after_focus: Option<Value>,
    hidden_probe: Option<Value>,
    woken: bool,
    gate: Option<Gate>,
}

impl Mock {
    fn reply(&mut self, packet: &Value) -> Value {
        self.calls.push(packet.clone());
        if matches!(
            packet["action"].as_str(),
            Some("observe-group-notice" | "observe-private-state" | "observe-chat")
        ) && !self.woken
        {
            if let Some(hidden) = &self.hidden_probe {
                return hidden.clone();
            }
        }
        match packet["action"].as_str().unwrap() {
            "discover" => json!({"windows":self.selection}),
            "select" => self.selection.clone(),
            "confirm-local-unbind" => self.receipt.clone().unwrap_or_else(|| json!({"approved":false})),
            "read-visual-chat" => self.receipt.clone().unwrap_or_else(||json!({
                "stamp":"s".repeat(44),"group":false,"atTail":true,"empty":true,
                "messages":[{"id":"i".repeat(44),"text":"历史消息","direction":"in"}]
            })),
            "read" | "directory" => self.snapshot.clone(),
            "verify-row" => json!({"verified":true,"recipient":packet["recipient"]}),
            "observe-private-state" => self.private_state.clone().unwrap_or_else(|| {
                let name = &packet["contacts"][0];
                let snap = self.receipt.clone().unwrap_or_else(|| json!({"verified":true,"recipient":name,"transcriptId":[1],"bubbleIds":[[1,2,3]],"directions":["incoming"],"questions":["旧问题"]}));
                json!({"verified":true,"opened":name,"rows":{},"snapshot":snap})
            }),
            "open-private-chat" => json!({"verified":true,"recipient":packet["recipient"]}),
            "observe-group-notice" => {
                #[cfg(all(windows, not(target_vendor = "win7")))]
                if let Some(row) = self.group_notice.as_ref().and_then(Value::as_str) {
                    let aliases: Vec<_> = packet["groupAliases"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    return wechat_native::group_notice_with_aliases(
                        row, packet["recipient"].as_str().unwrap(), false,
                        packet["nickname"].as_str(), &aliases,
                    );
                }
                let mut notice = self.group_notice.clone().unwrap_or_else(|| json!({"verified":true,"recipient":packet["recipient"]}));
                if packet["includeOpenChat"] == true && notice["groupOpen"] == true {
                    notice["openChat"] = self.receipt.clone().unwrap_or(Value::Null);
                }
                notice
            }
            "open-group-chat" => {
                if let Some(after) = self.after_focus.take() {
                    self.receipt = Some(after);
                }
                json!({"verified":true,"recipient":packet["recipient"],"returnTo":"之前的会话"})
            },
            "restore-group-chat" => json!({"verified":true}),
            "observe-chat" => self.receipt.clone().unwrap_or_else(
                || json!({"verified":true,"recipient":packet["recipient"],"transcriptId":[1],"bubbleIds":[[1,2,3]],"directions":["incoming"],"questions":["旧问题"]}),
            ),
            "read-chat" => self.receipt.clone().unwrap_or_else(|| {
                json!({
                    "verified":true,"recipient":"SZ-合成联系人","messages":[{"text":"收到，下周见"}]
                })
            }),
            "park-wechat-window" | "wake-window" => {
                self.woken = true;
                json!({"verified":true,"leftOpen":true})
            }
            "fill-draft" | "fill-target-draft" => self
                .receipt
                .clone()
                .unwrap_or_else(|| json!({"state":"paste-requested"})),
            "submit-target-text" => self.send_receipt.clone().unwrap_or_else(||json!({"state":"submitted"})),
            "send" => self.send_receipt.clone().or_else(|| self.receipt.clone()).unwrap_or_else(|| {
                json!({
                    "verified":true, "recipient":packet["recipient"], "text":packet["text"],
                })
            }),
            action => panic!("unexpected action {action}"),
        }
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn visual_previews_do_not_authorize_replies_or_reuse_previous_grants() {
    let f = Fixture::hidden_poll_fixture().await;
    f.mock.lock().unwrap().snapshot["status"] = json!("仅可预览会话");
    let preview = f.action(json!({"action":"check-windows"})).await.unwrap();
    assert_eq!(preview["rows"][0]["name"], "合成会话");
    assert!(preview["windowsSendVersion"].is_null());
    assert!(preview["windowsChatReadGranted"].is_null());
    assert!(preview["windowsAutoReplySettingsVersion"].is_null());
    assert!(f.service.view("other", "persona")["rows"].is_null());
    assert!(f.service.background_targets().is_none());
    assert!(f.service.send("owner", "persona", "合成会话", "test", true).await.is_err());
    assert!(f.service.read_chat("owner", "persona", "合成会话").await.is_err());
    assert_eq!(preview["windowsDraftFillVersion"], 1);
    let mut fill = json!({"action":"fill-windows-draft","draftSession":preview["draftSession"],
        "windowsDraftFillVersion":1,"text":"多行\n草稿","recipient":"OCR 不得用于选人"});
    assert!(f.service.request("other", "persona", &fill, || true).await.is_err());
    assert_eq!(f.action(fill.clone()).await.unwrap(), json!({"state":"paste-requested"}));
    {
        let mock = f.mock.lock().unwrap();
        let packet = mock.calls.last().unwrap();
        assert_eq!(packet["action"], "fill-draft");
        assert_eq!(packet["text"], "多行\n草稿");
        assert!(packet.get("recipient").is_none());
    }
    for (key, value) in [("text", json!(" ")), ("text", json!("a\0b")), ("background", json!(true)),
        ("windowsDraftFillVersion",json!(2)), ("draftSession",json!("stale"))] {
        let mut invalid = fill.clone();
        invalid[key] = value;
        assert!(f.action(invalid).await.is_err());
    }
    f.mock.lock().unwrap().snapshot["status"] = json!("已连接");
    let restored = f.action(json!({"action":"check-windows"})).await.unwrap();
    assert_eq!(restored["windowsSendMode"], "confirm");
    assert_eq!(restored["windowsSendVersion"], 1);
    assert_eq!(restored["autoReply"]["enabled"], false);
    let reconnected = f.connect().await;
    assert_ne!(preview["draftSession"], reconnected["draftSession"]);
    assert!(f.action(fill.clone()).await.is_err());
    fill["draftSession"] = reconnected["draftSession"].clone();
    assert_eq!(f.action(fill).await.unwrap()["state"], "paste-requested");
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn target_drafts_require_an_opted_in_binding_and_a_fresh_unique_snapshot() {
    let f = Fixture::new();
    let anchor = "a".repeat(44);
    {
        let mut mock = f.mock.lock().unwrap();
        mock.selection["targetDraftVersion"] = json!(1);
        mock.snapshot["status"] = json!("仅可预览会话");
        mock.snapshot["rows"][0]["draftAnchor"] = json!(anchor);
    }
    let draft = |s: &Value| json!({
        "action":"fill-target-draft","windowsDraftFillVersion":1,"windowsTargetDraftVersion":1,
        "draftSession":s["draftSession"],"snapshotTime":s["last"],"recipient":"合成会话",
        "draftAnchor":"never trust the client","text":"仅草稿"
    });
    let old = f.connect().await;
    assert_eq!(old["windowsTargetDraftGranted"], false);
    assert!(f.action(draft(&old)).await.is_err());
    let s = f.action(json!({"action":"connect-windows","windowsTargetDraftVersion":1})).await.unwrap();
    assert_eq!(s["windowsTargetDraftGranted"], true);
    assert!(s["rows"][0]["draftAnchor"].is_null());
    assert!(s["windowsSendVersion"].is_null());
    assert!(f.action(draft(&old)).await.is_err());
    for (key,value) in [("snapshotTime",json!(0)),("recipient",json!("会话")),("windowsTargetDraftVersion",json!(9))] {
        let mut request = draft(&s);
        request[key] = value;
        assert!(f.action(request).await.is_err());
    }
    assert_eq!(f.action(draft(&s)).await.unwrap()["state"], "paste-requested");
    {
        let mut mock = f.mock.lock().unwrap();
        let last = mock.calls.last().unwrap();
        assert_eq!(last["action"], "fill-target-draft");
        assert_eq!(last["draftAnchor"], anchor);
        let row = mock.snapshot["rows"][0].clone();
        mock.snapshot["rows"].as_array_mut().unwrap().push(row);
    }
    let dup = f.action(json!({"action":"check-windows"})).await.unwrap();
    assert!(f.action(draft(&dup)).await.is_err());
    assert!(f.mock.lock().unwrap().calls.iter().all(|p| p["action"] != "send"));
}

#[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
#[tokio::test]
async fn mac_read_failure_disables_drafting_and_refresh_recovers_the_same_binding() {
    let mut f = Fixture::new();
    f.mock.lock().unwrap().snapshot["status"] = json!(PREVIEW_ONLY);
    f.connect().await;
    let service = Arc::get_mut(&mut f.service).unwrap();
    service.mac = true;
    service.lock().binding.as_mut().unwrap().window.draft_only = true;
    let native = std::mem::replace(
        &mut service.native,
        Box::new(|_| Box::pin(async { Err(PersonaError::bad("未识别到微信会话列表")) })),
    );
    let check = json!({"action": "check-windows"});
    let failed = f.action(check.clone()).await.unwrap();
    assert_eq!(failed["status"], "未识别到微信会话列表");
    assert_eq!(failed["connectionMode"], "macos");
    assert!(failed["rows"].is_null() && failed["draftSession"].is_null());
    Arc::get_mut(&mut f.service).unwrap().native = native;
    let recovered = f.action(check).await.unwrap();
    assert_eq!(recovered["status"], PREVIEW_ONLY);
    assert_eq!(recovered["rows"][0]["name"], "合成会话");
    assert!(recovered["draftSession"].is_string());
}

#[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
#[tokio::test]
async fn visual_read_is_separate_from_watch_and_stops_on_session_change() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    for mac in [false,true] {
        let mut f=Fixture::new();
        let signing=Ed25519KeyPair::from_seed_unchecked(&[6;32]).unwrap();
        let service=Arc::get_mut(&mut f.service).unwrap();
        service.click_key=Some(signing.public_key().as_ref().to_vec());
        service.mac=mac;
        {
            let mut m=f.mock.lock().unwrap();
            m.selection=json!([{"hwnd":"10","started":"222","pid":4}]);
            m.snapshot["status"]=json!(PREVIEW_ONLY);
            m.snapshot["rows"][0]["draftAnchor"]=json!("a".repeat(44));
        }
        let initial=f.service.view("owner","persona");
        let time=now_ms();
        let nonce=initial["connectChallenge"].as_str().unwrap();
        let sign=|data:String|STANDARD.encode(signing.sign(data.as_bytes()).as_ref());
        let s=f.action(json!({"action":"connect-windows-direct","choice":"","windowsDirectConnectVersion":1,
            "click":{"time":time,"signature":sign(format!("wechat-connect-v1\n{nonce}\n{time}\nowner\npersona\n"))}})).await.unwrap();
        assert_eq!(s["visualChatVersion"],1);
        assert_eq!(s["connectionMode"],if mac{"macos"}else{"windows"});
        let packet=|op:&str,t:i64|json!({"action":op,"visualChatVersion":1,"recipient":"合成会话","draftSession":s["draftSession"],
            "snapshotTime":s["last"],"click":{"time":t,"signature":sign(format!("wechat-visual-v1\n{}\n{t}\nowner\npersona\n{}\n合成会话\n{op}",s["draftSession"].as_str().unwrap(),s["last"]))}});
        let read=packet("read-visual-chat",time);
        let mut forged=read.clone();forged["action"]=json!("watch-visual-chat");
        assert!(f.action(forged).await.is_err());
        let mut unknown=read.clone();unknown["visualChatVersion"]=json!(2);
        assert!(f.action(unknown).await.is_err());
        assert!(f.service.request("other","persona",&read,||true).await.is_err());
        let view=f.action(read.clone()).await.unwrap();
        assert_eq!(view["messages"][0]["text"],"历史消息");
        assert!(view["visualWatch"].is_null());
        assert!(f.action(read).await.is_err());
        let start=packet("watch-visual-chat",time+1);
        assert_eq!(f.action(start.clone()).await.unwrap()["visualWatch"]["enabled"],true);
        assert!(f.action(start).await.is_err());
        let stop=json!({"action":"stop-visual-chat","visualChatVersion":1,"draftSession":s["draftSession"]});
        let old=json!({"id":"i".repeat(44),"text":"历史消息","direction":"in"});
        let fresh=json!({"id":"j".repeat(44),"text":"新问题","direction":"in"});
        f.mock.lock().unwrap().receipt=Some(json!({"stamp":"t".repeat(44),"atTail":true,"empty":true,"group":false,"messages":[old,fresh]}));
        assert!(!visual::simulate(&f.service,time+1,false).await.unwrap());
        assert!(visual::simulate(&f.service,time+1,false).await.unwrap());
        assert!(!visual::simulate(&f.service,time+1,false).await.unwrap());
        {
            let mut mock=f.mock.lock().unwrap();
            let last=mock.calls.iter().find(|p|p["action"]=="submit-target-text").unwrap();
            assert_eq!(last["text"],"【分身代答】模拟回答");
            assert_eq!(last["expectedStamp"],"t".repeat(44));
            mock.receipt=None;
        }
        assert!(f.action(stop.clone()).await.unwrap()["visualWatch"].is_null());
        assert!(f.service.view("owner","persona")["visualWatch"].is_null());
        f.action(packet("watch-visual-chat",time+2)).await.unwrap();
        f.mock.lock().unwrap().receipt=Some(json!({"stamp":"u".repeat(44),"atTail":true,"empty":true,"group":false,"messages":[old,fresh]}));
        assert!(!visual::simulate(&f.service,time+2,false).await.unwrap());
        assert!(visual::simulate(&f.service,time+2,true).await.is_err());
        f.action(packet("watch-visual-chat",time+3)).await.unwrap();
        f.mock.lock().unwrap().snapshot["rows"][0]["draftAnchor"]=json!("b".repeat(44));
        assert!(f.action(json!({"action":"check-windows"})).await.unwrap()["visualWatch"].is_null());
        f.action(json!({"action":"unbind"})).await.unwrap();
        assert!(f.action(stop).await.is_err());
        assert_eq!(f.mock.lock().unwrap().calls.iter().filter(|v|matches!(v["action"].as_str(),Some("submit-target-text"|"send"))).count(),1);
    }
}

#[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
#[tokio::test]
async fn visual_send_requires_a_distinct_click_for_exactly_one_body_and_snapshot() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let mut f = Fixture::new();
    let key = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
    let service = Arc::get_mut(&mut f.service).unwrap();
    service.click_key = Some(key.public_key().as_ref().to_vec());
    service.mac = cfg!(target_os = "macos");
    {
        let mut mock = f.mock.lock().unwrap();
        mock.snapshot["status"] = json!(PREVIEW_ONLY);
        mock.snapshot["rows"][0]["draftAnchor"] = json!("a".repeat(44));
    }
    let connect = if f.service.mac {
        f.mock.lock().unwrap().selection = json!([{"hwnd":"10","started":"222","pid":4}]);
        let initial = f.service.view("owner", "persona");
        let nonce = initial["connectChallenge"].as_str().unwrap();
        let time = now_ms();
        let message = format!("wechat-connect-v1\n{nonce}\n{time}\nowner\npersona\n");
        json!({
            "action":"connect-windows-direct", "choice":"", "windowsDirectConnectVersion":1,
            "click":{"time":time,"signature":STANDARD.encode(key.sign(message.as_bytes()).as_ref())}
        })
    } else {
        f.mock.lock().unwrap().selection["targetDraftVersion"] = json!(1);
        json!({"action":"connect-windows","windowsTargetDraftVersion":1})
    };
    let s = f.action(connect).await.unwrap();
    assert_eq!(
        s["connectionMode"],
        if f.service.mac { "macos" } else { "windows" }
    );
    assert_eq!(s["windowsSubmitTextVersion"], 1);
    assert!(s["windowsSendVersion"].is_null());
    let fill = json!({
        "action":"fill-target-draft","windowsDraftFillVersion":1,"windowsTargetDraftVersion":1,
        "draftSession":s["draftSession"],"snapshotTime":s["last"],"recipient":"合成会话","text":"好的"
    });
    f.mock.lock().unwrap().receipt = Some(json!({"state":"filled"}));
    assert_eq!(f.action(fill.clone()).await.unwrap()["state"], "filled");
    f.mock.lock().unwrap().receipt = Some(json!({"state":"submitted"}));
    assert!(f.action(fill).await.is_err());
    let sign = |time: i64| {
        let data = format!(
            "wechat-submit-v1\n{}\n{time}\nowner\npersona\n{}\n合成会话\n好的",
            s["draftSession"].as_str().unwrap(),
            s["last"]
        );
        json!({"action":"submit-target-text","windowsSubmitTextVersion":1,"windowsDraftFillVersion":1,
            "windowsTargetDraftVersion":1,"draftSession":s["draftSession"],"recipient":"合成会话",
            "text":"好的","snapshotTime":s["last"],"click":{"time":time,"signature":STANDARD.encode(key.sign(data.as_bytes()).as_ref())}})
    };
    let now = now_ms();
    assert!(f.action(sign(now - 16000)).await.is_err());
    for (field, value) in [
        ("click", Value::Null),
        ("background", json!(true)),
        ("text", json!("好的!")),
        ("recipient", json!("另一个人")),
        ("windowsSubmitTextVersion", json!(2)),
        ("draftSession", json!("old")),
    ] {
        let mut req = sign(now);
        req[field] = value;
        assert!(f.action(req).await.is_err());
    }
    assert_eq!(f.action(sign(now)).await.unwrap()["state"], "submitted");
    assert!(f.action(sign(now)).await.is_err());
    f.mock.lock().unwrap().send_receipt = Some(json!({"state":"paste-requested"}));
    assert_eq!(f.action(sign(now + 1)).await.unwrap()["state"], "unknown");
    assert!(f.action(sign(now + 1)).await.is_err());
    f.mock.lock().unwrap().send_receipt = Some(json!({"state":"blocked","error":"草稿已变化"}));
    assert_eq!(f.action(sign(now + 2)).await.unwrap()["state"], "blocked");
    assert!(f.action(sign(now + 2)).await.is_err());
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|p| p["action"] == "submit-target-text")
            .count(),
        3
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn desktop_click_selects_only_a_unique_window_and_cannot_grant_delivery() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let mut f = Fixture::new();
    assert!(f.service.view("owner","persona")["windowsDirectConnectVersion"].is_null());
    let key = Ed25519KeyPair::from_seed_unchecked(&[7;32]).unwrap();
    Arc::get_mut(&mut f.service).unwrap().click_key = Some(key.public_key().as_ref().to_vec());
    let click = |choice:&str| {
        let view = f.service.view("owner","persona");
        let nonce = view["connectChallenge"].as_str().unwrap();
        let time = now_ms();
        let data = format!("wechat-connect-v1\n{nonce}\n{time}\nowner\npersona\n{choice}");
        let sig = STANDARD.encode(key.sign(data.as_bytes()).as_ref());
        json!({"action":"connect-windows-direct","windowsDirectConnectVersion":1,
            "choice":choice,"click":{"time":time,"signature":sig},"sendGrantVersion":1,"chatReadVersion":1})
    };
    let window = json!({"hwnd":"23","pid":10,"started":"1234","sendMode":"session","chatReadVersion":1});
    f.mock.lock().unwrap().selection = json!([]);
    let first = click("");
    assert!(f.service.request("other","persona",&first,||true).await.is_err());
    assert_eq!(f.action(first.clone()).await.unwrap()["windowChoices"],json!([]));
    assert!(f.action(first).await.is_err());
    f.mock.lock().unwrap().selection = json!([window,{"hwnd":"24","pid":11,"started":"1234"}]);
    let multiple = f.action(click("")).await.unwrap();
    assert_eq!(multiple["windowChoices"].as_array().unwrap().len(),2);
    assert!(!multiple.to_string().contains("hwnd"));
    let choice = multiple["windowChoices"][0]["key"].as_str().unwrap();
    let mut tampered = click("");
    tampered["choice"]=json!(choice);
    assert!(f.action(tampered).await.is_err());
    let chosen = f.action(click(choice)).await.unwrap();
    assert_eq!(chosen["draftOnly"],true);
    assert_eq!(chosen["windowsTargetDraftGranted"],true);
    assert!(chosen["windowsSendVersion"].is_null());
    assert!(chosen["windowsChatReadGranted"].is_null());
    assert!(f.send(true).await.is_err());
    assert!(f.service.read_chat("owner","persona","合成会话").await.is_err());
    f.action(json!({"action":"unbind"})).await.unwrap();
    f.mock.lock().unwrap().selection = json!([window]);
    assert_eq!(f.action(click("")).await.unwrap()["rows"][0]["name"],"合成会话");
    assert!(f.mock.lock().unwrap().calls.iter().all(|p| matches!(p["action"].as_str(),Some("discover"|"read"))));
}

struct Fixture {
    service: Arc<PersonaWechat>,
    mock: Arc<Mutex<Mock>>,
}

impl Fixture {
    fn new() -> Self {
        let mock = Arc::new(Mutex::new(Mock {
            calls: vec![],
            selection: json!({"hwnd":"23","pid":10,"started":"1234","sendMode":"session"}),
            snapshot: json!({"status":"已连接","rows":[{"name":"合成会话","preview":"摘要","time":"12:34","pinned":true}]}),
            receipt: None,
            send_receipt: None,
            private_state: None,
            group_notice: None,
            after_focus: None,
            hidden_probe: None,
            woken: false,
            gate: None,
        }));
        let target = mock.clone();
        let service = Arc::new(PersonaWechat {
            mac:false,
            #[cfg(windows)]
            unbind_prompt: Default::default(),
            #[cfg(any(target_os="macos", all(windows, not(target_vendor = "win7"))))]
            click_key: None,
            #[cfg(all(windows, not(target_vendor = "win7")))]
            start_typing: typing::Monitor::simulated,
            available: || true,
            legacy: std::env::temp_dir()
                .join(uuid::Uuid::new_v4().to_string())
                .join("wechat-binding.json"),
            native: Box::new(move |packet| {
                let target = target.clone();
                Box::pin(async move {
                    let (reply, gate) = {
                        let mut mock = target.lock().unwrap();
                        let gate = if mock
                            .gate
                            .as_ref()
                            .is_some_and(|g| packet["action"] == g.action)
                        {
                            mock.gate.take()
                        } else {
                            None
                        };
                        (mock.reply(&packet), gate)
                    };
                    if let Some(gate) = gate {
                        let _ = gate.started.send(());
                        // When the operation is canceled, the receiver is dropped.
                        gate.release.await.unwrap();
                    }
                    if reply["cancelled"] == true {
                        return Err(PersonaError::bad("已取消本条消息，未发送"));
                    }
                    Ok(reply)
                })
            }),
            state: Mutex::default(),
        });
        Self { service, mock }
    }

    async fn action(&self, body: Value) -> Result<Value, PersonaError> {
        self.service
            .request("owner", "persona", &body, || true)
            .await
    }
    async fn connect(&self) -> Value {
        self.action(json!({"action":"connect-windows","sendGrantVersion":1}))
            .await
            .unwrap()
    }
    #[cfg(all(windows, not(target_vendor = "win7")))]
    async fn hidden_poll_fixture() -> Self {
        let f = Self::new();
        f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
        f.mock.lock().unwrap().private_state = Some(json!({"verified":true,"rows":{}}));
        f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
            .await
            .unwrap();
        f.action(json!({"action":"set-auto-reply","settings":{
            "enabled":true,"contacts":["测试联系人"],"groups":["测试群"],"knowledge":["public"],
            "backgroundDrafts":true,"backgroundSend":true
        }}))
        .await
        .unwrap();
        f.mock.lock().unwrap().calls.clear();
        f
    }

    #[cfg(all(windows, not(target_vendor = "win7")))]
    async fn poll_hidden_without_question(&self, recipient: &str, mut probe: Value) -> usize {
        probe["verified"] = json!(false);
        probe["windowHidden"] = json!(true);
        {
            let mut mock = self.mock.lock().unwrap();
            mock.hidden_probe = Some(probe);
            mock.woken = false;
        }
        assert!(
            !self
                .service
                .background_tick(
                    "owner",
                    "persona",
                    recipient,
                    || true,
                    |_| async { panic!("an external alert alone cannot generate a reply") }
                )
                .await
        );
        let mock = self.mock.lock().unwrap();
        assert!(mock.calls.iter().all(|call| !matches!(
            call["action"].as_str(),
            Some("open-private-chat" | "open-group-chat" | "send")
        )));
        mock.calls
            .iter()
            .filter(|call| call["action"] == "wake-window")
            .count()
    }
    async fn send(&self, modern: bool) -> Result<String, PersonaError> {
        self.service
            .send("owner", "persona", "合成会话", "原文\n第二行", modern)
            .await
    }
    fn gate(&self, action: &'static str) -> (Receiver<()>, Sender<()>) {
        let (started, entered) = oneshot::channel();
        let (resume, release) = oneshot::channel();
        self.mock.lock().unwrap().gate = Some(Gate {
            action,
            started,
            release,
        });
        (entered, resume)
    }
}

#[tokio::test]
async fn negotiates_native_grants_without_offering_web_login_or_leaking_window_identity() {
    let f = Fixture::new();
    let view = f.service.view("owner", "persona");
    assert_eq!(view["windowsConnectVersion"], 1);
    assert!(view["qrConnectVersion"].is_null());
    assert!(view["windowsSendVersion"].is_null());
    for action in [
        "connect",
        "qr",
        "start",
        "conversation",
        "request-local-unbind",
    ] {
        assert_eq!(
            f.action(json!({"action":action})).await.unwrap_err().code,
            Some("UNSUPPORTED_FEATURE")
        );
    }
    for version in [Value::Null, json!("1"), json!(2), json!(true)] {
        let view = f
            .action(
                json!({"action":"connect-windows","sendGrantVersion":version,
            "window":{"hwnd":"1","sendMode":"session"}, "offerSessionSend":true}),
            )
            .await
            .unwrap();
        assert_eq!(view["windowsSendMode"], "confirm");
        assert!(f
            .mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|p| p["action"] == "select")
            .all(|p| p["offerSessionSend"] == false && p["window"].is_null()));
    }
    let view = f.connect().await;
    assert_eq!(view["rows"][0]["name"], "合成会话");
    assert_eq!(view["windowsSendMode"], "session");
    assert_eq!(view["windowsSendVersion"], 1);
    assert!(view["window"].is_null() && view["pid"].is_null());
    for (owner, id) in [("different", "persona"), ("owner", "other")] {
        let hidden = f.service.view(owner, id);
        assert_eq!(hidden["status"], OTHER);
        assert!(hidden["rows"].is_null() && hidden["windowsSendMode"].is_null());
        for action in [
            "check-windows",
            "connect-windows",
            "unbind",
            "revoke-windows-send",
        ] {
            assert!(f
                .service
                .request(owner, id, &json!({"action":action}), || true)
                .await
                .is_err());
        }
        assert!(f.service.send(owner, id, "x", "y", true).await.is_err());
        f.service.remove(owner, id);
    }
    assert!(f.send(true).await.unwrap().contains("原文\n第二行"));
    f.send(false).await.unwrap();
    f.action(json!({"action":"revoke-windows-send"}))
        .await
        .unwrap();
    f.send(true).await.unwrap();
    let mock = f.mock.lock().unwrap();
    let modes: Vec<_> = mock
        .calls
        .iter()
        .filter(|p| p["action"] == "send")
        .map(|p| p["window"]["sendMode"].as_str().unwrap())
        .collect();
    assert_eq!(modes, ["session", "confirm", "confirm"]);
}

#[cfg(windows)]
#[tokio::test]
async fn local_unbind_requires_native_approval_and_never_transfers_a_grant() {
    let f = Fixture::new();
    let wx = &f.service;
    assert!(wx.view("owner", "persona")["localUnbindVersion"].is_null());
    f.connect().await;
    assert!(wx.request_local_unbind("owner", "persona", || true).await.is_err());
    let other = wx.view("second", "persona");
    assert_eq!(other["localUnbindVersion"], 1);
    for field in ["rows", "autoReply", "directoryId", "windowsConnectVersion", "draftSession"] {
        assert!(other[field].is_null());
    }
    assert!(wx.request_local_unbind("second", "persona", || true).await.is_err());
    assert_eq!(wx.view("owner", "persona")["windowsSendMode"], "session");
    {
        let mut mock = f.mock.lock().unwrap();
        assert_eq!(mock.calls.last().unwrap(), &json!({"action":"confirm-local-unbind"}));
        mock.receipt = Some(json!({"approved":true}));
    }
    let (view, previous) = wx.request_local_unbind("second", "persona", || true).await.unwrap();
    assert_eq!(previous, "owner");
    assert_eq!(view["status"], "未绑定");
    assert_eq!(view["windowsConnectVersion"], 1);
    assert!(view["rows"].is_null() && view["windowsSendVersion"].is_null());
    assert_eq!(wx.view("owner", "persona")["status"], "未绑定");
    assert!(wx.request_local_unbind("second", "persona", || true).await.is_err());
}

#[cfg(windows)]
#[tokio::test]
async fn local_unbind_rejects_overlapping_prompts_and_stale_approval_after_reconnect() {
    let f = Fixture::new();
    f.connect().await;
    f.mock.lock().unwrap().receipt = Some(json!({"approved":true}));
    let (started, resume) = f.gate("confirm-local-unbind");
    let wx = f.service.clone();
    let pending = tokio::spawn(async move {
        wx.request_local_unbind("owner", "other", || true).await
    });
    started.await.unwrap();
    assert!(f.service.request_local_unbind("other", "persona", || true).await.is_err());
    f.connect().await;
    resume.send(()).unwrap();
    assert_eq!(pending.await.unwrap().unwrap_err().message, CHANGED);
    assert_eq!(f.service.view("owner", "persona")["status"], "已连接");
}

#[tokio::test]
async fn exact_receipt_is_required_and_pending_or_expired_windows_cannot_send() {
    let f = Fixture::new();
    f.mock.lock().unwrap().snapshot = json!({"status":"等待在 Windows 微信登录"});
    assert!(f.connect().await["windowsSendVersion"].is_null());
    assert!(f.send(true).await.is_err());
    f.mock.lock().unwrap().snapshot = json!({"status":"已连接"});
    f.action(json!({"action":"check-windows"})).await.unwrap();
    for receipt in [
        json!({"verified":false}),
        json!({"verified":true,"recipient":"其他","text":"原文\n第二行"}),
        json!({"verified":true,"recipient":"合成会话","text":"不同正文"}),
    ] {
        f.mock.lock().unwrap().receipt = Some(receipt);
        assert_eq!(f.send(true).await.unwrap_err().message, UNKNOWN_SEND);
    }
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|p| p["action"] == "send")
            .count(),
        3
    );
    f.mock.lock().unwrap().snapshot = json!({"status":"微信窗口已关闭，请重新选择","expired":true});
    let expired = f.action(json!({"action":"check-windows"})).await.unwrap();
    assert!(expired["windowsSendVersion"].is_null() && expired["rows"].is_null());
    assert!(expired["windowsSendMode"].is_null());
    let calls = f.mock.lock().unwrap().calls.len();
    f.mock.lock().unwrap().snapshot = json!({"status":"已连接"});
    f.action(json!({"action":"check-windows"})).await.unwrap();
    assert!(f.send(true).await.is_err());
    assert_eq!(f.mock.lock().unwrap().calls.len(), calls);
    assert_eq!(
        f.action(json!({"action":"unbind"})).await.unwrap()["status"],
        "未绑定"
    );
}

#[tokio::test]
async fn revocation_cancels_inflight_send_and_reselection_and_drop_releases_reservation() {
    let f = Arc::new(Fixture::new());
    f.connect().await;
    let (entered, resume) = f.gate("send");
    let sender = f.clone();
    let pending = tokio::spawn(async move { sender.send(true).await });
    entered.await.unwrap();
    assert!(f.send(true).await.unwrap_err().message.contains("稍后"));
    assert!(f.action(json!({"action":"check-windows"})).await.is_err());
    f.action(json!({"action":"revoke-windows-send"}))
        .await
        .unwrap();
    assert_eq!(pending.await.unwrap().unwrap_err().message, UNKNOWN_SEND);
    assert!(resume.send(()).is_err());

    let (entered, resume) = f.gate("read");
    let picker = f.clone();
    let pending = tokio::spawn(async move {
        picker
            .action(json!({"action":"connect-windows","sendGrantVersion":1}))
            .await
    });
    entered.await.unwrap();
    f.action(json!({"action":"revoke-windows-send"}))
        .await
        .unwrap();
    assert_eq!(pending.await.unwrap().unwrap_err().message, CHANGED);
    assert!(resume.send(()).is_err());
    assert_eq!(
        f.service.view("owner", "persona")["windowsSendMode"],
        "confirm"
    );

    let (entered, resume) = f.gate("send");
    let sender = f.clone();
    let pending = tokio::spawn(async move { sender.send(false).await });
    entered.await.unwrap();
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    assert!(resume.send(()).is_err());
    assert!(f.send(false).await.is_ok());
}

#[tokio::test]
async fn removal_and_unbind_during_first_selection_cannot_resurrect_a_deleted_binding() {
    let f = Arc::new(Fixture::new());
    // The HTTP route saw the persona but it was removed before we reserved the picker.
    let deleted = f
        .service
        .request(
            "owner",
            "persona",
            &json!({"action":"connect-windows"}),
            || false,
        )
        .await;
    assert!(deleted.unwrap_err().message.contains("已删除"));
    assert!(f.mock.lock().unwrap().calls.is_empty());
    // Removal in the other order already has a reservation to cancel.
    let deleted = f
        .service
        .request(
            "owner",
            "persona",
            &json!({"action":"connect-windows"}),
            || {
                f.service.remove("owner", "persona");
                true
            },
        )
        .await;
    assert!(deleted.is_err());
    assert!(f.mock.lock().unwrap().calls.is_empty());
    for remove in [false, true] {
        let (entered, resume) = f.gate("select");
        let picker = f.clone();
        let pending = tokio::spawn(async move {
            picker
                .action(json!({"action":"connect-windows","sendGrantVersion":1}))
                .await
        });
        entered.await.unwrap();
        if remove {
            f.service.remove("owner", "persona");
        } else {
            f.action(json!({"action":"unbind"})).await.unwrap();
        }
        assert!(pending.await.unwrap().is_err());
        assert!(resume.send(()).is_err());
        assert_eq!(f.service.view("owner", "persona")["status"], "未绑定");
    }
    assert!(!f
        .mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|p| p["action"] == "read"));
}

#[tokio::test]
async fn existing_node_file_is_opaque_and_never_changed_or_used_to_restore_a_grant() {
    let f = Fixture::new();
    f.connect().await;
    let path = &f.service.legacy;
    let dir = path.parent().unwrap();
    std::fs::create_dir(dir).unwrap();
    let original = b"simulated unreadable Node binding data";
    std::fs::write(path, original).unwrap();
    for owner in ["owner", "unrelated"] {
        let view = f.service.view(owner, "persona");
        assert_eq!(view["status"], LEGACY);
        assert!(view["rows"].is_null() && view["windowsConnectVersion"].is_null());
    }
    assert!(f.action(json!({"action":"connect-windows"})).await.is_err());
    assert!(f.send(true).await.is_err());
    f.service.remove("owner", "persona");
    assert_eq!(std::fs::read(path).unwrap(), original);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert_eq!(f.service.view("owner", "persona")["status"], "未绑定");
    assert!(f.send(true).await.is_err());
}

#[tokio::test]
async fn semantic_wechat_switches_contacts_and_reuses_verified_recipient() {
    use super::super::{model::MODEL_FIXTURE, store::RunSpec, wechat_tools::Task, AichatClient};
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let client: AichatClient =
        serde_json::from_value(json!({"url":"","token":"fixture","baseURL":"","seenAt":0}))
            .unwrap();
    let (_tx, mut cancel) = tokio::sync::watch::channel(false);
    for (text, expected) in [
        ("给传输助手发等下要开会", "文件传输助手"),
        ("开会的内容是智能体大赛", "文件传输助手"),
        ("给Alex Chen发消息，这是测试", "Alex Chen"),
        ("你好", "Alex Chen"),
        ("看下他的回复消息", "Alex Chen"),
    ] {
        let input = json!({"text":text,"ownerComposer":true,"wechatContextVersion":1,"wechatComposeMode":true,"chatReadVersion":1,"sendGrantVersion":1});
        let Some(Task::Semantic(turn)) = Task::from_input(&input) else {
            panic!("missing semantic route")
        };
        let spec = RunSpec {
            key: "key".into(),
            owner: "owner".into(),
            id: "persona".into(),
            request_id: "test".into(),
            text: text.into(),
            context_mode: "conversation".into(),
        };
        if text == "看下他的回复消息" {
            f.mock.lock().unwrap().receipt =
                Some(json!({"verified":true,"recipient":expected,"messages":[{"text":"[图片]"}]}));
        }
        let reply = MODEL_FIXTURE
            .scope(
                |payload| {
                    assert_eq!(payload["model"], "keepwork-flash");
                    assert_eq!(payload["stream"], false);
                    assert!(payload.get("localTools").is_none());
                    let (previous, route) = match payload["messages"][1]["content"]
                        .as_str()
                        .unwrap()
                    {
                        "给传输助手发等下要开会" => (
                            None,
                            json!({"action":"send","recipient":"传输助手","text":"等下要开会"}),
                        ),
                        "开会的内容是智能体大赛" => {
                            (Some("文件传输助手"), json!({"action":"compose"}))
                        }
                        "给Alex Chen发消息，这是测试" => (
                            Some("文件传输助手"),
                            json!({"action":"send","target":"named","recipient":"Alex Chen","text":"这是测试"}),
                        ),
                        "你好" => (Some("Alex Chen"), json!({"action":"compose"})),
                        "看下他的回复消息" => (
                            Some("Alex Chen"),
                            json!({"action":"read","target":"current"}),
                        ),
                        text => panic!("unexpected input {text}"),
                    };
                    let prompt = payload["messages"][0]["content"].as_str().unwrap();
                    assert!(prompt.contains(&format!("\"currentRecipient\":{}", json!(previous))));
                    json!({"result":route.to_string()})
                },
                turn.run(&f.service, &spec, client.clone(), &mut cancel),
            )
            .await
            .unwrap()
            .unwrap();
        assert!(reply.contains(&format!("微信「{expected}」")));
        if text == "看下他的回复消息" {
            assert!(reply.contains("[图片]"));
        }
    }
    let mock = f.mock.lock().unwrap();
    let sends: Vec<_> = mock
        .calls
        .iter()
        .filter(|call| call["action"] == "send")
        .collect();
    assert_eq!(sends.len(), 4);
    assert!(sends
        .iter()
        .all(|send| send["window"]["sendMode"] == "session"));
    assert_eq!(sends[1]["text"], "开会的内容是智能体大赛");
    assert_eq!(sends[3]["recipient"], "Alex Chen");
}

#[tokio::test]
async fn directory_stop_only_cancels_a_scan_and_releases_the_window() {
    let f = Arc::new(Fixture::new());
    let view = f.connect().await;
    let stop = json!({"action":"directory-stop","directoryId":view["directoryId"]});
    let scan =
        json!({"action":"directory-sync","confirmed":true,"directoryId":view["directoryId"]});
    let (entered, release) = f.gate("directory");
    let worker = f.clone();
    let pending = tokio::spawn(async move { worker.action(scan).await });
    entered.await.unwrap();
    assert!(f
        .action(json!({"action":"directory-stop","directoryId":"stale"}))
        .await
        .is_err());
    f.action(stop.clone()).await.unwrap();
    assert!(pending.await.unwrap().is_err());
    assert!(release.send(()).is_err());
    assert_eq!(
        f.service.view("owner", "persona")["directoryRows"],
        view["directoryRows"]
    );
    let (entered, release) = f.gate("read");
    let worker = f.clone();
    let pending =
        tokio::spawn(async move { worker.action(json!({"action":"check-windows"})).await });
    entered.await.unwrap();
    f.action(stop).await.unwrap();
    release.send(()).unwrap();
    assert!(pending.await.unwrap().is_ok());
}

#[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
#[tokio::test]
async fn wechat_cache_cleanup_is_local_revision_bound_and_namesake_safe() {
    for directory in [false, true] {
        let mut f = Fixture::new();
        let first = json!({"key":"one","name":"同名","preview":"甲","time":"11:05","pinned":false});
        let second = json!({"key":"two","name":"同名","preview":"乙","time":"11:06","pinned":true});
        let status = if directory { "已连接" } else { PREVIEW_ONLY };
        f.mock.lock().unwrap().snapshot = json!({"status":status,"rows":[first,second]});
        let mut view = f.connect().await;
        if directory {
            f.mock.lock().unwrap().snapshot =
                json!({"rows":[second,first],"complete":true,"restored":true});
            view = f.action(json!({"action":"directory-sync","confirmed":true,"directoryId":view["directoryId"]})).await.unwrap();
        } else {
            Arc::get_mut(&mut f.service).unwrap().mac = true;
        }
        assert_eq!(view["wechatCacheVersion"], 1);
        let calls = f.mock.lock().unwrap().calls.len();
        let mut req = json!({"action":"clear-wechat-cache","wechatCacheVersion":1,
            "draftSession":view["draftSession"],"wechatCacheRevision":view["wechatCacheRevision"],
            "confirmed":true,"scope":"conversation","rowIndex":if directory {0} else {1},"recipient":"同名"});
        for (key, bad) in [
            ("wechatCacheVersion", json!(2)),
            ("confirmed", json!(false)),
            ("rowIndex", json!(2)),
            ("scope", json!("all")),
            ("recipient", json!("其他")),
            ("draftSession", json!("old")),
            ("wechatCacheRevision", Value::Null),
            ("background", json!(true)),
        ] {
            let mut wrong = req.clone();
            wrong[key] = bad;
            assert!(f.action(wrong).await.is_err());
        }
        assert!(f
            .service
            .request("other", "persona", &req, || true)
            .await
            .is_err());
        assert!(f
            .service
            .request("owner", "other", &req, || true)
            .await
            .is_err());
        assert_eq!(f.service.view("owner", "persona")["rows"], view["rows"]);
        let reply = f.action(req.clone()).await.unwrap();
        assert_eq!(reply["cleared"], true);
        assert_eq!(reply["previousRevision"], view["wechatCacheRevision"]);
        assert!(f.action(req.clone()).await.is_err());
        let now = f.service.view("owner", "persona");
        assert_eq!(now["rows"][0]["preview"], "甲");
        assert_eq!(now["rows"][1]["preview"], "");
        assert_eq!(now["rows"][1]["pinned"], true);
        if directory {
            assert_eq!(now["directoryRows"][0]["preview"], "");
            assert_eq!(now["directoryRows"][1]["preview"], "甲");
        }
        req["scope"] = json!("message");
        req["rowIndex"] = json!(if directory { 1 } else { 0 });
        req["clearPreview"] = json!(false);
        req["wechatCacheRevision"] = reply["wechatCacheRevision"].clone();
        let single = f.action(req).await.unwrap();
        assert_eq!(
            f.service.view("owner", "persona")["rows"][0]["preview"],
            "甲"
        );
        let mut all = json!({"action":"clear-wechat-cache","wechatCacheVersion":1,
            "draftSession":view["draftSession"],"confirmed":true,"scope":"all",
            "wechatCacheRevision":single["wechatCacheRevision"]});
        let result = f.action(all.clone()).await.unwrap();
        let clean = f.service.view("owner", "persona");
        assert_eq!(clean["rows"][0]["preview"], "");
        assert_eq!(clean["draftSession"], view["draftSession"]);
        assert_eq!(clean["last"], view["last"]);
        assert_eq!(f.mock.lock().unwrap().calls.len(), calls);
        all["wechatCacheRevision"] = result["wechatCacheRevision"].clone();
        f.mock.lock().unwrap().snapshot = json!({"status":status,"rows":[first]});
        let fresh = f.action(json!({"action":"check-windows"})).await.unwrap();
        assert_eq!(fresh["rows"][0]["preview"], "甲");
        assert!(f.action(all).await.is_err());
    }
}

#[tokio::test]
async fn directory_preserves_interruption_reason_and_rejects_duplicate_keys() {
    let f = Fixture::new();
    let row = json!({"key":"8.2","name":"测试","time":"","preview":"","pinned":false});
    f.mock.lock().unwrap().snapshot = json!({"status":"已连接","rows":[row]});
    let view = f.connect().await;
    let scan =
        json!({"action":"directory-sync","confirmed":true,"directoryId":view["directoryId"]});
    f.mock.lock().unwrap().snapshot = json!({"rows":[],"notice":"检测到键鼠操作。"});
    let error = f.action(scan.clone()).await.unwrap_err();
    assert!(error.message.contains("键鼠操作"));
    f.mock.lock().unwrap().snapshot = json!({"rows":[row,row],"complete":true,"restored":true});
    assert!(f.action(scan).await.unwrap_err().message.contains("重复"));
    let current = f.service.view("owner", "persona");
    assert_eq!(current["directoryRows"], json!([row]));
    assert_eq!(current["directoryComplete"], false);
}

#[tokio::test]
async fn directory_read_uses_only_trusted_neighbors_from_a_complete_scan() {
    let f = Fixture::new();
    let rows: Vec<_> = (0..6)
        .map(|i| json!({"key":format!("8.{i}"),"name":format!("Chat{i}"),"time":"","preview":"","pinned":false}))
        .collect();
    {
        let mut m = f.mock.lock().unwrap();
        m.selection["chatReadVersion"] = json!(1);
        m.snapshot = json!({"status":"已连接","rows":rows,"complete":true,"restored":true});
        m.receipt = Some(json!({"verified":true,"recipient":"Chat1","messages":[]}));
    }
    let view = f
        .action(json!({"action":"connect-windows","directoryVersion":1,"chatReadVersion":1}))
        .await
        .unwrap();
    let id = &view["directoryId"];
    let scan = json!({"action":"directory-sync","confirmed":true,"directoryId":id});
    let read = json!({"action":"directory-read","rowKey":"8.1","recipient":"Chat1",
        "directoryId":id,"rowContext":["forged"]});
    for complete in [true, false] {
        f.mock.lock().unwrap().snapshot["complete"] = json!(complete);
        f.action(scan.clone()).await.unwrap();
        f.action(read.clone()).await.unwrap();
        let m = f.mock.lock().unwrap();
        let context = &m.calls.last().unwrap()["rowContext"];
        if complete {
            assert_eq!(context, &json!(["", "8.0", "8.1", "8.2", "8.3"]));
        } else {
            assert!(context.is_null());
        }
    }
}

#[tokio::test]
async fn directory_image_previews_require_matching_offer_grant_and_read_request() {
    for (offer, grant, request) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
        (true, true, true),
    ] {
        let f = Fixture::new();
        {
            let mut mock = f.mock.lock().unwrap();
            mock.selection["chatReadVersion"] = json!(1);
            mock.selection["imagePreview"] = json!(grant);
            mock.snapshot["rows"][0]["key"] = json!("8.2");
            mock.receipt = Some(
                json!({"recipient":"合成会话","verified":true,"messages":[{"text":"[图片]"}]}),
            );
        }
        let view = f
            .action(
                json!({"action":"connect-windows","directoryVersion":1,"chatReadVersion":1,
                "imagePreviewVersion":if offer { 1 } else { 0 }}),
            )
            .await
            .unwrap();
        assert_eq!(view["windowsImagePreviewVersion"], 1);
        assert_eq!(view["windowsImagePreviewGranted"] == true, offer && grant);
        let result = f
            .action(json!({"action":"directory-read","directoryId":view["directoryId"],
                "recipient":"合成会话","rowKey":"8.2","imagePreviewVersion":if request { 1 } else { 0 }}))
            .await
            .unwrap();
        assert_eq!(result["messages"][0]["text"], "[图片]");
        let mock = f.mock.lock().unwrap();
        let read = mock.calls.last().unwrap();
        assert_eq!(read["action"], "read-chat");
        assert_eq!(
            read["includeImagePreviews"] == true,
            offer && grant && request
        );
    }
}

#[tokio::test]
async fn directory_history_requires_an_offer_grant_and_explicit_read_request() {
    for (offer, grant, request) in [(1, true, 2), (2, false, 2), (2, true, 1), (2, true, 2)] {
        let allowed = offer == 2 && grant && request == 2;
        let f = Fixture::new();
        {
            let mut mock = f.mock.lock().unwrap();
            mock.selection["chatReadVersion"] = json!(1);
            mock.selection["history"] = json!(grant);
            mock.snapshot["rows"][0]["key"] = json!("8.2");
            let mut receipt = json!({"recipient":"合成会话","verified":true,"messages":[]});
            if allowed {
                receipt["history"] = json!({"version":2,"maxMessages":100,"screens":17,
                    "reason":"limit","visibleCount":3,"restored":true});
                receipt["messages"] = json!(vec![json!({"text":"重复"}); 100]);
            }
            mock.receipt = Some(receipt);
        }
        let view = f
            .action(
                json!({"action":"connect-windows","directoryVersion":1,"chatReadVersion":1,
                "historyVersion":offer}),
            )
            .await
            .unwrap();
        assert_eq!(view["windowsHistoryVersion"], 2);
        assert_eq!(view["windowsHistoryGranted"] == true, offer == 2 && grant);
        let read = json!({"action":"directory-read","directoryId":view["directoryId"],
            "recipient":"合成会话","rowKey":"8.2","historyVersion":request});
        let result = f.action(read.clone()).await.unwrap();
        assert_eq!(
            f.mock.lock().unwrap().calls.last().unwrap()["includeHistory"] == true,
            allowed
        );
        if allowed {
            assert_eq!(result["messages"].as_array().unwrap().len(), 100);
            let mut oversized = result;
            oversized["messages"]
                .as_array_mut()
                .unwrap()
                .push(json!({"text":"多余"}));
            f.mock.lock().unwrap().receipt = Some(oversized);
            assert!(f.action(read).await.is_err());
        }
    }
}

#[tokio::test]
async fn directory_respects_grant_scope_ambiguity_pause_and_delivery_identity() {
    let f = Fixture::new();
    let row = json!({"key":"8.2","name":"合成会话","time":"16:02","preview":"摘要","pinned":false});
    f.mock.lock().unwrap().snapshot =
        json!({"status":"已连接","rows":[row],"complete":true,"restored":true});
    let view = f.connect().await;
    let grant = &view["directoryId"];
    let target = json!({"action":"directory-read","directoryId":grant,"rowKey":"8.2","recipient":"合成会话"});
    assert!(f.action(target.clone()).await.is_err());
    assert!(f
        .action(json!({"action":"directory-sync","directoryId":grant}))
        .await
        .is_err());
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    let current = f
        .action(json!({"action":"connect-windows","directoryVersion":1,"chatReadVersion":1}))
        .await
        .unwrap();
    assert_ne!(current["directoryId"], *grant);
    assert!(f.action(target.clone()).await.is_err());
    let mut target = target;
    target["directoryId"] = current["directoryId"].clone();
    let sync =
        json!({"action":"directory-sync","directoryId":current["directoryId"],"confirmed":true});
    assert_eq!(
        f.action(sync.clone()).await.unwrap()["directoryComplete"],
        true
    );
    f.mock.lock().unwrap().receipt =
        Some(json!({"recipient":"合成会话","verified":true,"messages":[{"text":"你好"}]}));
    assert_eq!(
        f.action(target.clone()).await.unwrap()["messages"][0]["text"],
        "你好"
    );
    f.mock.lock().unwrap().receipt = None;
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":["合成会话"],"groups":[]}})).await.unwrap();
    let mut message = target.clone();
    message["action"] = json!("directory-send");
    message["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    message["text"] = json!("回复");
    assert_eq!(f.action(message.clone()).await.unwrap()["state"], "sent");
    assert_eq!(f.action(message.clone()).await.unwrap()["paused"], true);
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|v| v["action"] == "send")
            .count(),
        1
    );
    assert_eq!(
        f.service.view("owner", "persona")["pausedConversations"],
        json!(["合成会话"])
    );
    assert_eq!(
        f.service.view("owner", "persona")["directoryRows"][0]["preview"],
        "回复"
    );
    let mut resume = target.clone();
    resume["action"] = json!("directory-resume");
    #[cfg(all(windows, not(target_vendor = "win7")))]
    {
        f.mock.lock().unwrap().receipt = Some(json!({"verified":true,"recipient":"其他会话"}));
        assert!(f.action(resume.clone()).await.is_err());
        assert_eq!(
            f.service.view("owner", "persona")["pausedConversations"],
            json!(["合成会话"])
        );
        f.mock.lock().unwrap().receipt = None;
    }
    assert_eq!(
        f.action(resume).await.unwrap()["pausedConversations"],
        json!([])
    );
    f.mock.lock().unwrap().send_receipt = Some(json!({"cancelled":true}));
    message["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    let cancelled = f.action(message.clone()).await.unwrap();
    assert_eq!(cancelled["state"], "failed");
    assert_eq!(cancelled["paused"], false);
    let mut same_name = row.clone();
    same_name["key"] = json!("9.3");
    f.mock.lock().unwrap().snapshot["rows"] = json!([row, same_name]);
    assert_eq!(
        f.action(sync).await.unwrap()["directoryRows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(f.action(target).await.is_err());
    assert!(f.action(message).await.is_err());
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|v| v["action"] == "send")
            .count(),
        2 // one verified send and one cancelled native confirmation
    );
}

#[tokio::test]
async fn auto_reply_settings_belong_to_the_authorized_binding() {
    let f = Fixture::new();
    let action = json!({"action":"set-auto-reply","settings":{
        "enabled":true,"contacts":["小陈"],"groups":["项目讨论群"]
    }});
    assert!(f.action(action.clone()).await.is_err());
    f.connect().await;
    assert_eq!(
        f.service.view("owner", "persona")["autoReply"]["enabled"],
        false
    );
    assert!(f
        .service
        .request("owner", "another", &action, || true)
        .await
        .is_err());
    let configured = f.action(action).await.unwrap();
    assert_eq!(configured["autoReply"]["contacts"], json!(["小陈"]));
    assert_eq!(configured["autoReply"]["groups"], json!(["项目讨论群"]));
    let checked = f.action(json!({"action":"check-windows"})).await.unwrap();
    assert_eq!(checked["autoReply"], configured["autoReply"]);
    assert!(f.service.view("owner", "another")["autoReply"].is_null());
    assert!(f
        .action(json!({"action":"set-auto-reply","settings":{
            "enabled":true,"contacts":[],"groups":[]
        }}))
        .await
        .is_err());
    f.connect().await;
    assert_eq!(
        f.service.view("owner", "persona")["autoReply"]["enabled"],
        false
    );
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn auto_reply_check_requires_read_grant_and_exact_configured_session() {
    let f = Fixture::new();
    f.connect().await;
    let configure = json!({"action":"set-auto-reply","settings":{
        "enabled":true,"contacts":["小陈"],"groups":[],"knowledge":["公开资料"]
    }});
    let check = json!({"action":"check-auto-reply","recipient":"小陈"});
    f.action(configure.clone()).await.unwrap();
    assert!(f.action(check.clone()).await.is_err());

    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    f.action(json!({"action":"connect-windows","chatReadVersion":1}))
        .await
        .unwrap();
    f.action(configure).await.unwrap();
    assert!(f
        .action(json!({"action":"check-auto-reply","recipient":"小"}))
        .await
        .is_err());
    assert!(f
        .service
        .request("owner", "another", &check, || true)
        .await
        .is_err());
    assert_eq!(
        f.action(check.clone()).await.unwrap(),
        json!({"verified":true,"visibleCount":1,"newIncomingCount":0,"baselineCreated":true,"draftAvailable":false})
    );
    f.mock.lock().unwrap().receipt = Some(json!({
        "verified":true,"recipient":"小陈","transcriptId":[1],
        "bubbleIds":[[1,2,3],[2],[3],[4]],"directions":["incoming","outgoing",null,"incoming"],"questions":["旧问题",null,null,"新问题"]
    }));
    let waiting = f.action(check.clone()).await.unwrap();
    assert_eq!(waiting["waitingForDirection"], true);
    f.mock.lock().unwrap().receipt.as_mut().unwrap()["directions"][2] = json!("outgoing");
    let appended = f.action(check.clone()).await.unwrap();
    assert_eq!(appended["newIncomingCount"], 1);
    assert_eq!(appended["draftAvailable"], true);
    assert!(f.service.background_targets().is_none());
    assert!(f
        .service
        .draft_inputs("owner", "persona", "小陈", true)
        .is_err());
    let inputs = f
        .service
        .draft_inputs("owner", "persona", "小陈", false)
        .unwrap();
    assert_eq!(inputs.question, "新问题");
    assert_eq!(inputs.knowledge, ["公开资料"]);
    assert!(inputs.group.is_none());
    assert!(f
        .service
        .draft_inputs("owner", "another", "小陈", false)
        .is_err());
    assert!(f
        .service
        .draft_inputs("owner", "persona", "其他人", false)
        .is_err());
    assert_eq!(
        f.action(check.clone()).await.unwrap()["newIncomingCount"],
        0
    );
    f.mock.lock().unwrap().receipt = Some(json!({
        "verified":true,"recipient":"小陈","transcriptId":[2],
        "bubbleIds":[[4],[5]],"directions":["incoming","incoming"],"questions":["新问题","历史内容"]
    }));
    assert_eq!(
        f.action(check.clone()).await.unwrap()["newIncomingCount"],
        0
    );
    f.mock.lock().unwrap().receipt =
        Some(json!({"verified":true,"recipient":"其他人","bubbleIds":[[1]]}));
    assert!(f.action(check).await.is_err());
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn automatic_reply_requires_enabled_session_and_consumes_the_question_once() {
    let f = Fixture::new();
    f.mock.lock().unwrap().selection["chatReadVersion"] = json!(1);
    let settings = |send| {
        json!({"action":"set-auto-reply","settings":{
            "enabled":true,"contacts":["小陈"],"groups":[],"knowledge":["public"],
            "backgroundDrafts":true,"backgroundSend":send,"stopAfterSend":true
        }})
    };
    f.action(json!({"action":"connect-windows","chatReadVersion":1}))
        .await
        .unwrap();
    assert!(f.action(settings(true)).await.is_err());
    f.action(json!({"action":"connect-windows","chatReadVersion":1,"sendGrantVersion":1}))
        .await
        .unwrap();
    let mut ambiguous = settings(true);
    ambiguous["settings"]["groups"] = json!(["小陈"]);
    assert!(f.action(ambiguous).await.is_err());
    f.action(settings(true)).await.unwrap();
    let review = json!({"action":"check-auto-reply","recipient":"小陈","reviewQuestion":"旧问题"});
    f.action(review.clone()).await.unwrap();
    let ticket = f
        .service
        .draft_inputs("owner", "persona", "小陈", true)
        .unwrap();
    assert!(f
        .service
        .send_background_reply("owner", "persona", "其他联系人", &ticket, "模拟回复")
        .await
        .unwrap()
        .is_none());
    assert!(f
        .service
        .send_background_reply("owner", "persona", "小陈", &ticket, "模拟回复")
        .await
        .unwrap()
        .is_some());
    assert!(f
        .service
        .send_background_reply("owner", "persona", "小陈", &ticket, "模拟回复")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        f.service.view("owner", "persona")["autoReply"]["backgroundSend"],
        true
    );
    f.action(settings(false)).await.unwrap();
    f.action(review).await.unwrap();
    assert!(f
        .service
        .send_background_reply("owner", "persona", "小陈", &ticket, "模拟回复")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        f.service.view("owner", "persona")["autoReply"]["backgroundSend"],
        false
    );
    f.action(settings(true)).await.unwrap();
    let review = json!({"action":"check-auto-reply","recipient":"小陈","reviewQuestion":"旧问题"});
    f.action(review.clone()).await.unwrap();
    f.mock.lock().unwrap().receipt = Some(json!({
        "verified":true,"recipient":"小陈","transcriptId":[1],
        "bubbleIds":[[9]],"directions":["incoming"],"questions":["旧问题"]
    }));
    assert!(f
        .service
        .send_background_reply("owner", "persona", "小陈", &ticket, "模拟回复")
        .await
        .unwrap()
        .is_none());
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

    f.action(settings(true)).await.unwrap();
    f.mock.lock().unwrap().receipt = None;
    f.action(review).await.unwrap();
    f.mock.lock().unwrap().send_receipt = Some(json!({"verified":false}));
    assert!(f
        .service
        .send_background_reply("owner", "persona", "小陈", &ticket, "模拟回复")
        .await
        .is_err());
    assert!(f
        .service
        .send_background_reply("owner", "persona", "小陈", &ticket, "模拟回复")
        .await
        .unwrap()
        .is_none());
    let mock = f.mock.lock().unwrap();
    let sent: Vec<_> = mock
        .calls
        .iter()
        .filter(|call| call["action"] == "send")
        .collect();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["recipient"], "小陈");
    assert_eq!(sent[0]["stayInChat"], true);
    assert!(sent[0].get("quote").is_none());
}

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
    let source = include_str!("../../../../../../src/core/wechatWindowScript.ts");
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
