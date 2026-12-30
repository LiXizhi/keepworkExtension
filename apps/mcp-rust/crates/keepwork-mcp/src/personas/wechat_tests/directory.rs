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
            .action(
                json!({"action":"directory-read","directoryId":view["directoryId"],
                "recipient":"合成会话","rowKey":"8.2","windowsChatMediaVersion":1,
                "imagePreviewVersion":if request { 1 } else { 0 }}),
            )
            .await
            .unwrap();
        assert_eq!(result["messages"][0]["text"], "[图片]");
        let mock = f.mock.lock().unwrap();
        let read = mock.calls.last().unwrap();
        assert_eq!(read["action"], "read-chat");
        #[cfg(all(windows, not(target_vendor = "win7")))]
        assert_eq!(read["includeChatMedia"] == true, offer && grant && request);
        assert_eq!(
            read["includeImagePreviews"] == true,
            offer && grant && request
        );
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[tokio::test]
async fn directory_open_image_requires_a_fresh_click_for_the_same_photo_and_session() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let mut f = Fixture::new();
    let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    Arc::get_mut(&mut f.service).unwrap().click_key = Some(key.public_key().as_ref().to_vec());
    {
        let mut mock = f.mock.lock().unwrap();
        mock.selection["chatReadVersion"] = json!(1);
        mock.selection["imagePreview"] = json!(true);
        mock.selection["history"] = json!(true);
        mock.snapshot["rows"][0]["key"] = json!("8.2");
    }
    let view = f
        .action(json!({"action":"connect-windows","directoryVersion":1,
        "chatReadVersion":1,"imagePreviewVersion":1,"historyVersion":2}))
        .await
        .unwrap();
    assert_eq!(view["windowsImageOpenVersion"], 1);
    assert_eq!(view["windowsImageSwitchVersion"], 1);
    assert_eq!(view["windowsChatMediaVersion"], 1);
    assert_eq!(view["windowsAutoMediaVersion"], 1);
    assert_eq!(view["windowsImageCacheVersion"], 1);
    let image = STANDARD.encode([19; 32]);
    let avatar = "data:image/png;base64,iVBORw0KGgoAAAA=";
    {
        let mut mock = f.mock.lock().unwrap();
        mock.snapshot["rows"][0]["avatarPreview"] = json!(avatar);
        mock.receipt = Some(json!({"recipient":"合成会话","verified":true,
            "viewerCopy":{"key":image,"url":avatar},
            "history":{"version":2,"maxMessages":100,"reason":"start","visibleCount":0,"restored":true},
            "messages":[{"text":"[图片]","imagePreview":"data:image/jpeg;base64,/9j/AAAA","imageKey":image}]}));
    }
    let scan = f
        .action(
            json!({"action":"directory-sync","directoryId":view["directoryId"],
        "confirmed":true,"windowsAutoMediaVersion":1}),
        )
        .await
        .unwrap();
    assert_eq!(scan["directoryRows"][0]["avatarPreview"], avatar);
    assert!(scan["rows"][0].get("avatarPreview").is_none());
    assert_eq!(
        f.mock.lock().unwrap().calls.last().unwrap()["includeDirectoryAvatars"],
        true
    );
    let mut read = json!({"action":"directory-read","directoryId":view["directoryId"],
        "recipient":"合成会话","rowKey":"8.2","historyVersion":2,"imagePreviewVersion":1,
        "windowsChatMediaVersion":1,"windowsAutoMediaVersion":1});
    let legacy = f.action(read.clone()).await.unwrap();
    assert!(legacy.get("viewerCopy").is_none());
    assert!(f.mock.lock().unwrap().calls.last().unwrap().get("includeImageCache").is_none());
    read["windowsImageCacheVersion"] = json!(1);
    let cached = f.action(read.clone()).await.unwrap();
    assert_eq!(cached["viewerCopy"]["url"], avatar);
    assert_eq!(cached["viewerCopy"]["key"], image);
    assert_eq!(f.mock.lock().unwrap().calls.last().unwrap()["includeImageCache"], true);
    assert_eq!(
        f.mock.lock().unwrap().calls.last().unwrap()["includeHistoryMedia"],
        true
    );
    let time = now_ms();
    let session = view["draftSession"].as_str().unwrap();
    let signed =
        format!("wechat-open-image-v1\n{session}\n{time}\nowner\npersona\n合成会话\n{image}");
    let click =
        json!({"time":time,"signature":STANDARD.encode(key.sign(signed.as_bytes()).as_ref())});
    let input = json!({"action":"directory-open-image","directoryId":view["directoryId"],
        "recipient":"合成会话","rowKey":"8.2","windowsImageOpenVersion":1,"draftSession":session,
        "imageKey":image,"click":click,"windowsAutoMediaVersion":1,"windowsImageSwitchVersion":1});
    for (field, value) in [
        ("imageKey", json!(STANDARD.encode([13; 32]))),
        ("draftSession", json!("stale")),
        ("background", json!(true)),
        ("recipient", json!("另一会话")),
        ("click", Value::Null),
    ] {
        let mut changed = input.clone();
        changed[field] = value;
        assert!(f.action(changed).await.is_err());
    }
    assert_eq!(
        f.action(input.clone()).await.unwrap(),
        json!({"requested":true})
    );
    assert!(f.action(input).await.is_err());
    assert_eq!(view["windowsImageFetchVersion"], 1);
    assert_eq!(view["windowsImageFetchForegroundVersion"], 1);
    let sign = |target: &str, time: i64| {
        let signed = format!("wechat-fetch-images-v1\n{session}\n{time}\nowner\npersona\n合成会话\n8.2\n{target}");
        json!({"time":time,"signature":STANDARD.encode(key.sign(signed.as_bytes()).as_ref())})
    };
    read["draftSession"] = json!(session);
    read["windowsImageFetchVersion"] = json!(1);
    read["imageFetchClick"] = sign("refresh", time - 20_000);
    assert!(f.action(read.clone()).await.unwrap()["imageFetchTicket"].is_null());
    {
        let mut mock = f.mock.lock().unwrap();
        let history = &mut mock.receipt.as_mut().unwrap()["history"];
        history["restored"] = json!(false);
        history["reason"] = json!("interrupted");
    }
    read["imageFetchClick"] = sign("refresh", time + 1);
    assert!(f.action(read.clone()).await.unwrap()["imageFetchTicket"].is_null());
    // The same un-restored viewport is eligible when the read is complete.
    f.mock.lock().unwrap().receipt.as_mut().unwrap()["history"]["reason"] = json!("start");
    let time = time + 1;
    read["imageFetchClick"] = sign("refresh", time + 1);
    let response = f.action(read.clone()).await.unwrap();
    let ticket = response["imageFetchTicket"].as_str().unwrap();
    let mut fetch = json!({"action":"directory-fetch-images","directoryId":view["directoryId"],
        "recipient":"合成会话","rowKey":"8.2","windowsImageFetchVersion":1,"draftSession":session,
        "imageKeys":[image],"windowsAutoMediaVersion":1,"imageFetchTicket":ticket});
    for (field, value) in [
        ("imageKeys", json!([STANDARD.encode([11; 32])])),
        ("imageKeys", json!([image,image])),
        ("imageFetchTicket", json!("wrong")),
        ("draftSession", json!("other")),
        ("background", json!(true)),
        ("rowKey", json!("8.3")),
        ("recipient", json!("另一会话")),
        ("windowsAutoMediaVersion", json!(0)),
    ] {
        let mut invalid = fetch.clone();
        invalid[field] = value;
        assert!(f.action(invalid).await.is_err());
    }
    let valid = json!({"verified":true,"recipient":"合成会话","copies":[{"key":image,"url":avatar}]});
    f.mock.lock().unwrap().receipt = Some(valid.clone());
    fetch["requireWechatForeground"] = json!(true);
    assert_eq!(f.action(fetch.clone()).await.unwrap(), valid);
    assert_eq!(f.mock.lock().unwrap().calls.last().unwrap()["requireWechatForeground"], true);
    assert!(f.action(fetch.clone()).await.is_err());
    assert!(f.mock.lock().unwrap().calls.last().unwrap().get("imageFetchTicket").is_none());
    fetch.as_object_mut().unwrap().remove("imageFetchTicket");
    fetch.as_object_mut().unwrap().remove("requireWechatForeground");
    fetch["click"] = sign("refresh", time + 2);
    assert!(f.action(fetch.clone()).await.is_err());
    fetch["click"] = sign(&image, time + 2);
    assert_eq!(f.action(fetch.clone()).await.unwrap(), valid);
    assert!(f.action(fetch.clone()).await.is_err());
    let mut swapped = valid;
    swapped["copies"][0]["key"] = json!(STANDARD.encode([11; 32]));
    f.mock.lock().unwrap().receipt = Some(swapped);
    fetch["click"] = sign(&image, time + 3);
    assert!(f.action(fetch).await.is_err());
    let mock = f.mock.lock().unwrap();
    let calls: Vec<_> = mock
        .calls
        .iter()
        .filter(|p| p["action"] == "open-image")
        .collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["imageKey"], image);
    assert_eq!(calls[0]["seekImage"], true);
    assert_eq!(calls[0]["switchConversation"], true);
    assert!(calls[0].get("click").is_none());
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

