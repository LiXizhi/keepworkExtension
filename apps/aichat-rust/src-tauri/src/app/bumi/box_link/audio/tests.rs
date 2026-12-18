use super::*;
use super::super::pcm::pack_frame;
use playback::{complete_pcm_playback, play_live, send_playback_frames, PLAYBACK_PREBUFFER_BYTES};
use tokio::time::timeout;

#[test]
fn read_aloud_detects_a_phrase_after_a_pause_without_counting_leading_silence_or_clicks() {
    let mut pauses = SpeechPauses::default();
    let quiet = [0; PCM_FRAME];
    let voiced = (-800_i16).to_le_bytes().repeat(PCM_FRAME / 2);
    let long_pause = |p: &mut SpeechPauses| {
        for _ in 0..14 {
            assert!(!p.resumed(&quiet));
        }
    };
    long_pause(&mut pauses);
    for _ in 0..8 { assert!(!pauses.resumed(&voiced)); }
    for _ in 0..13 { assert!(!pauses.resumed(&quiet)); }
    for _ in 0..3 { assert!(!pauses.resumed(&voiced)); }
    long_pause(&mut pauses);
    assert!(!pauses.resumed(&voiced));
    assert!(!pauses.resumed(&quiet));
    for _ in 0..2 { assert!(!pauses.resumed(&voiced)); }
    assert!(pauses.resumed(&voiced));
    for _ in 0..15 { assert!(!pauses.resumed(&voiced)); }
}

#[test]
fn audio_frames_match_the_gui_little_endian_header() {
    assert_eq!(
        pack_frame(&[1, 2], 0x1234, 40, 6),
        vec![1, 6, 0x34, 0x12, 40, 0, 0, 0, 1, 2]
    );
    assert_eq!(samples(&[0, 128, 255, 127]), vec![-32768, 32767]);
}

#[test]
fn file_and_live_audio_have_independent_size_limits() {
    assert_eq!(
        pcm_bytes(vec![0; 32_000], MAX_PLAYING / 2).unwrap().len(),
        64_000
    );
    assert!(pcm_bytes(vec![0; MAX_LIVE_FRAME + 1], MAX_LIVE_FRAME).is_err());
    assert!(pcm_bytes(Vec::new(), MAX_PLAYING / 2).is_err());
    assert!(pcm_bytes(vec![0; MAX_PLAYING / 2 + 1], MAX_PLAYING / 2).is_err());
}

#[test]
fn recorded_wav_is_mono_16_bit_and_16_khz() {
    let AudioEvent::Recording { wav, .. } = make_wav(vec![0; 640], 16_000) else {
        panic!()
    };
    let bytes = STANDARD.decode(wav).unwrap();
    assert_eq!(decode_wav(&STANDARD.encode(&bytes)).unwrap(), bytes);
    assert!(decode_wav(&STANDARD.encode(b"RIFFnot a wav")).is_err());
    assert_eq!(
        u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
        16_000
    );
    assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
    assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 16);
    let input = (0..800).flat_map(i16::to_le_bytes).collect::<Vec<_>>();
    assert_eq!(resample_to_16k(&input, 8_000).len(), 3200);

    for (offset, value) in [
        (4, 0_u32),
        (16, 0),
        (20, 0),
        (24, 8_000),
        (28, 16_000),
        (40, 0),
    ] {
        let mut invalid = bytes.clone();
        invalid[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(
            decode_wav(&STANDARD.encode(invalid)).is_err(),
            "WAV field at {offset}"
        );
    }
    for (offset, value) in [(22, 2_u16), (32, 4), (34, 8)] {
        let mut invalid = bytes.clone();
        invalid[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        assert!(
            decode_wav(&STANDARD.encode(invalid)).is_err(),
            "WAV field at {offset}"
        );
    }
}

#[test]
fn recording_keeps_pcm_buffered_during_the_stop_handshake() {
    let control = Arc::new(Control::default());
    control.box_link.lock().unwrap().audio.phase = Phase::Starting;
    received(&control, json!({"t":"audio","op":"pcm_ack","rate":16_000}));
    received_bytes(&control, &pack_frame(&[1, 2], 0, 0, 0x05));
    control.box_link.lock().unwrap().audio.phase = Phase::Stopping;
    received_bytes(&control, &pack_frame(&[3, 4], 1, 20, 0x05));
    assert_eq!(control.box_link.lock().unwrap().audio.pcm, vec![1, 2, 3, 4]);
    received(&control, json!({"t":"audio","op":"pcm_result"}));
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[test]
fn wav_writer_uses_a_complete_atomic_file() {
    let AudioEvent::Recording { wav, .. } = make_wav(vec![0; 640], 16_000) else {
        panic!()
    };
    let bytes = STANDARD.decode(wav).unwrap();
    let path = std::env::temp_dir().join(format!("keepwork-box-{}.wav", uuid::Uuid::new_v4()));
    write_audio_file(&path, &bytes).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_file(path).unwrap();
}

#[test]
fn recording_cleanup_matches_the_demo_for_short_and_regular_audio() {
    let raw = (0..32_000)
        .map(|index| ((index % 127) as i16 - 63) * 200)
        .flat_map(i16::to_le_bytes)
        .collect::<Vec<_>>();
    let enhanced = enhance(&raw);
    assert_eq!(enhanced.len(), raw.len() - 12_800);
    let peak = samples(&enhanced)
        .iter()
        .map(|sample| sample.abs())
        .max()
        .unwrap();
    assert!((22_000..=23_500).contains(&peak));
    assert_eq!(enhance(&vec![0; 640]).len(), 640);
}

fn playing_control() -> (Arc<Control>, watch::Receiver<()>) {
    let control = Arc::new(Control::default());
    let (stop, cancelled) = watch::channel(());
    let mut link = control.box_link.lock().unwrap();
    link.connected = Some(super::super::Device::default());
    link.audio.operation = Some(stop);
    link.audio.phase = Phase::Playing;
    drop(link);
    (control, cancelled)
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test]
async fn social_actions_play_only_the_current_synthesized_pcm_once_on_an_idle_box() {
    use crate::app::bumi::Command;

    let control = Arc::new(Control::default());
    let cheer = Command::Cheer.action_sound().unwrap();
    assert!(cheer.reserve(&control).is_none());
    let (socket, mut frames) = mpsc::channel(8);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(socket);
        link.audio.phase = Phase::Capturing;
    }
    assert!(cheer.reserve(&control).is_none());
    assert!(Command::STOP.action_sound().is_none());
    assert!(Command::Status.action_sound().is_none());
    control.box_link.lock().unwrap().audio.phase = Phase::Idle;

    let play = |id, pcm| start_playback(&control, false, pcm, Some(PlaybackCue::Voice(id)));
    let expired = cheer.reserve(&control).unwrap();
    control.box_link.lock().unwrap().audio.pending_cue.as_mut().unwrap().deadline = Instant::now();
    assert!(play(expired, vec![0; 640]).is_err());
    let cancelled = cheer.reserve(&control).unwrap();
    invalidate_main_audio(&control);
    assert!(play(cancelled, vec![0; 640]).is_err());
    let interrupted = cheer.reserve(&control).unwrap();
    {
        let mut link = control.box_link.lock().unwrap();
        link.audio.state(Phase::Capturing, None);
        link.audio.cancel(None);
    }
    assert!(play(interrupted, vec![0; 640]).is_err());

    for (index, action) in ["cheer", "wave", "handshake"].into_iter().enumerate() {
        let command: Command = serde_json::from_value(json!({ "action": action })).unwrap();
        let sound = command.action_sound().unwrap();
        assert_eq!(sound.action, action);
        let old = cheer.reserve(&control).unwrap();
        let id = sound.reserve(&control).unwrap();
        assert!(play(old, vec![0; 640]).is_err());
        assert!(frames.try_recv().is_err());
        let pcm = vec![index as u8 + 1; PCM_FRAME + 12];
        play(id, pcm.clone()).unwrap();
        assert!(matches!(frames.try_recv(), Ok(Message::Text(start)) if start.contains("pcm_play_start")));
        assert!(cheer.reserve(&control).is_none());
        for (sequence, data) in pcm.chunks(PCM_FRAME).enumerate() {
            let frame = timeout(Duration::from_secs(2), frames.recv()).await.unwrap().unwrap();
            assert_eq!(frame, Message::Binary(pack_frame(data, sequence as u16, sequence as u32 * 20, 6)));
        }
        let stop = timeout(Duration::from_secs(2), frames.recv()).await.unwrap();
        assert!(matches!(stop, Some(Message::Text(end)) if end.contains("pcm_play_stop")));
        assert!(start_file_playback(&control, uuid::Uuid::new_v4()).is_err());
        assert!(begin_read_aloud(&mut control.box_link.lock().unwrap(), uuid::Uuid::new_v4()).is_err());
        received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
        assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
        assert!(play(id, pcm).is_err());
        assert!(frames.try_recv().is_err());
    }
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test]
async fn dance_speaks_before_the_saved_music_and_drains_after_robot_disconnect() {
    use crate::app::bumi::Command;
    use std::sync::atomic::{AtomicBool, Ordering};

    let control = Arc::new(Control::default());
    let (_window, window) = watch::channel(());
    let (_disconnect, disconnected) = watch::channel(());
    let (_actions, teach_actions) = watch::channel(Arc::from([]));
    let lost = Arc::new(AtomicBool::new(false));
    let robot = BumiLink {
        id: "test-robot".into(),
        device_name: "Bumi".into(),
        window,
        disconnected,
        teach_actions,
        lost: Arc::clone(&lost),
    };
    let dance = Command::Dance.action_sound().unwrap();
    let speech = vec![23; PCM_FRAME];
    let song = vec![47; 12 * 32_000];
    let path = std::env::temp_dir().join(format!("bumi-dance-{}.json", uuid::Uuid::new_v4()));
    assert!(DanceMusic::load(&path).unwrap().is_none());
    DanceMusic { name: "POWER.mp3".into(), data: STANDARD.encode(&song) }.save(&path).unwrap();
    let loaded = DanceMusic::load(&path).unwrap().unwrap();
    assert_eq!(loaded, ("POWER.mp3".into(), song));
    fs::remove_file(&path).unwrap();

    let start = |id| start_action_cue(&control, id, speech.clone(), robot.clone(), || {
        Some(loaded.1.clone())
    });
    assert!(dance.reserve(&control).is_none());
    assert!(start(uuid::Uuid::new_v4()).is_err());

    let (socket, mut frames) = mpsc::channel(8);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(socket);
        link.audio.phase = Phase::Capturing;
    }
    assert!(dance.reserve(&control).is_none());
    assert!(frames.try_recv().is_err());
    control.box_link.lock().unwrap().audio.phase = Phase::Idle;

    let id = dance.reserve(&control).unwrap();
    start(id).unwrap();
    assert!(start(id).is_err());
    assert!(matches!(frames.try_recv(), Ok(Message::Text(start)) if start.contains("pcm_play_start")));
    let frames_in_order = [
        speech.as_slice(),
        &[0; PCM_FRAME], &[0; PCM_FRAME], &[0; PCM_FRAME],
        &[0; PCM_FRAME], &[0; PCM_FRAME], &[0; PCM_FRAME],
        &loaded.1[..PCM_FRAME],
    ];
    timeout(Duration::from_secs(2), async {
        for (index, audio) in frames_in_order.into_iter().enumerate() {
            assert_eq!(
                frames.recv().await,
                Some(Message::Binary(pack_frame(audio, index as u16, index as u32 * 20, 6)))
            );
        }
    }).await.unwrap();

    lost.store(true, Ordering::Release);
    // A frame already in the socket queue may precede the stop.
    timeout(Duration::from_secs(2), async {
        loop {
            match frames.recv().await {
                Some(Message::Binary(_)) => {}
                Some(Message::Text(stop)) if stop.contains("pcm_play_stop") => break,
                message => panic!("unexpected dance audio message: {message:?}"),
            }
        }
    })
    .await
    .expect("the robot disconnected before the dance clip ended");
    assert!(start_file_playback(&control, uuid::Uuid::new_v4()).is_err());
    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
    assert!(start(dance.reserve(&control).unwrap()).is_err());
    assert!(frames.try_recv().is_err());
}

#[tokio::test]
async fn file_playback_sends_framed_pcm_to_the_box() {
    let (sender, mut receive) = mpsc::channel(64);
    let (control, mut cancelled) = playing_control();
    let worker = Arc::clone(&control);
    let started = Instant::now();
    let pcm = (0..640)
        .map(|index| (index * 47) as i16)
        .flat_map(i16::to_le_bytes)
        .collect::<Vec<_>>();
    let playing =
        tokio::spawn(
            async move { play_file(&worker, &Some(sender), pcm, &mut cancelled, false).await },
        );
    for index in 0..2_u16 {
        let Some(Message::Binary(frame)) = receive.recv().await else {
            panic!("missing box frame")
        };
        assert_eq!(&frame[..4], &[1, 6, index as u8, 0]);
        assert_eq!(frame.len(), 648);
        assert_eq!(samples(&frame[8..]).len(), PCM_FRAME / 2);
    }
    assert!(
        matches!(receive.recv().await, Some(Message::Text(message)) if message.contains("pcm_play_stop"))
    );
    playing.await.unwrap().unwrap();
    assert!(started.elapsed() >= Duration::from_millis(35));
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[tokio::test]
async fn streamed_file_keeps_order_and_waits_for_the_box_receipt() {
    let control = Arc::new(Control::default());
    let (socket, mut frames) = mpsc::channel(8);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(socket);
    }
    let id = uuid::Uuid::new_v4();
    start_file_playback(&control, id).unwrap();
    assert!(
        matches!(frames.try_recv(), Ok(Message::Text(message)) if message.contains("pcm_play_start"))
    );
    assert!(finish_file_playback(&control, id).is_err());
    let other_id = uuid::Uuid::new_v4();
    assert_eq!(stop_file_playback(&control, other_id).await.unwrap(), 0);
    assert!(send_file_chunk(&control, other_id, vec![32]).await.is_err());

    // Simulate the first two minutes having streamed without delaying the test.
    control
        .box_link
        .lock()
        .unwrap()
        .audio
        .file_playback
        .as_mut()
        .unwrap()
        .samples = MAX_PLAYING / 2;
    send_file_chunk(&control, id, vec![1; PCM_FRAME / 2])
        .await
        .unwrap();
    send_file_chunk(&control, id, vec![-2; 2]).await.unwrap();
    assert!(send_file_chunk(&control, id, vec![3]).await.is_err());
    finish_file_playback(&control, id).unwrap();
    timeout(Duration::from_secs(1), async {
        let first = Message::Binary(pack_frame(&[1, 0].repeat(PCM_FRAME / 2), 0, 0, 0x06));
        let last = Message::Binary(pack_frame(&[254, 255, 254, 255], 1, 20, 0x06));
        assert_eq!(frames.recv().await, Some(first));
        assert_eq!(frames.recv().await, Some(last));
        assert!(
            matches!(frames.recv().await, Some(Message::Text(message)) if message.contains("pcm_play_stop"))
        );
    })
    .await
    .unwrap();
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Playing);
    received(&control, json!({ "t": "audio", "op": "pcm_play_stop", "samples": 322 }));
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[tokio::test]
async fn streamed_file_backpressures_and_cancels_only_its_owner() {
    let (control, _cancelled) = playing_control();
    let (socket, mut frames) = mpsc::channel(8);
    let (input, mut chunks) = mpsc::channel(PLAYBACK_QUEUE_CHUNKS);
    let id = uuid::Uuid::new_v4();
    {
        let mut link = control.box_link.lock().unwrap();
        link.socket = Some(socket);
        link.audio.file_playback = Some(FilePlayback {
            id,
            input: Some(input),
            samples: MAX_FILE_SAMPLES - (PLAYBACK_QUEUE_CHUNKS + 1) * PLAYBACK_CHUNK_SAMPLES,
            played_samples: 320,
            final_chunk_received: false,
            input_sent: false,
            stopping: None,
        });
    }
    for _ in 1..PLAYBACK_QUEUE_CHUNKS {
        send_file_chunk(&control, id, vec![0; PLAYBACK_CHUNK_SAMPLES])
            .await
            .unwrap();
    }
    let worker = Arc::clone(&control);
    let blocked = tokio::spawn(async move {
        send_file_chunk(&worker, id, vec![0; PLAYBACK_CHUNK_SAMPLES]).await
    });
    timeout(Duration::from_secs(1), async {
        while chunks.len() < PLAYBACK_QUEUE_CHUNKS {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!blocked.is_finished());
    chunks.recv().await.unwrap();
    timeout(Duration::from_secs(1), blocked).await.unwrap().unwrap().unwrap();
    assert_eq!(chunks.len(), PLAYBACK_QUEUE_CHUNKS - 1);
    let worker = Arc::clone(&control);
    let blocked = tokio::spawn(async move {
        send_file_chunk(&worker, id, vec![0; PLAYBACK_CHUNK_SAMPLES]).await
    });
    timeout(Duration::from_secs(1), async {
        while chunks.len() < PLAYBACK_QUEUE_CHUNKS {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    let error = send_file_chunk(&control, id, vec![0]).await.unwrap_err();
    assert!(error.contains("20 分钟"));
    assert_eq!(
        stop_file_playback(&control, uuid::Uuid::new_v4()).await.unwrap(),
        0
    );
    assert!(frames.try_recv().is_err());
    let worker = Arc::clone(&control);
    let stopping = tokio::spawn(async move { stop_file_playback(&worker, id).await });
    assert!(
        matches!(frames.recv().await, Some(Message::Text(message)) if message.contains("pcm_play_stop"))
    );
    assert!(!stopping.is_finished());
    let replacement = uuid::Uuid::new_v4();
    assert!(start_file_playback(&control, replacement).is_err());
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Playing);
    drop(chunks);
    assert!(blocked.await.unwrap().is_err());
    received(&control, json!({ "t": "audio", "op": "pcm_play_stop" }));
    assert_eq!(stopping.await.unwrap().unwrap(), 320);
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
    start_file_playback(&control, replacement).unwrap();
    assert_eq!(stop_file_playback(&control, id).await.unwrap(), 0);
    assert_eq!(
        control.box_link.lock().unwrap().audio.file_playback.as_ref().unwrap().id,
        replacement,
    );
    control.box_link.lock().unwrap().audio.cancel(None);
}

#[tokio::test(start_paused = true)]
async fn file_progress_counts_only_paced_samples_including_the_partial_tail() {
    let (control, mut cancelled) = playing_control();
    let (socket, mut frames) = mpsc::channel(8);
    let (send_events, mut events) = mpsc::unbounded_channel();
    let id = uuid::Uuid::new_v4();
    {
        let mut link = control.box_link.lock().unwrap();
        link.audio.events = Channel::new(move |body| {
            let tauri::ipc::InvokeResponseBody::Json(data) = body else {
                panic!("expected event JSON");
            };
            let _ = send_events.send(serde_json::from_str::<Value>(&data).unwrap());
            Ok(())
        });
        link.audio.file_playback = Some(FilePlayback {
            id,
            input: None,
            samples: PCM_FRAME / 2 * 5 + 2,
            played_samples: 0,
            final_chunk_received: true,
            input_sent: false,
            stopping: None,
        });
    }
    let worker = Arc::clone(&control);
    let sending = tokio::spawn(async move {
        let pcm = vec![0; PCM_FRAME * 5 + 4];
        if send_playback_frames(
            &worker,
            &socket,
            &pcm,
            &mut cancelled,
            &mut 0,
            &mut Instant::now(),
            false,
        )
        .await
        .unwrap()
        {
            complete_pcm_playback(&worker, &Some(socket), &mut cancelled).await.unwrap();
        }
    });
    for _ in 0..5 {
        assert!(matches!(frames.recv().await, Some(Message::Binary(_))));
        assert!(events.try_recv().is_err());
    }
    assert!(matches!(frames.recv().await, Some(Message::Binary(frame)) if frame.len() == 12));
    assert_eq!(
        events.recv().await.unwrap(),
        json!({ "type": "fileProgress", "streamId": id.to_string(), "samples": 1600 }),
    );
    assert!(
        matches!(frames.recv().await, Some(Message::Text(message)) if message.contains("pcm_play_stop"))
    );
    assert_eq!(
        events.recv().await.unwrap(),
        json!({ "type": "fileProgress", "streamId": id.to_string(), "samples": 1602 }),
    );
    let finishing = events.recv().await.unwrap();
    assert_eq!(finishing["phase"], "playing");
    assert_eq!(finishing["fileStreamId"], id.to_string());
    received(&control, json!({ "t": "audio", "op": "pcm_play_stop", "samples": 1602 }));
    let idle = events.recv().await.unwrap();
    assert_eq!(idle["phase"], "idle");
    assert_eq!(idle["fileStreamId"], id.to_string());
    assert_eq!(
        events.recv().await.unwrap(),
        json!({ "type": "fileEnded", "streamId": id.to_string(), "samples": 1602, "completed": true }),
    );
    sending.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn scoped_file_stop_has_a_bounded_wait_without_a_firmware_receipt() {
    let (control, _cancelled) = playing_control();
    let (socket, mut frames) = mpsc::channel(8);
    let id = uuid::Uuid::new_v4();
    {
        let mut link = control.box_link.lock().unwrap();
        link.socket = Some(socket);
        link.audio.file_playback = Some(FilePlayback {
            id,
            input: None,
            samples: 960,
            played_samples: 640,
            final_chunk_received: false,
            input_sent: false,
            stopping: None,
        });
    }
    let worker = Arc::clone(&control);
    let stopping = tokio::spawn(async move { stop_file_playback(&worker, id).await });
    assert!(
        matches!(frames.recv().await, Some(Message::Text(message)) if message.contains("pcm_play_stop"))
    );
    assert!(!stopping.is_finished());
    let started_waiting = Instant::now();
    assert_eq!(stopping.await.unwrap().unwrap(), 640);
    assert!(started_waiting.elapsed() >= RESULT_TIMEOUT);
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

fn reading_control() -> (
    Arc<Control>,
    watch::Receiver<()>,
    oneshot::Receiver<ReadAloudReply>,
    uuid::Uuid,
) {
    let (control, cancelled) = playing_control();
    let (completed, receipt) = oneshot::channel();
    let id = uuid::Uuid::new_v4();
    control.box_link.lock().unwrap().audio.read_aloud = Some(ReadAloudPlayback {
        id,
        completed,
        failed: false,
        input_sent: false,
        played_samples: 0,
        pauses: SpeechPauses::default(),
    });
    (control, cancelled, receipt, id)
}

#[tokio::test]
#[ignore = "requires a physical box and a 16 kHz mono s16le speech fixture"]
async fn physical_box_reads_without_opening_the_console() {
    let control = Arc::new(Control::default());
    let pcm = std::fs::read(std::env::var_os("KEEPWORK_BOX_TEST_PCM").unwrap()).unwrap();
    assert!(pcm.len() % 2 == 0);
    let samples = pcm
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    assert!(control.window.lock().unwrap().is_none());
    super::super::connect_for_read_aloud(&control).await.unwrap();
    let reply = play_read_aloud(&control, uuid::Uuid::new_v4(), samples, false).await.unwrap();
    control.box_link.lock().unwrap().disconnect();
    assert_eq!(reply.status, "completed", "{}", reply.message);
}

#[tokio::test]
async fn read_aloud_stream_sends_pcm_before_finish_and_waits_for_box_receipt() {
    let control = Arc::new(Control::default());
    let (socket, mut frames) = mpsc::channel(8);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(socket);
    }
    let id = uuid::Uuid::new_v4();
    assert_eq!(
        start_read_aloud_stream(&control, id, "owner".into())
            .unwrap()
            .status,
        "ready"
    );
    assert!(
        matches!(frames.try_recv(), Ok(Message::Text(message)) if message.contains("pcm_play_start"))
    );
    assert_eq!(
        send_read_aloud_chunk(&control, id, "other", vec![0; 320])
            .await
            .unwrap()
            .status,
        "stopped"
    );

    // A manual gesture cannot preempt narration, even before its first frame.
    #[cfg(any(target_os = "macos", windows))]
    assert!(crate::app::bumi::Command::Cheer.action_sound().unwrap().reserve(&control).is_none());
    assert!(frames.try_recv().is_err());
    let half = PLAYBACK_PREBUFFER_BYTES / 4;
    assert_eq!(
        send_read_aloud_chunk(&control, id, "owner", vec![-1; half])
            .await
            .unwrap()
            .status,
        "ready"
    );
    assert!(frames.try_recv().is_err());
    // The next input can arrive while the worker is still buffering.
    assert_eq!(
        send_read_aloud_chunk(&control, id, "owner", vec![-1; half])
            .await
            .unwrap()
            .status,
        "ready"
    );
    for sequence in 0_u16..10 {
        let Some(Message::Binary(frame)) = timeout(Duration::from_secs(1), frames.recv())
            .await
            .unwrap()
        else {
            panic!("missing buffered PCM before stream finish");
        };
        assert_eq!(
            frame,
            pack_frame(&[255; PCM_FRAME], sequence, u32::from(sequence) * 20, 0x06)
        );
    }
    assert_eq!(
        send_read_aloud_chunk(&control, id, "owner", vec![-1; 12])
            .await
            .unwrap()
            .status,
        "ready"
    );
    assert_eq!(
        timeout(Duration::from_secs(1), frames.recv())
            .await
            .unwrap(),
        Some(Message::Binary(pack_frame(&[255; 24], 10, 200, 0x06)))
    );
    assert!(send_read_aloud_chunk(&control, id, "owner", vec![0; 320])
        .await
        .is_err());
    assert!(frames.try_recv().is_err());

    let worker = Arc::clone(&control);
    let finished =
        tokio::spawn(async move { finish_read_aloud_stream(&worker, id, "owner").await });
    assert!(
        matches!(timeout(Duration::from_secs(1), frames.recv()).await.unwrap(), Some(Message::Text(message)) if message.contains("pcm_play_stop"))
    );
    assert!(!finished.is_finished());
    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    assert_eq!(
        timeout(Duration::from_secs(1), finished)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .status,
        "completed"
    );
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[tokio::test]
async fn read_aloud_stream_queues_ahead_and_backpressures_at_capacity() {
    let (control, _cancelled, receipt, id) = reading_control();
    let (input, mut chunks) = mpsc::channel(PLAYBACK_QUEUE_CHUNKS);
    control.box_link.lock().unwrap().audio.read_aloud_stream = Some(ReadAloudStream {
        document: "owner".into(),
        input,
        receipt,
        samples: 0,
        input_ended: false,
    });
    for _ in 1..PLAYBACK_QUEUE_CHUNKS {
        let reply = timeout(
            Duration::from_secs(1),
            send_read_aloud_chunk(&control, id, "owner", vec![0; PCM_FRAME / 2]),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(reply.status, "ready");
    }
    let worker = Arc::clone(&control);
    let blocked = tokio::spawn(async move {
        send_read_aloud_chunk(&worker, id, "owner", vec![0; PCM_FRAME / 2]).await
    });
    timeout(Duration::from_secs(1), async {
        while chunks.len() < PLAYBACK_QUEUE_CHUNKS {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!blocked.is_finished());
    chunks.recv().await.unwrap();
    let reply = timeout(Duration::from_secs(1), blocked).await.unwrap().unwrap().unwrap();
    assert_eq!(reply.status, "ready");
    assert_eq!(chunks.len(), PLAYBACK_QUEUE_CHUNKS - 1);
}

#[tokio::test]
async fn read_aloud_stream_flushes_a_short_clip_on_finish() {
    let control = Arc::new(Control::default());
    let (socket, mut frames) = mpsc::channel(8);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(socket);
    }
    let id = uuid::Uuid::new_v4();
    assert_eq!(
        start_read_aloud_stream(&control, id, "owner".into())
            .unwrap()
            .status,
        "ready"
    );
    assert!(
        matches!(frames.try_recv(), Ok(Message::Text(message)) if message.contains("pcm_play_start"))
    );
    assert_eq!(
        send_read_aloud_chunk(&control, id, "owner", vec![-1; 12])
            .await
            .unwrap()
            .status,
        "ready"
    );
    assert!(frames.try_recv().is_err());
    let worker = Arc::clone(&control);
    let finished =
        tokio::spawn(async move { finish_read_aloud_stream(&worker, id, "owner").await });
    assert_eq!(
        timeout(Duration::from_secs(1), frames.recv())
            .await
            .unwrap(),
        Some(Message::Binary(pack_frame(&[255; 24], 0, 0, 0x06)))
    );
    assert!(
        matches!(timeout(Duration::from_secs(1), frames.recv()).await.unwrap(),
        Some(Message::Text(message)) if message.contains("pcm_play_stop"))
    );
    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    assert_eq!(
        timeout(Duration::from_secs(1), finished)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .status,
        "completed"
    );
}

#[tokio::test]
async fn read_aloud_stream_stop_releases_the_lease_and_rejects_late_input() {
    let control = Arc::new(Control::default());
    let (socket, mut frames) = mpsc::channel(8);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(socket);
    }
    let id = uuid::Uuid::new_v4();
    assert_eq!(
        start_read_aloud_stream(&control, id, "owner".into())
            .unwrap()
            .status,
        "ready"
    );
    assert!(
        matches!(frames.try_recv(), Ok(Message::Text(message)) if message.contains("pcm_play_start"))
    );
    stop_read_aloud(&control, Some(id)).unwrap();
    assert!(
        matches!(frames.try_recv(), Ok(Message::Text(message)) if message.contains("pcm_play_stop"))
    );
    assert_eq!(
        send_read_aloud_chunk(&control, id, "owner", vec![0; 320])
            .await
            .unwrap()
            .status,
        "stopped"
    );
    assert_eq!(
        start_read_aloud_stream(&control, id, "owner".into())
            .unwrap()
            .status,
        "stopped"
    );
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
    assert!(frames.try_recv().is_err());
}

#[tokio::test]
async fn read_aloud_waits_for_the_final_box_receipt_before_completing() {
    let (sender, mut receive) = mpsc::channel(64);
    let (control, mut cancelled, receipt, _id) = reading_control();
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(sender.clone());
        link.detach_console();
        assert!(link.connected.is_some());
        assert!(link.socket.is_some());
        assert!(link.audio.read_aloud.is_some());
    }
    let worker = Arc::clone(&control);
    let playing = tokio::spawn(async move {
        play_file(&worker, &Some(sender), vec![0; 640], &mut cancelled, false).await
    });
    assert!(matches!(receive.recv().await, Some(Message::Binary(_))));
    assert!(matches!(receive.recv().await, Some(Message::Text(message)) if message.contains("pcm_play_stop")));
    timeout(Duration::from_secs(1), async {
        while !control
            .box_link
            .lock()
            .unwrap()
            .audio
            .read_aloud
            .as_ref()
            .is_some_and(|playback| playback.input_sent)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!playing.is_finished());
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Playing);

    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    timeout(Duration::from_secs(1), playing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(1), receipt)
            .await
            .unwrap()
            .unwrap(),
        read_aloud_reply("completed", "本句机器人朗读完成。")
    );
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);

    // A receipt from the old sentence must not cancel its replacement.
    let (_next_stop, mut next_cancelled) = watch::channel(());
    let (_next_completed, next_receipt) = oneshot::channel();
    let mut link = control.box_link.lock().unwrap();
    link.audio.operation = Some(_next_stop);
    link.audio.phase = Phase::Playing;
    link.audio.read_aloud = Some(ReadAloudPlayback {
        id: uuid::Uuid::new_v4(),
        completed: _next_completed,
        failed: false,
        input_sent: false,
        played_samples: 0,
        pauses: SpeechPauses::default(),
    });
    drop(link);
    // Firmware receipts have no session ID: an old receipt before the next
    // sentence's input is indistinguishable from an early stop and must fail it.
    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
    assert!(next_cancelled.changed().await.is_err());
    assert_eq!(next_receipt.await.unwrap().status, "failed");
}

#[tokio::test]
async fn read_aloud_stop_and_old_uuid_are_scoped_to_the_current_sentence() {
    let (sender, mut messages) = mpsc::channel(8);
    let (control, mut cancelled, receipt, id) = reading_control();
    control.box_link.lock().unwrap().socket = Some(sender);
    cancelled.mark_unchanged();

    assert!(stop_read_aloud(&control, Some(uuid::Uuid::new_v4())).unwrap().is_none());
    assert!(!cancelled.has_changed().unwrap_or(true));
    assert!(messages.try_recv().is_err());

    stop_read_aloud(&control, Some(id)).unwrap();
    assert!(cancelled.has_changed().unwrap_or(true));
    assert!(matches!(messages.try_recv(), Ok(Message::Text(message)) if message.contains("pcm_play_stop")));
    assert_eq!(receipt.await.unwrap(), read_aloud_reply("stopped", "朗读已停止。"));
    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[tokio::test]
async fn early_stop_failure_and_disconnect_settle_read_aloud_as_failures() {
    let (control, _cancelled, receipt, _id) = reading_control();
    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    assert_eq!(receipt.await.unwrap().status, "failed");

    let (control, _cancelled, receipt, _id) = reading_control();
    received(&control, json!({"t":"audio","op":"error","msg":"播放通道被占用"}));
    let reply = receipt.await.unwrap();
    assert_eq!(reply.status, "failed");
    assert!(reply.message.contains("播放通道被占用"));

    let (control, _cancelled, receipt, _id) = reading_control();
    control.box_link.lock().unwrap().disconnect();
    let reply = receipt.await.unwrap();
    assert_eq!(reply.status, "failed");
    assert!(reply.message.contains("断开"));
}

#[tokio::test(start_paused = true)]
async fn read_aloud_stop_waits_for_receipt_and_reports_only_paced_samples() {
    let (sender, mut frames) = mpsc::channel(8);
    let (control, mut cancelled, receipt, id) = reading_control();
    control.box_link.lock().unwrap().socket = Some(sender.clone());
    let worker = control.clone();
    let playing = tokio::spawn(async move {
        play_file(&worker, &Some(sender), vec![0; PCM_FRAME * 10], &mut cancelled, false).await
    });
    for _ in 0..2 {
        assert!(matches!(frames.recv().await, Some(Message::Binary(_))));
    }
    let worker = control.clone();
    let stopping = tokio::spawn(async move { stop_read_aloud_reply(&worker, id).await });
    assert!(matches!(frames.recv().await, Some(Message::Text(m)) if m.contains("pcm_play_stop")));
    assert_eq!(receipt.await.unwrap().status, "stopped");
    playing.await.unwrap().unwrap();
    assert!(!stopping.is_finished());
    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    let reply = stopping.await.unwrap().unwrap();
    assert_eq!(reply.status, "stopped");
    assert_eq!(json!(reply)["playedSamples"], PCM_FRAME / 2);
    assert!(frames.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn read_aloud_receipt_timeout_releases_the_audio_lease() {
    let (sender, mut receive) = mpsc::channel(64);
    let (control, mut cancelled, receipt, _id) = reading_control();
    let worker = Arc::clone(&control);
    let playing = tokio::spawn(async move {
        play_file(&worker, &Some(sender), vec![0; 640], &mut cancelled, false).await
    });
    assert!(matches!(receive.recv().await, Some(Message::Binary(_))));
    assert!(matches!(receive.recv().await, Some(Message::Text(_))));
    tokio::task::yield_now().await;
    tokio::time::advance(RESULT_TIMEOUT).await;
    timeout(Duration::from_secs(1), playing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply = receipt.await.unwrap();
    assert_eq!(reply.status, "failed");
    assert!(reply.message.contains("超时"));
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[tokio::test]
async fn file_playback_stops_sending_when_cancelled() {
    let (sender, mut receive) = mpsc::channel(64);
    let (control, mut cancelled) = playing_control();
    let worker = Arc::clone(&control);
    let playing = tokio::spawn(async move {
        play_file(&worker, &Some(sender), vec![0; 1280], &mut cancelled, false).await
    });
    assert!(matches!(receive.recv().await, Some(Message::Binary(frame)) if frame.len() == 648));
    control.box_link.lock().unwrap().audio.cancel(None);
    playing.await.unwrap().unwrap();
    assert!(receive.try_recv().is_err());
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

// A paused Tokio clock cannot reproduce Windows rounding 20 ms waits up to
// two timer ticks. Run in isolation so other playback tasks cannot mask it.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real-time Windows cadence check, run alone on an idle machine"]
async fn windows_pcm_websocket_keeps_real_time() {
    measure_windows_pcm(0).await;
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real-time Windows streaming cadence, run alone on an idle machine"]
async fn windows_pcm_streams_keep_real_time_under_ipc_jitter() {
    measure_windows_pcm(1).await;
    measure_windows_pcm(10).await;
}

#[cfg(windows)]
async fn measure_windows_pcm(frames_per_chunk: usize) {
    use tokio_tungstenite::tungstenite::protocol::Role;

    let (client, server) = tokio::io::duplex(4096);
    let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    let (stop, socket_cancelled) = watch::channel(());
    let (sender, receiver) = mpsc::channel(64);
    let control = Arc::new(Control::default());
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(sender.clone());
    }
    let monitor = tokio::spawn(super::super::monitor(
        control.clone(),
        client,
        receiver,
        socket_cancelled,
        sender.clone(),
    ));
    let pcm: Vec<_> = (0..201 * PCM_FRAME).map(|i| i as u8).collect();
    let input = pcm.clone();
    let worker = control.clone();
    let playing = tokio::spawn(async move {
        let control = worker;
        if frames_per_chunk == 0 {
            let cue = crate::app::bumi::Command::Wave.action_sound().unwrap();
            let ticket = cue.reserve(&control).unwrap();
            return start_playback(&control, false, input, Some(PlaybackCue::Voice(ticket)));
        }
        let id = uuid::Uuid::new_v4();
        let reading = frames_per_chunk == 1;
        if reading {
            assert_eq!(start_read_aloud_stream(&control, id, "owner".into())?.status, "ready");
        } else {
            start_file_playback(&control, id)?;
        }
        // Submit serially like the WebView, including occasional pauses longer
        // than one chunk. Exercise the actual IPC queue and backpressure.
        for (i, pcm) in input.chunks(frames_per_chunk * PCM_FRAME).enumerate() {
            if reading {
                assert_eq!(send_read_aloud_chunk(&control, id, "owner", samples(pcm)).await?.status, "ready");
            } else {
                send_file_chunk(&control, id, samples(pcm)).await?;
            }
            if i > 10 && i % 7 == 0 {
                tokio::time::sleep(Duration::from_millis(if reading { 45 } else { 250 })).await;
            }
        }
        if reading {
            assert_eq!(finish_read_aloud_stream(&control, id, "owner").await?.status, "completed");
        } else {
            finish_file_playback(&control, id)?;
        }
        Ok(())
    });
    assert!(matches!(timeout(Duration::from_secs(2), server.next()).await.unwrap(),
        Some(Ok(Message::Text(t))) if t.contains("pcm_play_start")));
    let mut arrivals = Vec::new();
    for (index, frame) in pcm.chunks_exact(PCM_FRAME).enumerate() {
        let message = timeout(Duration::from_secs(2), server.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        arrivals.push(Instant::now());
        assert_eq!(
            message,
            Message::Binary(pack_frame(frame, index as u16, index as u32 * 20, 6))
        );
    }
    assert!(matches!(timeout(Duration::from_secs(2), server.next()).await.unwrap(),
        Some(Ok(Message::Text(t))) if t.contains("pcm_play_stop")));
    received(&control, json!({"t":"audio","op":"pcm_play_stop"}));
    playing.await.unwrap().unwrap();
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
    drop(stop);
    monitor.await.unwrap();
    let elapsed = arrivals[200] - arrivals[0];
    let mut gaps: Vec<_> = arrivals.windows(2).map(|pair| pair[1] - pair[0]).collect();
    gaps.sort_unstable();
    eprintln!(
        "{frames_per_chunk} frames per chunk, 200 intervals: {elapsed:?}, p95 {:?}, over 25 ms: {}",
        gaps[189],
        gaps.iter()
            .filter(|&&gap| gap > Duration::from_millis(25))
            .count()
    );
    assert!((3800..=4200).contains(&elapsed.as_millis()), "{elapsed:?}");
    assert!(gaps[189] <= Duration::from_millis(25), "p95 {:?}", gaps[189]);
}

#[tokio::test(start_paused = true)]
async fn websocket_spaces_backlogged_pcm_and_keeps_control_order() {
    use tokio_tungstenite::tungstenite::protocol::Role;

    let (client, server) = tokio::io::duplex(4096);
    let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    let (stop, cancelled) = watch::channel(());
    let (sender, receiver) = mpsc::channel(64);
    let control = Arc::new(Control::default());
    // Model a writer resuming with three frames already queued.
    let frames: Vec<_> = (0..3)
        .map(|i| Message::Binary(pack_frame(&[0; PCM_FRAME], i, u32::from(i) * 20, 6)))
        .collect();
    for frame in &frames {
        sender.try_send(frame.clone()).unwrap();
    }
    let end = Message::Text(operation_message("pcm_play_stop", json!({})).to_string());
    sender.try_send(end.clone()).unwrap();
    let monitor = tokio::spawn(super::super::monitor(
        control, client, receiver, cancelled, sender,
    ));
    let mut previous = None;
    for frame in frames {
        assert_eq!(server.next().await.unwrap().unwrap(), frame);
        let now = Instant::now();
        if let Some(last) = previous {
            assert!(now.duration_since(last) >= Duration::from_millis(15));
        }
        previous = Some(now);
    }
    assert_eq!(server.next().await.unwrap().unwrap(), end);
    drop(stop);
    monitor.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn playback_does_not_burst_after_waiting_for_a_socket_slot() {
    let (control, mut cancelled) = playing_control();
    let (sender, mut frames) = mpsc::channel(1);
    let playing = tokio::spawn(async move {
        play_file(&control, &Some(sender), vec![0; PCM_FRAME * 4], &mut cancelled, false).await
    });
    while frames.is_empty() {
        tokio::task::yield_now().await;
    }
    // Frame 0 occupies the only slot while frame 1 misses several deadlines.
    tokio::time::advance(Duration::from_millis(20)).await;
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_millis(70)).await;
    assert!(matches!(frames.try_recv(), Ok(Message::Binary(_))));
    for index in 1..4 {
        let Some(Message::Binary(frame)) = frames.recv().await else {
            panic!("missing PCM")
        };
        assert_eq!(frame, pack_frame(&[0; PCM_FRAME], index, u32::from(index) * 20, 6));
        assert!(timeout(Duration::from_millis(15), frames.recv()).await.is_err());
    }
    assert!(matches!(frames.recv().await, Some(Message::Text(_))));
    playing.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn live_playback_preserves_pcm_and_cadence_across_capture_callbacks() {
    // At 48 kHz the 15 callbacks end on frame 64. At 44.1 kHz a short tail remains.
    verify_live_callbacks(48_000).await;
    verify_live_callbacks(44_100).await;
}

async fn verify_live_callbacks(rate: usize) {
    let (control, cancelled) = playing_control();
    control.box_link.lock().unwrap().audio.phase = Phase::Live;
    let (sender, mut frames) = mpsc::channel(8);
    let (input, receive_input) = mpsc::channel(4);
    let count = move |i: usize| i * 4096 * 16_000 / rate;
    let capture = tokio::spawn(async move {
        let start = Instant::now();
        for i in 0..15 {
            sleep_until(start + Duration::from_secs_f64(i as f64 * 4096.0 / rate as f64)).await;
            let range = count(i)..count(i + 1);
            input.try_send(range.map(|n| n as i16).collect()).unwrap();
        }
    });
    let playing = tokio::spawn(async move {
        play_live(&control, Some(sender), receive_input, cancelled).await
    });
    let mut previous = None;
    let expected: Vec<_> = (0..count(15) as u16).flat_map(u16::to_le_bytes).collect();
    for (index, pcm) in expected.chunks(PCM_FRAME).enumerate() {
        let Some(Message::Binary(frame)) = frames.recv().await else {
            panic!("missing PCM")
        };
        assert_eq!(frame.len(), pcm.len() + 8, "frame {index}");
        assert_eq!(frame, pack_frame(pcm, index as u16, index as u32 * 20, 6));
        let now = Instant::now();
        if let Some(last) = previous {
            let gap = now.duration_since(last).as_millis();
            assert!((19..=21).contains(&gap), "frame {index} gap {gap} ms");
        }
        previous = Some(now);
    }
    capture.await.unwrap();
    playing.await.unwrap().unwrap();
    assert!(frames.recv().await.is_none());
}

#[tokio::test]
async fn live_playback_sends_the_same_bounded_pcm_frames() {
    let (sender, mut receive) = mpsc::channel(64);
    let (input, receive_input) = mpsc::channel(4);
    let (control, cancelled) = playing_control();
    input.send((0..320).collect()).await.unwrap();
    drop(input);
    play_live(&control, Some(sender), receive_input, cancelled)
        .await
        .unwrap();
    let Some(Message::Binary(frame)) = receive.recv().await else {
        panic!("missing live box frame")
    };
    assert_eq!(&frame[..8], &[1, 6, 0, 0, 0, 0, 0, 0]);
    assert_eq!(samples(&frame[8..]), (0..320).collect::<Vec<_>>());
    assert!(receive.try_recv().is_err());
}

#[tokio::test]
async fn live_playback_stops_waiting_for_input_when_cancelled() {
    let (sender, _receive) = mpsc::channel(64);
    let (input, receive_input) = mpsc::channel(4);
    let (control, cancelled) = playing_control();
    control.box_link.lock().unwrap().audio.phase = Phase::Live;
    let worker = Arc::clone(&control);
    let playing = tokio::spawn(async move {
        play_live(&worker, Some(sender), receive_input, cancelled).await
    });
    control.box_link.lock().unwrap().audio.cancel(None);
    timeout(Duration::from_secs(1), playing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(input);
}

#[tokio::test]
async fn volume_requires_the_requested_device_readback() {
    let control = Arc::new(Control::default());
    let (sender, mut messages) = mpsc::channel(4);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(sender);
    }
    let setting = tokio::spawn({
        let control = Arc::clone(&control);
        async move { set_volume(&control, 42).await }
    });
    assert_eq!(
        serde_json::from_str::<Value>(&messages.recv().await.unwrap().into_text().unwrap())
            .unwrap(),
        json!({"t":"audio","op":"set_volume","volume":42})
    );
    received(&control, json!({"t":"audio","op":"volume","volume":40}));
    assert!(control
        .box_link
        .lock()
        .unwrap()
        .audio
        .volume_request
        .is_some());
    received(&control, json!({"t":"audio","op":"volume","volume":42}));
    setting.await.unwrap().unwrap();
    assert_eq!(
        control
            .box_link
            .lock()
            .unwrap()
            .connected
            .as_ref()
            .unwrap()
            .volume,
        Some(42)
    );
}

#[tokio::test(start_paused = true)]
async fn volume_rejection_timeout_and_cancellation_do_not_report_success() {
    let control = Arc::new(Control::default());
    let (sender, mut messages) = mpsc::channel(4);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(sender);
    }
    let setting = tokio::spawn({
        let control = Arc::clone(&control);
        async move { set_volume(&control, 30).await }
    });
    messages.recv().await.unwrap();
    received(
        &control,
        json!({"t":"audio","op":"error","msg":"音量不可用"}),
    );
    assert!(setting.await.unwrap().unwrap_err().contains("音量不可用"));

    let setting = tokio::spawn({
        let control = Arc::clone(&control);
        async move { set_volume(&control, 40).await }
    });
    messages.recv().await.unwrap();
    tokio::task::yield_now().await;
    assert!(control
        .box_link
        .lock()
        .unwrap()
        .audio
        .volume_request
        .is_some());
    tokio::time::advance(RESULT_TIMEOUT).await;
    assert!(setting.await.unwrap().unwrap_err().contains("超时"));
    assert!(control
        .box_link
        .lock()
        .unwrap()
        .audio
        .volume_request
        .is_none());

    let setting = tokio::spawn({
        let control = Arc::clone(&control);
        async move { set_volume(&control, 50).await }
    });
    messages.recv().await.unwrap();
    control.box_link.lock().unwrap().reset();
    assert!(setting.await.unwrap().unwrap_err().contains("断开"));
}

#[tokio::test]
async fn stop_frames_bypass_the_closed_outgoing_channel() {
    let (client, server) = tokio::io::duplex(2048);
    let mut client = WebSocketStream::from_raw_socket(
        client,
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    let mut server = WebSocketStream::from_raw_socket(
        server,
        tokio_tungstenite::tungstenite::protocol::Role::Server,
        None,
    )
    .await;
    let control = Arc::new(Control::default());
    control.box_link.lock().unwrap().audio.phase = Phase::Capturing;
    let stopping = Arc::clone(&control);
    let sending = tokio::spawn(async move {
        send_stopped(&stopping, &mut client).await;
    });
    let message = server.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&message.into_text().unwrap()).unwrap(),
        json!({"t":"audio","op":"pcm_stop"})
    );
    sending.await.unwrap();
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[test]
fn classroom_microphone_streams_resampled_pcm_and_revokes_only_the_owner() {
    let control = Arc::new(Control::default());
    let emitted = Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = Arc::clone(&emitted);
    let (ready, mut started) = oneshot::channel();
    let id = uuid::Uuid::new_v4();
    let (socket, mut outgoing) = mpsc::channel(8);
    {
        let mut link = control.box_link.lock().unwrap();
        link.socket = Some(socket);
        let mic = Microphone::Classroom {
            id,
            events: Channel::new(move |body| {
                let tauri::ipc::InvokeResponseBody::Json(json) = body else {
                    panic!("expected a JSON microphone event");
                };
                captured.lock().unwrap().push(serde_json::from_str::<Value>(&json).unwrap());
                Ok(())
            }),
            ready: Some(ready),
        };
        let _operation = begin_recording(&mut link, Some(mic)).unwrap();
    }
    assert!(outgoing.try_recv().unwrap().into_text().unwrap().contains("pcm_start"));
    received(&control, json!({"t":"audio","op":"pcm_ack","rate":48_000}));
    assert_eq!(started.try_recv().unwrap(), Ok(()));
    let frame = |sample: i16| pack_frame(&sample.to_le_bytes(), 0, 0, 0x05);
    for sample in [300, 600, 900] {
        received_bytes(&control, &frame(sample));
    }
    assert_eq!(*emitted.lock().unwrap(), vec![json!({"samples": [600]})]);
    assert!(control.box_link.lock().unwrap().audio.pcm.is_empty());
    stop_classroom_microphone(&control, Some(uuid::Uuid::new_v4())).unwrap();
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Capturing);
    stop_classroom_microphone(&control, Some(id)).unwrap();
    assert!(outgoing.try_recv().unwrap().into_text().unwrap().contains("pcm_stop"));
    received_bytes(&control, &frame(100));
    assert_eq!(emitted.lock().unwrap().len(), 1);
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[tokio::test(start_paused = true)]
async fn remote_press_uses_the_box_stream_without_a_console_recording() {
    let control = Arc::new(Control::default());
    assert!(remote_microphone(&control).is_none());
    let (socket, mut outgoing) = mpsc::channel(8);
    {
        let mut link = control.box_link.lock().unwrap();
        link.connected = Some(super::super::Device::default());
        link.socket = Some(socket);
        link.audio.events = Channel::new(|body| {
            let tauri::ipc::InvokeResponseBody::Json(data) = body else {
                panic!()
            };
            let event: Value = serde_json::from_str(&data).unwrap();
            assert_eq!(event["type"], "state");
            assert_eq!(event["remote"], event["phase"] != "idle");
            Ok(())
        });
    }
    let mut mic = remote_microphone(&control).unwrap();
    assert!(remote_microphone(&control).is_none());
    assert!(outgoing
        .try_recv()
        .unwrap()
        .into_text()
        .unwrap()
        .contains("pcm_start"));
    received(&control, json!({"t":"audio","op":"pcm_ack","rate":48_000}));
    assert!(outgoing
        .recv()
        .await
        .unwrap()
        .into_text()
        .unwrap()
        .contains("pcm_pull"));
    stop_classroom_microphone(&control, None).unwrap();
    for (index, value) in [6000_i16, 9000, 12000].into_iter().enumerate() {
        received_bytes(
            &control,
            &pack_frame(&value.to_le_bytes(), index as u16, 0, 5),
        );
    }
    // Downsample to 9000, mix with -4500. Both channels cancel before filtering.
    assert_eq!(mic.push(vec![-4500]).unwrap(), [0]);
    drop(mic);
    assert!(outgoing
        .try_recv()
        .unwrap()
        .into_text()
        .unwrap()
        .contains("pcm_stop"));
    assert!(remote_microphone(&control).is_none());
    received_bytes(&control, &pack_frame(&[1, 2], 3, 20, 5));
    assert!(control.box_link.lock().unwrap().audio.pcm.is_empty());
    received(&control, json!({"t":"audio","op":"pcm_result"}));
    assert_eq!(control.box_link.lock().unwrap().audio.phase, Phase::Idle);
}

#[tokio::test]
async fn cancelled_box_press_cannot_stop_a_replacement_operation() {
    let (control, _) = playing_control();
    let (socket, mut outgoing) = mpsc::channel(8);
    control.box_link.lock().unwrap().socket = Some(socket);
    assert!(remote_microphone(&control).is_none());
    control.box_link.lock().unwrap().audio.cancel(None);
    let mut old = remote_microphone(&control).unwrap();
    assert!(outgoing.try_recv().is_ok());
    control.box_link.lock().unwrap().audio.cancel(None);
    let current = remote_microphone(&control).unwrap();
    assert!(outgoing.try_recv().is_ok());
    assert_eq!(old.push(vec![5, 6]).unwrap(), [5, 6]);
    drop(old);
    assert!(outgoing.try_recv().is_err());
    drop(current);
    assert!(outgoing
        .try_recv()
        .unwrap()
        .into_text()
        .unwrap()
        .contains("pcm_stop"));
    received(&control, json!({"t":"audio","op":"pcm_ack"}));
    assert_eq!(
        control.box_link.lock().unwrap().audio.phase,
        Phase::Stopping
    );
}
