use super::*;
use crate::remote_voice::dialogue::{Dialogue, Surface, TEST_OWNER_LOCK};
use std::sync::{Arc, Mutex};

struct Remote {
    now: Instant,
    dialogue: Arc<Dialogue>,
    gesture: RecordGesture,
    ptt: Ptt,
    recognition: Option<Recognition>,
    target: VoiceTarget,
    press_tap: Option<super::super::gestures::SingleTapAction>,
}

impl Remote {
    fn packet(&mut self, time: u64, bytes: &[u8]) -> Vec<Action> {
        self.ptt.confirm_hold(self.now + Duration::from_millis(time)).unwrap();
        handle_record_control(
            bytes,
            self.now + Duration::from_millis(time),
            &self.dialogue,
            &self.target,
            &mut self.gesture,
            &mut self.ptt,
            &mut self.recognition,
            &mut self.press_tap,
            || None,
        )
        .unwrap()
    }
}

#[tokio::test]
async fn only_a_completed_single_record_tap_invokes_its_bound_action() {
    let _exclusive = TEST_OWNER_LOCK.lock().await;
    let mut remote = Remote {
        now: Instant::now(),
        dialogue: Arc::new(Dialogue::default()),
        gesture: RecordGesture::default(),
        ptt: Ptt::new(Caps { version: 0x100, frame_size: 120 }),
        recognition: None,
        target: VoiceTarget::Desktop,
        press_tap: None,
    };
    let fired = Arc::new(Mutex::new(Vec::new()));
    let start = |remote: &mut Remote, at| {
        let fired = Arc::clone(&fired);
        remote.press_tap = Some(Box::new(move || fired.lock().unwrap().push(at)));
        remote.packet(at, &[8]);
    };
    start(&mut remote, 0);
    remote.packet(40, &[0]);
    assert!(remote.recognition.is_none());
    remote.gesture.finish_single_tap(remote.now + Duration::from_millis(440));
    assert!(fired.lock().unwrap().is_empty());
    for at in [441, 490] {
        remote.gesture.finish_single_tap(remote.now + Duration::from_millis(at));
    }
    assert_eq!(*fired.lock().unwrap(), [0]);

    start(&mut remote, 500);
    remote.packet(530, &[0]);
    start(&mut remote, 780);
    remote.packet(810, &[0]);
    remote.gesture.finish_single_tap(remote.now + Duration::from_millis(1300));

    start(&mut remote, 1400);
    remote.packet(1800, &[0]);
    assert!(remote.gesture.single_tap_deadline().is_none(), "a hold retains dictation");

    start(&mut remote, 2000);
    remote.packet(2040, &[0]);
    remote.gesture = RecordGesture::default(); // reconnect / cancellation
    remote.gesture.finish_single_tap(remote.now + Duration::from_millis(2800));
    assert_eq!(*fired.lock().unwrap(), [0]);
}

#[tokio::test]
async fn deadline_qualifies_a_silent_hold_once_and_preserves_the_encoded_prefix() {
    let _exclusive = TEST_OWNER_LOCK.lock().await;
    for target in [
        VoiceTarget::Desktop,
        VoiceTarget::ChatAndBumi(None),
        VoiceTarget::Bumi(Arc::new(|_| Ok(()))),
    ] {
        let mut remote = Remote {
            now: Instant::now(),
            dialogue: Arc::new(Dialogue::default()),
            gesture: RecordGesture::default(),
            ptt: Ptt::new(Caps { version: 0x100, frame_size: 120 }),
            recognition: None,
            target,
            press_tap: None,
        };
        assert!(matches!(remote.packet(0, &[8]).as_slice(), [Action::AcknowledgePress(_)]));
        assert!(remote.packet(12, &[8]).is_empty(), "do not acknowledge a duplicate request");
        assert!(remote.packet(20, &[4, 0, 2, 1]).is_empty());
        remote.ptt.audio(&[0x77; 1200]).unwrap();
        assert!(remote.packet(40, &[4, 0, 2, 1]).is_empty());
        assert!(remote.ptt.take_chunk().is_none(), "no decoded PCM before a hold");
        let confirm = |remote: &mut Remote, ms| {
            remote.ptt.confirm_hold(remote.now + Duration::from_millis(ms))
                .unwrap().map(|(started, _)| started)
        };
        assert_eq!(confirm(&mut remote, 299), None);
        assert_eq!(remote.ptt.hold_deadline(), Some(remote.now + Duration::from_millis(300)));
        // No new device packet is required. Production also polls this deadline.
        assert_eq!(confirm(&mut remote, 300), Some(true));
        assert_eq!(confirm(&mut remote, 301), None);
        let prefix = remote.ptt.take_chunk().unwrap();
        let finished = remote.packet(380, &[0]);
        let [Action::Recognize { samples }] = finished.as_slice() else { panic!("missing hold result") };
        assert_eq!(prefix.len() + samples.len(), 2400);

        remote.ptt.busy = false;
        assert!(remote.packet(900, &[4, 0, 2, 7]).is_empty());
        assert!(remote.packet(912, &[8]).is_empty(), "autonomous stream needs no MIC_OPEN");
        remote.ptt.audio(&[0x77; 1200]).unwrap();
        remote.packet(1199, &[0]);
        assert!(remote.ptt.hold_deadline().is_none(), "release at 299 ms cancels the hold");
        assert!(remote.ptt.take_chunk().is_none());
    }
}

#[tokio::test]
async fn remote_dialogue_and_robot_taps_never_start_recording() {
    let _exclusive = TEST_OWNER_LOCK.lock().await;
    let dialogue = Arc::new(Dialogue::default());
    let routed = Arc::new(Mutex::new(Vec::new()));
    let events = routed.clone();
    dialogue.install(move |_| {
        let events = events.clone();
        Some(Surface {
            label: "pet",
            send: Box::new(move |action, _, _| {
                events.lock().unwrap().push(action.to_owned());
                let (reply, result) = tokio::sync::oneshot::channel();
                let _ = reply.send(true);
                Ok(result)
            }),
        })
    });
    let mut remote = Remote {
        now: Instant::now(),
        dialogue,
        gesture: RecordGesture::default(),
        ptt: Ptt::new(Caps {
            version: 0x100,
            frame_size: 120,
        }),
        recognition: None,
        target: VoiceTarget::Desktop,
        press_tap: None,
    };

    assert!(matches!(
        remote.packet(0, &[8]).as_slice(),
        [Action::AcknowledgePress(_)]
    ));
    assert_eq!(
        &*routed.lock().unwrap(),
        &["interrupt"],
        "playback stops before PCM or ASR"
    );
    assert!(remote.packet(7, &[4, 0, 2, 1]).is_empty());
    remote.ptt.audio(&[0x77; 1200]).unwrap();
    assert!(remote.ptt.take_chunk().is_none(), "short tap never decodes audio");
    assert!(remote.packet(130, &[0]).is_empty(), "no recording status transition on tap");
    assert!(remote.recognition.is_none(), "a stop tap must not insert text");
    assert!(!remote.ptt.busy);
    assert!(remote
        .gesture
        .defer_result(remote.now + Duration::from_millis(131)));

    assert!(matches!(
        remote.packet(210, &[8]).as_slice(),
        [Action::AcknowledgePress(_)]
    ));
    assert!(
        remote.recognition.is_none(),
        "the first tap's ready result must never reach the current input"
    );
    assert!(
        !remote.ptt.busy,
        "the short first capture must not swallow the second tap"
    );
    assert!(remote.packet(220, &[4, 0, 2, 2]).is_empty());
    assert!(remote.packet(230, &[4, 0, 2, 2]).is_empty());
    assert!(remote.packet(278, &[0]).is_empty());
    assert!(remote.recognition.is_none());
    assert!(remote.dialogue.active());
    assert_eq!(&*routed.lock().unwrap(), &["interrupt", "enter"]);

    assert!(matches!(
        remote.packet(340, &[8]).as_slice(),
        [Action::AcknowledgePress(data)] if data == &[12, 0]
    ));
    assert!(remote.packet(345, &[4, 0, 2, 3]).is_empty());
    remote.ptt.audio(&[0x77; 1200]).unwrap();
    assert!(remote.ptt.take_chunk().is_none());
    assert!(remote.packet(429, &[0]).is_empty());
    assert_eq!(&*routed.lock().unwrap(), &["interrupt", "enter", "record"]);
    remote.target = VoiceTarget::Bumi(Arc::new(|_| Ok(())));
    for (at, stream) in [(450, 4), (570, 5)] {
        assert!(matches!(
            remote.packet(at, &[8]).as_slice(),
            [Action::AcknowledgePress(_)]
        ));
        assert!(remote.packet(at + 10, &[4, 0, 2, stream]).is_empty());
        remote.ptt.audio(&[0x77; 1200]).unwrap();
        assert!(remote.packet(at + 60, &[0]).is_empty());
        assert!(remote.ptt.take_chunk().is_none());
        assert!(!remote.gesture.defer_result(remote.now + Duration::from_millis(at + 61)));
    }
    assert_eq!(&*routed.lock().unwrap(), &["interrupt", "enter", "record"]);
    remote.target = VoiceTarget::Blocked;
    assert!(matches!(
        remote.packet(650, &[8]).as_slice(),
        [Action::AcknowledgePress(_)]
    ));
    assert!(remote.packet(660, &[4, 0, 2, 6]).is_empty());
    remote.ptt.audio(&[0x77; 1200]).unwrap();
    assert!(remote.ptt.take_chunk().is_none());
    assert!(remote.packet(710, &[0]).is_empty());
    assert_eq!(&*routed.lock().unwrap(), &["interrupt", "enter", "record"]);

    remote.target = VoiceTarget::Desktop;
    assert!(remote.dialogue.exit("back"));
    assert!(matches!(
        remote.packet(800, &[8]).as_slice(),
        [Action::AcknowledgePress(_)]
    ));
    assert_eq!(
        &*routed.lock().unwrap(),
        &["interrupt", "enter", "record", "exit", "interrupt"]
    );
}
