use crate::remote_voice::{MainWindowVoiceState, RecordingWindow};
use serde_json::json;

fn command_controller() -> crate::pet::PetController {
    let controller = crate::pet::PetController::new(
        std::env::temp_dir().join(format!("aichat-pet-mic-{}.json", uuid::Uuid::new_v4())),
    );
    controller.update_raw_state(json!({ "context": "alice", "ready": true }));
    controller
}

#[tokio::test]
async fn legacy_microphone_starts_prepare_the_owner_on_all_platforms() {
    let ready = json!({
        "ready": true, "canCall": true, "compactVoice": true,
        "classroomRecording": { "enabled": false }
    });
    // Absent and unknown optional capabilities keep the browser-owned
    // capture contract. In particular, Windows must not skip preparation.
    for version in [serde_json::Value::Null, json!(2), json!("1")] {
        let mut snapshot = ready.clone();
        snapshot["petVoiceAudioVersion"] = version;
        for action in ["dictation", "call", "voice-start", "record-start"] {
            let mut prepared = 0;
            super::prepare_legacy_media_owner(&snapshot, action, false, None, || {
                prepared += 1;
                std::future::ready(Ok(()))
            })
            .await
            .unwrap();
            assert_eq!(prepared, 1, "{action}");
        }
    }
}

#[tokio::test]
async fn negotiated_pet_capture_keeps_a_visible_main_composer_available() {
    let ready = json!({
        "ready": true, "canCall": true, "compactVoice": true,
        "classroomRecording": { "enabled": false }
    });
    let (_window, changes) = tokio::sync::watch::channel(MainWindowVoiceState {
        visible: true,
        foreground: true,
        revision: 7,
    });
    let owner =
        super::prepare_legacy_media_owner(&ready, "dictation", true, Some(changes), || async {
            panic!("negotiated pet capture must not prepare main")
        })
        .await;
    assert!(owner.unwrap().is_none());
}

#[tokio::test]
async fn pet_capture_and_non_start_commands_never_reveal_main() {
    let ready = json!({
        "ready": true, "canCall": true, "compactVoice": true,
        "classroomRecording": { "enabled": false }
    });
    let must_stay_hidden = || async { panic!("main must stay hidden") };
    for action in ["dictation", "call", "voice-start", "record-start"] {
        super::prepare_legacy_media_owner(&ready, action, true, None, must_stay_hidden)
            .await
            .unwrap();
        for (key, value) in [
            ("ready", json!(false)),
            ("dictating", json!(true)),
            ("voice", json!({ "active": true })),
        ] {
            let mut unavailable = ready.clone();
            unavailable[key] = value;
            super::prepare_legacy_media_owner(
                &unavailable,
                action,
                false,
                None,
                must_stay_hidden,
            )
            .await
            .unwrap();
        }
    }
    for action in [
        "input",
        "send",
        "stop",
        "mute",
        "voice-stop",
        "record-stop",
        "toggle-target",
    ] {
        super::prepare_legacy_media_owner(&ready, action, false, None, must_stay_hidden)
            .await
            .unwrap();
    }
    super::prepare_legacy_media_owner(
        &json!({ "ready": true }),
        "call",
        false,
        None,
        must_stay_hidden,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn failed_owner_preparation_returns_the_error_without_retry() {
    let mut attempts = 0;
    let result = super::prepare_legacy_media_owner(
        &json!({ "ready": true }),
        "dictation",
        false,
        None,
        || {
            attempts += 1;
            std::future::ready(Err("Cannot reveal the microphone permission UI".to_string()))
        },
    )
    .await;
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("failed presentation must not start capture"),
    };
    assert_eq!(attempts, 1);
    assert_eq!(error, "Cannot reveal the microphone permission UI");
}

#[tokio::test]
async fn legacy_capture_binds_to_the_presentation_created_by_preparation() {
    let ready = json!({
        "ready": true, "canCall": true, "compactVoice": true,
        "classroomRecording": { "enabled": false }
    });
    let (window, changes) = tokio::sync::watch::channel(MainWindowVoiceState::default());
    let owner = super::prepare_legacy_media_owner(
        &ready,
        "dictation",
        false,
        Some(changes),
        || async {
            window
                .send(MainWindowVoiceState {
                    visible: true,
                    foreground: true,
                    revision: 1,
                })
                .unwrap();
            Ok(())
        },
    )
    .await
    .unwrap()
    .expect("legacy capture must retain its exact visible presentation");
    assert!(owner.visible() && owner.current());
    window
        .send(MainWindowVoiceState {
            visible: false,
            foreground: false,
            revision: 2,
        })
        .unwrap();
    assert!(!owner.current());
    // A later visible window is a new presentation, not the old capture owner.
    window
        .send(MainWindowVoiceState {
            visible: true,
            foreground: true,
            revision: 3,
        })
        .unwrap();
    assert!(!owner.current());
}

#[tokio::test]
async fn legacy_capture_never_steals_an_already_visible_main_composer() {
    let ready = json!({
        "ready": true, "canCall": true, "compactVoice": true,
        "classroomRecording": { "enabled": false }
    });
    let (_window, changes) = tokio::sync::watch::channel(MainWindowVoiceState {
        visible: true,
        foreground: true,
        revision: 7,
    });
    let result = super::prepare_legacy_media_owner(
        &ready,
        "dictation",
        false,
        Some(changes),
        || async { panic!("must not start a second capture in main") },
    )
    .await;
    assert!(matches!(result, Err(error) if error.contains("对话输入框")));
}

#[tokio::test]
async fn legacy_command_cancels_on_hide_and_ignores_its_late_acknowledgement() {
    let controller = command_controller();
    let (command, receiver) = controller
        .begin_command("dictation", &json!({ "context": "alice" }))
        .unwrap();
    let request_id = command["requestId"].as_str().unwrap().to_string();
    let (window, changes) = tokio::sync::watch::channel(MainWindowVoiceState {
        visible: true,
        foreground: true,
        revision: 4,
    });
    let owner = Some(RecordingWindow::from_receiver(changes));
    let wait = super::wait_for_pet_command(&controller, &request_id, receiver, owner);
    tokio::pin!(wait);
    assert!(futures_util::poll!(&mut wait).is_pending());
    window
        .send(MainWindowVoiceState {
            visible: false,
            foreground: false,
            revision: 5,
        })
        .unwrap();
    assert!(wait.await.unwrap_err().contains("录音页面已隐藏"));
    assert!(!controller.resolve_command(&json!({
        "requestId": request_id, "ok": true, "data": { "late": true }
    })));
}

#[tokio::test]
async fn legacy_command_accepts_only_the_current_presentations_ack() {
    let controller = command_controller();
    let (command, receiver) = controller
        .begin_command("dictation", &json!({ "context": "alice" }))
        .unwrap();
    let request_id = command["requestId"].as_str().unwrap().to_string();
    let (_window, changes) = tokio::sync::watch::channel(MainWindowVoiceState {
        visible: true,
        foreground: true,
        revision: 6,
    });
    controller.resolve_command(&json!({
        "requestId": request_id, "ok": true, "data": { "started": true }
    }));
    let ack = super::wait_for_pet_command(
        &controller,
        &request_id,
        receiver,
        Some(RecordingWindow::from_receiver(changes)),
    )
    .await
    .unwrap();
    assert_eq!(ack, json!({ "started": true }));
}

#[test]
fn macos_button_mask_distinguishes_primary_from_other_buttons() {
    for (mask, pressed) in [
        (0, false),
        (1, true),
        (2, false),
        (3, true),
        (4, false),
        (1 << 16, false),
        (usize::MAX, true),
    ] {
        assert_eq!(
            super::pet_pointer::primary_button_from_macos_mask(mask),
            pressed,
            "macOS button mask {mask:#x}"
        );
    }
}

#[test]
fn windows_button_state_uses_current_high_bit_without_historical_low_bit() {
    for (bits, pressed) in [
        (0u16, false),
        (1, false),
        (0x7fff, false),
        (0x8000, true),
        (0x8001, true),
        (0xffff, true),
    ] {
        assert_eq!(
            super::pet_pointer::primary_button_from_windows_state(bits as i16),
            pressed,
            "Windows button state {bits:#x}"
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
#[ignore = "requires an unlocked interactive desktop with the physical primary mouse button released; run separately with --ignored --exact"]
fn primary_button_is_up_without_a_held_click() {
    assert!(
        !super::primary_button_down(),
        "idle primary button must read as up, or every drag frame will end immediately"
    );
}

#[cfg(windows)]
#[test]
fn main_narration_can_own_enter_with_the_editor_open_and_no_pet_claim() {
    let mut state = json!({
        "context":"chat-1", "expanded":true, "remoteNarrationToken":"reply:one"
    });
    assert_eq!(super::main_reply_key_owner(&state), Some(("chat-1", "reply:one")));
    for (key, blocked) in [
        ("petSpeech", json!({"requestId":"one","state":"speaking"})),
        ("permission", json!({})), ("exitPrompt", json!({})),
        ("phoneState", json!("listening")), ("remoteDialogue", json!({})),
        ("voice", json!({"active":true})), ("dictating", json!(true)),
        ("remoteNarrationToken", json!("call-token")), ("context", json!("")),
    ] {
        let saved = state[key].clone();
        state[key] = blocked;
        assert!(super::main_reply_key_owner(&state).is_none(), "{key}");
        state[key] = saved;
    }
}
