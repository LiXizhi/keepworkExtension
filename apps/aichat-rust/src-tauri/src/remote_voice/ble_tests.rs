use super::*;

#[test]
fn bumi_rejects_another_connected_atvv_even_if_a_voice_device_was_explicitly_selected() {
    assert!(!same_voice_source_only(&"RC001-uuid", []));
    assert!(!same_voice_source_only(&"RC001-uuid", ["RC003-uuid"]));
    assert!(!same_voice_source_only(
        &"RC001-uuid",
        ["RC001-uuid", "RC003-uuid"]
    ));
    assert!(same_voice_source_only(
        &"RC003-uuid",
        ["RC003-uuid", "RC003-uuid"]
    ));
}

#[test]
fn bumi_press_never_focuses_an_editor_or_turns_partial_audio_into_a_command() {
    let delivered = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let received = delivered.clone();
    let target: super::super::BumiDelivery = std::sync::Arc::new(move |outcome| {
        if let Ok(text) = outcome {
            received.lock().unwrap().push(text.to_owned());
        }
        Ok(())
    });
    let (_cancel, receiver) = watch::channel(false);
    let service = RemoteVoice::new(std::path::Path::new("unused-recognition-test"));
    let job = Recognition::start(
        &service,
        &VoiceTarget::Bumi(target),
        None,
        || panic!("a Bumi recording must not prepare chat, pet, or system input"),
        receiver,
        std::sync::Arc::new(asr::SpeechConnection::default()),
    );
    let bound = job.bumi.as_ref().unwrap();
    for partial in ["跳舞", "走到讲台", "停止"] {
        let result = Err(RecognitionError::Partial(partial.into(), "断线".into()));
        assert_eq!(deliver_bumi_result(bound, result).0, "cloud-error");
    }
    assert_eq!(
        deliver_bumi_result(bound, Ok("跳舞".repeat(161))).0,
        "input-blocked"
    );
    assert_eq!(
        deliver_bumi_result(bound, Ok("跳舞\0停止".into())).0,
        "input-blocked"
    );
    assert_eq!(deliver_bumi_result(bound, Ok(" ".into())).0, "no-speech");
    assert_eq!(deliver_bumi_result(bound, Ok(" 跳舞。 ".into())).0, "ready");
    assert_eq!(deliver_bumi_result(bound, Ok("走到讲台".into())).0, "ready");
    assert_eq!(&delivered.lock().unwrap()[..], &["跳舞。", "走到讲台"]);
}
use std::sync::Arc;

#[tokio::test]
async fn mixed_press_selects_one_recipient_and_never_retargets_a_draft() {
    let service = RemoteVoice::new(std::path::Path::new("unused-mixed-voice-test"));
    let (cancel, receiver) = watch::channel(false);
    {
        let mut inner = service.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    let edits = Arc::new(std::sync::Mutex::new(Vec::new()));
    let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
    let notices = Arc::new(std::sync::Mutex::new(Vec::new()));
    let reported = notices.clone();
    service.set_bumi_step_error(move |reason| reported.lock().unwrap().push(reason.to_owned()));
    let capture = commands.clone();
    let target = VoiceTarget::ChatAndBumi(Some(Arc::new(move |result| {
        capture.lock().unwrap().push(result.unwrap().to_owned());
        Ok(())
    })));
    let deliveries = edits.clone();
    let focus_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let focus_calls = focus_count.clone();
    service.set_recording_focus(move || {
        focus_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let edits = deliveries.clone();
        let (send, ack) = tokio::sync::oneshot::channel();
        send.send(true).unwrap();
        let owner = RecordingFeedback {
            focus: Some(ack),
            window_revision: None,
            pet_delivery: Some(Box::new(move |action, text| {
                assert_eq!(action, "insert");
                edits.lock().unwrap().push(text.to_owned());
                let (send, ack) = tokio::sync::oneshot::channel();
                send.send(true).unwrap();
                Ok(ack)
            })),
            notify: Box::new(|_| {}),
        };
        Ok(Some(owner))
    });
    let press = |target: &VoiceTarget| {
        let mut ptt = Ptt::new(Caps { version: 0x100, frame_size: 120 });
        let mut gesture = RecordGesture::default();
        let mut job = None;
        let now = Instant::now();
        let before = focus_count.load(std::sync::atomic::Ordering::Relaxed);
        handle_record_control(&[8], now, &service.dialogue, target, &mut gesture, &mut ptt, &mut job, &mut None, || None).unwrap();
        let speech = Arc::new(asr::SpeechConnection::default());
        begin_confirmed_hold(now + Duration::from_millis(299), &service, target, 1,
            &mut ptt, &mut job, &receiver, &speech).unwrap();
        assert!(job.is_none());
        assert_eq!(focus_count.load(std::sync::atomic::Ordering::Relaxed), before);
        begin_confirmed_hold(now + Duration::from_millis(300), &service, target, 1,
            &mut ptt, &mut job, &receiver, &speech).unwrap();
        assert_eq!(focus_count.load(std::sync::atomic::Ordering::Relaxed), before + 1);
        job.unwrap()
    };
    let weather = Ok("今天深圳的天气多少度？".into());
    assert!(press(&target).finish_mixed(&service, 1, &weather).await);
    let step = Ok("小布米，向前走一步。".into());
    let mut moving = press(&target);
    assert!(!moving.finish_mixed(&service, 1, &step).await);
    assert_eq!(
        deliver_bumi_result(moving.bumi.as_ref().unwrap(), step).0,
        "ready"
    );
    let mut late = press(&target);
    service.sync_main_window_state(true, true);
    assert!(late.finish_mixed(&service, 1, &weather).await);
    service.sync_main_window_state(false, false);
    let blocked = VoiceTarget::ChatAndBumi(None);
    assert!(
        press(&blocked)
            .finish_mixed(&service, 1, &Ok("小布米向前走一步".into()))
            .await
    );
    assert!(
        press(&blocked)
            .finish_mixed(&service, 1, &Ok("普通听写".into()))
            .await
    );
    assert!(
        press(&target)
            .finish_mixed(
                &service,
                1,
                &Err(RecognitionError::Partial("小布米".into(), "断线".into()))
            )
            .await
    );
    assert_eq!(
        *edits.lock().unwrap(),
        ["今天深圳的天气多少度？", "普通听写"]
    );
    assert_eq!(*commands.lock().unwrap(), ["小布米，向前走一步。"]);
    assert_eq!(notices.lock().unwrap().len(), 1);
    assert!(notices.lock().unwrap()[0].contains("本次录音没有可用的 Bumi 遥控连接"));
}

#[tokio::test]
async fn addressed_step_feedback_preserves_dictation_and_only_reports_current_trusted_failures() {
    let service = Arc::new(RemoteVoice::new(std::path::Path::new(
        "unused-step-feedback-test",
    )));
    let (cancel, _receiver) = watch::channel(false);
    assert_eq!(service.active_generation(), None);
    {
        let mut inner = service.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel.clone());
        inner.snapshot.running = true;
    }
    let notices = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = notices.clone();
    let active = Arc::downgrade(&service);
    service.set_bumi_step_error(move |reason| {
        assert_eq!(active.upgrade().unwrap().active_generation(), Some(1));
        observed.lock().unwrap().push(reason.to_owned());
    });
    let edits = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = edits.clone();
    let owner = RecordingFeedback {
        focus: None,
        window_revision: Some(service.main_window_voice_state().revision),
        pet_delivery: Some(Box::new(move |action, text| {
            assert_eq!(action, "insert");
            recorded.lock().unwrap().push(text.to_owned());
            let (send, ack) = tokio::sync::oneshot::channel();
            send.send(true).unwrap();
            Ok(ack)
        })),
        notify: Box::new(|_| {}),
    };
    let phrase = "小布米，向前走一步。";
    let drafts = [
        "今天天气怎么样？",
        "向前走一步",
        "小布米，向前走一步吗？",
        phrase,
    ];
    for draft in drafts {
        service.deliver_desktop_speech(1, Some(&owner), draft).await;
    }
    assert_eq!(*edits.lock().unwrap(), drafts);
    assert_eq!(notices.lock().unwrap().len(), 1);
    assert!(notices.lock().unwrap()[0].contains("草稿"));

    let refuse: crate::remote_voice::BumiDelivery = Arc::new(|_| Err("private detail".into()));
    service.finish_bumi_speech(1, &refuse, true, Ok(phrase.into()));
    service.finish_bumi_speech(1, &refuse, false, Ok("挥手".into()));
    cancel.send(true).unwrap();
    assert_eq!(service.active_generation(), None);
    service.finish_bumi_speech(1, &refuse, true, Ok(phrase.into()));
    let notices = notices.lock().unwrap();
    assert_eq!(notices.len(), 2);
    assert!(notices
        .iter()
        .all(|detail| !detail.contains(phrase) && !detail.contains("private")));
}

#[tokio::test]
async fn mixed_press_inserts_literal_text_in_the_bound_main_composer() {
    use crate::remote_voice::ComposerDelivery;
    let service = RemoteVoice::new(std::path::Path::new("unused-mixed-composer-test"));
    let (cancel, receiver) = watch::channel(false);
    {
        let mut inner = service.inner.lock().unwrap();
        inner.generation = 1;
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
    }
    service.sync_main_window_state(true, true);
    let revision = service.main_window_voice_state().revision;
    let edits = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = edits.clone();
    service.set_composer_delivery(move |_, bound, text, auto_send| {
        assert_eq!(bound, Some(revision));
        recorded.lock().unwrap().push((text.to_owned(), auto_send));
        let (send, ack) = tokio::sync::oneshot::channel();
        send.send(Ok(ComposerDelivery::Inserted)).unwrap();
        Ok(Some(ack))
    });
    let target = VoiceTarget::ChatAndBumi(Some(Arc::new(|_| panic!("dictation reached robot"))));
    let question = "今天深圳的天气多少度？";
    for (auto_send, ready, text) in [
        (false, true, question),
        (true, true, question),
        (true, true, "清除提示词"),
        (true, true, "发送提示词"),
        (true, false, "输入框已切换"),
    ] {
        service.inner.lock().unwrap().snapshot.config.auto_send_after_hold = auto_send;
        let (send, ack) = tokio::sync::oneshot::channel();
        send.send(ready).unwrap();
        let owner = RecordingFeedback {
            focus: Some(ack),
            window_revision: Some(revision),
            pet_delivery: None,
            notify: Box::new(|_| {}),
        };
        let mut job = Recognition::start(
            &service,
            &target,
            Some(Ok(Some(owner))),
            || panic!("late binding"),
            receiver.clone(),
            Arc::new(asr::SpeechConnection::default()),
        );
        assert!(job.finish_mixed(&service, 1, &Ok(text.into())).await);
    }
    assert_eq!(
        *edits.lock().unwrap(),
        [
            (question.into(), false),
            (question.into(), true),
            ("清除提示词".into(), false),
            ("发送提示词".into(), false),
        ]
    );
}

#[tokio::test]
async fn a_bumi_press_keeps_its_owner_through_desktop_focus_changes() {
    let (sender, mut changes) = watch::channel(super::super::MainWindowVoiceState::default());
    let robot = VoiceTarget::Bumi(Arc::new(|_| Ok(())));
    let follows_desktop = AtomicBool::new(true);
    {
        // Windows can activate the chat window after key-down while GET_CAPS is pending.
        let changed =
            desktop_owner_changed(&mut changes, || follows_desktop.load(Ordering::Relaxed));
        tokio::pin!(changed);
        assert!(futures_util::poll!(&mut changed).is_pending());
        follows_desktop.store(follows_desktop_focus(&robot, None), Ordering::Relaxed);
        sender.send_modify(|state| state.foreground = true);
        assert!(futures_util::poll!(&mut changed).is_pending());
    }

    // A later physical press must not change which owner the active ASR job uses.
    let mut job = released_job(Ok(None), pending());
    job.bumi = robot.bumi_delivery();
    sender.send_modify(|state| state.foreground = false);
    {
        let changed = desktop_owner_changed(&mut changes, || {
            follows_desktop_focus(&VoiceTarget::Desktop, Some(&job))
        });
        tokio::pin!(changed);
        assert!(futures_util::poll!(&mut changed).is_pending());
    }
    job.bumi = None;
    sender.send_modify(|state| state.foreground = true);
    let changed = desktop_owner_changed(&mut changes, || follows_desktop_focus(&robot, Some(&job)));
    tokio::pin!(changed);
    assert!(matches!(
        futures_util::poll!(&mut changed),
        std::task::Poll::Ready(Ok(()))
    ));
    assert!(follows_desktop_focus(&VoiceTarget::Desktop, None));
    assert!(!follows_desktop_focus(&VoiceTarget::Blocked, None));
}

fn released_job(
    target: RecordingTarget,
    work: impl Future<Output = Result<String, String>> + Send + 'static,
) -> Recognition {
    let mut job = Recognition::with_transcriber(target, move |_, _| Box::pin(work));
    job.release();
    job
}

#[tokio::test]
async fn key_down_opens_one_stream_which_receives_all_pcm_and_finishes_only_on_release() {
    use std::sync::Mutex;
    let events = Arc::new(Mutex::new(Vec::new()));
    let ui = events.clone();
    let target = RecordingFeedback {
        pet_delivery: None,
        focus: None,
        window_revision: None,
        notify: Box::new(move |phase| {
            ui.lock().unwrap().push(match phase {
                RecordingPhase::Recording => "record".into(),
                RecordingPhase::AutoSendDraft => "final-draft".into(),
                RecordingPhase::NoAudio => "no-audio".into(),
                RecordingPhase::Preview(text) => text,
                RecordingPhase::Transcribing => "waiting".into(),
                RecordingPhase::End => "end".into(),
            });
        }),
    };
    let captured = Arc::new(Mutex::new(Vec::new()));
    let received = captured.clone();
    let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opened = connected.clone();
    let mut job = Recognition::with_transcriber(Ok(Some(target)), move |mut audio, mut preview| {
        Box::pin(async move {
            opened.store(true, std::sync::atomic::Ordering::Relaxed);
            let mut first = true;
            while let Some(chunk) = audio.recv().await {
                received.lock().unwrap().extend(chunk);
                if first {
                    preview("早期假设");
                    first = false;
                }
            }
            Ok("完整结果".into())
        })
    });
    assert!(futures_util::poll!(&mut job.work).is_pending());
    assert!(connected.load(std::sync::atomic::Ordering::Relaxed));
    job.stream_started = true;
    assert!(
        events.lock().unwrap().is_empty(),
        "a stream start alone contains no audio"
    );
    let mut ptt = Ptt::new(Caps {
        version: 0x100,
        frame_size: 1,
    });
    ptt.control(&[4, 0, 2, 1]).unwrap();
    for i in 0..800 {
        ptt.audio(&vec![if i == 0 { 0 } else { 0x77 }; CHUNK_SAMPLES / 2])
            .unwrap();
        job.enqueue(ptt.take_chunk().unwrap());
        assert!(futures_util::poll!(&mut job.work).is_pending());
        if i == 0 {
            assert_eq!(&*events.lock().unwrap(), &["record", "早期假设"]);
        }
    }
    ptt.audio(&[0x77; 2]).unwrap();
    let Action::Recognize { samples } = ptt.control(&[0]).unwrap().pop().unwrap() else {
        panic!("invalid release")
    };
    job.enqueue(samples);
    job.release();
    assert_eq!(job.work.as_mut().await.unwrap(), "完整结果");
    let pcm = captured.lock().unwrap();
    assert_eq!(pcm.len(), 800 * CHUNK_SAMPLES + 4);
    assert_eq!(&pcm[..CHUNK_SAMPLES], vec![0; CHUNK_SAMPLES]);
    assert_eq!(pcm.last(), Some(&i16::MAX));
    drop(job);
    assert_eq!(
        &*events.lock().unwrap(),
        &["record", "早期假设", "waiting", "end"]
    );
}

#[tokio::test]
async fn pending_capacity_closes_only_the_contiguous_prefix_for_literal_completion() {
    let mut job = Recognition::with_transcriber(Ok(None), |mut pcm, _| {
        Box::pin(async move {
            let mut count = 0;
            while pcm.recv().await.is_some() {
                count += 1;
            }
            assert_eq!(count, MAX_PENDING_CHUNKS);
            Ok("发送提示词".into())
        })
    });
    for _ in 0..MAX_PENDING_CHUNKS + 2 {
        job.enqueue(vec![100]);
    }
    job.release();
    job.result = Some(job.work.as_mut().await);
    assert!(matches!(job.finish(),Err(RecognitionError::Partial(text,_)) if text=="发送提示词"));
}

#[test]
fn unavailable_adapters_retry_across_sleep_but_confirmed_denial_stops() {
    assert!(bluetooth_error(btleplug::Error::NoAdapterAvailable).retry);
    assert!(bluetooth_error(btleplug::Error::TimedOut(Duration::from_secs(5))).retry);
    let localized_denial = btleplug::Error::Other("HRESULT(0x80070005): 拒绝访问".into());
    assert!(!bluetooth_error(localized_denial).retry);
    assert!(missing_atvv(false, false).retry);
    assert!(missing_atvv(true, true).retry);
    assert!(!missing_atvv(true, false).retry);
    for absent in [false, true] {
        assert!(radio_unavailable(absent, false).retry);
        assert!(!radio_unavailable(absent, true).retry);
    }
}

#[test]
fn gatt_access_denial_reopens_the_session_once() {
    let mut attempted = false;
    let mut unrelated = Failure::permanent("permission denied");
    assert!(!retry_after_gatt_denial(&mut unrelated, &mut attempted));
    assert!(!attempted);

    let denied = Failure {
        gatt_access_denied: true,
        ..Failure::permanent("GATT access denied")
    };
    let mut first = denied.clone();
    assert!(retry_after_gatt_denial(&mut first, &mut attempted));
    assert!(first.retry);
    let mut repeated = denied;
    assert!(!retry_after_gatt_denial(&mut repeated, &mut attempted));
    assert!(!repeated.retry);
    assert_eq!(repeated.message, "GATT access denied");
}

#[test]
fn incomplete_first_discovery_retries_once_and_pins_the_same_remote() {
    #[cfg(target_os = "macos")]
    let identity = "12345678-1234-5678-1234-567812345678";
    #[cfg(windows)]
    let identity = "E8:55:40:EE:4D:D9";
    let device = requested_id(identity).unwrap();
    let mut target = None;
    let mut uncertain = missing_atvv(false, false);
    recover_missing_atvv(&mut uncertain, device.clone(), &mut target);
    assert!(uncertain.retry);
    assert!(
        target.is_none(),
        "failed live discovery does not spend the confirmed retry"
    );
    let mut first = missing_atvv(true, false);
    recover_missing_atvv(&mut first, device.clone(), &mut target);
    assert!(first.retry);
    assert_eq!(target.as_ref(), Some(&device));
    let mut second = missing_atvv(true, false);
    recover_missing_atvv(&mut second, device.clone(), &mut target);
    assert!(!second.retry);
    assert!(second.message.contains("蓝牙服务诊断"));
    assert!(!second.message.contains("设备不提供"));
    // Permission/cancellation errors cannot be converted into connection retries.
    for mut error in [
        bluetooth_error(btleplug::Error::PermissionDenied),
        Failure::permanent("已停止。"),
    ] {
        let mut target = None;
        recover_missing_atvv(&mut error, device.clone(), &mut target);
        assert!(!error.retry);
        assert!(target.is_none());
    }
    for confirmed in [false, true] {
        let mut error = missing_atvv(confirmed, true);
        recover_missing_atvv(&mut error, device.clone(), &mut target);
        assert!(
            error.retry,
            "previously validated devices retain sleep recovery"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn saved_uuid_requires_exact_identity_and_remote_evidence_without_a_connection() {
    let requested = requested_id("12345678-1234-5678-1234-567812345678").unwrap();
    let other = requested_id("12345678-1234-5678-1234-567812345679").unwrap();
    assert!(saved_remote_matches(
        &requested,
        &requested,
        Some("小米蓝牙语音遥控器"),
        &[]
    ));
    assert!(saved_remote_matches(
        &requested,
        &requested,
        None,
        &[SERVICE]
    ));
    for name in [
        None,
        Some("Xiaomi"),
        Some("Bluetooth Remote"),
        Some("Xiaomi Keyboard"),
        Some("Xiaomi Headphones"),
    ] {
        assert!(!saved_remote_matches(&requested, &requested, name, &[]));
    }
    assert!(!saved_remote_matches(
        &requested,
        &other,
        Some("RC003"),
        &[SERVICE]
    ));
    assert!(requested_id("AA:BB:CC:DD:EE:FF").is_err());
}

#[test]
fn invalid_identifiers_and_permission_errors_are_bounded() {
    assert!(requested_id("invalid").is_err());
    assert!(!bluetooth_error(btleplug::Error::PermissionDenied).retry);
    assert!(bluetooth_error(btleplug::Error::NotConnected).retry);
    assert!(remote_name("Xiaomi Bluetooth Remote 2 Pro"));
    assert!(!remote_name("普通键盘"));
}

#[test]
fn reconnect_backoff_stays_short_and_scan_ends_soon_after_the_first_remote() {
    // A sleeping remote fails within seconds; waiting half a minute between
    // attempts was what made a key press take so long to reconnect.
    let mut delay = 2;
    let mut delays = Vec::new();
    for _ in 0..6 {
        delays.push(delay);
        delay = next_delay(delay);
    }
    assert_eq!(delays, [2, 4, 4, 4, 4, 4]);
    assert!(
        delays.iter().sum::<u64>() < 30,
        "five retries no longer exceed one old backoff slot"
    );

    let now = Instant::now();
    assert!(
        !scan_settled(None, now),
        "no advertisement keeps the full window"
    );
    assert!(!scan_settled(Some(now), now));
    assert!(!scan_settled(
        Some(now),
        now + SCAN_SETTLE - Duration::from_millis(1)
    ));
    assert!(
        scan_settled(Some(now), now + SCAN_SETTLE),
        "a second remote still gets the settle window"
    );
    assert!(scan_settled(Some(now - SCAN_LIMIT), now));
}

#[test]
fn stale_pairing_is_named_after_a_few_dead_links_and_removed_only_once() {
    for links in 0..STALE_PAIRING_HINT {
        assert_eq!(
            stale_pairing(links, false),
            StalePairing::No,
            "{links} short links are still a sleeping remote"
        );
    }
    assert_eq!(stale_pairing(STALE_PAIRING_HINT, false), StalePairing::Hint);
    assert_eq!(
        stale_pairing(STALE_PAIRING_REPAIR - 1, false),
        StalePairing::Hint
    );
    assert_eq!(
        stale_pairing(STALE_PAIRING_REPAIR, false),
        StalePairing::Repair,
        "a confirmed dead bond is removed for the user"
    );
    assert_eq!(
        stale_pairing(STALE_PAIRING_REPAIR + 5, false),
        StalePairing::Repair
    );
    assert_eq!(
        stale_pairing(STALE_PAIRING_REPAIR, true),
        StalePairing::Hint,
        "never thrash pair and unpair"
    );
    assert!(STALE_PAIRING_CLEARED.contains("主页 + 菜单") && STALE_PAIRING.contains("自动清除"));
    // The remote has no indicator light, so no pairing message may ask for one.
    assert!(!STALE_PAIRING_CLEARED.contains("指示灯") && !STALE_PAIRING.contains("指示灯"));
    assert!(STALE_PAIRING_CLEARED.contains("3～5 秒"));
}

#[test]
fn short_link_counter_ignores_connected_transient_errors_and_non_unreachable_failures() {
    let mut count = 0;
    for _ in 0..10 {
        // Still connected (e.g. SMP encryption / HOGP settle): never triggers unpair.
        count = next_short_links(count, Duration::from_millis(120), true, true);
    }
    assert_eq!(count, 0);

    // Non-unreachable error after disconnect does not count as a dead bond.
    count = next_short_links(count, Duration::from_millis(120), false, false);
    assert_eq!(count, 0);

    // Genuine rapid link drops do increment.
    for expected in 1..=STALE_PAIRING_REPAIR {
        count = next_short_links(count, Duration::from_millis(180), true, false);
        assert_eq!(count, expected);
    }
    assert_eq!(stale_pairing(count, false), StalePairing::Repair);

    // A link that survived >= 600ms resets the counter.
    assert_eq!(
        next_short_links(count, Duration::from_millis(600), true, false),
        0
    );
}

#[test]
fn discovered_devices_merge_paired_sleeping_and_scanned_remotes_without_duplicates() {
    let paired = vec![VoiceDevice {
        id: "E8:55:40:EE:4D:D9".into(),
        name: "MI RC".into(),
        connected: false,
        paired: Some(true),
    }];
    let scanned = vec![
        VoiceDevice {
            id: "e8:55:40:ee:4d:d9".into(),
            name: "小米遥控器".into(),
            connected: false,
            paired: None,
        },
        VoiceDevice {
            id: "AA:BB:CC:DD:EE:01".into(),
            name: "MI RC".into(),
            connected: false,
            paired: None,
        },
    ];
    let merged = merge_discovered_devices(paired, scanned);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].id, "E8:55:40:EE:4D:D9");
    assert_eq!(merged[0].name, "MI RC");
    assert_eq!(merged[0].paired, Some(true));
    assert_eq!(merged[1].id, "AA:BB:CC:DD:EE:01");
    assert_eq!(merged[1].paired, Some(false));
}

#[cfg(target_os = "windows")]
#[test]
fn windows_connected_only_inventory_stays_unpaired_after_a_duplicate_advertisement() {
    let connected = VoiceDevice {
        id: "AA:BB:CC:DD:EE:01".into(),
        name: "RC003".into(),
        paired: Some(false),
        connected: true,
    };
    let advertisement = VoiceDevice {
        id: connected.id.to_lowercase(),
        name: "小米遥控器".into(),
        paired: None,
        connected: false,
    };
    assert_eq!(
        merge_discovered_devices(vec![connected.clone()], vec![advertisement]),
        vec![connected]
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_fresh_scan_uses_advertisement_events_and_preserves_their_device_ids() {
    use btleplug::api::BDAddr;

    let target: PeripheralId = BDAddr::from([0xe8, 0x55, 0x40, 0xee, 0x4d, 0xd9]).into();
    let other: PeripheralId = BDAddr::from([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01]).into();
    let events = [
        CentralEvent::DeviceConnected(target.clone()),
        CentralEvent::DeviceDiscovered(other.clone()),
        CentralEvent::DeviceDisconnected(other.clone()),
        CentralEvent::DeviceUpdated(target.clone()),
    ];
    let advertised: Vec<_> = events
        .into_iter()
        .filter_map(discovery::advertised_device)
        .collect();
    assert_eq!(advertised, [other, target]);
}

#[test]
fn timing_line_reports_each_measured_phase_and_hides_unknown_ones() {
    let mut timings = ConnectTimings::default();
    assert_eq!(
        timings.line(),
        "连接耗时：查找 0 毫秒，蓝牙连接 0 毫秒，服务发现 0 毫秒，能力协商 0 毫秒"
    );
    timings.discover = Duration::from_millis(1200);
    timings.connect = Duration::from_millis(50);
    timings.services = Duration::from_millis(2_500);
    timings.refresh = Some(Duration::from_millis(900));
    timings.paired = Some(Duration::from_millis(60));
    timings.negotiate = Duration::from_millis(300);
    assert_eq!(
        timings.line(),
        "连接耗时：查找 1200 毫秒，蓝牙连接 50 毫秒，服务发现 2500 毫秒，刷新服务缓存 900 毫秒，配对检查 60 毫秒，能力协商 300 毫秒"
    );
}

#[tokio::test]
async fn early_recognition_failure_ends_pet_feedback_before_release() {
    for (focus_allowed, expected) in [(false, "input-blocked"), (true, "cloud-error")] {
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = events.clone();
        let (ack, focus) = tokio::sync::oneshot::channel();
        ack.send(focus_allowed).unwrap();
        let target = RecordingFeedback {
            pet_delivery: None,
            focus: Some(focus),
            window_revision: None,
            notify: Box::new(move |phase| observed.lock().unwrap().push(phase)),
        };
        let mut job = Recognition::with_transcriber(Ok(Some(target)), |_, _| {
            Box::pin(async { Err("ASR unavailable".into()) })
        });
        let result = job.work.as_mut().await;
        job.set_result(result);
        assert!(!job.released);
        for phase in ["preparing-microphone", "transcribing", "no-audio"] {
            let (state, reason) = job.live_status(phase);
            assert_eq!(state, expected);
            assert!(!reason.is_empty());
        }
        assert!(!job.enqueue(vec![0; CHUNK_SAMPLES]));
        job.release();
        assert!(matches!(
            &events.lock().unwrap()[..],
            [RecordingPhase::Preview(_), RecordingPhase::End]
        ));
    }
}

#[tokio::test]
async fn main_listening_follows_focused_audio_and_ends_on_window_change() {
    use crate::remote_voice::{MainWindowVoiceState, RecordingWindow};
    use tokio::sync::{mpsc, oneshot, watch};
    let state = MainWindowVoiceState { visible: true, foreground: true, revision: 2 };
    for accepted in [false, true] {
        let (window_tx, changes) = watch::channel(state);
        let mut window = RecordingWindow::from_receiver(changes);
        let (starts, mut started) = mpsc::unbounded_channel();
        window.on_audio = Some(Arc::new(move || {
            let (lease, done) = oneshot::channel();
            starts.send(done).unwrap();
            lease
        }));
        let (ready, focus) = oneshot::channel();
        let (tx, pcm) = mpsc::channel(2);
        let work = recognize_for_focus(Ok(Some(focus)), pcm, Some(window), |mut audio| {
            Box::pin(async move {
                while audio.recv().await.is_some() {}
                Ok(String::new())
            })
        });
        tokio::pin!(work);
        assert!(futures_util::poll!(&mut work).is_pending());
        ready.send(accepted).unwrap();
        if !accepted {
            assert!(work.await.is_err());
            assert!(started.try_recv().is_err());
            continue;
        }
        assert!(futures_util::poll!(&mut work).is_pending());
        assert!(started.try_recv().is_err());
        tx.send(vec![1]).await.unwrap();
        tx.send(vec![2]).await.unwrap();
        assert!(futures_util::poll!(&mut work).is_pending());
        let mut done = started.try_recv().expect("first PCM starts listening");
        assert!(started.try_recv().is_err());
        assert!(futures_util::poll!(&mut done).is_pending());
        window_tx.send_modify(|w| w.foreground = false);
        assert!(work.await.is_err());
        assert!(done.await.is_err());
    }
}

#[tokio::test]
async fn pet_handshake_is_immediate_but_pcm_waits_for_its_own_focus() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (send_focus, focus) = tokio::sync::oneshot::channel();
    let (send, pcm) = tokio::sync::mpsc::channel(2);
    send.send(vec![9]).await.unwrap();
    drop(send); // Even a fast release before focus returns can complete normally.
    let opened = Arc::new(AtomicBool::new(false));
    let observed = opened.clone();
    let work = recognize_for_focus(Ok(Some(focus)), pcm, None, move |mut gated| {
        Box::pin(async move {
            observed.store(true, Ordering::SeqCst);
            assert_eq!(gated.recv().await, Some(vec![9]));
            assert_eq!(gated.recv().await, None);
            Ok("发送提示词".into())
        })
    });
    tokio::pin!(work);
    assert!(futures_util::poll!(&mut work).is_pending());
    assert!(opened.load(Ordering::SeqCst));
    send_focus.send(true).unwrap();
    assert_eq!(work.await.unwrap(), "发送提示词");
}

#[tokio::test(start_paused = true)]
async fn delivery_requires_a_positive_foreground_composer_ack_but_external_paste_is_immediate() {
    use tokio::sync::oneshot;
    assert_eq!(confirm_composer(Ok(None), None).await, Ok(()));
    let (sender, receiver) = oneshot::channel();
    let checked = confirm_composer(Ok(Some(receiver)), None);
    tokio::pin!(checked);
    assert!(futures_util::poll!(&mut checked).is_pending());
    sender.send(true).unwrap();
    assert_eq!(checked.await, Ok(()));
    let (refused, receiver) = oneshot::channel();
    refused.send(false).unwrap();
    assert!(matches!(
        confirm_composer(Ok(Some(receiver)), None).await,
        Err(RecognitionError::Focus(_))
    ));
    let (_silent, receiver) = oneshot::channel();
    assert!(matches!(
        confirm_composer(Ok(Some(receiver)), None).await,
        Err(RecognitionError::Focus(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn unavailable_pet_focus_blocks_cloud_work_and_keeps_cloud_errors_distinct() {
    use tokio::sync::oneshot;
    let (refused, negative) = oneshot::channel();
    refused.send(false).unwrap();
    let (closed, unavailable) = oneshot::channel();
    drop(closed);
    let (silent, unanswered) = oneshot::channel();
    for focus in [
        Ok(Some(negative)),
        Ok(Some(unavailable)),
        Ok(Some(unanswered)),
        Err("桌宠未就绪".into()),
    ] {
        let (send, pcm) = tokio::sync::mpsc::channel(2);
        send.send(vec![3]).await.unwrap();
        drop(send);
        let result = recognize_for_focus(focus, pcm, None, |mut gated| Box::pin(async move {
            let received = gated.recv().await;
            panic!("focus refusal must drop the handshake before sending audio or EOF: {received:?}")
        })).await;
        assert!(matches!(result, Err(RecognitionError::Focus(_))));
    }
    assert!(
        silent.send(true).is_err(),
        "a timed-out acknowledgement cannot deliver"
    );
    let (_send, pcm) = tokio::sync::mpsc::channel(1);
    let result = recognize_for_focus(Ok(None), pcm, None, |_| {
        Box::pin(async { Err("network".into()) })
    })
    .await;
    assert_eq!(result, Err(RecognitionError::Cloud("network".into())));
}

#[tokio::test]
async fn presentation_switch_cancels_focus_and_final_composer_waits_in_both_directions() {
    let profile =
        std::env::temp_dir().join(format!("keepwork-voice-window-{}", uuid::Uuid::new_v4()));
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::oneshot;
    let voice = Arc::new(RemoteVoice::new(&profile));
    for visible in [true, false] {
        voice.sync_main_window_state(visible, visible);
        let (ready, focus) = oneshot::channel();
        let mut owner = RecordingFeedback {
            pet_delivery: (!visible).then(|| {
                Box::new(
                    |_: &str, _: &str| -> Result<tokio::sync::oneshot::Receiver<bool>, String> {
                        unreachable!()
                    },
                ) as Box<crate::remote_voice::PetDelivery>
            }),
            focus: Some(focus),
            window_revision: Some(voice.main_window_voice_state().revision),
            notify: Box::new(|_| {}),
        };
        let window = voice.recording_window(Some(&owner));
        let (send, pcm) = tokio::sync::mpsc::channel(2);
        send.send(vec![42]).await.unwrap();
        drop(send);
        let audio_forwarded = Arc::new(AtomicUsize::new(0));
        let forwarded = audio_forwarded.clone();
        let work = recognize_for_focus(Ok(owner.focus.take()), pcm, window, move |mut audio| {
            Box::pin(async move {
                // The connection may be prepared in parallel, but no PCM may
                // cross the focus gate after this window revision is revoked.
                while let Some(chunk) = audio.recv().await {
                    forwarded.fetch_add(chunk.len(), Ordering::SeqCst);
                }
                Ok("late transcript".into())
            })
        });
        tokio::pin!(work);
        assert!(futures_util::poll!(&mut work).is_pending());
        voice.sync_main_window_state(!visible, !visible);
        assert!(matches!(work.await, Err(RecognitionError::Focus(_))));
        assert_eq!(audio_forwarded.load(Ordering::SeqCst), 0);
        assert!(
            ready.send(true).is_err(),
            "late focus acknowledgement must lose its receiver"
        );

        voice.sync_main_window_state(visible, visible);
        owner.window_revision = Some(voice.main_window_voice_state().revision);
        let (accepted, ack) = oneshot::channel();
        let checked = confirm_composer(Ok(Some(ack)), voice.recording_window(Some(&owner)));
        tokio::pin!(checked);
        assert!(futures_util::poll!(&mut checked).is_pending());
        voice.sync_main_window_state(!visible, !visible);
        assert!(matches!(checked.await, Err(RecognitionError::Focus(_))));
        assert!(
            accepted.send(true).is_err(),
            "late edit acknowledgement must lose its receiver"
        );
    }
    drop(voice);
    // RemoteVoice reads its optional configuration without creating a profile.
    assert!(!profile.exists());
}

#[test]
fn clear_drops_a_pending_recognition_so_late_text_and_voice_send_cannot_complete() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    for text in ["late private transcript", "发送提示词。"] {
        let mut ptt = Ptt::new(Caps {
            version: 0x100,
            frame_size: 120,
        });
        ptt.busy = true;
        let completed = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&completed);
        let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
        let mut recognition = Some(released_job(Ok(None), async move {
            let result = receiver.await.map_err(|_| "cancelled".to_owned())?;
            count.fetch_add(1, Ordering::SeqCst);
            Ok(result)
        }));
        let mut context = Context::from_waker(futures_util::task::noop_waker_ref());
        assert!(matches!(
            recognition
                .as_mut()
                .unwrap()
                .work
                .as_mut()
                .poll(&mut context),
            Poll::Pending
        ));
        cancel_utterance(&mut ptt, &mut recognition);
        assert!(recognition.is_none());
        assert!(!ptt.busy);
        assert!(
            sender.send(text.to_string()).is_err(),
            "the revoked utterance must have no receiver"
        );
        assert_eq!(completed.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn clear_wins_over_an_already_ready_result_without_poisoning_the_next_utterance() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for text in ["already ready transcript", "发送提示词"] {
        let mut ptt = Ptt::new(Caps {
            version: 0x100,
            frame_size: 120,
        });
        ptt.busy = true;
        let completed = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&completed);
        let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
        let mut recognition = Some(released_job(Ok(None), async move {
            let result = receiver.await.map_err(|_| "cancelled".to_owned())?;
            count.fetch_add(1, Ordering::SeqCst);
            Ok(result)
        }));
        sender.send(text.to_string()).unwrap();
        cancel_utterance(&mut ptt, &mut recognition);
        assert!(recognition.is_none());
        assert_eq!(completed.load(Ordering::SeqCst), 0);
        let next = released_job(Ok(None), async { Ok("fresh next utterance".into()) });
        assert_eq!(next.work.await.unwrap(), "fresh next utterance");
    }
}

#[tokio::test]
async fn wake_restore_retries_transient_failures_while_connected_and_stops_on_link_loss() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (_tx, cancel) = watch::channel(false);
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts);
    let restored = retry_wake_restore(
        &cancel,
        3,
        Duration::from_millis(1),
        move || {
            let attempts = Arc::clone(&attempts_clone);
            async move { attempts.fetch_add(1, Ordering::SeqCst) >= 1 }
        },
        || async { true },
    )
    .await;
    assert!(restored);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);

    let disconnected_attempts = Arc::new(AtomicUsize::new(0));
    let disconnected_clone = Arc::clone(&disconnected_attempts);
    let aborted = retry_wake_restore(
        &cancel,
        3,
        Duration::from_millis(50),
        move || {
            let attempts = Arc::clone(&disconnected_clone);
            async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                false
            }
        },
        || async { false },
    )
    .await;
    assert!(!aborted);
    assert_eq!(disconnected_attempts.load(Ordering::SeqCst), 1);

    let (cancel_tx, cancelled_rx) = watch::channel(true);
    let cancelled_attempts = Arc::new(AtomicUsize::new(0));
    let cancelled_clone = Arc::clone(&cancelled_attempts);
    let cancelled_res = retry_wake_restore(
        &cancelled_rx,
        3,
        Duration::from_millis(50),
        move || {
            let attempts = Arc::clone(&cancelled_clone);
            async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                true
            }
        },
        || async { true },
    )
    .await;
    drop(cancel_tx);
    assert!(!cancelled_res);
    assert_eq!(cancelled_attempts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn box_capture_starts_once_on_down_and_only_a_hold_feeds_the_speech_stream() {
    use crate::remote_voice::box_mic::{BoxMicrophone, BoxPcm};
    use std::sync::{atomic::AtomicUsize, Mutex};
    let input = Arc::new(Mutex::new(BoxPcm::default()));
    let starts = AtomicUsize::new(0);
    let stops = Arc::new(AtomicUsize::new(0));
    let start = || {
        starts.fetch_add(1, Ordering::SeqCst);
        let stops = stops.clone();
        Some(BoxMicrophone::new(&input, move || {
            stops.fetch_add(1, Ordering::SeqCst);
        }))
    };
    let dialogue = Arc::new(super::super::dialogue::Dialogue::default());
    let mut ptt = Ptt::new(Caps {
        version: 0x100,
        frame_size: 120,
    });
    let mut gesture = RecordGesture::default();
    let now = Instant::now();
    let mut packet = |time, data: &[u8]| {
        handle_record_control(
            data,
            now + Duration::from_millis(time),
            &dialogue,
            &VoiceTarget::Desktop,
            &mut gesture,
            &mut ptt,
            &mut None,
            &mut None,
            start,
        )
        .unwrap();
    };
    packet(0, &[8]);
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    packet(10, &[4, 0, 2, 1]);
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    packet(299, &[0]);
    assert_eq!(stops.load(Ordering::SeqCst), 1);

    packet(900, &[8]);
    packet(915, &[4, 0, 2, 2]);
    assert_eq!(starts.load(Ordering::SeqCst), 2);
    input.lock().unwrap().push(&[3000, -3000].repeat(640));
    let (started, mic) = ptt
        .confirm_hold(now + Duration::from_millis(1200))
        .unwrap()
        .unwrap();
    assert!(started);
    let mut job = Recognition::with_transcriber(Ok(None), |mut pcm, _| {
        Box::pin(async move {
            let mixed = pcm.recv().await.unwrap();
            assert_eq!(mixed.len(), CHUNK_SAMPLES);
            assert!(mixed[500] > 900 && mixed[501] < -900);
            assert_eq!(pcm.recv().await.unwrap(), [111, 222, 333]);
            assert!(pcm.recv().await.is_none());
            Ok("完成".into())
        })
    });
    job.box_mic = mic;
    job.enqueue(vec![0; CHUNK_SAMPLES]);
    assert!(futures_util::poll!(&mut job.work).is_pending());
    job.enqueue(vec![111, 222, 333]);
    job.release();
    assert_eq!(stops.load(Ordering::SeqCst), 2);
    assert_eq!(job.work.as_mut().await.unwrap(), "完成");
}
