//! Isolated messaging enterprise regressions.
use super::*;

fn two_enterprises() -> LifecycleFixture {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    let a = inner.runs.get_mut("binding").unwrap();
    a.binding.root = valid_root(&a.binding.root).unwrap();
    a.binding.agent_id = Some("default-persona".into());
    a.binding.agent_owner = Some("owner".into());
    let mut b = a.binding.clone();
    b.id = "second".into();
    b.profile = "other:user".into();
    let root = Path::new(&b.root);
    std::fs::write(
        root.join(RULE_DIR).join("config.json"),
        json!({"version":1,"keywords":["hello"],"groups":["group"],"knowledge":[]}).to_string(),
    )
    .unwrap();
    let config = read_rules(&b.root, None).unwrap().0;
    inner
        .runs
        .insert(b.id.clone(), MessagingService::new_runtime(b));
    for run in inner.runs.values_mut() {
        run.status = "listening".into();
        run.identity = run.binding.profile.clone();
        run.self_id = format!("self-{}", run.binding.id);
        run.since = 0;
        run.subscriptions = subscription_key(&config, false);
    }
    drop(inner);
    f
}

#[test]
fn private_chat_permission_is_local_to_the_receipt_not_the_listener() {
    let f = two_enterprises();
    let incoming = message("shared", "private", "hello", "direct");
    let mut inner = f.service.lock();
    for id in ["binding", "second"] {
        assert!(matches!(
            inbox::decide_incoming(&mut inner, id, &incoming, false, false),
            inbox::IncomingDecision::SaveQueue
        ));
    }
    let receipt = |id: &str| {
        inner.runs[id].receipts[0]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (first, second) = (receipt("binding"), receipt("second"));
    drop(inner);
    f.service.set_receipt("binding", &first, "done", None);
    let error = cli::classify_cli_error("", "CrossOrgPermissionDenied private-value", false);
    assert!(!error.uncertain);
    assert!(error.message.contains("CrossOrgPermissionDenied"));
    assert!(!error.message.contains("private-value"));
    assert!(!needs_login_text(&error.message));
    f.service.fail_job("second", &second, &error.message);
    let views = f.service.list_views();
    assert_eq!(views[0]["recent"][0]["state"], "done");
    assert_eq!(views[1]["recent"][0]["state"], "error");
    assert_eq!(views[1]["recent"][0]["reason"], error.message);
    for view in views {
        assert_eq!(view["listening"], true);
        assert_eq!(view["error"], "");
    }
    let login = cli::classify_cli_error("", "expired token", false);
    f.service.fail_job("second", &second, &login.message);
    let generic = cli::classify_cli_error("", "permission denied", false);
    f.service.fail_job("second", &second, &generic.message);
    assert_eq!(
        f.service.lock().runs["second"].error,
        "DingTalk login required"
    );
}

fn admit_group(inner: &mut service::Inner, id: &str, message: &Incoming) -> Option<String> {
    let decision = inbox::decide_incoming(inner, id, message, message.recovered, false);
    enterprise::admit(inner, id, message, decision).1
}

#[tokio::test]
async fn enterprise_candidates_prefer_one_mention_or_quote_before_generation() {
    for kind in ["mention", "quote", "overlapping-at"] {
        let f = two_enterprises();
        let mut m = message("one", "group", "hello", "group");
        let key = admit_group(&mut f.service.lock(), "binding", &m).unwrap();
        assert!(f.service.claim_next_job("binding").await.is_none());
        if kind == "overlapping-at" {
            assert!(admit_group(&mut f.service.lock(), "second", &m).is_none());
        }
        if kind == "quote" {
            m.quoted = Some(QuotedMessage {
                sender: "self-second".into(),
                id: "previous".into(),
                text: "old".into(),
            });
        } else {
            m.kind = "mention".into();
        }
        assert!(admit_group(&mut f.service.lock(), "second", &m).is_none());
        assert!(f.service.claim_next_job("second").await.is_none());
        assert_eq!(enterprise::settle(&mut f.service.lock(), &key).len(), 2);
        assert!(f.service.claim_next_job("binding").await.is_none());
        elapse_wait(&f.service, "second");
        assert!(f.service.claim_next_job("second").await.is_some());
        assert_eq!(
            f.service.lock().runs["binding"].receipts[0]["reason"],
            "duplicate-enterprise"
        );
    }
}

#[tokio::test]
async fn enterprise_ambiguous_deliveries_stay_in_both_inboxes_without_automatic_reply() {
    for kind in ["mention", "group"] {
        let f = two_enterprises();
        let incoming = message("one", "group", "hello", kind);
        let key = admit_group(&mut f.service.lock(), "binding", &incoming).unwrap();
        assert!(admit_group(&mut f.service.lock(), "second", &incoming).is_none());
        enterprise::settle(&mut f.service.lock(), &key);
        for id in ["binding", "second"] {
            assert!(f.service.claim_next_job(id).await.is_none());
            let inner = f.service.lock();
            assert_eq!(inner.inbox[id].messages[0]["needsAttention"], true);
            assert_eq!(inner.runs[id].receipts[0]["reason"], "ambiguous-enterprise");
            assert!(inner.inbox[id].auto_reply_times.is_empty());
        }
    }
}

#[test]
fn enterprise_late_delivery_after_restart_is_not_replayed_or_confused_with_another_group() {
    let f = two_enterprises();
    let mut incoming = message("one", "group", "hello", "mention");
    let key = admit_group(&mut f.service.lock(), "binding", &incoming).unwrap();
    enterprise::settle(&mut f.service.lock(), &key);
    f.service.save_all("binding");
    let service = MessagingService::open(
        f.home.join("messaging"),
        Arc::clone(&f.service.personas),
        Arc::clone(&f.service.presence),
    );
    let mut inner = service.lock();
    assert!(inner.runs.values().all(|r| r.binding.enabled));
    let b = inner.runs.get_mut("second").unwrap();
    b.status = "listening".into();
    b.identity = b.binding.profile.clone();
    b.subscriptions = subscription_key(&read_rules(&b.binding.root, None).unwrap().0, false);
    // A fresh delivery on the second enterprise still uses shared deduplication.
    b.since = 0;
    assert!(admit_group(&mut inner, "second", &incoming).is_none());
    assert!(inner.runs["second"].queues["group"].is_empty());
    assert_eq!(
        inner.runs["second"].receipts[0]["reason"],
        "duplicate-enterprise"
    );
    incoming.conversation = "different".into();
    assert!(admit_group(&mut inner, "second", &incoming).is_some());
    assert_eq!(inner.runs["second"].queues["different"].len(), 1);
}

#[tokio::test]
async fn enterprise_rejects_misrouted_private_group_and_mention_events() {
    let f = two_enterprises();
    for kind in [
        "user_im_message_receive_o2o_all",
        "user_im_message_receive_group_all",
        "user_im_message_receive_at",
    ] {
        for field in ["corp_id", "corpId"] {
            let event = json!({"type":kind,field:"other","message_id":"one","content":"hello",
                "conversation_id":"group","sender_open_dingtalk_id":"someone","create_time":now_ms()});
            assert!(incoming_from_event(&event).is_some());
            f.service.receive_event("binding", 0, event).await;
        }
    }
    assert!(f.service.lock().inbox.is_empty());
}
