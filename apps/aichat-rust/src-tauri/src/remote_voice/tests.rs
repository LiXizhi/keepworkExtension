use super::*;
#[test]
fn old_configuration_keeps_device_and_opts_into_pairing_without_restoring_legacy_environment() {
    let dir = std::env::temp_dir().join(format!("voice-migration-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("remote-voice")).unwrap();
    std::fs::write(
        dir.join("remote-voice/config.json"),
        br#"{"python":"old-exe","model":"old-model","device":"RC003"}"#,
    )
    .unwrap();
    let voice = RemoteVoice::new(&dir);
    let snapshot = voice.snapshot();
    assert_eq!(snapshot.config.device, "RC003");
    assert!(snapshot.config.auto_start);
    assert!(!snapshot.config.robot_voice_commands);
    voice.set_bumi_target(|_, _, robot_commands| {
        if robot_commands {
            VoiceTarget::Blocked
        } else {
            VoiceTarget::Desktop
        }
    });
    assert!(matches!(
        voice.voice_target_at(Instant::now(), "RC003"),
        VoiceTarget::Desktop
    ));
    voice.inner.lock().unwrap().snapshot.config.robot_voice_commands = true;
    assert!(matches!(voice.voice_target_at(Instant::now(), "RC003"), VoiceTarget::Blocked));
    assert!(!snapshot.running);
    let json = serde_json::to_string(&snapshot).unwrap();
    assert!(!json.contains("old-exe") && !json.contains("old-model"));
    let _ = std::fs::remove_dir_all(dir);
}
#[tokio::test]
async fn cancelled_generation_never_changes_status_or_delivers_late_text() {
    let voice = RemoteVoice::new(Path::new("unused-voice-fixture"));
    let (cancel, _receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    voice.update(1, "recording", "", None);
    voice.set_diagnostic(1, "selected device metadata".into());
    assert_eq!(voice.snapshot().diagnostic, "selected device metadata");
    assert_eq!(voice.snapshot().state, "recording");
    voice.stop();
    voice.set_diagnostic(1, "late metadata".into());
    assert!(voice.snapshot().diagnostic.is_empty());
    voice.update(1, "pasted", "", None);
    voice
        .deliver_recognition(1, None, "private transcript", true)
        .await;
    voice
        .deliver_recognition(1, None, "发送提示词。", true)
        .await;
    assert_eq!(voice.snapshot().state, "stopping");
    voice.finish(1, Some("late network failure".into()));
    assert_eq!(voice.snapshot().state, "stopped");
    assert!(!serde_json::to_string(&voice.snapshot())
        .unwrap()
        .contains("private transcript"));
}

#[test]
fn key_activity_deduplicates_edges_and_stale_generations_cannot_change_the_guide() {
    let voice = RemoteVoice::new(Path::new("unused-voice-fixture"));
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    voice.set_key_activity_callback(move |activity, non_back_press| {
        sink.lock()
            .unwrap()
            .push((activity, non_back_press.map(|(generation, _)| generation)))
    });
    let (cancel, _receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 3;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    voice.update_key_activity(3, Some(true));
    voice.update_key_activity(3, Some(true));
    assert_eq!(voice.snapshot().pressed_keys, ["voice"]);
    voice.update_key_activity(2, Some(false));
    assert_eq!(voice.snapshot().pressed_keys, ["voice"]);
    voice.update_key_activity(3, Some(false));
    assert!(voice.snapshot().pressed_keys.is_empty());
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0.revision, 1);
    assert_eq!(events[0].0.pressed_keys, ["voice"]);
    assert_eq!(events[0].1, Some(3));
    assert_eq!(events[1].0.revision, 2);
    assert!(events[1].0.pressed_keys.is_empty());
    assert_eq!(events[1].1, None);
}

#[test]
fn slide_keys_never_reveal_a_hidden_pet_even_when_back_is_still_held() {
    let keys = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert!(!has_non_back_key_press(&keys(&[]), &keys(&["back"])));
    assert!(!has_non_back_key_press(&keys(&["back"]), &keys(&[])));
    assert!(!has_non_back_key_press(&keys(&["up"]), &keys(&["up"])));
    assert!(!has_non_back_key_press(&keys(&["up"]), &keys(&[])));
    assert!(!has_non_back_key_press(&keys(&[]), &keys(&["tv"])));
    assert!(!has_non_back_key_press(&keys(&["tv"]), &keys(&[])));
    assert!(has_non_back_key_press(&keys(&["tv"]), &keys(&["tv", "ok"])));
    for key in ["up", "down", "left", "right"] {
        for previous in [&[][..], &["back"], &["tv"], &["left"]] {
            assert!(!has_non_back_key_press(&keys(previous), &keys(&[key])));
        }
        assert!(!has_non_back_key_press(&keys(&["back"]), &keys(&["back", key])));
    }
    for key in ["ok", "home", "menu", "volume", "voice"] {
        assert!(
            has_non_back_key_press(&keys(&[]), &keys(&[key])),
            "expected {key} press to restore a hidden pet"
        );
        assert!(
            has_non_back_key_press(&keys(&["back"]), &keys(&["back", key])),
            "expected {key} pressed alongside back to restore a hidden pet"
        );
    }
}

#[tokio::test]
async fn demo_mode_continues_key_activity_and_requires_a_fresh_action_after_exit() {
    let _exclusive = dialogue::TEST_OWNER_LOCK.lock().await;
    let voice = RemoteVoice::new(Path::new("unused-voice-fixture"));
    let (cancel, _receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    let before = Instant::now();
    assert!(voice.input_allowed(1, before));
    assert!(voice.set_demo_mode(true));
    let during = Instant::now();
    let blocked_during_demo = !voice.input_allowed(1, during);
    voice.update_key_activity(1, Some(true));
    let pressed = voice.snapshot().pressed_keys;
    voice.update_key_activity(1, Some(false));
    let released = voice.snapshot().pressed_keys;
    let enabled = voice.set_demo_mode(false);

    assert!(blocked_during_demo);
    assert_eq!(pressed, ["voice"]);
    assert!(released.is_empty());
    assert!(!enabled);
    assert!(!voice.input_allowed(1, before));
    assert!(!voice.input_allowed(1, during));
    let after = voice.demo_mode.borrow().changed_at.unwrap() + std::time::Duration::from_nanos(1);
    assert!(voice.input_allowed(1, after));
}

#[test]
fn diagnostic_is_bounded_local_metadata_for_only_the_current_device_generation() {
    let voice = RemoteVoice::new(Path::new("unused-voice-fixture"));
    assert!(serde_json::to_value(voice.snapshot())
        .unwrap()
        .get("diagnostic")
        .is_none());
    let (cancel, _receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 2;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    voice.set_diagnostic(2, "语".repeat(20_000));
    assert_eq!(voice.snapshot().diagnostic.chars().count(), 12_000);
    voice.set_diagnostic(1, "previous generation".into());
    assert_eq!(voice.snapshot().diagnostic.chars().count(), 12_000);
    voice.update(2, "connecting", "", Some("another-device".into()));
    assert!(voice.snapshot().diagnostic.is_empty());
    voice.set_diagnostic(2, "current metadata".into());
    voice.finish(2, Some("missing supported service".into()));
    assert_eq!(
        voice.snapshot().diagnostic,
        "current metadata",
        "failure retains a report for copying"
    );
    voice.set_diagnostic(2, "late metadata after finish".into());
    assert_eq!(voice.snapshot().diagnostic, "current metadata");
    voice.stop();
    assert!(voice.snapshot().diagnostic.is_empty());
}

fn auto_profile(name: &str) -> PathBuf {
    let profile = std::env::temp_dir().join(format!("voice-auto-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(profile.join("remote-voice")).unwrap();
    profile
}
fn assert_no_native_session(voice: &RemoteVoice) {
    let inner = voice.inner.lock().unwrap();
    assert_eq!(inner.generation, 0);
    assert!(inner.native.is_none());
    assert!(inner.cancel.is_none());
    assert!(!inner.snapshot.running);
    assert!(!inner.buttons.poll_clear());
    assert!(!inner.buttons.poll_home());
}

fn selection_fixture() -> Vec<VoiceDevice> {
    [
        "12345678-1234-5678-1234-567812345671",
        "12345678-1234-5678-1234-567812345672",
    ]
    .into_iter()
    .map(|id| VoiceDevice {
        id: id.into(),
        name: "同名遥控器".into(),
        connected: true,
        paired: None,
    })
    .collect()
}

#[test]
fn classroom_reuses_the_running_worker_and_requires_an_explicit_device_choice() {
    let voice = Arc::new(RemoteVoice::new(Path::new("unused-classroom-voice-fixture")));
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 7;
        inner.snapshot.running = true;
        inner.snapshot.state = "recording".into();
    }
    voice.ensure_classroom_input().unwrap();
    {
        let mut inner = voice.inner.lock().unwrap();
        assert_eq!(inner.generation, 7);
        assert_eq!(inner.snapshot.state, "recording");
        inner.snapshot.running = false;
        inner.snapshot.state = "waiting-selection".into();
        inner.snapshot.devices = selection_fixture();
    }
    assert!(voice.ensure_classroom_input().unwrap_err().contains("选择遥控器"));
    assert_eq!(voice.inner.lock().unwrap().generation, 7);
}

#[test]
fn ambiguous_inventory_offers_choices_without_input_or_persisting_a_default() {
    let profile = auto_profile("selection");
    let voice = Arc::new(RemoteVoice::new(&profile));
    let revision = voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .unwrap();
    let devices = selection_fixture();
    assert!(voice.apply_auto_probe(revision, Ok(paired::Probe::NeedsSelection(devices.clone()))));
    let snapshot = voice.snapshot();
    assert_eq!(snapshot.state, "waiting-selection");
    assert_eq!(snapshot.devices, devices);
    assert!(snapshot.config.device.is_empty());
    assert!(!voice.config_path.exists());
    assert_no_native_session(&voice);
    // Losing the other candidate cannot silently turn a pending choice into
    // automatic admission. Only a fresh, explicit settings action resumes it.
    voice.apply_auto_probe(
        revision,
        Ok(paired::Probe::Available(devices[0].id.clone())),
    );
    assert_eq!(voice.snapshot().state, "waiting-selection");
    assert_no_native_session(&voice);
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn idle_choices_keep_automatic_detection_open_until_the_inventory_changes() {
    let voice = Arc::new(RemoteVoice::new(Path::new("unused-idle-remotes-fixture")));
    let revision = voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .unwrap();
    let mut devices = selection_fixture();
    for device in &mut devices {
        device.paired = Some(true);
        device.connected = false;
    }
    assert!(voice.apply_auto_probe(revision, Ok(paired::Probe::WaitingForWake(devices.clone()))));
    assert_eq!(voice.snapshot().devices, devices);
    assert_eq!(voice.snapshot().error, paired::MULTIPLE_IDLE);
    assert_no_native_session(&voice);
    assert_eq!(
        voice.inner.lock().unwrap().automatic.ticket(true, false),
        Some(revision)
    );
    assert!(!voice.apply_auto_probe(revision, Ok(paired::Probe::Waiting)));
    assert_eq!(voice.snapshot().state, "waiting-paired");
    assert!(voice.snapshot().devices.is_empty());
}

#[test]
fn completed_empty_discovery_offers_manual_pairing_only_on_windows() {
    let profile = auto_profile("empty-discovery");
    let voice = RemoteVoice::new(&profile);
    let (cancel, _receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    voice.offer_devices(1, Vec::new());
    voice.finish(1, None);
    let snapshot = voice.snapshot();
    assert!(!snapshot.running);
    assert!(snapshot.devices.is_empty());
    assert!(snapshot.config.device.is_empty());
    assert_eq!(
        snapshot.state,
        if cfg!(target_os = "windows") {
            "waiting-pairing-mode"
        } else {
            "waiting-selection"
        }
    );
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn discovery_cleanup_preserves_choices_but_stop_and_new_generations_revoke_late_results() {
    for stop in [false, true] {
        let profile = auto_profile("selection-cleanup");
        let voice = RemoteVoice::new(&profile);
        let (cancel, _receiver) = watch::channel(false);
        {
            let mut inner = voice.inner.lock().unwrap();
            inner.generation = 1;
            inner.cancel = Some(cancel);
            inner.snapshot.running = true;
        }
        voice.offer_devices(0, selection_fixture());
        assert!(
            voice.snapshot().devices.is_empty(),
            "obsolete discovery must not publish devices"
        );
        voice.offer_devices(1, selection_fixture());
        if stop {
            voice.stop();
            voice.offer_devices(1, selection_fixture());
        }
        voice.finish(1, None);
        let snapshot = voice.snapshot();
        assert!(!snapshot.running);
        assert_eq!(
            snapshot.state,
            if stop { "stopped" } else { "waiting-selection" }
        );
        assert_eq!(snapshot.devices.len(), if stop { 0 } else { 2 });
        assert!(snapshot.config.device.is_empty());
        assert!(!voice.config_path.exists());
        voice.offer_devices(1, selection_fixture());
        assert_eq!(
            voice.snapshot().state,
            snapshot.state,
            "completed discovery no longer owns the state"
        );
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }
}

#[test]
fn successful_toolbar_connection_saves_the_actual_remote_for_the_next_automatic_start() {
    let profile = auto_profile("remember-connected");
    let voice = RemoteVoice::new(&profile);
    let device = selection_fixture()[1].id.clone();
    let (cancel, _receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
        inner.snapshot.device = device.clone();
        inner.snapshot.config.robot_voice_commands = true;
        inner.session_config = Some(inner.snapshot.config.clone());
        inner.toolbar_start = true;
    }
    voice.complete_connection(0, &device, true);
    assert!(
        !voice.config_path.exists(),
        "an obsolete connection saves nothing"
    );
    assert_ne!(voice.snapshot().state, "ready");

    voice.complete_connection(1, &device, true);
    let snapshot = voice.snapshot();
    assert_eq!(snapshot.state, "ready");
    assert_eq!(snapshot.config.device, device);
    assert!(snapshot.config.auto_start);
    assert!(snapshot.config.robot_voice_commands);
    assert!(snapshot.error.is_empty());
    assert_eq!(
        voice
            .inner
            .lock()
            .unwrap()
            .session_config
            .as_ref()
            .unwrap()
            .device,
        device
    );
    let reopened = RemoteVoice::new(&profile);
    assert_eq!(reopened.snapshot().config.device, device);
    assert!(reopened.snapshot().config.auto_start);
    assert!(reopened.snapshot().config.robot_voice_commands);
    assert_no_native_session(&reopened);

    drop((voice, reopened));
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn selected_target_persists_through_preference_changes_restart_and_wake() {
    let profile = auto_profile("selected-target");
    let config = VoiceConfig {
        device: selection_fixture()[1].id.clone(),
        auto_start: false,
        ..Default::default()
    };
    atomic_json_write(&profile.join("remote-voice/config.json"), &config).unwrap();
    let voice = RemoteVoice::new(&profile);
    voice.set_auto_start(true).unwrap();
    let reopened = RemoteVoice::new(&profile);
    assert_eq!(reopened.snapshot().config.device, config.device);
    let (cancel, _receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.session_config = Some(inner.snapshot.config.clone());
        inner.snapshot.running = true;
        inner.cancel = Some(cancel);
        inner.generation = 1;
    }
    voice.power_changed(true);
    voice.finish(1, None);
    voice.power_changed(false);
    assert_eq!(
        RemoteVoice::take_resume(&mut voice.inner.lock().unwrap())
            .unwrap()
            .device,
        config.device
    );
    drop((voice, reopened));
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn hold_auto_send_defaults_off_and_persists_without_interrupting_the_session() {
    let profile = auto_profile("hold-auto-send");
    let path = profile.join("remote-voice/config.json");
    assert!(!VoiceConfig::default().auto_send_after_hold);
    std::fs::write(&path, r#"{"device":"legacy-device","autoStart":false}"#).unwrap();
    let voice = RemoteVoice::new(&profile);
    assert!(!voice.snapshot().config.auto_send_after_hold);
    let (cancel, stop) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.snapshot.running = true;
        inner.snapshot.state = "ready".into();
        inner.generation = 1;
        inner.cancel = Some(cancel);
    }
    let enabled = voice.set_auto_send_after_hold(true).unwrap();
    assert!(enabled.running && enabled.config.auto_send_after_hold);
    assert!(!*stop.borrow());
    assert!(voice.auto_send_after_hold());
    let reopened = RemoteVoice::new(&profile);
    assert!(reopened.snapshot().config.auto_send_after_hold);
    assert_eq!(reopened.snapshot().config.device, "legacy-device");
    assert!(!reopened.snapshot().config.auto_start);
    reopened.set_auto_send_after_hold(false).unwrap();
    assert!(!RemoteVoice::new(&profile).snapshot().config.auto_send_after_hold);
    drop((voice, reopened));
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn automatic_start_defaults_true_for_new_and_valid_legacy_configs_but_preserves_explicit_false() {
    assert!(VoiceConfig::default().auto_start);
    for (json, expected) in [
        (None, true),
        (Some("{}"), true),
        (Some(r#"{"device":"saved-device"}"#), true),
        (
            Some(r#"{"device":"saved-device","autoStart":false}"#),
            false,
        ),
    ] {
        let profile = auto_profile("config");
        let path = profile.join("remote-voice/config.json");
        if let Some(json) = json {
            std::fs::write(&path, json).unwrap();
        }
        let voice = RemoteVoice::new(&profile);
        assert_eq!(voice.snapshot().config.auto_start, expected);
        assert_no_native_session(&voice);
        if let Some(json) = json {
            assert_eq!(std::fs::read_to_string(&path).unwrap(), json);
        } else {
            assert!(
                !path.exists(),
                "reading defaults does not write preferences"
            );
        }
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }
}

#[test]
fn damaged_or_unreadable_preferences_fail_closed_without_overwriting_user_data() {
    let profile = auto_profile("damaged");
    let path = profile.join("remote-voice/config.json");
    let damaged = b"{this is not valid json";
    std::fs::write(&path, damaged).unwrap();
    let voice = RemoteVoice::new(&profile);
    assert!(!voice.snapshot().config.auto_start);
    assert_eq!(voice.snapshot().state, "auto-error");
    assert!(!voice.snapshot().error.is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), damaged);
    assert_no_native_session(&voice);
    drop(voice);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap(); // Read error works on every platform without chmod/elevation.
    let voice = RemoteVoice::new(&profile);
    assert!(!voice.snapshot().config.auto_start && path.is_dir());
    assert_no_native_session(&voice);
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn automatic_preference_persists_while_manual_stop_only_suppresses_this_process() {
    let profile = auto_profile("preference");
    let voice = RemoteVoice::new(&profile);
    voice.stop();
    assert!(voice.snapshot().config.auto_start && voice.snapshot().auto_paused);
    let reopened = RemoteVoice::new(&profile);
    assert!(reopened.snapshot().config.auto_start && !reopened.snapshot().auto_paused);
    assert!(!voice.set_auto_start(false).unwrap().config.auto_start);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(voice.config_path.clone()).unwrap()).unwrap();
    assert_eq!(saved["autoStart"], false);
    let disabled = RemoteVoice::new(&profile);
    assert!(!disabled.snapshot().config.auto_start);
    assert!(voice.set_auto_start(true).unwrap().config.auto_start);
    let enabled = RemoteVoice::new(&profile);
    assert!(enabled.snapshot().config.auto_start && !enabled.snapshot().auto_paused);
    for instance in [&voice, &reopened, &disabled, &enabled] {
        assert_no_native_session(instance);
    }
    drop((voice, reopened, disabled, enabled));
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn stop_off_manual_start_intent_and_shutdown_all_reject_late_paired_probe_results() {
    for intent in 0..4 {
        let profile = auto_profile("stale");
        let voice = Arc::new(RemoteVoice::new(&profile));
        let revision = voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .unwrap();
        match intent {
            0 => {
                voice.stop();
            }
            1 => {
                voice.set_auto_start(false).unwrap();
            }
            2 => voice.inner.lock().unwrap().automatic.explicit_start(),
            _ => voice.shutdown(),
        }
        let state = voice.snapshot().state;
        // This is deliberately an invalidated Some result: never exercise
        // the valid launch branch or create a real BLE/native session.
        voice.apply_auto_probe(
            revision,
            Ok(paired::Probe::Available(
                "stale-device-must-never-launch".into(),
            )),
        );
        voice.apply_auto_probe(revision, Err("stale permission error".into()));
        assert_eq!(voice.snapshot().state, state);
        assert_no_native_session(&voice);
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }
}

#[test]
fn missing_setup_keeps_rechecking_passively_and_stop_cancels_the_hint() {
    let profile = auto_profile("permission");
    let voice = Arc::new(RemoteVoice::new(&profile));
    let ticket = voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .unwrap();
    assert!(voice.apply_auto_probe(ticket, Ok(paired::Probe::NeedsPermission("Bluetooth"))));
    assert_eq!(voice.snapshot().state, "needs-permission");
    assert_no_native_session(&voice);
    assert!(!voice.apply_auto_probe(ticket, Ok(paired::Probe::Waiting)));
    assert_eq!(voice.snapshot().state, "waiting-paired");
    voice.stop();
    assert!(!voice.apply_auto_probe(ticket, Ok(paired::Probe::NeedsPermission("Bluetooth"))));
    assert_eq!(voice.snapshot().state, "stopped");
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn no_paired_device_does_not_launch_and_probe_errors_block_repeated_automatic_attempts() {
    let profile = auto_profile("empty-or-denied");
    let voice = Arc::new(RemoteVoice::new(&profile));
    let revision = voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .unwrap();
    voice.apply_auto_probe(revision, Ok(paired::Probe::Waiting));
    assert_eq!(voice.snapshot().state, "waiting-paired");
    assert_no_native_session(&voice);
    voice.apply_auto_probe(revision, Err("permission denied fixture".into()));
    assert_eq!(voice.snapshot().state, "auto-error");
    assert!(voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .is_none());
    voice.apply_auto_probe(revision, Ok(paired::Probe::Waiting));
    assert_eq!(voice.snapshot().error, "permission denied fixture");
    assert_no_native_session(&voice);
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

fn active_voice_before_sleep(auto_start: bool) -> (RemoteVoice, watch::Receiver<bool>, PathBuf) {
    let profile = auto_profile("wake");
    let voice = RemoteVoice::new(&profile);
    let (cancel, stopped) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.snapshot.config.auto_start = auto_start;
        inner.session_config = Some(inner.snapshot.config.clone());
        inner.snapshot.device = "connected-remote".into();
        inner.snapshot.running = true;
        inner.generation = 1;
        inner.cancel = Some(cancel);
    }
    (voice, stopped, profile)
}

#[test]
fn toolbar_never_reports_a_disconnected_or_stopping_session_as_connected() {
    let (voice, _stopped, profile) = active_voice_before_sleep(true);
    let native = Arc::new(NativeInput::new().unwrap());
    native.enable_remote_buttons().unwrap();
    native.start().unwrap();
    voice.inner.lock().unwrap().native = Some(native);
    voice.update(1, "ready", "", None);
    assert_eq!(voice.toolbar_status().state, "connected");
    assert_eq!(voice.toolbar_phase(), "connected");

    // Windows retains the input guards while the BLE link is down so a
    // button press can wake the remote. Input readiness is not link health.
    voice.update(1, "reconnecting", "遥控器蓝牙已断开。", None);
    assert!(voice
        .inner
        .lock()
        .unwrap()
        .native
        .as_deref()
        .is_some_and(NativeInput::is_armed));
    assert_eq!(voice.toolbar_status().state, "reconnecting");
    assert_eq!(voice.toolbar_phase(), "reconnecting");
    assert_eq!(voice.snapshot().state, "reconnecting");

    voice.update(1, "ready", "", None);
    assert_eq!(voice.toolbar_status().state, "connected");
    voice.power_changed(true);
    assert_eq!(voice.toolbar_status().state, "reconnecting");
    voice.power_changed(false);
    assert_eq!(voice.toolbar_status().state, "reconnecting");

    voice.stop();
    assert_eq!(voice.toolbar_status().state, "reconnecting");
    voice.finish(1, None);
    assert_eq!(voice.toolbar_status().state, "idle");
    assert_eq!(voice.snapshot().state, "stopped");
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn wake_restarts_only_the_previous_remote_after_cleanup_even_with_auto_start_off() {
    for auto in [false, true] {
        for wake_before_cleanup in [false, true] {
            let (voice, stopped, profile) = active_voice_before_sleep(auto);
            voice.power_changed(true);
            assert!(*stopped.borrow());
            assert!(!voice.current(1));
            assert_eq!(voice.snapshot().state, "sleeping");
            if wake_before_cleanup {
                voice.power_changed(false);
            }
            assert!(RemoteVoice::take_resume(&mut voice.inner.lock().unwrap()).is_none());
            voice.finish(1, Some("old Bluetooth error".into()));
            if !wake_before_cleanup {
                assert!(RemoteVoice::take_resume(&mut voice.inner.lock().unwrap()).is_none());
                voice.power_changed(false);
            }
            voice.power_changed(false);
            let mut inner = voice.inner.lock().unwrap();
            let selected = RemoteVoice::take_resume(&mut inner).unwrap();
            assert_eq!(selected.device, "connected-remote");
            assert_eq!(selected.auto_start, auto);
            assert!(RemoteVoice::take_resume(&mut inner).is_none());
            drop(inner);
            drop(voice);
            std::fs::remove_dir_all(profile).unwrap();
        }
    }
}

#[test]
fn stop_off_and_exit_win_even_if_wake_and_old_cleanup_are_pending() {
    for intent in 0..3 {
        let (voice, _, profile) = active_voice_before_sleep(true);
        voice.power_changed(true);
        match intent {
            0 => {
                voice.stop();
            }
            1 => {
                voice.set_auto_start(false).unwrap();
            }
            _ => voice.shutdown(),
        }
        voice.power_changed(false);
        voice.finish(1, None);
        let mut inner = voice.inner.lock().unwrap();
        assert!(RemoteVoice::take_resume(&mut inner).is_none());
        assert!(inner
            .automatic
            .ticket(inner.snapshot.config.auto_start, false)
            .is_none());
        drop(inner);
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }
}

#[test]
fn wake_invalidates_stale_inventory_and_transient_probe_errors_stay_retryable() {
    let profile = auto_profile("wake-probe");
    let voice = Arc::new(RemoteVoice::new(&profile));
    let old = voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .unwrap();
    voice.power_changed(true);
    assert!(voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .is_none());
    voice.power_changed(false);
    voice.apply_auto_probe(old, Err("stale failure".into()));
    let fresh = voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .unwrap();
    voice.apply_auto_probe(fresh, Ok(paired::Probe::Retry("radio starting".into())));
    assert_eq!(voice.snapshot().state, "waiting-paired");
    assert!(voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .accepts(fresh, true, false));
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[tokio::test]
async fn main_composer_acknowledges_literal_text_without_native_paste_or_holding_voice_lock() {
    let (voice, _stop, profile) = active_voice_before_sleep(true);
    let voice = Arc::new(voice);
    voice.sync_main_window_state(true, true);
    let weak = Arc::downgrade(&voice);
    let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
    assert_eq!(owner.window_revision, Some(1));
    let edits = Arc::new(Mutex::new(Vec::new()));
    let recorded = edits.clone();
    voice.set_composer_delivery(move |generation, window_revision, text, _| {
        assert_eq!(window_revision, Some(1));
        let current = weak.upgrade().unwrap();
        assert!(
            current.inner.try_lock().is_ok(),
            "UI delivery must not inherit the voice lock"
        );
        assert_eq!(generation, 1);
        recorded.lock().unwrap().push(text.to_owned());
        let (send, ack) = tokio::sync::oneshot::channel();
        send.send(Ok(ComposerDelivery::Inserted)).unwrap();
        Ok(Some(ack))
    });
    for (text, complete) in [
        ("你好\n第二行 <img onerror=alert(1)>", true),
        ("发送提示词", false),
        ("清除提示词", false),
    ] {
        assert!(
            voice
                .deliver_recognition(1, Some(&owner), text, complete)
                .await
        );
        assert_eq!(voice.snapshot().state, "pasted");
        assert_eq!(edits.lock().unwrap().last().unwrap(), text);
    }
    for text in ["发送提示词。", "清除提示词"] {
        assert_eq!(
            voice
                .deliver_composer_text(1, Some(1), text, true, false)
                .await
                .unwrap(),
            None
        );
    }
    assert_eq!(
        edits.lock().unwrap().len(),
        3,
        "exact complete commands must not become literal edits"
    );
    voice.stop();
    assert!(!voice.deliver_recognition(1, None, "late", true).await);
    assert_eq!(edits.lock().unwrap().len(), 3);
    std::fs::remove_dir_all(profile).unwrap();
}

#[tokio::test]
async fn only_an_explicitly_untouched_composer_can_decline_to_native_delivery() {
    for synchronous in [true, false] {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        voice.set_composer_delivery(move |_, _, _, _| {
            if synchronous {
                return Ok(None);
            }
            let (send, ack) = tokio::sync::oneshot::channel();
            send.send(Ok(ComposerDelivery::NotApplicable)).unwrap();
            Ok(Some(ack))
        });
        assert_eq!(
            voice
                .deliver_composer_text(1, None, "literal", true, false)
                .await
                .unwrap(),
            None
        );
        std::fs::remove_dir_all(profile).unwrap();
    }
}

#[tokio::test]
async fn rejected_dropped_and_timed_out_composer_edits_never_fall_back_or_report_pasted() {
    for mode in 0..4 {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        let held = Arc::new(Mutex::new(None));
        let pending = held.clone();
        voice.set_composer_delivery(move |_, _, _, _| {
            if mode == 0 {
                return Err("主聊天已切换".into());
            }
            let (send, ack) = tokio::sync::oneshot::channel();
            match mode {
                1 => {
                    send.send(Err("编辑已取消".into())).unwrap();
                }
                2 => drop(send),
                _ => {
                    *pending.lock().unwrap() = Some(send);
                }
            }
            Ok(Some(ack))
        });
        assert!(
            !voice
                .deliver_recognition(1, None, "never replay this", true)
                .await
        );
        let snapshot = voice.snapshot();
        assert_eq!(snapshot.state, "input-blocked");
        assert!(!snapshot.error.is_empty());
        assert!(!serde_json::to_string(&snapshot)
            .unwrap()
            .contains("never replay this"));
        std::fs::remove_dir_all(profile).unwrap();
    }
}

#[tokio::test]
async fn cancelling_a_composer_request_preserves_stop_and_never_falls_back() {
    let (voice, _stop, profile) = active_voice_before_sleep(true);
    let pending = Arc::new(Mutex::new(None));
    let slot = pending.clone();
    voice.set_composer_delivery(move |_, _, _, _| {
        let (send, ack) = tokio::sync::oneshot::channel();
        *slot.lock().unwrap() = Some(send);
        Ok(Some(ack))
    });
    let edit = voice.deliver_composer_text(1, None, "cancelled", true, false);
    let cancel = async {
        tokio::task::yield_now().await;
        voice.stop();
        pending
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(Ok(ComposerDelivery::Inserted))
            .unwrap();
    };
    let (result, ()) = tokio::join!(edit, cancel);
    assert_eq!(result.unwrap(), Some(Delivery::Cancelled));
    assert_eq!(voice.snapshot().state, "stopping");
    std::fs::remove_dir_all(profile).unwrap();
}

#[tokio::test]
async fn pet_final_edits_use_the_press_owner_including_partial_commands_and_rejected_edits() {
    let (voice, _stop, profile) = active_voice_before_sleep(true);
    let edits = Arc::new(Mutex::new(Vec::new()));
    let recorded = edits.clone();
    voice.inner.lock().unwrap().snapshot.config.auto_send_after_hold = true;
    let auto_sends = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = auto_sends.clone();
    let owner = RecordingFeedback {
        focus: None,
        window_revision: Some(voice.main_window_voice_state().revision),
        notify: Box::new(move |phase| {
            if matches!(phase, RecordingPhase::AutoSendDraft) {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }),
        pet_delivery: Some(Box::new(move |action, text| {
            recorded
                .lock()
                .unwrap()
                .push((action.to_owned(), text.to_owned()));
            let (reply, ack) = tokio::sync::oneshot::channel();
            reply.send(text != "hidden").unwrap();
            Ok(ack)
        })),
    };
    for (text, complete, action, state) in [
        ("draft", true, "insert", "pasted"),
        ("发送提示词。", true, "submit", "submitted"),
        ("清除提示词", true, "clear", "cleared"),
        ("发送提示词", false, "insert", "pasted"),
        ("hidden", true, "insert", "input-blocked"),
    ] {
        voice
            .deliver_recognition(1, Some(&owner), text, complete)
            .await;
        assert_eq!(voice.snapshot().state, state);
        assert_eq!(
            edits.lock().unwrap().last().unwrap(),
            &(
                action.into(),
                if action == "insert" { text } else { "" }.into()
            )
        );
    }
    voice.stop();
    voice
        .deliver_recognition(1, Some(&owner), "late", true)
        .await;
    assert_eq!(edits.lock().unwrap().len(), 5);
    assert_eq!(auto_sends.load(std::sync::atomic::Ordering::Relaxed), 1);
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn pet_focus_cannot_rebind_after_main_is_shown_and_hidden() {
    let (voice, _stop, profile) = active_voice_before_sleep(true);
    let voice = Arc::new(voice);
    let window = Arc::downgrade(&voice);
    voice.set_recording_focus(move || {
        let voice = window.upgrade().unwrap();
        voice.sync_main_window_state(true, true);
        voice.sync_main_window_state(false, false);
        Ok(Some(RecordingFeedback {
            pet_delivery: Some(Box::new(|_, _| unreachable!())),
            focus: None,
            window_revision: None,
            notify: Box::new(|_| {}),
        }))
    });
    let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
    assert!(!voice.input_target_current(1, Some(&owner)));
    assert!(voice.recording_window(Some(&owner)).is_none());
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn each_press_rebinds_after_switching_away_from_and_back_to_visible_main() {
    let (voice, _stop, profile) = active_voice_before_sleep(true);
    let targets = Arc::new(Mutex::new(Vec::new()));
    let recorded = targets.clone();
    voice.set_composer_focus(move |revision, _hold_started| {
        recorded.lock().unwrap().push(format!("main:{revision}"));
        let (ready, focus) = tokio::sync::oneshot::channel();
        ready.send(true).unwrap();
        Ok(Some(focus))
    });
    let recorded = targets.clone();
    voice.set_recording_focus(move || {
        recorded.lock().unwrap().push("pet".into());
        Ok(Some(RecordingFeedback {
            pet_delivery: Some(Box::new(|_, _| {
                let (ready, ack) = tokio::sync::oneshot::channel();
                ready.send(true).unwrap();
                Ok(ack)
            })),
            focus: None,
            window_revision: None,
            notify: Box::new(|_| {}),
        }))
    });
    for (visible, focused) in [
        (true, true),
        (true, true),
        (true, false),
        (true, false),
        (true, true),
        (false, false),
    ] {
        voice.sync_main_window_state(visible, focused);
        let state = voice.main_window_voice_state();
        let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
        assert_eq!(owner.window_revision, Some(state.revision));
        assert_eq!(owner.pet_delivery.is_some(), !focused);
        assert!(voice.input_target_current(1, Some(&owner)));
    }
    assert_eq!(
        &*targets.lock().unwrap(),
        &["main:1", "main:1", "pet", "pet", "main:3", "pet"]
    );
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[tokio::test]
async fn visible_main_switch_cancels_late_edit_acknowledgements() {
    assert_window_switch_cancels_late_edit_acknowledgements(true).await;
}

#[tokio::test]
async fn hidden_main_switch_cancels_late_edit_acknowledgements() {
    assert_window_switch_cancels_late_edit_acknowledgements(false).await;
}

async fn assert_window_switch_cancels_late_edit_acknowledgements(visible: bool) {
    {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        let voice = Arc::new(voice);
        let edits = Arc::new(Mutex::new(Vec::new()));
        let pending = Arc::new(Mutex::new(None));
        voice.sync_main_window_state(visible, visible);
        voice.update(1, "ready", "", None);
        let revision = voice.main_window_voice_state().revision;
        let slot = pending.clone();
        let recorded = edits.clone();
        let current_voice = Arc::downgrade(&voice);
        voice.set_composer_delivery(move |generation, window_revision, text, _| {
            let current = current_voice.upgrade().unwrap();
            assert!(current.main_window_visible(), "visible={visible}");
            assert!(
                current.composer_delivery_allowed(generation, window_revision),
                "visible={visible}"
            );
            recorded.lock().unwrap().push(text.to_owned());
            let (ready, ack) = tokio::sync::oneshot::channel();
            *slot.lock().unwrap() = Some(PendingEdit::Main(ready));
            Ok(Some(ack))
        });
        let slot = pending.clone();
        let recorded = edits.clone();
        voice.set_recording_focus(move || {
            let slot = slot.clone();
            let recorded = recorded.clone();
            Ok(Some(RecordingFeedback {
                pet_delivery: Some(Box::new(move |_, text| {
                    recorded.lock().unwrap().push(text.to_owned());
                    let (ready, ack) = tokio::sync::oneshot::channel();
                    *slot.lock().unwrap() = Some(PendingEdit::Pet(ready));
                    Ok(ack)
                })),
                focus: None,
                window_revision: None,
                notify: Box::new(|_| {}),
            }))
        });
        let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
        assert_eq!(owner.window_revision, Some(revision));
        assert_eq!(owner.pet_delivery.is_some(), !visible);
        let worker = {
            let voice = voice.clone();
            tokio::spawn(async move {
                voice
                    .deliver_recognition(1, Some(&owner), "late transcript", true)
                    .await
            })
        };
        for _ in 0..100 {
            if pending.lock().unwrap().is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(edits.lock().unwrap().as_slice(), ["late transcript"]);
        assert!(voice.input_allowed(1, Instant::now()));
        voice.sync_main_window_state(!visible, !visible);
        match pending.lock().unwrap().take().unwrap() {
            PendingEdit::Main(ready) if visible => {
                ready.send(Ok(ComposerDelivery::Inserted)).unwrap()
            }
            PendingEdit::Pet(ready) if !visible => ready.send(true).unwrap(),
            _ => panic!("press changed input target"),
        }
        assert!(!worker.await.unwrap());
        assert_eq!(voice.snapshot().state, "ready");
        let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
        assert!(voice.input_target_current(1, Some(&owner)));
        assert_eq!(owner.pet_delivery.is_some(), visible);
        {
            let result = voice.deliver_recognition(1, Some(&owner), "fresh transcript", true);
            tokio::pin!(result);
            for _ in 0..100 {
                if pending.lock().unwrap().is_some() {
                    break;
                }
                assert!(futures_util::poll!(&mut result).is_pending());
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            match pending
                .lock()
                .unwrap()
                .take()
                .expect("fresh edit reached its target")
            {
                PendingEdit::Main(ready) if !visible => {
                    ready.send(Ok(ComposerDelivery::Inserted)).unwrap()
                }
                PendingEdit::Pet(ready) if visible => ready.send(true).unwrap(),
                _ => panic!("second press retained the cancelled target"),
            }
            assert!(result.as_mut().await);
        }
        voice.sync_main_window_state(visible, visible);
        assert!(
            !voice
                .deliver_recognition(1, Some(&owner), "late fresh transcript", true)
                .await
        );
        assert_eq!(
            &*edits.lock().unwrap(),
            &["late transcript", "fresh transcript"]
        );
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }
}

enum PendingEdit {
    Main(tokio::sync::oneshot::Sender<Result<ComposerDelivery, String>>),
    Pet(tokio::sync::oneshot::Sender<bool>),
}

#[tokio::test]
async fn losing_focus_while_visible_invalidates_main_owner_and_duplicate_state_keeps_owner() {
    let (voice, _stop, profile) = active_voice_before_sleep(true);
    voice.sync_main_window_state(true, true);
    let revision = voice.main_window_voice_state().revision;
    let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
    // Duplicate foreground notifications do not bump revision or invalidate the press.
    voice.sync_main_window_state(true, true);
    assert_eq!(voice.main_window_voice_state().revision, revision);
    assert!(voice.input_target_current(1, Some(&owner)));
    // Switching to another app while main remains visible invalidates the main owner.
    voice.sync_main_window_state(true, false);
    assert!(voice.main_window_visible());
    assert!(!voice.main_window_voice_state().foreground);
    assert!(!voice.input_target_current(1, Some(&owner)));
    assert!(!voice.composer_delivery_allowed(1, Some(revision)));
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[tokio::test]
async fn switching_from_keepwork_to_other_app_routes_remote_voice_delivery_to_pet() {
    let (voice, _stop, profile) = active_voice_before_sleep(true);
    let voice = Arc::new(voice);
    let main_focus_calls = Arc::new(Mutex::new(Vec::<u64>::new()));
    let main_edits = Arc::new(Mutex::new(Vec::<String>::new()));
    let pet_edits = Arc::new(Mutex::new(Vec::<(String, String)>::new()));

    let focus_log = main_focus_calls.clone();
    voice.set_composer_focus(move |revision, _hold_started| {
        focus_log.lock().unwrap().push(revision);
        let (send, receive) = tokio::sync::oneshot::channel();
        let _ = send.send(true);
        Ok(Some(receive))
    });
    let main_log = main_edits.clone();
    voice.set_composer_delivery(move |_, _, text, _| {
        main_log.lock().unwrap().push(text.to_string());
        let (send, receive) = tokio::sync::oneshot::channel();
        let _ = send.send(Ok(ComposerDelivery::Inserted));
        Ok(Some(receive))
    });
    let pet_log = pet_edits.clone();
    voice.set_recording_focus(move || {
        let pet_log = pet_log.clone();
        Ok(Some(RecordingFeedback {
            pet_delivery: Some(Box::new(move |action, text| {
                pet_log
                    .lock()
                    .unwrap()
                    .push((action.to_string(), text.to_string()));
                let (send, receive) = tokio::sync::oneshot::channel();
                let _ = send.send(true);
                Ok(receive)
            })),
            focus: None,
            window_revision: None,
            notify: Box::new(|_| {}),
        }))
    });

    // 1. Keepwork app in foreground -> routes to Keepwork main composer.
    voice.sync_main_window_state(true, true);
    let owner_main = voice.prepare_recording_focus(1).unwrap().unwrap();
    assert!(owner_main.pet_delivery.is_none());
    assert!(
        voice
            .deliver_recognition(1, Some(&owner_main), "在主窗口说话", true)
            .await
    );
    assert_eq!(main_edits.lock().unwrap().as_slice(), ["在主窗口说话"]);
    assert!(pet_edits.lock().unwrap().is_empty());

    // 2. Switch from Keepwork app to another app (main still visible, not focused) -> routes to pet mode.
    voice.sync_main_window_state(true, false);
    let focus_count_before = main_focus_calls.lock().unwrap().len();
    let owner_pet = voice.prepare_recording_focus(1).unwrap().unwrap();
    assert!(owner_pet.pet_delivery.is_some());
    assert_eq!(
        main_focus_calls.lock().unwrap().len(),
        focus_count_before,
        "switching to another app must not focus the background Keepwork main composer"
    );
    assert!(
        voice
            .deliver_recognition(1, Some(&owner_pet), "切到其他应用后说的话", true)
            .await
    );
    assert_eq!(main_edits.lock().unwrap().as_slice(), ["在主窗口说话"]);
    assert_eq!(
        pet_edits.lock().unwrap().as_slice(),
        [("insert".to_string(), "切到其他应用后说的话".to_string())]
    );

    // 3. Switch back to Keepwork app -> routes back to Keepwork main composer.
    voice.sync_main_window_state(true, true);
    let owner_return = voice.prepare_recording_focus(1).unwrap().unwrap();
    assert!(owner_return.pet_delivery.is_none());
    assert!(
        voice
            .deliver_recognition(1, Some(&owner_return), "回到主窗口", true)
            .await
    );
    assert_eq!(
        main_edits.lock().unwrap().as_slice(),
        ["在主窗口说话", "回到主窗口"]
    );
    assert_eq!(pet_edits.lock().unwrap().len(), 1);

    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn membership_revocation_cancels_voice_and_rejects_old_pairing_probes() {
    let (voice, cancelled, profile) = active_voice_before_sleep(true);
    let voice = Arc::new(voice);
    let revision = voice
        .inner
        .lock()
        .unwrap()
        .automatic
        .ticket(true, false)
        .unwrap();
    voice.set_membership_allowed(false);
    assert!(*cancelled.borrow());
    assert!(!voice.input_allowed(1, Instant::now()));
    assert!(voice.start(VoiceConfig::default()).is_err());
    voice.set_membership_allowed(true);
    assert!(!voice.apply_auto_probe(revision, Ok(paired::Probe::NeedsPermission("stale"))));
    assert!(!voice.input_allowed(1, Instant::now()));
    std::fs::remove_dir_all(profile).unwrap();
}

#[tokio::test]
async fn disabling_automatic_start_cancels_an_existing_session_and_prevents_late_voice_actions() {
    let profile = auto_profile("off-cancels");
    let voice = RemoteVoice::new(&profile);
    let (cancel, receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    let snapshot = voice.set_auto_start(false).unwrap();
    assert!(!snapshot.config.auto_start && *receiver.borrow());
    assert_eq!(snapshot.state, "stopping");
    voice
        .deliver_recognition(1, None, "late transcript", true)
        .await;
    voice.deliver_recognition(1, None, "发送提示词", true).await;
    assert_eq!(voice.snapshot().state, "stopping");
    voice.finish(1, Some("late backend error".into()));
    assert!(!voice.snapshot().running);
    assert_eq!(voice.snapshot().state, "stopped");
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
}

/// Real hardware only, e.g.
/// `KEEPWORK_LIVE_REMOTE=E8:55:40:EE:4D:D9 cargo test -j 2 --lib live_remote_session -- --ignored --nocapture`.
/// Each cycle waits for the remote to sleep, starts a session, and the tester presses
/// a key on the remote; the report lists start→ready and key-press→ready times.
#[cfg(target_os = "windows")]
#[tokio::test]
#[ignore = "live BLE: needs the paired Xiaomi remote and a key press"]
async fn live_remote_session_reaches_ready_across_reconnects_without_repairing() {
    use std::sync::atomic::Ordering;
    use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothLEDevice};
    let Ok(address) = std::env::var("KEEPWORK_LIVE_REMOTE") else {
        return;
    };
    let cycles: usize = std::env::var("KEEPWORK_LIVE_CYCLES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(3);
    let numeric = u64::from_str_radix(&address.replace(':', ""), 16).expect("bluetooth address");
    let device = BluetoothLEDevice::FromBluetoothAddressAsync(numeric)
        .unwrap()
        .await
        .unwrap();
    let os_connected = || {
        device
            .ConnectionStatus()
            .map(|status| status == BluetoothConnectionStatus::Connected)
            .unwrap_or(false)
    };
    let profile = auto_profile("live-session");
    let voice = Arc::new(RemoteVoice::new(&profile));
    voice.set_membership_allowed(true);
    let pause = std::time::Duration::from_millis(50);
    let mut report = Vec::new();
    for cycle in 1..=cycles {
        // Let the remote drop its link so every cycle measures a wake-up reconnect.
        let sleep_by = Instant::now();
        while os_connected() && sleep_by.elapsed() < std::time::Duration::from_secs(90) {
            tokio::time::sleep(pause).await;
        }
        // The second cycle exercises the stale-cache refresh against the real remote.
        ble::SIMULATE_MISSING_ATVV.store(cycle == 2, Ordering::SeqCst);
        let started = Instant::now();
        let mut wake_at = os_connected().then_some(started);
        voice
            .start(VoiceConfig {
                device: address.clone(),
                auto_start: false,
                ..Default::default()
            })
            .expect("explicit start");
        eprintln!("[live] cycle {cycle}: session started; press a key on the remote");
        let mut last = String::new();
        let mut last_error = String::new();
        let outcome = loop {
            if wake_at.is_none() && os_connected() {
                wake_at = Some(Instant::now());
                eprintln!(
                    "[live] cycle {cycle} +{} ms: OS link connected (remote woke)",
                    started.elapsed().as_millis()
                );
            }
            let snapshot = voice.snapshot();
            if snapshot.state != last {
                eprintln!(
                    "[live] cycle {cycle} +{} ms {}",
                    started.elapsed().as_millis(),
                    snapshot.state
                );
                last = snapshot.state.clone();
            }
            if snapshot.error != last_error {
                eprintln!(
                    "[live] cycle {cycle} +{} ms   error: {}",
                    started.elapsed().as_millis(),
                    snapshot.error
                );
                last_error = snapshot.error.clone();
            }
            if snapshot.state == "ready" {
                break Ok(());
            }
            if !snapshot.running {
                break Err(snapshot.error);
            }
            if started.elapsed() > std::time::Duration::from_secs(120) {
                break Err("timeout waiting for the remote".into());
            }
            tokio::time::sleep(pause).await;
        };
        let elapsed = started.elapsed();
        let since_wake = wake_at.map(|at| elapsed - at.duration_since(started));
        let diagnostic = voice.snapshot().diagnostic;
        let line = format!(
            "[live] cycle {cycle} {} start->ready {} ms, key press->ready {} ms\n{diagnostic}",
            if outcome.is_ok() { "ready" } else { "FAILED" },
            elapsed.as_millis(),
            since_wake.map_or("n/a".into(), |time| format!("{} ms", time.as_millis()))
        );
        eprintln!("{line}");
        report.push(line);
        voice.stop();
        while voice.snapshot().running {
            tokio::time::sleep(pause).await;
        }
        if let Err(error) = outcome {
            drop(voice);
            std::fs::remove_dir_all(&profile).unwrap();
            panic!("cycle {cycle} failed: {error}");
        }
    }
    drop(voice);
    std::fs::remove_dir_all(profile).unwrap();
    eprintln!("[live] report\n{}", report.join("\n"));
}

#[tokio::test]
async fn shutdown_and_wait_drains_active_workers_before_returning() {
    let voice = Arc::new(RemoteVoice::new(Path::new("unused-voice-fixture")));
    assert!(!voice.has_active_workers());
    assert!(
        voice
            .shutdown_and_wait(std::time::Duration::from_millis(50))
            .await
    );

    let voice = Arc::new(RemoteVoice::new(Path::new("unused-voice-fixture")));
    let (cancel, mut receiver) = watch::channel(false);
    {
        let mut inner = voice.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    let guard = WorkerGuard::acquire(&voice.workers);
    assert!(voice.has_active_workers());
    let worker = tokio::spawn(async move {
        let _guard = guard;
        let _ = receiver.changed().await;
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    });

    let drained = voice
        .shutdown_and_wait(std::time::Duration::from_secs(1))
        .await;
    assert!(drained);
    assert!(!voice.has_active_workers());
    worker.await.unwrap();
}

#[tokio::test]
async fn shutdown_and_wait_returns_false_when_worker_exceeds_timeout() {
    let voice = Arc::new(RemoteVoice::new(Path::new("unused-voice-fixture")));
    let guard = WorkerGuard::acquire(&voice.workers);
    assert!(voice.has_active_workers());

    let drained = voice
        .shutdown_and_wait(std::time::Duration::from_millis(30))
        .await;
    assert!(!drained);
    assert!(voice.has_active_workers());

    drop(guard);
    assert!(!voice.has_active_workers());
}
