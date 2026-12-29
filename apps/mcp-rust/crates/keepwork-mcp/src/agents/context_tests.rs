use super::*;
use futures_util::StreamExt;

fn registration() -> Value {
    json!({"pageId":"page-a","generation":"generation-a","instructions":"Follow the selected skill.","revision":"abc123","tools":[{"name":"fixture_echo","description":"Fixture only","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"],"additionalProperties":false}},{"name":"read_file","description":"Read a granted file","inputSchema":{"type":"object"}},{"name":"delete_file","description":"Delete one file","inputSchema":{"type":"object"}}]})
}

fn query() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("pageId".into(), "page-a".into()),
        ("generation".into(), "generation-a".into()),
    ])
}

#[tokio::test]
async fn backend_approval_timeout_cancels_original_prompt_and_expires_the_result() {
    let manager = Arc::new(ContextManager::new());
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    manager.set_mode("owner", "conversation", "craft");
    manager.set_approval_mode("owner", "conversation", Some("ask"));
    let (sender, mut receiver) = mpsc::channel(16);
    manager
        .bindings
        .lock()
        .unwrap()
        .get_mut(&("owner".into(), "conversation".into()))
        .unwrap()
        .stream = Some(("fixture".into(), sender));
    let cloned = Arc::clone(&manager);
    let task = tokio::spawn(async move {
        cloned
            .authorize_workspace(
                "owner",
                "conversation",
                &json!({"operation":"write","path":"file.txt","content":"must not execute"}),
                None,
                None,
                Duration::from_millis(20),
            )
            .await
    });
    let event = receiver.recv().await.unwrap().unwrap();
    let event: Value =
        serde_json::from_str(event.split("data: ").nth(1).unwrap().trim()).unwrap();
    assert!(task.await.unwrap().unwrap_err().contains("expired"));
    let cancel = receiver.recv().await.unwrap().unwrap();
    assert!(cancel.starts_with("event: cancel\n"));
    let cancel: Value =
        serde_json::from_str(cancel.split("data: ").nth(1).unwrap().trim()).unwrap();
    assert_eq!(
        cancel,
        json!({"callId":event["callId"],"pageId":event["pageId"],"generation":event["generation"]})
    );
    assert!(
        manager.bindings.lock().unwrap()[&("owner".into(), "conversation".into())]
            .pending
            .is_empty()
    );
    let mut response = event;
    response["result"] = tool_result(json!({"approved":true}));
    assert!(manager.result("owner", "conversation", &response).is_err());
}

#[tokio::test]
async fn backend_approval_holds_original_file_change_and_invalidates_stale_consent() {
    for scenario in [
        "approve",
        "reject",
        "cancel",
        "revoke",
        "revision",
        "policy",
        "native-cancel",
    ] {
        let directory =
            std::env::temp_dir().join(format!("kp-context-gate-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let root = directory.canonicalize().unwrap();
        std::fs::write(root.join("file.txt"), "original").unwrap();
        let manager = Arc::new(ContextManager::new());
        manager
            .register("owner", "conversation", &registration())
            .unwrap();
        manager.credentials("owner", "conversation", &json!({"username":"tester","primaryId":"local","spaces":[{"id":"local","type":"local","root":root,"aliases":["local"]}]})).unwrap();
        manager.set_mode("owner", "conversation", "craft");
        manager.set_approval_mode("owner", "conversation", Some("ask"));
        let (sender, mut receiver) = mpsc::channel(16);
        manager
            .bindings
            .lock()
            .unwrap()
            .get_mut(&("owner".into(), "conversation".into()))
            .unwrap()
            .stream = Some(("fixture".into(), sender));
        let _ = manager
            .invoke(
                "owner",
                "conversation",
                "workspace_file",
                &json!({"operation":"read","path":"file.txt"}),
            )
            .await;
        let capability = manager.bindings.lock().unwrap()
            [&("owner".into(), "conversation".into())]
            .capability
            .clone();
        let cloned = Arc::clone(&manager);
        let task = tokio::spawn(async move {
            cloned.invoke_scoped("owner", "conversation", "workspace_file", &json!({"operation":"write","path":"file.txt","content":"approved","expectedContent":"original"}), None, Some("1".into())).await
        });
        let event = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let event: Value =
            serde_json::from_str(event.split("data: ").nth(1).unwrap().trim()).unwrap();
        assert_eq!(event["name"], "aichat_approve_tool");
        assert_eq!(event["arguments"]["approvalMode"], "ask");
        assert_eq!(event["arguments"]["approvalKind"], "edit");
        assert_eq!(
            std::fs::read_to_string(root.join("file.txt")).unwrap(),
            "original"
        );
        match scenario {
            "cancel" => manager.cancel("owner", "conversation"),
            "revoke" => manager.revoke("owner"),
            "revision" => {
                let mut updated = registration();
                updated["revision"] = json!("changed");
                manager.register("owner", "conversation", &updated).unwrap();
            }
            "policy" => manager.set_approval_mode("owner", "conversation", Some("readonly")),
            "native-cancel" => {
                manager
                    .cancel_request("owner", "conversation", &capability, &json!(1))
                    .unwrap();
            }
            _ => {}
        }
        if ["approve", "reject", "revision", "policy"].contains(&scenario) {
            let mut response = event.clone();
            response["result"] = tool_result(json!({"approved":scenario != "reject"}));
            assert!(manager
                .result("wrong-owner", "conversation", &response)
                .is_err());
            manager.result("owner", "conversation", &response).unwrap();
            assert!(manager.result("owner", "conversation", &response).is_err());
        }
        let result = task.await.unwrap();
        assert_eq!(
            result["isError"] == true,
            scenario != "approve",
            "{scenario}: {result}"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("file.txt")).unwrap(),
            if scenario == "approve" {
                "approved"
            } else {
                "original"
            }
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn context_credentials_and_capabilities_stay_private_and_scoped() {
    let manager = ContextManager::new();
    manager
        .register("owner-a", "conversation", &registration())
        .unwrap();
    manager
        .register("owner-b", "conversation", &registration())
        .unwrap();
    let a = manager.descriptor("owner-a", "conversation", 8123).unwrap();
    let b = manager.descriptor("owner-b", "conversation", 8123).unwrap();
    assert_ne!(a["env"], b["env"]);
    assert_eq!(a["args"][0], "--agent-tool-proxy");
    assert_eq!(a["args"][1], "http://127.0.0.1:8123/agents/tool-proxy");
    manager.credentials("owner-a","conversation",&json!({"username":"test-user","token":"private-cloud-token","git":{"github.com":"private-git-token"},"primaryId":"cloud","spaces":[{"id":"cloud","type":"project","aliases":[".brain"]}]})).unwrap();
    let snapshot = manager.snapshot("owner-a", "conversation").to_string();
    assert!(!snapshot.contains("private-cloud-token"));
    assert!(!snapshot.contains("private-git-token"));
    assert!(!snapshot.contains(a["env"][0]["value"].as_str().unwrap()));
    assert_eq!(
        manager.snapshot("owner-a", "conversation")["workspace"]["spaces"][0]
            ["backendAvailable"],
        false
    );
    assert!(manager.context("unknown-owner", "conversation").is_err());
    assert!(manager
        .context("owner-a", "conversation")
        .unwrap()
        .0
        .contains("LOCAL spaces only"));
    manager.revoke("owner-a");
    assert!(manager.descriptor("owner-a", "conversation", 8123).is_err());
    assert!(manager.descriptor("owner-b", "conversation", 8123).is_ok());
}

#[tokio::test]
async fn page_tool_round_trip_rejects_other_owners_and_stale_generations() {
    let manager = Arc::new(ContextManager::new());
    manager
        .register("owner-a", "conversation", &registration())
        .unwrap();
    manager
        .register("owner-b", "conversation", &registration())
        .unwrap();
    let response = manager.stream("owner-a", "conversation", &query()).unwrap();
    let mut stream = response.into_body().into_data_stream();
    assert!(
        String::from_utf8_lossy(&stream.next().await.unwrap().unwrap())
            .contains("event: ready")
    );
    let running = Arc::clone(&manager);
    let task = tokio::spawn(async move {
        running
            .invoke(
                "owner-a",
                "conversation",
                "fixture_echo",
                &json!({"text":"hello 中文"}),
            )
            .await
    });
    let frame = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let event: Value = serde_json::from_str(
        String::from_utf8_lossy(&frame)
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(event["arguments"]["text"], "hello 中文");
    let mut result = json!({"pageId":"page-a","generation":"generation-a","callId":event["callId"],"result":{"content":[{"type":"text","text":"confirmed"}]}});
    assert!(manager.result("owner-b", "conversation", &result).is_err());
    result["generation"] = json!("stale-generation");
    assert!(manager.result("owner-a", "conversation", &result).is_err());
    result["generation"] = json!("generation-a");
    manager.result("owner-a", "conversation", &result).unwrap();
    assert_eq!(task.await.unwrap()["content"][0]["text"], "confirmed");
    assert!(manager.result("owner-a", "conversation", &result).is_err());
    let mut replacement = registration();
    replacement["pageId"] = json!("other-page");
    assert!(manager
        .register("owner-a", "conversation", &replacement)
        .is_err());
    drop(stream);
    manager
        .register("owner-a", "conversation", &replacement)
        .unwrap();
    assert!(manager.stream("owner-a", "conversation", &query()).is_err());
}

#[tokio::test]
async fn tool_stream_disconnect_preserves_unknown_mutation_outcomes_without_replay() {
    let manager = Arc::new(ContextManager::new());
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    let response = manager.stream("owner", "conversation", &query()).unwrap();
    let mut stream = response.into_body().into_data_stream();
    stream.next().await.unwrap().unwrap();
    let running = Arc::clone(&manager);
    let task = tokio::spawn(async move {
        running
            .invoke("owner", "conversation", "delete_file", &json!({}))
            .await
    });
    let frame = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&frame).contains("delete_file"));
    drop(stream);
    let result = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["isError"], true);
    assert!(text(&result["content"][0], "text").contains("web_result_unknown"));
    let response = manager.stream("owner", "conversation", &query()).unwrap();
    let mut stream = response.into_body().into_data_stream();
    assert!(
        String::from_utf8_lossy(&stream.next().await.unwrap().unwrap())
            .contains("event: ready")
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(20), stream.next())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn plan_filters_mutating_tools_and_invalid_calls_never_dispatch() {
    let manager = ContextManager::new();
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    let invalid = manager
        .invoke("owner", "conversation", "fixture_echo", &json!({"text":3}))
        .await;
    assert_eq!(invalid["isError"], true);
    assert!(text(&invalid["content"][0], "text").contains("Invalid tool argument type"));
    manager.set_mode("owner", "conversation", "plan");
    let tools = manager.tools("owner", "conversation").unwrap();
    assert_eq!(tools["tools"].as_array().unwrap().len(), 1);
    assert_eq!(tools["tools"][0]["name"], "read_file");
    let denied = manager
        .invoke("owner", "conversation", "delete_file", &json!({}))
        .await;
    assert!(text(&denied["content"][0], "text").contains("Plan mode"));
    let offline = manager
        .invoke("owner", "conversation", "read_file", &json!({}))
        .await;
    assert!(text(&offline["content"][0], "text").contains("web_offline"));
}

#[test]
fn explicit_readonly_approvals_block_background_writes_and_unknown_web_tools() {
    let directory =
        std::env::temp_dir().join(format!("kp-context-approval-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let root = directory.canonicalize().unwrap();
    std::fs::write(root.join("file.txt"), "original").unwrap();
    let manager = ContextManager::new();
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    manager.credentials("owner", "conversation", &json!({"username":"tester","primaryId":"local","spaces":[{"id":"local","type":"local","root":root,"aliases":["local"]}]})).unwrap();
    for (mode, approval) in [
        ("craft", "read-only"),
        ("ask", "never"),
        ("plan", "untrusted"),
    ] {
        manager.set_mode("owner", "conversation", mode);
        manager.set_approval_mode("owner", "conversation", Some(approval));
        let tools = manager.tools("owner", "conversation").unwrap();
        assert!(!tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "delete_file" || tool["name"] == "fixture_echo"));
        let read = manager
            .local_file(
                "owner",
                "conversation",
                &json!({"operation":"read","path":"file.txt"}),
            )
            .unwrap();
        assert_eq!(read["content"], "original");
        let error = manager.local_file("owner", "conversation", &json!({"operation":"write","path":"file.txt","content":"not allowed","expectedContent":"original"})).unwrap_err();
        assert!(error.contains("read-only Codex approvals"));
        assert_eq!(
            std::fs::read_to_string(root.join("file.txt")).unwrap(),
            "original"
        );
    }
    // Removing the explicit choice restores the ordinary Craft contract.
    manager.set_mode("owner", "conversation", "craft");
    manager.set_approval_mode("owner", "conversation", None);
    manager.local_file("owner", "conversation", &json!({"operation":"write","path":"file.txt","content":"approved","expectedContent":"original"})).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("file.txt")).unwrap(),
        "approved"
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn explicit_readonly_approvals_reject_frontend_write_before_dispatch() {
    let manager = ContextManager::new();
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    manager.set_approval_mode("owner", "conversation", Some("read-only"));
    let denied = manager
        .invoke("owner", "conversation", "delete_file", &json!({}))
        .await;
    assert_eq!(denied["isError"], true);
    assert!(text(&denied["content"][0], "text").contains("read-only Codex approvals"));
    assert!(
        manager.bindings.lock().unwrap()[&("owner".into(), "conversation".into())]
            .pending
            .is_empty()
    );
}

#[test]
fn local_workspace_enforces_grants_read_before_write_and_mode_policy() {
    let directory = std::env::temp_dir().join(format!("kp-context-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let root = directory.canonicalize().unwrap();
    std::fs::write(root.join("file.txt"), "original\nline two").unwrap();
    let manager = ContextManager::new();
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    manager.credentials("owner","conversation",&json!({"username":"tester","primaryId":"local","spaces":[{"id":"local","type":"local","root":root,"aliases":["local",".brain"]}]})).unwrap();
    assert!(manager
        .local_file(
            "owner",
            "conversation",
            &json!({"operation":"write","path":"file.txt","content":"changed"})
        )
        .is_err());
    let read = manager
        .local_file(
            "owner",
            "conversation",
            &json!({"operation":"read","path":"//.brain/file.txt"}),
        )
        .unwrap();
    assert_eq!(read["content"], "original\nline two");
    std::fs::write(root.join("file.txt"), "external edit").unwrap();
    assert!(manager
        .local_file(
            "owner",
            "conversation",
            &json!({"operation":"write","path":"file.txt","content":"changed"})
        )
        .is_err());
    manager.local_file("owner","conversation",&json!({"operation":"write","path":"file.txt","content":"changed","expectedContent":"external edit"})).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("file.txt")).unwrap(),
        "changed"
    );
    assert!(manager
        .local_file(
            "owner",
            "conversation",
            &json!({"operation":"read","path":"../file.txt"})
        )
        .is_err());
    assert!(manager
        .local_file(
            "owner",
            "conversation",
            &json!({"operation":"write","path":"%2e%2e/file.txt","content":"escape"})
        )
        .is_err());
    assert!(manager.local_file("owner","conversation",&json!({"operation":"rename","path":"file.txt","newPath":"whiteboard/qa-artifacts.json","expectedContent":"changed"})).is_err());
    manager.set_mode("owner", "conversation", "ask");
    assert!(manager
        .local_file(
            "owner",
            "conversation",
            &json!({"operation":"write","path":"new.txt","content":"forbidden"})
        )
        .is_err());
    assert!(!root.join("new.txt").exists());
    #[cfg(unix)]
    {
        let outside =
            std::env::temp_dir().join(format!("kp-context-outside-{}", Uuid::new_v4()));
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "private").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        assert!(manager
            .local_file(
                "owner",
                "conversation",
                &json!({"operation":"read","path":"link/secret.txt"})
            )
            .is_err());
        std::fs::remove_dir_all(outside).unwrap();
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn proxy_rejects_nonloopback_origins_and_unknown_capabilities() {
    let manager = Arc::new(ContextManager::new());
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    let descriptor = manager.descriptor("owner", "conversation", 8123).unwrap();
    let capability = descriptor["env"][0]["value"].as_str().unwrap();
    let request = Request::builder()
        .method("POST")
        .header("origin", "http://127.0.0.1:8123")
        .header("authorization", format!("Bearer {capability}"))
        .header("content-type", "application/json")
        .body(Body::from("{\"method\":\"tools/list\"}"))
        .unwrap();
    assert_eq!(
        Arc::clone(&manager).handle_proxy(request).await.status(),
        StatusCode::FORBIDDEN
    );
    let request = Request::builder()
        .method("POST")
        .header("authorization", "Bearer unknown")
        .header("content-type", "application/json")
        .body(Body::from("{\"method\":\"tools/list\"}"))
        .unwrap();
    assert_eq!(
        manager.handle_proxy(request).await.status(),
        StatusCode::FORBIDDEN
    );
    assert!(proxy_main("https://example.com/agents/tool-proxy")
        .await
        .is_err());
    assert!(proxy_main("http://127.0.0.1:8123/other").await.is_err());
}

#[test]
fn git_draft_registration_preserves_data_without_claiming_remote_validation() {
    let directory = std::env::temp_dir().join(format!("kp-context-overlay-{}", Uuid::new_v4()));
    let manager = ContextManager {
        overlay_directory: directory.clone(),
        ..ContextManager::default()
    };
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    manager.credentials("owner","conversation",&json!({"username":"tester","primaryId":"git","spaces":[{"id":"git","type":"git","aliases":["git"],"host":"github.com","owner":"test-owner","repo":"test-repo","branch":"main"}]})).unwrap();
    let imported=manager.overlay("owner","conversation",&json!({"operation":"import","spaceId":"git","files":{"draft.md":{"content":"keep this draft","updatedAt":12345},"gone.md":{"content":"","updatedAt":1,"deleted":true,"baseHash":"existing-base"}}})).unwrap();
    assert_eq!(imported["files"]["draft.md"]["content"], "keep this draft");
    assert_eq!(imported["files"]["draft.md"]["remoteBaseUnknown"], true);
    assert_eq!(imported["files"]["gone.md"]["deleted"], true);
    assert_eq!(imported["files"]["gone.md"]["baseHash"], "existing-base");
    assert!(manager
        .overlay(
            "owner",
            "conversation",
            &json!({"operation":"check","spaceId":"git","files":imported["files"]})
        )
        .is_err());
    assert!(manager.overlay("owner","conversation",&json!({"operation":"import","spaceId":"git","files":{"draft.md":{"content":"conflicting draft"}}})).is_err());
    assert!(manager
        .overlay(
            "owner",
            "conversation",
            &json!({"operation":"drop","spaceId":"git","revision":0})
        )
        .is_err());
    let restored = ContextManager {
        overlay_directory: directory.clone(),
        ..ContextManager::default()
    };
    restored
        .register("owner", "conversation", &registration())
        .unwrap();
    restored.credentials("owner","conversation",&json!({"username":"tester","primaryId":"git","spaces":[{"id":"git","type":"git","aliases":["git"],"host":"github.com","owner":"test-owner","repo":"test-repo","branch":"main"}]})).unwrap();
    let persisted = restored
        .overlay(
            "owner",
            "conversation",
            &json!({"operation":"get","spaceId":"git"}),
        )
        .unwrap();
    assert_eq!(persisted, imported);
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn page_replacement_revokes_old_native_capability_and_local_grants() {
    let manager = ContextManager::new();
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    let descriptor = manager.descriptor("owner", "conversation", 8123).unwrap();
    let old = descriptor["env"][0]["value"].as_str().unwrap();
    manager.credentials("owner","conversation",&json!({"username":"tester","primaryId":"cloud","spaces":[{"id":"cloud","type":"project","aliases":["cloud"]}]})).unwrap();
    let mut replacement = registration();
    replacement["generation"] = json!("replacement-generation");
    manager
        .register("owner", "conversation", &replacement)
        .unwrap();
    assert_eq!(
        manager.snapshot("owner", "conversation")["workspace"]["authorized"],
        false
    );
    let result = manager
        .invoke_scoped(
            "owner",
            "conversation",
            "fixture_echo",
            &json!({"text":"stale"}),
            Some(old),
            None,
        )
        .await;
    assert!(text(&result["content"][0], "text").contains("capability expired"));
    let result = manager
        .invoke_scoped(
            "owner",
            "conversation",
            "workspace_file",
            &json!({"operation":"write","path":"stale.txt","content":"stale"}),
            Some(old),
            None,
        )
        .await;
    assert!(text(&result["content"][0], "text").contains("capability expired"));
}

#[tokio::test]
async fn native_cancellation_handles_pre_dispatch_and_in_flight_calls() {
    let manager = Arc::new(ContextManager::new());
    manager
        .register("owner", "conversation", &registration())
        .unwrap();
    let descriptor = manager.descriptor("owner", "conversation", 8123).unwrap();
    let capability = descriptor["env"][0]["value"].as_str().unwrap();
    manager
        .cancel_request("owner", "conversation", capability, &json!(1))
        .unwrap();
    let before = manager
        .invoke_scoped(
            "owner",
            "conversation",
            "delete_file",
            &json!({}),
            Some(capability),
            Some("1".into()),
        )
        .await;
    assert!(text(&before["content"][0], "text").contains("cancelled before dispatch"));
    let response = manager.stream("owner", "conversation", &query()).unwrap();
    let mut stream = response.into_body().into_data_stream();
    stream.next().await.unwrap().unwrap();
    let running = Arc::clone(&manager);
    let token = capability.to_string();
    let task = tokio::spawn(async move {
        running
            .invoke_scoped(
                "owner",
                "conversation",
                "delete_file",
                &json!({}),
                Some(&token),
                Some("2".into()),
            )
            .await
    });
    let frame = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&frame).contains("event: tool"));
    manager
        .cancel_request("owner", "conversation", capability, &json!(2))
        .unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&frame).contains("event: cancel"));
    let result = task.await.unwrap();
    assert_eq!(result["isError"], true);
    assert!(text(&result["content"][0], "text").contains("web_result_unknown"));
}
