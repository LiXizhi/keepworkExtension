use super::*;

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
    write_wav(&path, &bytes).unwrap();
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

    let half = READ_ALOUD_PREBUFFER_BYTES / 4;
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
    let (input, mut chunks) = mpsc::channel(READ_ALOUD_QUEUE_CHUNKS);
    control.box_link.lock().unwrap().audio.read_aloud_stream = Some(ReadAloudStream {
        document: "owner".into(),
        input,
        receipt,
        samples: 0,
        input_ended: false,
    });
    for _ in 1..READ_ALOUD_QUEUE_CHUNKS {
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
        while chunks.len() < READ_ALOUD_QUEUE_CHUNKS {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!blocked.is_finished());
    for _ in 0..READ_ALOUD_QUEUE_CHUNKS {
        let _ = chunks.recv().await.unwrap().accepted.send(());
    }
    assert_eq!(blocked.await.unwrap().unwrap().status, "ready");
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
    stop_read_aloud(&control, Some(id));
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

    stop_read_aloud(&control, Some(uuid::Uuid::new_v4()));
    assert!(!cancelled.has_changed().unwrap_or(true));
    assert!(messages.try_recv().is_err());

    stop_read_aloud(&control, Some(id));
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
        let _operation = begin_recording(&mut link).unwrap();
        link.audio.microphone = Some(ClassroomMicrophone {
            id,
            events: Channel::new(move |body| {
                let tauri::ipc::InvokeResponseBody::Json(json) = body else {
                    panic!("expected a JSON microphone event");
                };
                captured.lock().unwrap().push(serde_json::from_str::<Value>(&json).unwrap());
                Ok(())
            }),
            ready: Some(ready),
            weight: 0,
            sum: 0,
        });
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
