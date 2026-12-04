use super::*;
use std::sync::Arc;
use tokio::sync::oneshot::{Receiver, Sender};

struct Gate {
    action: &'static str,
    started: Sender<()>,
    release: Receiver<()>,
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
