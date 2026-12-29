//! Isolated messaging message actions regressions.
use super::*;

#[tokio::test]
async fn message_delete_is_local_durable_and_history_cannot_revive_it() {
    for channel in ["feishu", "dingtalk"] {
        let (f, mut action) = message_action_fixture(channel, "failed", "out");
        let svc = &f.service;
        let call = |input: Value| async move {
            svc.inbox_message_action("owner", "default-persona", &input)
                .await
        };
        assert!(call(action.clone()).await.is_err());
        action["action"] = json!("delete");
        assert!(svc
            .inbox_message_action("other", "default-persona", &action)
            .await
            .is_err());
        let row = svc.lock().inbox["binding"].messages[0].clone();
        assert_eq!(call(action).await.unwrap()["state"], "deleted");
        let disk: Value =
            serde_json::from_slice(&std::fs::read(svc.home.join("inbox.json")).unwrap()).unwrap();
        let store = super::service::InboxStore::from_json(&disk["binding"]);
        assert_eq!(store.messages.len(), 1);
        assert_eq!(store.messages[0]["id"], "om_other");
        let mut inner = svc.lock();
        inner.inbox.insert("binding".into(), store);
        assert_eq!(
            svc.store_history(&mut inner, "binding", [row], false)
                .unwrap(),
            0
        );
        assert_eq!(inner.inbox["binding"].messages.len(), 1);
    }
}

#[tokio::test]
async fn message_recall_checks_confirmation_identity_target_and_no_replay() {
    let (f, mut input) = message_action_fixture("feishu", "sent", "out");
    let svc = &f.service;
    svc.lock().inbox.get_mut("binding").unwrap().messages[0]["remoteMessageId"] =
        json!("om_native");
    let call = |v: Value| async move {
        svc.inbox_message_action("owner", "default-persona", &v)
            .await
    };
    for (field, bad) in [
        ("confirmed", json!(false)),
        ("direction", json!("in")),
        ("time", json!(11)),
        ("conversation", json!("oc_wrong")),
        ("messageId", json!("om_wrong")),
        ("channel", json!("dingtalk")),
    ] {
        let mut stale = input.clone();
        stale[field] = bad;
        assert!(call(stale).await.is_err());
    }
    input["remoteMessageId"] = json!("om_wrong");
    super::cli::LARK_FIXTURE
        .scope(|_| json!({}), async {
            assert!(call(input.clone()).await.is_err());
        })
        .await;
    assert!(svc.lock().inbox["binding"].message_actions.is_empty());
    super::cli::LARK_FIXTURE.scope(|a| {
        if a[0]=="auth" {return json!({"appId":"corp","identities":{"user":{"openId":"user","verified":true,"available":true,"status":"ready"}}});}
        assert_eq!(&a[..5],["im","messages","delete","--message-id","om_native"]);
        assert!(a.windows(2).any(|v|v==["--as","user"]));
        assert!(a.contains(&"--yes".into()));
        json!({"code":0,"data":{}})
    },async {
        assert_eq!(call(input.clone()).await.unwrap()["state"],"recalled");
        assert!(call(input).await.is_err());
    }).await;
    assert_eq!(svc.lock().inbox["binding"].messages.len(), 1);
    let (g, action) = message_action_fixture("dingtalk", "synced", "out");
    let call = || {
        g.service
            .inbox_message_action("owner", "default-persona", &action)
    };
    super::cli::DWS_FIXTURE
        .scope(
            |a| {
                if a[0] == "event" {
                    return json!({"identity":{"corp_id":"corp","user_id":"user"}});
                }
                assert_eq!(
                    &a[..4],
                    ["chat", "+messages-recall", "--msg-id", "om_target"]
                );
                assert!(a
                    .windows(2)
                    .any(|v| v == ["--conversation-id", "oc_example"]));
                json!({"result":{"status":"PENDING"}})
            },
            async {
                assert_eq!(call().await.unwrap()["state"], "unknown");
            },
        )
        .await;
    super::cli::DWS_FIXTURE
        .scope(
            |a| {
                assert_eq!(a[0], "event");
                json!({"identity":{"corp_id":"corp","user_id":"user"}})
            },
            async {
                assert!(call().await.is_err());
            },
        )
        .await;
    assert_eq!(g.service.lock().inbox["binding"].messages.len(), 2);
}

#[tokio::test]
async fn message_recall_dingtalk_direct_uses_the_receipt_not_the_peer_id() {
    let (f, action) = message_action_fixture("dingtalk", "sent", "out");
    {
        let mut inner = f.service.lock();
        let row = &mut inner.inbox.get_mut("binding").unwrap().messages[0];
        row["kind"] = json!("direct");
        row["remoteMessageId"] = json!("native+ding/1=");
    }
    super::cli::DWS_FIXTURE
        .scope(
            |a| {
                if a[0] == "event" {
                    return json!({"identity":{"corp_id":"corp","user_id":"user"}});
                }
                assert_eq!(
                    &a[..4],
                    ["chat", "+messages-recall", "--msg-id", "native+ding/1="]
                );
                assert!(!a.contains(&"--conversation-id".into()));
                json!({"result":{"success":true}})
            },
            async {
                let receipt = f
                    .service
                    .inbox_message_action("owner", "default-persona", &action)
                    .await
                    .unwrap();
                assert_eq!(receipt["state"], "recalled");
            },
        )
        .await;
    let inner = f.service.lock();
    assert!(inner.inbox["binding"].removed("oc_example", "native+ding/1="));
    assert_eq!(inner.inbox["binding"].messages.len(), 1);
}

#[tokio::test]
async fn message_recall_never_dispatches_incoming_unknown_or_synthetic_ids() {
    for (state, dir) in [
        ("synced", "in"),
        ("unknown", "out"),
        ("pending", "out"),
        ("sent", "out"),
    ] {
        let (f, action) = message_action_fixture("dingtalk", state, dir);
        super::cli::DWS_FIXTURE
            .scope(|_| panic!("unexpected CLI"), async {
                assert!(f
                    .service
                    .inbox_message_action("owner", "default-persona", &action)
                    .await
                    .is_err());
            })
            .await;
    }
}

#[test]
fn live_messages_with_the_same_id_in_different_conversations_are_kept_separately() {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    inner.runs.get_mut("binding").unwrap().since = 0;
    inner.runs.get_mut("binding").unwrap().subscriptions =
        subscription_key(&MessageConfig::default(), false);
    for conversation in ["first", "second"] {
        let incoming = message("shared-id", conversation, "hello", "direct");
        assert!(matches!(
            super::inbox::decide_incoming(&mut inner, "binding", &incoming, false, false),
            super::inbox::IncomingDecision::SaveQueue
        ));
    }
    assert_eq!(inner.inbox["binding"].messages.len(), 2);
    assert_eq!(inner.inbox["binding"].messages[0]["conversation"], "first");
    assert_eq!(inner.inbox["binding"].messages[1]["conversation"], "second");
}
