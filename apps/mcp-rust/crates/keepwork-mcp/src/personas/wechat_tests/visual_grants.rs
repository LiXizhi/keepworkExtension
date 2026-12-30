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
    f.mock.lock().unwrap().snapshot["displayCrop"] = json!(true);
    let recovered = f.action(check.clone()).await.unwrap();
    assert!(recovered.get("displayCrop").is_none());
    assert_eq!(f.service.lock().binding.as_ref().unwrap().window.display_crop, Some(true));
    f.mock.lock().unwrap().snapshot.as_object_mut().unwrap().remove("displayCrop");
    f.mock.lock().unwrap().snapshot["systemCapture"]=json!(true);
    let updated=f.action(check).await.unwrap();
    assert!(updated.get("systemCapture").is_none());
    assert_eq!(f.service.lock().binding.as_ref().unwrap().window.system_capture,Some(true));
    assert_eq!(f.service.lock().binding.as_ref().unwrap().window.display_crop, None);
    assert_eq!(recovered["status"], PREVIEW_ONLY);
    assert_eq!(recovered["rows"][0]["name"], "合成会话");
    assert!(recovered["draftSession"].is_string());
}

#[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
#[tokio::test]
async fn visual_read_is_separate_from_watch_and_stops_on_session_change() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    for (mac,ax) in [(false,false),(true,false),(true,true)] {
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
        let choice=if ax {"ax"} else {""};
        let connect=if ax {"connect-mac-accessibility"} else {"connect-windows-direct"};
        let s=f.action(json!({"action":connect,"choice":choice,"windowsDirectConnectVersion":1,"macAccessibilityReadVersion":1,
            "click":{"time":time,"signature":sign(format!("wechat-connect-v1\n{nonce}\n{time}\nowner\npersona\n{choice}"))}})).await.unwrap();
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
        if ax {
            assert_eq!(s["accessibilityOnly"],true);
            assert!(s["windowsSubmitTextVersion"].is_null() && s["windowsDraftFillVersion"].is_null());
            assert!(f.action(start).await.is_err());
            continue;
        }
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

