use super::*;
use serde_json::json;

fn session(level: u8) -> Session {
    let session = Session::default();
    *session.level.lock().unwrap() = Some(level);
    session
}

fn publish(session: &Session, mut state: Value) -> Run {
    state["ready"] = Value::Bool(true);
    state["context"] = json!("test");
    session.update(|t| t.observe(speech(&state), Instant::now()));
    *session.changes.borrow()
}

#[test]
fn absent_settings_default_to_half_and_zero_survives_restart() {
    let file = std::env::temp_dir().join(format!("bumi-{}.json", uuid::Uuid::new_v4()));
    assert_eq!(load(&file), 50);
    for (value, expected) in [(0, 0), (100, 100), (101, 0), (40, 40)] {
        crate::files::atomic_json_write(&file, &value).unwrap();
        assert_eq!(load(&file), expected);
    }
    std::fs::remove_file(file).unwrap();
}

#[test]
fn only_high_levels_translate_and_wave_is_one_shot() {
    for n in 0..100 {
        assert_eq!(plan(50, n, true, false), Plan::Turn(true));
        assert_eq!(plan(69, n, false, false), Plan::Turn(false));
        assert_ne!(plan(99, n, true, false), Plan::Wave);
        assert_ne!(plan(100, n, true, true), Plan::Step);
    }
    assert!(matches!(
        plan(70, 11, false, false).actions(),
        (Action::Forward, Some(Action::Backward))
    ));
    assert!(matches!(
        plan(100, 0, false, false).actions(),
        (Action::Wave, None)
    ));
    assert!(matches!(
        plan(50, 0, true, false).actions(),
        (Action::Left, Some(Action::Right))
    ));
    assert!(matches!(
        plan(50, 0, false, false).actions(),
        (Action::Right, Some(Action::Left))
    ));
    assert!(interval(100, 255) < interval(50, 0));
    assert!(interval(50, 255) < interval(10, 0));
}

#[test]
fn manual_takeover_survives_streamed_captions_thinking_and_pauses() {
    let s = session(50);
    let call =
        |state, role| json!({"remoteDialogue":{"id":"call","state":state,"caption":{"role":role}}});
    assert!(!publish(&s, call("listening", "")).active);
    let initial = publish(&s, call("listening", "user"));
    assert!(initial.active && initial.brief);
    assert!(s.interrupt());
    for (phase, role) in [
        ("listening", "user"),
        ("thinking", "user"),
        ("speaking", "assistant"),
        ("paused", "assistant"),
        ("speaking", "assistant"),
        ("thinking", ""),
        ("speaking", "assistant"),
    ] {
        let r = publish(&s, call(phase, role));
        assert_eq!(r.turn, initial.turn);
        assert!(r.manual && !r.active);
    }
    publish(&s, call("listening", "assistant"));
    let next = publish(&s, call("listening", "user"));
    assert!(next.active && next.turn != initial.turn);
    assert_eq!(publish(&s, call("thinking", "user")).turn, next.turn);
}

#[test]
fn phone_without_captions_resumes_next_exchange_but_not_during_the_first() {
    let s = session(50);
    let phase = |name| publish(&s, json!({"phoneState":name}));
    assert!(phase("starting").active);
    s.interrupt();
    for name in ["listening", "thinking", "speaking", "listening"] {
        assert!(!phase(name).active);
    }
    assert!(phase("thinking").active);
    assert!(phase("speaking").active);
    assert!(!publish(&s, json!({})).active);
}

#[test]
fn no_generic_activity_and_passive_recording_does_not_block_actual_teaching() {
    let s = session(50);
    assert!(
        !publish(
            &s,
            json!({"busy":true,"classroomRecording":{"enabled":true}})
        )
        .active
    );
    assert!(!publish(&s, json!({"phoneState":"unknown"})).active);
    assert!(
        publish(
            &s,
            json!({"classroomRecording":{"enabled":true},"phoneState":"speaking"})
        )
        .active
    );
    s.invalidate();
    assert!(!s.changes.borrow().active);
    let off = session(0);
    assert!(!publish(&off, json!({"phoneState":"speaking"})).active);
    assert!(!off.permits_legacy());
}

#[test]
fn delayed_asr_and_late_end_cannot_rearm_a_manually_interrupted_press() {
    let s = session(50);
    publish(&s, json!({}));
    s.recording(1, true);
    s.recording(2, true);
    s.recording(1, false);
    assert!(s.changes.borrow().active);
    s.interrupt();
    s.recording(2, false);
    let reply = |id, state| publish(&s, json!({"petSpeech":{"requestId":id,"state":state}}));
    for phase in ["waiting", "speaking", "paused", "speaking", "ended"] {
        assert!(!reply("one", phase).active);
    }
    assert!(reply("two", "waiting").active);
}

#[tokio::test]
async fn manual_or_zero_between_steps_cancels_return_even_before_timer_starts() {
    for stop in ["manual", "off", "pause", "disconnect"] {
        let s = session(85);
        let speak = |state| publish(&s, json!({"petSpeech":{"requestId":"A","state":state}}));
        assert!(speak("speaking").active);
        let events = s.changes.subscribe();
        let before = *events.borrow();
        match stop {
            "manual" => {
                s.interrupt();
            }
            "off" => {
                *s.level.lock().unwrap() = Some(0);
                s.update(|_| {});
            }
            "pause" => {
                speak("paused");
            }
            _ => s.invalidate(),
        }
        assert!(!return_due(&events, before).await);
        assert!(!s.changes.borrow().active);
    }
}

#[tokio::test]
async fn ordinary_speech_end_finishes_the_pair_but_input_or_a_new_turn_cancels_it() {
    let s = session(50);
    let start = publish(&s, json!({"petSpeech":{"requestId":"A","state":"speaking"}}));
    let events = s.changes.subscribe();
    let done = publish(&s, json!({}));
    assert!(can_finish(start, done));
    assert!(return_due(&events, start).await);
    s.interrupt();
    assert!(!return_due(&events, start).await);
    let next = publish(&s, json!({"petSpeech":{"requestId":"B","state":"speaking"}}));
    assert!(!can_finish(start, next));
    assert!(!can_finish(start, Run { paused: true, ..done }));
    assert!(!can_finish(start, Run { level: 0, ..done }));
}

#[test]
fn reconnect_never_replays_a_turn_and_only_maximum_allows_legacy_box_gestures() {
    let s = session(50);
    let speaking = |id| {
        publish(
            &s,
            json!({"petSpeech":{"requestId": id, "state":"speaking"}}),
        )
    };
    assert!(speaking("a").active);
    assert!(!s.permits_legacy());
    s.interrupt();
    let subscriber = s.changes.subscribe();
    assert!(!speaking("a").active);
    assert!(!subscriber.has_changed().unwrap());
    *s.level.lock().unwrap() = Some(100);
    assert!(speaking("b").active);
    assert!(s.permits_legacy());
    s.interrupt();
    assert!(!s.permits_legacy());
}

#[tokio::test]
async fn one_audio_session_cannot_end_a_later_sentence_or_reset_manual_control() {
    let core = Arc::new(Control::default());
    *core.conversation.level.lock().unwrap() = Some(50);
    let (a, first) = watch::channel(());
    let (b, second) = watch::channel(());
    box_started(&core, first);
    assert!(core.conversation.interrupt());
    box_started(&core, second);
    drop(a);
    tokio::task::yield_now().await;
    assert!(core.conversation.turn.lock().unwrap().audio.is_some());
    assert!(!core.conversation.changes.borrow().active);
    drop(b);
    tokio::time::timeout(Duration::from_secs(2), async {
        while core.conversation.turn.lock().unwrap().audio.is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[test]
fn classroom_narration_pauses_without_resetting_manual_override() {
    let s = session(50);
    let state = |token, paused| {
        publish(
            &s,
            json!({"remoteNarrationToken":token,"remoteNarrationPaused":paused}),
        )
    };
    assert!(state("reply:1", false).active);
    assert!(!state("reply:1", true).active);
    assert!(state("reply:1", false).active);
    s.interrupt();
    assert!(!state("reply:1", true).active);
    assert!(!state("reply:1", false).active);
    assert!(state("reply:2", false).active);
}
