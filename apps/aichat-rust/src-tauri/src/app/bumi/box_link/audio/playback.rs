use super::super::pcm::{pack_frame, pcm_bytes};
use super::{
    operation_message, stop_after_error, Control, Phase, PlaybackCue, FRAME_DURATION,
    MAX_LIVE_FRAME, MIN_PCM_INTERVAL, PCM_FRAME, RESULT_TIMEOUT,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::{sleep_until, timeout, Instant},
};
use tokio_tungstenite::tungstenite::Message;

pub(super) const PLAYBACK_PREBUFFER_BYTES: usize = PCM_FRAME * 10;
const PLAYBACK_PREBUFFER_WAIT: Duration = Duration::from_millis(300);
const PLAYBACK_STREAM_IDLE: Duration = Duration::from_secs(30);
const PLAYBACK_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const FILE_PROGRESS_FRAMES: usize = 5;

// With the default Windows timer resolution a 20 ms Tokio sleep can take
// ~31 ms repeatedly. Keep the finer resolution for one playback task only,
// including both its enqueue timer and the WebSocket writer in this process.
#[cfg(windows)]
struct PlaybackTimer;

#[cfg(windows)]
impl PlaybackTimer {
    const PERIOD_MS: u32 = 1;

    fn request() -> Option<Self> {
        use windows_sys::Win32::Media::{timeBeginPeriod, TIMERR_NOERROR};
        // SAFETY: no pointers. Only a successful request needs a matching end.
        let status = unsafe { timeBeginPeriod(Self::PERIOD_MS) };
        (status == TIMERR_NOERROR).then(|| Self)
    }
}

#[cfg(windows)]
impl Drop for PlaybackTimer {
    fn drop(&mut self) {
        // SAFETY: balance this task's request even on cancellation or error.
        unsafe { windows_sys::Win32::Media::timeEndPeriod(Self::PERIOD_MS) };
    }
}

pub(super) async fn play_pcm_stream(
    control: &Arc<Control>,
    socket: &Option<mpsc::Sender<Message>>,
    chunks: &mut mpsc::Receiver<Vec<u8>>,
    cancelled: &mut watch::Receiver<()>,
    source: &str,
) -> Result<(), String> {
    let sender = socket.as_ref().ok_or("请先连接感知盒子。")?;
    #[cfg(windows)]
    let _timer = PlaybackTimer::request();
    let mut index = 0;
    let mut next_frame = Instant::now();
    let mut prebuffer = Vec::with_capacity(PLAYBACK_PREBUFFER_BYTES);
    let mut prebuffer_deadline = None;
    let mut input_closed = false;
    loop {
        let chunk = tokio::select! {
            biased;
            _ = cancelled.changed() => return Ok(()),
            chunk = timeout(
                prebuffer_deadline.map_or(PLAYBACK_STREAM_IDLE, |deadline: Instant| {
                    deadline.saturating_duration_since(Instant::now())
                }),
                chunks.recv(),
            ) => chunk,
        };
        let pcm = match chunk {
            Ok(Some(pcm)) => {
                if index != 0 {
                    pcm
                } else {
                    prebuffer.extend_from_slice(&pcm);
                    if prebuffer.len() < PLAYBACK_PREBUFFER_BYTES {
                        prebuffer_deadline
                            .get_or_insert_with(|| Instant::now() + PLAYBACK_PREBUFFER_WAIT);
                        continue;
                    }
                    std::mem::take(&mut prebuffer)
                }
            }
            Ok(None) => {
                input_closed = true;
                std::mem::take(&mut prebuffer)
            }
            Err(_) if prebuffer_deadline.is_some() => std::mem::take(&mut prebuffer),
            Err(_) => return Err(format!("等待{source}音频超时。")),
        };
        prebuffer_deadline = None;
        let sent = timeout(
            PLAYBACK_SEND_TIMEOUT,
            send_playback_frames(
                control,
                sender,
                &pcm,
                cancelled,
                &mut index,
                &mut next_frame,
                false,
            ),
        )
        .await
        .map_err(|_| format!("发送{source}音频超时。"))??;
        if !sent {
            return Ok(());
        }
        if input_closed {
            return complete_pcm_playback(control, socket, cancelled).await;
        }
    }
}

pub(super) fn start_playback(
    control: &Arc<Control>,
    live: bool,
    pcm: Vec<u8>,
    cue: Option<PlaybackCue>,
) -> Result<(), String> {
    let mut link = control.box_link.lock().unwrap();
    if let Some(cue) = &cue {
        let pending = link
            .audio
            .pending_cue
            .take_if(|pending| pending.id == cue.id())
            .ok_or("动作语音已取消。")?;
        if Instant::now() >= pending.deadline {
            return Err("动作语音已过期。".into());
        }
        #[cfg(any(target_os = "macos", windows))]
        if !pending.sound.current() {
            return Err("动作语音已取消。".into());
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    if let Some(PlaybackCue::Dance { sound, robot, .. }) = &cue {
        if !sound.current() || !robot.is_live() {
            return Err("跳舞配乐已取消。".into());
        }
    }
    if link.connected.is_none() || link.socket.is_none() {
        return Err("请先连接感知盒子。".into());
    }
    if link.audio.phase != Phase::Idle {
        return Err("请先结束当前盒子音频操作。".into());
    }
    link.audio
        .send(&link.socket, operation_message("pcm_play_start", json!({})))?;
    let (stop, mut cancelled) = watch::channel(());
    link.audio.operation = Some(stop);
    let message = match &cue {
        #[cfg(any(target_os = "macos", windows))]
        Some(PlaybackCue::Dance { .. }) => "盒子正在播放跳舞音频…",
        _ if live => "盒子正在播放电脑麦克风音频…",
        _ => "盒子正在播放…",
    };
    link.audio.playing_cue = cue;
    link.audio.live_frames = 0;
    let live_input = live.then(|| {
        let (input, receive) = mpsc::channel(4);
        link.audio.live_input = Some(input);
        receive
    });
    link.audio.state(
        if live { Phase::Live } else { Phase::Playing },
        Some(message.into()),
    );
    let socket = link.socket.clone();
    drop(link);
    let control = Arc::clone(control);
    tauri::async_runtime::spawn(async move {
        let outcome = match live_input {
            Some(receive) => play_live(&control, socket, receive, cancelled.clone()).await,
            None => {
                let outcome = play_file(&control, &socket, pcm, &mut cancelled, false).await;
                // Let a disconnected link's monitor finish before error cleanup.
                drop(socket);
                outcome
            }
        };
        if let Err(error) = outcome {
            stop_after_error(&control, Some(&cancelled), error);
        }
    });
    Ok(())
}

pub(super) async fn play_file(
    control: &Arc<Control>,
    socket: &Option<mpsc::Sender<Message>>,
    pcm: Vec<u8>,
    cancelled: &mut watch::Receiver<()>,
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(unused_variables))]
    speech_gesture: bool,
) -> Result<(), String> {
    let sender = socket.as_ref().ok_or("请先连接感知盒子。")?;
    #[cfg(windows)]
    let _timer = PlaybackTimer::request();
    if send_playback_frames(
        control,
        sender,
        &pcm,
        cancelled,
        &mut 0,
        &mut Instant::now(),
        speech_gesture,
    )
    .await?
    {
        complete_pcm_playback(control, socket, cancelled).await?;
    }
    Ok(())
}

pub(super) async fn send_playback_frames(
    control: &Arc<Control>,
    sender: &mpsc::Sender<Message>,
    pcm: &[u8],
    cancelled: &mut watch::Receiver<()>,
    index: &mut usize,
    next_frame: &mut Instant,
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(unused_variables))]
    speech_gesture: bool,
) -> Result<bool, String> {
    for frame in pcm.chunks(PCM_FRAME) {
        let timestamp = (*index as u32).wrapping_mul(FRAME_DURATION.as_millis() as u32);
        let message = Message::Binary(pack_frame(frame, *index as u16, timestamp, 0x06));
        let slot = tokio::select! {
            biased;
            _ = cancelled.changed() => return Ok(false),
            result = sender.reserve() =>
                result.map_err(|_| "播放失败，请重新连接盒子。".to_string())?,
        };
        let (sent_at, _phrase) = {
            let mut link = control.box_link.lock().unwrap();
            if !link.owns_audio(cancelled) {
                return Ok(false);
            }
            #[cfg(any(target_os = "macos", windows))]
            if let Some(PlaybackCue::Dance { sound, robot, .. }) = &link.audio.playing_cue {
                if !sound.current() || !robot.is_live() {
                    // End through the usual stop handshake before releasing the box.
                    break;
                }
            }
            // Order the last PCM packet and any control stop under the same lease lock.
            slot.send(message);
            let sent_at = Instant::now();
            let phrase = cfg!(any(target_os = "macos", windows))
                && link
                    .audio
                    .read_aloud
                    .as_mut()
                    .is_some_and(|playback| playback.pauses.resumed(frame) || *index == 0);
            (sent_at, phrase)
        };
        #[cfg(any(target_os = "macos", windows))]
        if _phrase {
            if *index == 0 {
                crate::app::bumi::conversation_motion::box_started(control, cancelled.clone());
            } else {
                crate::app::bumi::conversation_motion::box_phrase(control, cancelled);
            }
        }
        // Begin after PCM has entered the box playback queue. Short clips
        // leave little time for the readiness query and the one-shot gesture.
        #[cfg(any(target_os = "macos", windows))]
        if speech_gesture && *index == 0 && pcm.len() >= 2 * 16_000 * 2 {
            let control = Arc::clone(control);
            let audio = cancelled.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(mut bluetooth) = control.bluetooth.try_lock() {
                    bluetooth.speech_gesture(&control, &audio).await;
                }
            });
        }
        // Anchor on the first actual enqueue, including after prebuffering.
        // Keep the absolute clock through timer jitter, but never burst after
        // a missed frame or a blocked reserve, even in the middle of a chunk.
        if *index == 0 || sent_at.saturating_duration_since(*next_frame) >= FRAME_DURATION {
            *next_frame = sent_at;
        }
        *index += 1;
        *next_frame += FRAME_DURATION;
        let wake = (*next_frame).max(sent_at + MIN_PCM_INTERVAL);
        tokio::select! {
            biased;
            _ = cancelled.changed() => return Ok(false),
            _ = sleep_until(wake) => {}
        }
        let mut link = control.box_link.lock().unwrap();
        if !link.owns_audio(cancelled) {
            return Ok(false);
        }
        if let Some(playback) = link.audio.read_aloud.as_mut() {
            playback.played_samples += frame.len() / 2;
        }
        if let Some(file) = link.audio.file_playback.as_mut() {
            // Count a frame after its pacing interval. A frame interrupted by a
            // stop can be replayed on resume and is at most 20 ms long.
            file.played_samples += frame.len() / 2;
            if *index % FILE_PROGRESS_FRAMES == 0 {
                let event = file.progress();
                link.audio.emit(event);
            }
        }
    }
    Ok(true)
}

pub(super) async fn complete_pcm_playback(
    control: &Arc<Control>,
    socket: &Option<mpsc::Sender<Message>>,
    cancelled: &mut watch::Receiver<()>,
) -> Result<(), String> {
    let wait_for_receipt = {
        let mut link = control.box_link.lock().unwrap();
        if !link.owns_audio(cancelled) {
            return Ok(());
        }
        if let Some(playback) = link.audio.read_aloud.as_mut() {
            playback.input_sent = true;
        }
        link.audio
            .send(socket, operation_message("pcm_play_stop", json!({})))?;
        if let Some(file) = link.audio.file_playback.as_mut() {
            file.input_sent = true;
            let progress = file.progress();
            link.audio.deadline = Some(Instant::now() + RESULT_TIMEOUT);
            link.audio.emit(progress);
            link.audio
                .emit_state(Some("音频文件已发送，正在等待盒子确认…".into()));
            true
        } else if link.audio.read_aloud.is_some() || link.audio.playing_cue.is_some() {
            // Firmware stop receipts have no session ID. Keep the lease until
            // the cue's receipt so it cannot stop the next sentence or file.
            link.audio.deadline = Some(Instant::now() + RESULT_TIMEOUT);
            true
        } else {
            link.audio.cancel(Some("音频发送结束。".into()));
            false
        }
    };
    if wait_for_receipt {
        let mut interval = tokio::time::interval(Duration::from_millis(100));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            tokio::select! { _ = cancelled.changed() => break, _ = interval.tick() => {} }
            let mut link = control.box_link.lock().unwrap();
            if !link.owns_audio(cancelled) {
                break;
            }
            if link.audio.deadline.is_some_and(|at| at <= Instant::now()) {
                let message = if let Some(playback) = link.audio.read_aloud.as_mut() {
                    playback.failed = true;
                    "等待盒子朗读完成回执超时，请检查固件后重试。"
                } else if link.audio.playing_cue.is_some() {
                    "盒子未返回动作音频播放确认。"
                } else {
                    "音频文件已发送，盒子未返回播放确认。"
                };
                link.audio.cancel(Some(message.into()));
                break;
            }
        }
    }
    Ok(())
}

pub(super) async fn play_live(
    control: &Arc<Control>,
    socket: Option<mpsc::Sender<Message>>,
    mut input: mpsc::Receiver<Vec<i16>>,
    mut cancelled: watch::Receiver<()>,
) -> Result<(), String> {
    let sender = socket.as_ref().ok_or("请先连接感知盒子。")?;
    #[cfg(windows)]
    let _timer = PlaybackTimer::request();
    let mut index = 0;
    let mut next_frame = Instant::now();
    let mut pending = Vec::with_capacity(MAX_LIVE_FRAME * 2 + PCM_FRAME);
    loop {
        let samples = tokio::select! {
            biased;
            _ = cancelled.changed() => return Ok(()),
            samples = input.recv() => samples,
        };
        // Capture callbacks do not end on 20 ms boundaries. Carry the suffix
        // into the next callback, flushing it only on a clean end of input.
        let finished = samples.is_none();
        let ready = if let Some(samples) = samples {
            pending.extend(pcm_bytes(samples, MAX_LIVE_FRAME)?);
            let ready = pending.len() / PCM_FRAME * PCM_FRAME;
            if ready == 0 {
                continue;
            }
            ready
        } else if pending.is_empty() {
            return Ok(());
        } else {
            pending.len()
        };
        if index == 0 && !finished {
            // Allow one frame for the next callback to complete a partial frame.
            tokio::select! {
                _ = cancelled.changed() => return Ok(()),
                _ = tokio::time::sleep(FRAME_DURATION) => {}
            }
        }
        let sent = send_playback_frames(
            control,
            sender,
            &pending[..ready],
            &mut cancelled,
            &mut index,
            &mut next_frame,
            false,
        )
        .await?;
        if !sent || finished {
            return Ok(());
        }
        pending.drain(..ready);
    }
}
