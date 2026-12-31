//! Isolated messaging lifecycle regressions.
use super::*;

#[test]
fn dingtalk_sync_loss_restores_only_the_correct_organization() {
    let f = LifecycleFixture::new();
    f.service.lock().runs.clear();
    let root = f.home.join("brain");
    for profile in ["a:user", "b:user"] {
        let row = f
            .service
            .http_configure(
                &json!({"root":root,"profile":profile,"config":default_config(),"prompt":profile}),
            )
            .unwrap();
        f.service
            .bind_agent("owner", "agent", row["id"].as_str().unwrap(), false)
            .unwrap();
    }
    std::fs::remove_dir_all(root.join(RULE_DIR)).unwrap();
    let inner = f.service.lock();
    for run in inner.runs.values() {
        let b = &run.binding;
        super::rule_backup::ensure(&f.service.home, &inner, b).unwrap();
        assert_eq!(
            read_rules(&b.root, b.rules_dir.as_deref()).unwrap().1,
            b.profile
        );
    }
}

#[test]
fn dingtalk_org_rules_remain_separate_when_bound_to_one_persona() {
    let f = LifecycleFixture::new();
    f.service.lock().runs.clear();
    let brain = f.home.join("brain");
    let save = |profile: &str, group: &str| {
        let mut config = default_config();
        config["groups"] = json!([group]);
        if profile == "b:user" {
            config["model"] = json!("keepwork-flash");
        }
        std::fs::create_dir_all(brain.join(group)).unwrap();
        config["knowledge"] = json!([group]);
        f.service
            .http_configure(&json!({
                "root": brain, "profile": profile, "config": config, "prompt": group,
            }))
            .unwrap()
    };
    let first = save("a:user", "first-group");
    let second = save("b:user", "second-group");
    let root = first["root"].as_str().unwrap();
    let a = first["id"].as_str().unwrap();
    let b = second["id"].as_str().unwrap();
    assert_eq!(read_rules(root, None).unwrap().1, "first-group");
    let first = f.service.bind_agent("owner", "agent", a, false).unwrap();
    let second = f.service.bind_agent("owner", "agent", b, false).unwrap();
    assert_ne!(first["rulesDir"], second["rulesDir"]);
    assert_eq!(first["rulesDir"], format!("{RULE_DIR}/agents/agent"));
    assert_eq!(
        read_rules(root, second["rulesDir"].as_str())
            .unwrap()
            .0
            .groups,
        ["second-group"]
    );

    let preview = |owner, agent, binding, root| {
        f.service
            .dingtalk_preview_rules(owner, agent, binding, root, "")
    };
    assert_eq!(
        preview("owner", "agent", a, root).unwrap().0 .0,
        ["first-group"]
    );
    assert_eq!(
        preview("owner", "agent", b, root).unwrap().0 .0,
        ["second-group"]
    );
    assert_eq!(preview("owner", "agent", a, root).unwrap().2, None);
    assert_eq!(
        preview("owner", "agent", b, root).unwrap().2.as_deref(),
        Some("keepwork-flash")
    );
    assert_eq!(
        preview("owner", "agent", "", root).unwrap(),
        Default::default()
    );
    assert!(preview("other", "agent", a, root).is_err());
    assert!(preview("owner", "other", a, root).is_err());
    assert!(preview("owner", "agent", a, "wrong-root").is_err());
    f.service.lock().runs.get_mut(a).unwrap().binding.channel = "feishu".into();
    assert!(preview("owner", "agent", a, root).is_err());
    f.service.lock().runs.get_mut(a).unwrap().binding.channel = "dingtalk".into();

    // Old versions persisted the same agent directory for several bindings.
    f.service.lock().runs.get_mut(b).unwrap().binding.rules_dir =
        first["rulesDir"].as_str().map(String::from);
    let saved = save("b:user", "edited-group");
    assert_ne!(saved["rulesDir"], first["rulesDir"]);
    assert_eq!(
        read_rules(root, saved["rulesDir"].as_str()).unwrap().1,
        "edited-group"
    );
    assert_eq!(
        read_rules(root, first["rulesDir"].as_str()).unwrap().1,
        "first-group"
    );
}

#[test]
fn circle_send_cancels_pending_work_but_keeps_dingtalk_mention_policy() {
    use super::inbox::{decide_incoming, IncomingDecision};
    let f = LifecycleFixture::new();
    let enqueue = |id: &str| {
        let msg = message(id, "chat", "@self hello", "mention");
        decide_incoming(&mut f.service.lock(), "binding", &msg, false, false)
    };
    let send = || {
        f.service
            .prepare_circle_send("owner", "agent", "binding", "chat")
            .unwrap()
    };
    {
        let mut inner = f.service.lock();
        let run = inner.runs.get_mut("binding").unwrap();
        run.binding.agent_owner = Some("owner".into());
        run.binding.agent_id = Some("agent".into());
        run.since = 0;
        run.subscriptions = subscription_key(&MessageConfig::default(), false);
    }
    assert!(matches!(enqueue("before"), IncomingDecision::SaveQueue));
    assert!(f
        .service
        .prepare_circle_send("other", "agent", "binding", "chat")
        .is_err());
    assert_eq!(f.service.lock().runs["binding"].queues["chat"].len(), 1);
    send();
    {
        let inner = f.service.lock();
        let run = &inner.runs["binding"];
        assert!(!run.queues.contains_key("chat"));
        assert_eq!(run.receipts.last().unwrap()["state"], "cancelled");
    }
    assert!(matches!(enqueue("after"), IncomingDecision::SaveQueue));
    assert!(matches!(enqueue("after"), IncomingDecision::Done));
    f.service
        .inbox_action("owner", "agent", "binding", "chat", "pause")
        .unwrap();
    send();
    assert!(matches!(enqueue("paused"), IncomingDecision::Save));
    assert_eq!(
        f.service.lock().runs["binding"].receipts.last().unwrap()["reason"],
        "taken-over"
    );
    f.service
        .inbox_action("owner", "agent", "binding", "chat", "resume")
        .unwrap();
    assert!(matches!(enqueue("resumed"), IncomingDecision::SaveQueue));
    f.service
        .lock()
        .runs
        .get_mut("binding")
        .unwrap()
        .binding
        .channel = "feishu".into();
    send();
    assert!(f.service.lock().inbox["binding"]
        .paused
        .iter()
        .any(|id| id == "chat"));
}

#[tokio::test]
async fn disconnected_after_close_does_not_modify_runtime_state() {
    let f = LifecycleFixture::new();
    f.service.lock().closed = true;
    f.service
        .disconnected("binding", "Listener disconnected")
        .await;
    let inner = f.service.lock();
    let run = &inner.runs["binding"];
    assert_eq!(run.error, "");
    assert_eq!(run.identity, "corp:user");
    assert!(run.owns_identity);
    assert!(!run.retrying);
}

#[tokio::test]
async fn disconnected_while_listening_schedules_recovery() {
    let f = LifecycleFixture::new();
    f.service
        .disconnected("binding", "Listener disconnected")
        .await;
    let view = f.service.view("binding").unwrap();
    assert_eq!(view["status"], "reconnecting");
    assert_eq!(view["error"], "Listener disconnected");
    assert!(view["nextRetryAt"].as_i64().unwrap() > now_ms());
    assert!(f.service.lock().identities.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn start_failures_classify_occupied_and_invalid_identities_without_live_cli() {
    use std::os::unix::fs::PermissionsExt;

    let _env_lock = ENV_LOCK.lock().await;
    struct CliOverride(Option<std::ffi::OsString>);
    impl Drop for CliOverride {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("KEEPWORK_DWS_PATH", value),
                None => std::env::remove_var("KEEPWORK_DWS_PATH"),
            }
        }
    }
    let _restore = CliOverride(std::env::var_os("KEEPWORK_DWS_PATH"));
    for (name, response, expected) in [
        (
            "occupied",
            json!({"identity":{"corp_id":"corp","user_id":"user"},"bus":{"live":{"consumers":[{"id":"other-listener"}]}}}),
            "stopped",
        ),
        (
            "invalid-identity",
            json!({"identity":{"corp_id":"another-corp","user_id":"user"}}),
            "error",
        ),
        (
            "listener-subscription-failure",
            json!({"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"}}),
            "error",
        ),
        (
            "listener-transient-failure",
            json!({"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"}}),
            "reconnecting",
        ),
        (
            "invalid-rules",
            json!({"identity":{"corp_id":"corp","user_id":"user"}}),
            "error",
        ),
    ] {
        let f = LifecycleFixture::new();
        f.service.stop("binding");
        let cli = f.home.join(name);
        let diagnostics = if name == "listener-transient-failure" {
            "temporary connection loss"
        } else {
            "unsupported event"
        };
        std::fs::write(
            &cli,
            format!(
                "#!/bin/sh\nif [ \"$2\" != status ]; then printf '%s\\n' '{}' >&2; exit 1; fi\nprintf '%s\\n' '{}'\n",
                diagnostics, response
            ),
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("KEEPWORK_DWS_PATH", &cli);
        if name == "invalid-rules" {
            std::fs::write(f.home.join("brain").join(RULE_DIR).join("config.json"), "{").unwrap();
        }

        let error = f.service.start("binding").await.unwrap_err();
        assert!(!error.message.is_empty());
        let view = f.service.view("binding").unwrap();
        assert_eq!(view["status"], expected, "{name}: {view}");
        assert_eq!(view["autoReply"], expected != "stopped");
        assert_eq!(view["needsRepair"], expected == "error");
        assert_eq!(view["nextRetryAt"].is_number(), expected == "reconnecting");
        assert!(!view["error"].as_str().unwrap().is_empty());
        assert!(f.service.lock().identities.is_empty());
    }

    for stopped in [true, false] {
        let f = LifecycleFixture::new();
        f.service.stop("binding");
        let root = f.home.join("brain");
        let cli = f.home.join("delayed-status");
        std::fs::write(
            &cli,
            "#!/bin/sh\nprintf ready > ready\nwhile [ ! -f release ]; do sleep 0.01; done\nprintf '%s\\n' '{\"identity\":{\"corp_id\":\"another-corp\",\"user_id\":\"user\"}}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("KEEPWORK_DWS_PATH", &cli);
        let service = Arc::clone(&f.service);
        let pending = tokio::spawn(async move { service.start("binding").await });
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !root.join("ready").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if stopped {
            f.service.stop("binding");
        } else {
            f.service.lock().closed = true;
        }
        std::fs::write(root.join("release"), "").unwrap();
        pending.await.unwrap().unwrap();
        let view = f.service.view("binding").unwrap();
        assert_eq!(view["error"], "");
        assert_eq!(view["nextRetryAt"], Value::Null);
        if stopped {
            assert_eq!(view["status"], "stopped");
            assert_eq!(view["autoReply"], false);
        }
        assert!(f.service.lock().identities.is_empty());
    }
}

#[test]
fn dingtalk_stale_subscription_classification_guards_local_and_non_im_entries() {
    let stale_only = json!({
        "bus": { "entry": { "state": "not_running", "holder_pid": 0 } },
        "subscriptions": [
            { "subscribe_id": "subId-group-all", "event_key": "user_im_message_receive_group_all", "status": "active" },
            { "subscribe_id": "subId-o2o", "event_key": "user_im_message_receive_o2o_all", "status": "active" },
            { "subscribe_id": "subId-at", "event_key": "user_im_message_receive_at", "status": "active" },
            { "subscribe_id": "subId-cal", "event_key": "user_calendar_event_changed", "status": "active" },
            { "subscribe_id": "subId-deleted", "event_key": "user_im_message_receive_group", "status": "deleted" },
            { "subscribe_id": "--all", "event_key": "user_im_message_receive_at", "status": "active" }
        ]
    });
    assert!(!dingtalk_has_local_bus_conflict(&stale_only));
    assert!(dingtalk_has_blocking_subscriptions(&stale_only));
    assert_eq!(
        dingtalk_stale_im_subscription_ids(&stale_only),
        vec!["subId-group-all", "subId-o2o", "subId-at"]
    );

    let calendar_only = json!({
        "bus": { "entry": { "state": "not_running", "holder_pid": 0 } },
        "subscriptions": [
            { "subscribe_id": "subId-cal", "event_key": "user_calendar_event_changed", "status": "active" }
        ]
    });
    assert!(!dingtalk_has_blocking_subscriptions(&calendar_only));
    assert!(dingtalk_stale_im_subscription_ids(&calendar_only).is_empty());

    let unidentified = json!({
        "bus": { "live": { "consumers": [] } },
        "subscriptions": [{ "subscribe_id": "subId-unknown" }]
    });
    assert!(!dingtalk_has_local_bus_conflict(&unidentified));
    assert!(dingtalk_has_blocking_subscriptions(&unidentified));
    assert!(dingtalk_stale_im_subscription_ids(&unidentified).is_empty());

    let active_local = json!({
        "bus": { "live": { "consumers": [{ "id": "other" }] } },
        "subscriptions": []
    });
    assert!(dingtalk_has_local_bus_conflict(&active_local));

    let running_without_live = json!({
        "bus": { "entry": { "state": "running", "holder_pid": 1234 } },
        "subscriptions": []
    });
    assert!(dingtalk_has_local_bus_conflict(&running_without_live));

    let orphan_with_dead_pid = json!({
        "bus": { "entry": { "state": "orphan", "holder_pid": 21168 } },
        "subscriptions": [
            { "subscribe_id": "subId-at", "event_key": "user_im_message_receive_at", "status": "active" }
        ]
    });
    assert!(!dingtalk_has_local_bus_conflict(&orphan_with_dead_pid));
    assert_eq!(
        dingtalk_stale_im_subscription_ids(&orphan_with_dead_pid),
        vec!["subId-at"]
    );
}

#[tokio::test]
async fn dingtalk_blocked_resume_stops_until_one_explicit_start_clears_stale_im_subscriptions() {
    let _env_lock = ENV_LOCK.lock().await;
    struct CliOverride(Option<std::ffi::OsString>);
    impl Drop for CliOverride {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("KEEPWORK_DWS_PATH", value),
                None => std::env::remove_var("KEEPWORK_DWS_PATH"),
            }
        }
    }
    let _restore = CliOverride(std::env::var_os("KEEPWORK_DWS_PATH"));

    let f = LifecycleFixture::new();
    let root = f.home.join("brain");
    let stopped_log = root.join(".stopped.log");
    let cleared_flag = root.join(".cleared");

    #[cfg(unix)]
    let cli = {
        use std::os::unix::fs::PermissionsExt;
        let path = f.home.join("fake-dws-stale");
        let script = r#"#!/bin/sh
case "$1:$2" in
  event:status)
    if [ -f .cleared ]; then
      printf '%s\n' '{"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"},"bus":{"entry":{"state":"not_running","holder_pid":0}},"subscriptions":[{"subscribe_id":"subId-cal","event_key":"user_calendar_event_changed","status":"active"}]}'
    else
      printf '%s\n' '{"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"},"bus":{"entry":{"state":"not_running","holder_pid":0}},"subscriptions":[{"subscribe_id":"subId-at","event_key":"user_im_message_receive_at","status":"active"},{"subscribe_id":"subId-o2o","event_key":"user_im_message_receive_o2o_all","status":"active"},{"subscribe_id":"subId-cal","event_key":"user_calendar_event_changed","status":"active"}]}'
    fi
    ;;
  event:stop)
    printf '%s\n' "$3" >> .stopped.log
    if grep -q '^subId-at$' .stopped.log && grep -q '^subId-o2o$' .stopped.log; then
      : > .cleared
    fi
    printf '%s\n' '{"ok":true}'
    ;;
  event:consume)
    printf '%s\n' '[event] ready' >&2
    /bin/cat >/dev/null
    ;;
  *)
    exit 1
    ;;
esac
"#;
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    };

    #[cfg(windows)]
    let cli = {
        let path = f.home.join("fake-dws-stale.cmd");
        let script = "@echo off\r\n\
if \"%1\"==\"event\" if \"%2\"==\"status\" (\r\n\
  if exist .cleared (\r\n\
    echo {\"identity\":{\"corp_id\":\"corp\",\"user_id\":\"user\",\"open_dingtalk_id\":\"oid\"},\"bus\":{\"entry\":{\"state\":\"not_running\",\"holder_pid\":0}},\"subscriptions\":[{\"subscribe_id\":\"subId-cal\",\"event_key\":\"user_calendar_event_changed\",\"status\":\"active\"}]}\r\n\
  ) else (\r\n\
    echo {\"identity\":{\"corp_id\":\"corp\",\"user_id\":\"user\",\"open_dingtalk_id\":\"oid\"},\"bus\":{\"entry\":{\"state\":\"not_running\",\"holder_pid\":0}},\"subscriptions\":[{\"subscribe_id\":\"subId-at\",\"event_key\":\"user_im_message_receive_at\",\"status\":\"active\"},{\"subscribe_id\":\"subId-o2o\",\"event_key\":\"user_im_message_receive_o2o_all\",\"status\":\"active\"},{\"subscribe_id\":\"subId-cal\",\"event_key\":\"user_calendar_event_changed\",\"status\":\"active\"}]}\r\n\
  )\r\n\
  exit /b 0\r\n\
)\r\n\
if \"%1\"==\"event\" if \"%2\"==\"stop\" (\r\n\
  echo %3>> .stopped.log\r\n\
  findstr /x \"subId-at\" .stopped.log >nul && findstr /x \"subId-o2o\" .stopped.log >nul && type nul > .cleared\r\n\
  echo {\"ok\":true}\r\n\
  exit /b 0\r\n\
)\r\n\
if \"%1\"==\"event\" if \"%2\"==\"consume\" (\r\n\
  >&2 echo [event] ready\r\n\
  more >nul\r\n\
  exit /b 0\r\n\
)\r\n\
exit /b 1\r\n";
        std::fs::write(&path, script).unwrap();
        path
    };

    std::env::set_var("KEEPWORK_DWS_PATH", &cli);
    {
        let mut inner = f.service.lock();
        inner.identities.clear();
        let run = inner.runs.get_mut("binding").unwrap();
        run.status = "stopped".into();
        run.identity.clear();
        run.owns_identity = false;
        run.binding.enabled = true;
    }

    // Simulate a sync removing the skill between shutdown and passive resume.
    let b = f.service.lock().runs["binding"].binding.clone();
    super::rule_backup::remember(&f.service.home, &b);
    std::fs::remove_dir_all(root.join(RULE_DIR)).unwrap();
    // Passive resume must not delete remote subscriptions.
    f.service.resume().await;
    assert!(
        !stopped_log.exists(),
        "passive resume must not call event stop"
    );
    let paused = f.service.view("binding").unwrap();
    assert_eq!(paused["status"], "stopped", "{paused}");
    assert_eq!(paused["autoReply"], false);
    assert_eq!(paused["listening"], false);
    assert_eq!(paused["transitioning"], false);
    assert!(paused["nextRetryAt"].is_null());
    assert!(!f.service.lock().runs["binding"].retrying);
    assert!(f.service.lock().identities.is_empty());
    let saved: Value =
        serde_json::from_slice(&std::fs::read(f.service.home.join("bindings.json")).unwrap())
            .unwrap();
    assert_eq!(saved[0]["enabled"], false);
    let generation = f.service.lock().runs["binding"].generation;
    f.service.resume().await;
    assert_eq!(f.service.lock().runs["binding"].generation, generation);

    // Explicit connect clears stale IM subscriptions and enters listening.
    f.service.start("binding").await.unwrap();
    assert!(cleared_flag.exists());
    let stopped = std::fs::read_to_string(&stopped_log).unwrap();
    let stopped_ids: Vec<&str> = stopped.lines().map(str::trim).collect();
    assert_eq!(stopped_ids, vec!["subId-at", "subId-o2o"]);
    let listening = f.service.view("binding").unwrap();
    assert_eq!(listening["status"], "listening");
    assert_eq!(listening["autoReply"], true);
    assert_eq!(listening["error"], "");
    f.service.close().await;
}

#[tokio::test]
async fn dingtalk_explicit_start_converges_after_transient_stop_and_listener_failures() {
    let _env_lock = ENV_LOCK.lock().await;
    struct CliOverride(Option<std::ffi::OsString>);
    impl Drop for CliOverride {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("KEEPWORK_DWS_PATH", value),
                None => std::env::remove_var("KEEPWORK_DWS_PATH"),
            }
        }
    }
    let _restore = CliOverride(std::env::var_os("KEEPWORK_DWS_PATH"));

    let f = LifecycleFixture::new();
    let root = f.home.join("brain");

    #[cfg(unix)]
    let cli = {
        use std::os::unix::fs::PermissionsExt;
        let path = f.home.join("fake-dws-converge");
        let script = r#"#!/bin/sh
case "$1:$2" in
  event:status)
    if [ -f .sub-cleared ]; then
      printf '%s\n' '{"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"},"bus":{"entry":{"state":"orphan","holder_pid":21168}},"subscriptions":[]}'
    else
      printf '%s\n' '{"identity":{"corp_id":"corp","user_id":"user","open_dingtalk_id":"oid"},"bus":{"entry":{"state":"orphan","holder_pid":21168}},"subscriptions":[{"subscribe_id":"subId-at","event_key":"user_im_message_receive_at","status":"active"}]}'
    fi
    ;;
  event:stop)
    if [ ! -f .stop-failed-once ]; then
      : > .stop-failed-once
      printf '%s\n' 'temporary api hiccup' >&2
      exit 1
    fi
    : > .sub-cleared
    printf '%s\n' '{"ok":true}'
    ;;
  event:consume)
    if [ ! -f .consume-failed-once ]; then
      : > .consume-failed-once
      rm -f .sub-cleared
      printf '%s\n' 'transient bus handshake EOF' >&2
      exit 1
    fi
    printf '%s\n' '[event] ready' >&2
    /bin/cat >/dev/null
    ;;
  *)
    exit 1
    ;;
esac
"#;
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    };

    #[cfg(windows)]
    let cli = {
        let path = f.home.join("fake-dws-converge.cmd");
        let script = "@echo off\r\n\
if \"%1\"==\"event\" if \"%2\"==\"status\" (\r\n\
  if exist .sub-cleared (\r\n\
    echo {\"identity\":{\"corp_id\":\"corp\",\"user_id\":\"user\",\"open_dingtalk_id\":\"oid\"},\"bus\":{\"entry\":{\"state\":\"orphan\",\"holder_pid\":21168}},\"subscriptions\":[]}\r\n\
  ) else (\r\n\
    echo {\"identity\":{\"corp_id\":\"corp\",\"user_id\":\"user\",\"open_dingtalk_id\":\"oid\"},\"bus\":{\"entry\":{\"state\":\"orphan\",\"holder_pid\":21168}},\"subscriptions\":[{\"subscribe_id\":\"subId-at\",\"event_key\":\"user_im_message_receive_at\",\"status\":\"active\"}]}\r\n\
  )\r\n\
  exit /b 0\r\n\
)\r\n\
if \"%1\"==\"event\" if \"%2\"==\"stop\" (\r\n\
  if not exist .stop-failed-once (\r\n\
    type nul > .stop-failed-once\r\n\
    >&2 echo temporary api hiccup\r\n\
    exit /b 1\r\n\
  )\r\n\
  type nul > .sub-cleared\r\n\
  echo {\"ok\":true}\r\n\
  exit /b 0\r\n\
)\r\n\
if \"%1\"==\"event\" if \"%2\"==\"consume\" (\r\n\
  if not exist .consume-failed-once (\r\n\
    type nul > .consume-failed-once\r\n\
    del /q .sub-cleared 2>nul\r\n\
    >&2 echo transient bus handshake EOF\r\n\
    exit /b 1\r\n\
  )\r\n\
  >&2 echo [event] ready\r\n\
  more >nul\r\n\
  exit /b 0\r\n\
)\r\n\
exit /b 1\r\n";
        std::fs::write(&path, script).unwrap();
        path
    };

    std::env::set_var("KEEPWORK_DWS_PATH", &cli);
    {
        let mut inner = f.service.lock();
        inner.identities.clear();
        let run = inner.runs.get_mut("binding").unwrap();
        run.status = "stopped".into();
        run.identity.clear();
        run.owns_identity = false;
        run.binding.enabled = true;
    }

    f.service.start("binding").await.unwrap();
    assert!(root.join(".stop-failed-once").exists());
    assert!(root.join(".consume-failed-once").exists());
    assert!(root.join(".sub-cleared").exists());
    assert_eq!(f.service.view("binding").unwrap()["status"], "listening");
    f.service.close().await;
}
#[tokio::test]
async fn dingtalk_default_model_falls_back_only_on_known_failures_before_delivery() {
    use crate::personas::{AnswerFormat, MODEL_AT_CAPACITY, MODEL_NOT_FOUND, MODEL_TOOL_MARKUP};
    for (channel, model, failure, cancelled, should_fallback) in [
        ("dingtalk", None, MODEL_AT_CAPACITY, false, true),
        ("dingtalk", None, MODEL_NOT_FOUND, false, true),
        (
            "dingtalk",
            Some("keepwork-pro"),
            MODEL_NOT_FOUND,
            false,
            false,
        ),
        ("dingtalk", None, MODEL_NOT_FOUND, true, false),
        ("feishu", None, MODEL_NOT_FOUND, false, false),
        ("dingtalk", None, MODEL_TOOL_MARKUP, false, true),
        (
            "dingtalk",
            Some("keepwork-pro"),
            MODEL_AT_CAPACITY,
            false,
            false,
        ),
        ("dingtalk", None, MODEL_AT_CAPACITY, true, false),
        ("dingtalk", None, "需要重新登录 AIChat", false, false),
        ("feishu", None, MODEL_AT_CAPACITY, false, false),
    ] {
        let mut attempts = Vec::new();
        let result = super::inbox::generate_reply(
            channel,
            model,
            || cancelled,
            |name, format| {
                assert_eq!(matches!(format, AnswerFormat::Json), channel == "dingtalk");
                let fallback = name == "keepwork-flash";
                attempts.push(name);
                std::future::ready(if fallback {
                    Ok("你好！".to_string())
                } else {
                    Err(failure.into())
                })
            },
        )
        .await;
        if should_fallback {
            assert_eq!(attempts, ["keepwork-pro", "keepwork-flash"]);
            assert_eq!(result.unwrap(), "你好！");
        } else {
            assert_eq!(attempts, ["keepwork-pro"]);
            assert_eq!(result.unwrap_err(), failure);
        }
    }
}
