use super::*;
use std::sync::Arc;
use tokio::sync::oneshot::{Receiver, Sender};

struct Gate {
    action: &'static str,
    started: Sender<()>,
    release: Receiver<()>,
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
    gate: Option<Gate>,
}

impl Mock {
    fn reply(&mut self, packet: &Value) -> Value {
        self.calls.push(packet.clone());
        match packet["action"].as_str().unwrap() {
            "select" => self.selection.clone(),
            "read" => self.snapshot.clone(),
            "read-chat" => self.receipt.clone().unwrap_or_else(|| {
                json!({
                    "verified":true,"recipient":"SZ-合成联系人","messages":[{"text":"收到，下周见"}]
                })
            }),
            "send" => self.receipt.clone().unwrap_or_else(|| {
                json!({
                    "verified":true, "recipient":packet["recipient"], "text":packet["text"],
                })
            }),
            action => panic!("unexpected action {action}"),
        }
    }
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
            gate: None,
        }));
        let target = mock.clone();
        let service = Arc::new(PersonaWechat {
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
