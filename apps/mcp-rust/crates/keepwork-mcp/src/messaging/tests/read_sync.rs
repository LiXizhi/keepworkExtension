use super::*;

fn read_fixture() -> (LifecycleFixture, Value) {
    let (fixture, mut input) = message_action_fixture("dingtalk", "synced", "in");
    input["direction"] = json!("in");
    input["channel"] = json!("dingtalk");
    (fixture, input)
}

async fn read(fixture: &LifecycleFixture, input: &Value) -> Result<Value, MessageError> {
    fixture
        .service
        .inbox_action_request(
            "owner",
            "default-persona",
            "binding",
            "oc_example",
            "read",
            true,
            Some(input),
        )
        .await
}

fn success(arguments: &[String]) -> Value {
    assert!(arguments
        .windows(2)
        .any(|pair| pair == ["--profile", "corp:user"]));
    if arguments[0] == "event" {
        return json!({"identity":{"corp_id":"corp","user_id":"user"}});
    }
    assert_eq!(
        arguments,
        [
            "chat",
            "mark-read",
            "--conversation-id",
            "oc_example",
            "--message-id",
            "om_target",
            "--profile",
            "corp:user",
            "--format",
            "json"
        ]
    );
    json!({"success":true,"result":{"success":true}})
}

#[tokio::test]
async fn read_position_uses_exact_native_inbound_position_and_never_changes_local_read() {
    let (fixture, input) = read_fixture();
    let before = fixture.service.lock().inbox["binding"].to_json();
    super::super::cli::DWS_FIXTURE
        .scope(success, async {
            let value = read(&fixture, &input).await.unwrap();
            assert_eq!(value["readPositionSynced"], true);
            assert_eq!(value["messageId"], "om_target");
            assert_eq!(value["time"], 42);
            assert_eq!(value["conversation"], "oc_example");
        })
        .await;
    assert_eq!(fixture.service.lock().inbox["binding"].to_json(), before);
    let binding = &fixture.service.agent_bindings("owner", "default-persona")[0];
    assert_eq!(binding["inboxReadPositionVersion"], 1);
    assert_eq!(binding["inboxReadVersion"], 1);
}

#[tokio::test]
async fn read_position_invalid_or_unowned_targets_never_invoke_the_cli() {
    for (field, invalid) in [
        ("messageId", json!("other")),
        ("messageId", json!("--inject")),
        ("time", json!(43)),
        ("time", json!("42")),
        ("direction", json!("out")),
        ("channel", json!("feishu")),
    ] {
        let (fixture, mut input) = read_fixture();
        input[field] = invalid;
        super::super::cli::DWS_FIXTURE
            .scope(|_| panic!("invalid read reached native CLI"), async {
                assert!(read(&fixture, &input).await.is_err());
            })
            .await;
    }
    let (fixture, input) = read_fixture();
    super::super::cli::DWS_FIXTURE
        .scope(|_| panic!("unowned read reached native CLI"), async {
            assert!(fixture
                .service
                .inbox_action_request(
                    "other",
                    "default-persona",
                    "binding",
                    "oc_example",
                    "read",
                    true,
                    Some(&input)
                )
                .await
                .is_err());
            assert!(fixture
                .service
                .inbox_action_request(
                    "owner",
                    "other",
                    "binding",
                    "oc_example",
                    "read",
                    true,
                    Some(&input)
                )
                .await
                .is_err());
            assert!(fixture
                .service
                .inbox_action_request(
                    "owner",
                    "default-persona",
                    "binding",
                    "wrong",
                    "read",
                    true,
                    Some(&input)
                )
                .await
                .is_err());
            assert!(fixture
                .service
                .inbox_action_request(
                    "owner",
                    "default-persona",
                    "binding",
                    "oc_example",
                    "read",
                    false,
                    Some(&input)
                )
                .await
                .is_err());
        })
        .await;
}

#[tokio::test]
async fn read_position_rejects_duplicate_outgoing_synthetic_and_changed_rows() {
    for change in [
        "duplicate",
        "outgoing",
        "synthetic",
        "time",
        "channel",
        "closed",
    ] {
        let (fixture, input) = read_fixture();
        {
            let mut inner = fixture.service.lock();
            match change {
                "duplicate" => {
                    let row = inner.inbox["binding"].messages[0].clone();
                    inner.inbox.get_mut("binding").unwrap().messages.push(row);
                }
                "outgoing" => {
                    inner.inbox.get_mut("binding").unwrap().messages[0]["direction"] = json!("out")
                }
                "synthetic" => {
                    inner.inbox.get_mut("binding").unwrap().messages[0]["localTextReply"] =
                        json!(true)
                }
                "time" => inner.inbox.get_mut("binding").unwrap().messages[0]["time"] = json!(0),
                "channel" => {
                    inner.runs.get_mut("binding").unwrap().binding.channel = "feishu".into()
                }
                _ => inner.closed = true,
            }
        }
        super::super::cli::DWS_FIXTURE
            .scope(|_| panic!("changed row reached native CLI"), async {
                assert!(read(&fixture, &input).await.is_err(), "{change}");
            })
            .await;
    }
}

#[tokio::test]
async fn read_position_failure_does_not_undo_independent_local_ack_or_read_other_chats() {
    for response in [
        json!({"success":false}),
        json!({"result":{"success":true,"partial":true}}),
        json!({"success":true,"errorCode":7}),
        json!({}),
        json!({"success":true,"uncertain":true}),
        json!({"success":true,"result":{"status":"PENDING"}}),
        json!({"success":true,"result":{"messageId":"different"}}),
    ] {
        let (fixture, input) = read_fixture();
        fixture
            .service
            .inbox_action("owner", "default-persona", "binding", "oc_example", "read")
            .unwrap();
        let before = fixture.service.lock().inbox["binding"].to_json();
        READ_RESULT
            .scope(
                response,
                super::super::cli::DWS_FIXTURE.scope(
                    |arguments| {
                        if arguments[0] == "event" {
                            return json!({"identity":{"corp_id":"corp","user_id":"user"}});
                        }
                        assert_eq!(arguments[1], "mark-read");
                        READ_RESULT.with(Clone::clone)
                    },
                    async {
                        assert!(read(&fixture, &input).await.is_err());
                    },
                ),
            )
            .await;
        assert_eq!(fixture.service.lock().inbox["binding"].to_json(), before);
        assert!(fixture.service.lock().inbox["binding"]
            .read
            .get("different")
            .is_none());
    }
}

tokio::task_local! {
    static READ_RESULT: Value;
    static READ_SERVICE: Arc<MessagingService>;
    static READ_CHANGE: &'static str;
}

#[tokio::test]
async fn read_position_rechecks_context_after_native_awaits() {
    for change in [
        "account-before",
        "owner-before",
        "row-before",
        "row-after",
        "account-after",
        "identity-after",
        "generation-before",
        "generation-after",
    ] {
        let (fixture, input) = read_fixture();
        READ_SERVICE
            .scope(
                fixture.service.clone(),
                READ_CHANGE.scope(
                    change,
                    super::super::cli::DWS_FIXTURE.scope(
                        |arguments| {
                            let change = READ_CHANGE.with(|v| *v);
                            if arguments[0] == "event" {
                                if change.ends_with("before") {
                                    READ_SERVICE.with(|svc| {
                                        let mut inner = svc.lock();
                                        match change {
                                            "account-before" => {
                                                inner
                                                    .runs
                                                    .get_mut("binding")
                                                    .unwrap()
                                                    .binding
                                                    .profile = "other:user".into()
                                            }
                                            "generation-before" => {
                                                inner
                                                    .runs
                                                    .get_mut("binding")
                                                    .unwrap()
                                                    .generation += 1;
                                            }
                                            "owner-before" => {
                                                inner
                                                    .runs
                                                    .get_mut("binding")
                                                    .unwrap()
                                                    .binding
                                                    .agent_owner = Some("other".into())
                                            }
                                            _ => {
                                                inner.inbox.get_mut("binding").unwrap().messages
                                                    [0]["time"] = json!(43)
                                            }
                                        }
                                    });
                                }
                                if change == "identity-after" {
                                    return READ_SERVICE.with(|svc| {
                                        if svc.lock().inbox["binding"]
                                            .read
                                            .contains_key("native-called")
                                        {
                                            json!({"identity":{"corp_id":"other","user_id":"user"}})
                                        } else {
                                            json!({"identity":{"corp_id":"corp","user_id":"user"}})
                                        }
                                    });
                                }
                                return json!({"identity":{"corp_id":"corp","user_id":"user"}});
                            }
                            assert!(
                                !change.ends_with("before"),
                                "stale context dispatched mark-read"
                            );
                            assert_eq!(arguments[1], "mark-read");
                            READ_SERVICE.with(|svc| {
                                let mut inner = svc.lock();
                                match change {
                                    "generation-after" => {
                                        inner.runs.get_mut("binding").unwrap().generation += 1;
                                    }
                                    "account-after" => {
                                        inner.runs.get_mut("binding").unwrap().binding.profile =
                                            "other:user".into()
                                    }
                                    "row-after" => {
                                        inner.inbox.get_mut("binding").unwrap().messages[0]
                                            ["time"] = json!(43)
                                    }
                                    _ => {
                                        inner
                                            .inbox
                                            .get_mut("binding")
                                            .unwrap()
                                            .read
                                            .insert("native-called".into(), 1);
                                    }
                                }
                            });
                            json!({"success":true})
                        },
                        async {
                            assert!(read(&fixture, &input).await.is_err(), "{change}");
                        },
                    ),
                ),
            )
            .await;
    }
}

#[tokio::test]
async fn read_position_direct_chat_verifies_native_conversation_instead_of_using_peer_alias() {
    let (fixture, input) = read_fixture();
    {
        let mut inner = fixture.service.lock();
        let row = &mut inner.inbox.get_mut("binding").unwrap().messages[0];
        row["kind"] = json!("direct");
        row["sender"] = json!("oc_example");
    }
    super::super::cli::DWS_FIXTURE.scope(|arguments| {
        if arguments[0]=="event" {return json!({"identity":{"corp_id":"corp","user_id":"user"}});}
        if arguments[1]=="+conversation-info" {
            assert!(arguments.windows(2).any(|pair| pair==["--open-dingtalk-id","oc_example"]));
            return json!({"result":{"conversationInfo":{"singleChat":true,"openConversationId":"native-cid"}}});
        }
        assert_eq!(arguments[1],"mark-read");
        assert!(arguments.windows(2).any(|pair| pair==["--conversation-id","native-cid"]));
        assert!(arguments.windows(2).any(|pair| pair==["--message-id","om_target"]));
        json!({"success":true})
    }, async {assert_eq!(read(&fixture,&input).await.unwrap()["readPositionSynced"],true);}).await;
}

#[tokio::test]
async fn read_position_preserves_legacy_local_and_remote_red_point_contracts() {
    let (fixture, _) = read_fixture();
    super::super::cli::DWS_FIXTURE
        .scope(|_| panic!("legacy local read reached CLI"), async {
            assert_eq!(
                fixture
                    .service
                    .inbox_action_request(
                        "owner",
                        "default-persona",
                        "binding",
                        "oc_example",
                        "read",
                        false,
                        None
                    )
                    .await
                    .unwrap()["ok"],
                true
            );
        })
        .await;
    super::super::cli::DWS_FIXTURE
        .scope(
            |arguments| {
                if arguments[0] == "event" {
                    return json!({"identity":{"corp_id":"corp","user_id":"user"}});
                }
                assert_eq!(arguments[1], "clear-red-point");
                assert!(!arguments.contains(&"--message-id".into()));
                json!({"success":true})
            },
            async {
                let result = fixture
                    .service
                    .inbox_action_request(
                        "owner",
                        "default-persona",
                        "binding",
                        "oc_example",
                        "read",
                        true,
                        None,
                    )
                    .await
                    .unwrap();
                assert_eq!(result["remoteSynced"], true);
                assert!(result.get("readPositionSynced").is_none());
            },
        )
        .await;
}

#[tokio::test]
async fn read_position_local_ack_is_durable_and_storage_failure_preserves_memory() {
    let (fixture, _) = read_fixture();
    fixture
        .service
        .inbox_action_request(
            "owner",
            "default-persona",
            "binding",
            "oc_example",
            "read",
            false,
            None,
        )
        .await
        .unwrap();
    let disk: Value =
        serde_json::from_slice(&std::fs::read(fixture.service.home.join("inbox.json")).unwrap())
            .unwrap();
    assert!(disk["binding"]["read"]["oc_example"]
        .as_i64()
        .is_some_and(|time| time > 0));
    let before = fixture.service.lock().inbox["binding"].to_json();
    std::fs::remove_file(fixture.service.home.join("inbox.json")).unwrap();
    std::fs::create_dir(fixture.service.home.join("inbox.json")).unwrap();
    super::super::cli::DWS_FIXTURE
        .scope(
            |_| panic!("local storage failure reached native CLI"),
            async {
                assert!(fixture
                    .service
                    .inbox_action_request(
                        "owner",
                        "default-persona",
                        "binding",
                        "other",
                        "read",
                        false,
                        None
                    )
                    .await
                    .is_err());
            },
        )
        .await;
    assert_eq!(fixture.service.lock().inbox["binding"].to_json(), before);
}

#[tokio::test]
async fn read_position_requires_assigned_persona_group_channel_and_account() {
    let (fixture, input) = read_fixture();
    let root = fixture.service.lock().runs["binding"].binding.root.clone();
    let key = sha256_hex(&[b"owner", b"\0", b"group-persona"]);
    let set_groups = |groups: Value| {
        fixture.service.personas.lock().rows.insert(
            key.clone(),
            json!({
                "id":"group-persona","name":"群分身","owner":"owner","root":root,
                "messaging":{"groups":groups}
            }),
        );
    };
    for group in [
        json!({"id":"other","channel":"dingtalk","account":"corp:user"}),
        json!({"id":"oc_example","channel":"feishu","account":"corp:user"}),
        json!({"id":"oc_example","channel":"dingtalk","account":"corp:other"}),
    ] {
        set_groups(json!([group]));
        super::super::cli::DWS_FIXTURE
            .scope(
                |_| panic!("unassigned persona group reached native CLI"),
                async {
                    assert!(fixture
                        .service
                        .inbox_action_request(
                            "owner",
                            "group-persona",
                            "binding",
                            "oc_example",
                            "read",
                            true,
                            Some(&input)
                        )
                        .await
                        .is_err());
                },
            )
            .await;
    }
    set_groups(json!([{"id":"oc_example","channel":"dingtalk","account":"corp:user"}]));
    super::super::cli::DWS_FIXTURE
        .scope(success, async {
            assert_eq!(
                fixture
                    .service
                    .inbox_action_request(
                        "owner",
                        "group-persona",
                        "binding",
                        "oc_example",
                        "read",
                        true,
                        Some(&input)
                    )
                    .await
                    .unwrap()["readPositionSynced"],
                true
            );
        })
        .await;
    fixture
        .service
        .lock()
        .inbox
        .get_mut("binding")
        .unwrap()
        .messages[0]["kind"] = json!("direct");
    super::super::cli::DWS_FIXTURE
        .scope(
            |_| panic!("group persona direct message reached native CLI"),
            async {
                assert!(fixture
                    .service
                    .inbox_action_request(
                        "owner",
                        "group-persona",
                        "binding",
                        "oc_example",
                        "read",
                        true,
                        Some(&input)
                    )
                    .await
                    .is_err());
            },
        )
        .await;
}
