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

