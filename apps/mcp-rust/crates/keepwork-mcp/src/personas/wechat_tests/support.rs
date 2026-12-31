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
            "open-image" => json!({"requested":true,"recipient":packet["recipient"]}),
            "fetch-images" => self.receipt.clone().unwrap_or(Value::Null),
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
            "read-chat" | "peek-chat" => self.receipt.clone().unwrap_or_else(|| {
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
            #[cfg(all(windows, not(target_vendor = "win7")))]
            inbox_gate: Default::default(),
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
                    #[cfg(all(windows, not(target_vendor = "win7")))]
                    if packet["includeHistoryPreview"] == true {
                        wechat_native::HISTORY_PREVIEW.with(|slot| {
                            slot.set(json!({"verified":true,"recipient":packet["recipient"],
                                "messages":[{"text":"消息100"}]})).unwrap();
                        });
                    }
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

