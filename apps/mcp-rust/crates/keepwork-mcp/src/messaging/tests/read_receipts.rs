//! Isolated messaging read receipts regressions.
use super::*;

fn read_receipts_reply() -> Value {
    json!({"success":true,"errorCode":null,"errorMsg":null,"result":{
    "messageStatus":"SUCCESS","memberReadStatusList":[
        {"openDingTalkId":"read-user","userNick":"已读者","readStatus":"READ","readTime":"2026-12-29 12:33:36"},
        {"openDingTalkId":"unread-user","userNick":"未读者","readStatus":"UNREAD"}
    ]}})
}

fn read_receipts_cli(args: &[String]) -> Value {
    if args[0] == "event" {
        return json!({"identity":{"corp_id":"corp","user_id":"user"}});
    }
    assert_eq!(&args[..2], ["chat", "+messages-read-status"]);
    assert!(!args.contains(&"--yes".into()));
    assert!(!args.contains(&"--users".into()));
    assert!(args
        .windows(2)
        .any(|pair| pair == ["--profile", "corp:user"]));
    read_receipts_reply()
}

#[tokio::test]
async fn read_receipts_use_only_server_receipt_and_never_change_inbox_read_state() {
    let (f, mut input) = message_action_fixture("dingtalk", "sent", "out");
    {
        let mut inner = f.service.lock();
        let row = &mut inner.inbox.get_mut("binding").unwrap().messages[0];
        row["remoteMessageId"] = json!("native+message/1=");
        row["remoteConversationId"] = json!("native+group/1=");
    }
    input["remoteMessageId"] = json!("client-forged-id");
    input["remoteConversationId"] = json!("client-forged-chat");
    input.as_object_mut().unwrap().remove("action");
    input.as_object_mut().unwrap().remove("confirmed");
    let before = f.service.lock().inbox["binding"].to_json();
    let disk_before = std::fs::read(f.service.home.join("inbox.json")).ok();
    super::cli::DWS_FIXTURE
        .scope(
            |args| {
                if args[0] == "chat" {
                    assert!(args
                        .windows(2)
                        .any(|pair| pair == ["--message-id", "native+message/1="]));
                    assert!(args
                        .windows(2)
                        .any(|pair| pair == ["--conversation-id", "native+group/1="]));
                    assert!(!args.contains(&"client-forged-id".into()));
                }
                read_receipts_cli(args)
            },
            async {
                let response = f
                    .service
                    .inbox_message_read_status("owner", "default-persona", &input)
                    .await
                    .unwrap();
                assert_eq!(response["messageId"], "om_target");
                assert_eq!(response["conversation"], "oc_example");
                assert_eq!(response["unreadCount"], 1);
                assert_eq!(response["readCount"], 1);
                assert_eq!(response["unknownCount"], 0);
                assert_eq!(response["complete"], true);
            },
        )
        .await;
    assert_eq!(before, f.service.lock().inbox["binding"].to_json());
    assert_eq!(
        disk_before,
        std::fs::read(f.service.home.join("inbox.json")).ok()
    );
}

#[tokio::test]
async fn read_receipts_reject_wrong_owner_stale_message_and_unverified_targets_before_cli() {
    let (f, input) = message_action_fixture("dingtalk", "synced", "out");
    super::cli::DWS_FIXTURE
        .scope(|_| panic!("invalid target reached CLI"), async {
            assert!(f
                .service
                .inbox_message_read_status("other", "default-persona", &input)
                .await
                .is_err());
            assert!(f
                .service
                .inbox_message_read_status("owner", "other-persona", &input)
                .await
                .is_err());
            for (field, bad) in [
                ("binding", json!("unknown")),
                ("channel", json!("feishu")),
                ("conversation", json!("wrong")),
                ("messageId", json!("wrong")),
                ("time", json!(41)),
                ("time", json!("42")),
                ("direction", json!("in")),
            ] {
                let mut stale = input.clone();
                stale[field] = bad;
                assert!(f
                    .service
                    .inbox_message_read_status("owner", "default-persona", &stale)
                    .await
                    .is_err());
            }
            let row = f.service.lock().inbox["binding"].messages[0].clone();
            for (field, bad) in [
                ("direction", json!("in")),
                ("sentAs", json!("bot")),
                ("state", json!("sent")),
                ("state", json!("unknown")),
                ("state", json!("pending")),
                ("state", json!("failed")),
                ("kind", json!("direct")),
                ("remoteConversationId", json!("")),
            ] {
                f.service.lock().inbox.get_mut("binding").unwrap().messages[0][field] = bad;
                assert!(f
                    .service
                    .inbox_message_read_status("owner", "default-persona", &input)
                    .await
                    .is_err());
                f.service.lock().inbox.get_mut("binding").unwrap().messages[0] = row.clone();
            }
            f.service
                .lock()
                .inbox
                .get_mut("binding")
                .unwrap()
                .messages
                .push(row);
            assert!(f
                .service
                .inbox_message_read_status("owner", "default-persona", &input)
                .await
                .is_err());
        })
        .await;
    let (f, input) = message_action_fixture("feishu", "synced", "out");
    super::cli::DWS_FIXTURE
        .scope(|_| panic!("Feishu reached DWS"), async {
            assert!(f
                .service
                .inbox_message_read_status("owner", "default-persona", &input)
                .await
                .is_err());
        })
        .await;
}

#[tokio::test]
async fn read_receipts_verify_native_account_before_query() {
    let (f, input) = message_action_fixture("dingtalk", "synced", "out");
    super::cli::DWS_FIXTURE
        .scope(
            |args| {
                assert_eq!(args[0], "event");
                json!({"identity":{"corp_id":"corp","user_id":"other-user"}})
            },
            async {
                let error = f
                    .service
                    .inbox_message_read_status("owner", "default-persona", &input)
                    .await
                    .unwrap_err();
                assert!(error.message.contains("账号已变化"));
            },
        )
        .await;
}

fn read_receipts_persona(f: &LifecycleFixture, groups: Value) {
    let root = f.service.lock().runs["binding"].binding.root.clone();
    let key = sha256_hex(&[b"owner", b"\0", b"group-persona"]);
    f.service.personas.lock().rows.insert(
        key,
        json!({
            "id":"group-persona","name":"群分身","owner":"owner","root":root,
            "messaging":{"groups":groups}
        }),
    );
}

#[tokio::test]
async fn read_receipts_preserve_persona_group_channel_and_account_scope() {
    let (f, input) = message_action_fixture("dingtalk", "synced", "out");
    for group in [
        json!({"id":"other-group","channel":"dingtalk","account":"corp:user"}),
        json!({"id":"oc_example","channel":"feishu","account":"corp:user"}),
        json!({"id":"oc_example","channel":"dingtalk","account":"corp:other"}),
    ] {
        read_receipts_persona(&f, json!([group]));
        super::cli::DWS_FIXTURE
            .scope(|_| panic!("unassigned group reached CLI"), async {
                assert!(f
                    .service
                    .inbox_message_read_status("owner", "group-persona", &input)
                    .await
                    .is_err());
            })
            .await;
    }
    read_receipts_persona(
        &f,
        json!([{"id":"oc_example","channel":"dingtalk","account":"corp:user"}]),
    );
    super::cli::DWS_FIXTURE
        .scope(read_receipts_cli, async {
            assert_eq!(
                f.service
                    .inbox_message_read_status("owner", "group-persona", &input)
                    .await
                    .unwrap()["unreadCount"],
                1
            );
        })
        .await;
}

tokio::task_local! {
    static READ_RECEIPTS_CONTEXT: (Arc<MessagingService>, &'static str);
}

#[tokio::test]
async fn read_receipts_discard_results_when_owned_context_changes_across_native_calls() {
    for mutation in [
        "profile",
        "root",
        "owner",
        "closed",
        "message",
        "native-id",
        "groups",
        "before-query",
        "after-query-account",
    ] {
        let (f, input) = message_action_fixture("dingtalk", "synced", "out");
        read_receipts_persona(
            &f,
            json!([{"id":"oc_example","channel":"dingtalk","account":"corp:user"}]),
        );
        READ_RECEIPTS_CONTEXT.scope((Arc::clone(&f.service), mutation), async {
            super::cli::DWS_FIXTURE.scope(|args| {
                READ_RECEIPTS_CONTEXT.with(|(service, mutation)| {
                    if *mutation == "after-query-account" && args[0] == "event" {
                        let queried = service.lock().runs["binding"].error == "queried";
                        if queried {
                            return json!({"identity":{"corp_id":"corp","user_id":"other"}});
                        }
                    }
                    if *mutation == "before-query" && args[0] == "event" {
                        service.lock().runs.get_mut("binding").unwrap().binding.profile = "corp:other".into();
                    } else if args[0] == "chat" {
                        let mut inner = service.lock();
                        match *mutation {
                            "profile" => inner.runs.get_mut("binding").unwrap().binding.profile = "corp:other".into(),
                            "root" => inner.runs.get_mut("binding").unwrap().binding.root = "/changed".into(),
                            "owner" => {
                                // No persona root fallback after the binding loses ownership.
                                inner.runs.get_mut("binding").unwrap().binding.agent_owner = Some("other".into());
                                inner.runs.get_mut("binding").unwrap().binding.root = "/changed".into();
                            }
                            "closed" => inner.closed = true,
                            "message" => inner.inbox.get_mut("binding").unwrap().messages[0]["time"] = json!(43),
                            "native-id" => inner.inbox.get_mut("binding").unwrap().messages[0]["id"] = json!("different"),
                            "groups" => {
                                drop(inner);
                                let key = sha256_hex(&[b"owner", b"\0", b"group-persona"]);
                                service.personas.lock().rows.get_mut(&key).unwrap()["messaging"]["groups"] = json!([]);
                                return read_receipts_cli(args);
                            }
                            "after-query-account" => inner.runs.get_mut("binding").unwrap().error = "queried".into(),
                            "before-query" => panic!("changed account reached query"),
                            _ => unreachable!(),
                        }
                    }
                    read_receipts_cli(args)
                })
            }, async {
                assert!(f.service.inbox_message_read_status("owner", "group-persona", &input).await.is_err(), "{mutation}");
            }).await;
        }).await;
    }
}

#[test]
fn read_receipts_capability_is_additive_and_only_verified_outgoing_groups_are_decorated() {
    let (f, _) = message_action_fixture("dingtalk", "synced", "out");
    assert_eq!(
        f.service.agent_bindings("owner", "default-persona")[0]["inboxReadReceiptsVersion"],
        1
    );
    let view = f
        .service
        .inbox_window(
            "owner",
            "default-persona",
            "binding",
            "oc_example",
            i64::MAX,
            None,
        )
        .unwrap();
    assert_eq!(view["messages"][0]["canReadStatus"], true);
    let store = super::service::InboxStore::default();
    for (channel, state, direction, kind) in [
        ("feishu", "synced", "out", "group"),
        ("dingtalk", "sent", "out", "group"),
        ("dingtalk", "synced", "in", "group"),
        ("dingtalk", "synced", "out", "direct"),
    ] {
        let mut row = json!({"id":"native","conversation":"group","state":state,"direction":direction,"kind":kind});
        store.decorate_message_action(channel, &mut row);
        assert!(row.get("canReadStatus").is_none());
    }
    f.service
        .lock()
        .runs
        .get_mut("binding")
        .unwrap()
        .binding
        .channel = "feishu".into();
    assert!(f.service.agent_bindings("owner", "default-persona")[0]
        .get("inboxReadReceiptsVersion")
        .is_none());
}
