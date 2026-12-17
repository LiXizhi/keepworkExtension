use crate::remote_voice::box_mic::{BoxMicrophone, BoxPcm};
#[cfg(any(target_os = "macos", windows))]
use crate::remote_voice::buttons::directions::{live_bumi_link, BumiLink};
use super::pcm::{decode_wav, make_wav, pack_frame, pcm_bytes, write_audio_file};
#[cfg(test)]
use super::pcm::{enhance, resample_to_16k, samples};
use super::{trusted_page, Control};
use base64::{engine::general_purpose::STANDARD, Engine};
#[cfg(test)]
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tauri::{
    ipc::{Channel, JavaScriptChannelId},
    Manager, Webview, WebviewWindow,
};
use tauri_plugin_dialog::DialogExt;
#[cfg(test)]
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;
use tokio::time::{sleep_until, Instant};
use tokio_tungstenite::tungstenite::Message;
#[cfg(test)]
use tokio_tungstenite::WebSocketStream;

const PCM_FRAME: usize = 640;
const FRAME_DURATION: Duration = Duration::from_millis(20);
// Allow up to 5 ms of catch-up per frame without draining a backlog in a burst.
pub(super) const MIN_PCM_INTERVAL: Duration = Duration::from_millis(15);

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

const MAX_LIVE_FRAME: usize = 4096;
const RECORD_SECONDS: usize = 300;
pub(super) const MAX_RECORDING: usize = 16_000 * 2 * RECORD_SECONDS + 44;
const MAX_PLAYING: usize = 16_000 * 2 * 60 * 2;
const ACK_TIMEOUT: Duration = Duration::from_secs(3);
const RESULT_TIMEOUT: Duration = Duration::from_secs(3);
const READ_ALOUD_STOP_HISTORY: usize = 64;
const PLAYBACK_CHUNK_SAMPLES: usize = PCM_FRAME / 2 * 10;
const PLAYBACK_QUEUE_CHUNKS: usize = 4;
const PLAYBACK_PREBUFFER_BYTES: usize = PCM_FRAME * 10;
const PLAYBACK_PREBUFFER_WAIT: Duration = Duration::from_millis(300);
const PLAYBACK_STREAM_IDLE: Duration = Duration::from_secs(30);
const PLAYBACK_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const FILE_PROGRESS_FRAMES: usize = 5;
// Leave room below the box wire format's 16-bit frame sequence limit.
const MAX_FILE_SAMPLES: usize = 16_000 * 60 * 20;
const MAX_DANCE_MUSIC_BYTES: usize = 16_000 * 2 * 60 * 5;
const MAX_DANCE_MUSIC_BASE64: usize = MAX_DANCE_MUSIC_BYTES.div_ceil(3) * 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) enum Phase {
    #[default]
    Idle,
    Starting,
    Capturing,
    Stopping,
    Playing,
    Live,
}

#[derive(Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(in crate::app) enum AudioEvent {
    State {
        phase: Phase,
        remote: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        file_stream_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Recording {
        wav: String,
        seconds: f64,
    },
    Progress {
        seconds: f64,
    },
    FileProgress {
        stream_id: String,
        samples: usize,
    },
    FileEnded {
        stream_id: String,
        samples: usize,
        completed: bool,
    },
    Volume {
        percent: u8,
    },
    DanceMusic {
        name: Option<String>,
    },
}

pub(in crate::app) struct Session {
    pub(super) events: Channel<AudioEvent>,
    pub(super) phase: Phase,
    pub(super) rate: u32,
    pub(super) pcm: Vec<u8>,
    pub(super) operation: Option<watch::Sender<()>>,
    pub(super) deadline: Option<Instant>,
    pub(super) live_frames: u64,
    pub(super) live_input: Option<mpsc::Sender<Vec<i16>>>,
    pub(super) volume_request: Option<VolumeRequest>,
    pub(super) next_volume_request: u64,
    pub(super) read_aloud: Option<ReadAloudPlayback>,
    read_aloud_stream: Option<ReadAloudStream>,
    pending_cue: Option<ActionCue>,
    playing_cue: Option<PlaybackCue>,
    file_playback: Option<FilePlayback>,
    stopped_read_aloud: VecDeque<uuid::Uuid>,
    microphone: Option<Microphone>,
    resampler: Resampler,
}

pub(super) struct ReadAloudPlayback {
    pub(super) id: uuid::Uuid,
    pub(super) completed: oneshot::Sender<ReadAloudReply>,
    pub(super) failed: bool,
    input_sent: bool,
    pauses: SpeechPauses,
}

// The synthesizer may combine several sentences in one read-aloud request.
// Only inspect the submitted PCM. Capture, ordinary files and action sounds
// have no ReadAloudPlayback, and socket delays never count as silence.
#[derive(Default)]
struct SpeechPauses {
    started: bool,
    quiet: u8,
    voiced: u8,
}

impl SpeechPauses {
    fn resumed(&mut self, frame: &[u8]) -> bool {
        if frame.len() != PCM_FRAME {
            return false;
        }
        // Sample one in four i16s, without copying or changing the audio.
        let amplitude: u32 = frame.chunks_exact(8)
            .map(|s| u32::from(i16::from_le_bytes([s[0], s[1]]).unsigned_abs()))
            .sum();
        if amplitude < 160 * (PCM_FRAME as u32 / 8) {
            self.quiet = self.quiet.saturating_add(1);
            self.voiced = 0;
            return false;
        }
        self.voiced = self.voiced.saturating_add(1);
        if self.voiced < 3 {
            return false;
        }
        // 14 quiet frames (280 ms) followed by 60 ms of sustained sound.
        let resumed = self.started && self.quiet >= 14;
        self.started = true;
        self.quiet = 0;
        resumed
    }
}

struct ReadAloudStream {
    document: String,
    input: mpsc::Sender<Vec<u8>>,
    receipt: oneshot::Receiver<ReadAloudReply>,
    samples: usize,
    input_ended: bool,
}

struct FilePlayback {
    id: uuid::Uuid,
    input: Option<mpsc::Sender<Vec<u8>>>,
    samples: usize,
    played_samples: usize,
    final_chunk_received: bool,
    input_sent: bool,
    stopping: Option<watch::Sender<()>>,
}

impl FilePlayback {
    fn progress(&self) -> AudioEvent {
        AudioEvent::FileProgress {
            stream_id: self.id.to_string(),
            samples: self.played_samples,
        }
    }
}

pub(super) struct VolumeRequest {
    pub(super) id: u64,
    pub(super) percent: u8,
    pub(super) confirmed: oneshot::Sender<Result<u8, String>>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            events: Channel::new(|_| Ok(())),
            phase: Phase::Idle,
            rate: 0,
            pcm: Vec::new(),
            operation: None,
            deadline: None,
            live_frames: 0,
            live_input: None,
            volume_request: None,
            next_volume_request: 0,
            read_aloud: None,
            read_aloud_stream: None,
            pending_cue: None,
            playing_cue: None,
            file_playback: None,
            stopped_read_aloud: VecDeque::new(),
            microphone: None,
            resampler: Resampler::default(),
        }
    }
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct ReadAloudReply {
    status: &'static str,
    message: String,
}

pub(super) fn read_aloud_reply(status: &'static str, message: impl Into<String>) -> ReadAloudReply {
    ReadAloudReply {
        status,
        message: message.into(),
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(in crate::app) enum ReadAloudRequest {
    #[cfg(any(target_os = "macos", windows))]
    ActionCue {
        session_id: String,
        samples: Vec<i16>,
    },
    Status {
        session_id: String,
    },
    Play {
        session_id: String,
        samples: Vec<i16>,
        #[serde(default)]
        speech_gesture: bool,
    },
    StreamStart {
        session_id: String,
    },
    StreamChunk {
        session_id: String,
        samples: Vec<i16>,
    },
    StreamFinish {
        session_id: String,
    },
    Stop {
        session_id: String,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
pub(in crate::app) enum MicrophoneEvent {
    Audio { samples: Vec<i16> },
    Error { error: String },
}

enum Microphone {
    Classroom {
        id: uuid::Uuid,
        events: Channel<MicrophoneEvent>,
        ready: Option<oneshot::Sender<Result<(), String>>>,
    },
    Remote(Arc<std::sync::Mutex<BoxPcm>>),
}

#[derive(Default)]
struct Resampler {
    weight: u32,
    sum: i64,
}

impl Resampler {
    fn resample(&mut self, payload: &[u8], rate: u32) -> Vec<i16> {
        let mut output = Vec::with_capacity(payload.len() / 2 * 16_000 / rate as usize + 1);
        for sample in payload.chunks_exact(2) {
            let sample = i64::from(i16::from_le_bytes([sample[0], sample[1]]));
            let mut remaining = 16_000;
            while remaining > 0 {
                let weight = remaining.min(rate - self.weight);
                self.weight += weight;
                self.sum += sample * i64::from(weight);
                remaining -= weight;
                if self.weight == rate {
                    output.push((self.sum / i64::from(rate)) as i16);
                    self.weight = 0;
                    self.sum = 0;
                }
            }
        }
        output
    }
}

#[tauri::command]
pub(in crate::app) async fn bumi_box_microphone(
    window: WebviewWindow,
    webview: Webview,
    state: tauri::State<'_, Arc<crate::app::state::AppCore>>,
    control: tauri::State<'_, Arc<Control>>,
    document: String,
    token: String,
    session_id: String,
    events: Option<JavaScriptChannelId>,
) -> Result<bool, String> {
    let origin = crate::app::launch::trusted_main_document_origin(&window, &state)?;
    let id = uuid::Uuid::parse_str(&session_id).map_err(|_| "课堂录音会话参数无效。")?;
    {
        let mut intents = state.launch_intents.lock().unwrap();
        intents.authenticate(&token)?;
        intents.bind_document(&document, &origin)?;
    }
    let Some(events) = events else {
        stop_classroom_microphone(control.inner(), Some(id))?;
        return Ok(false);
    };
    let events = events.channel_on(webview);
    {
        let link = control.box_link.lock().unwrap();
        if link.connected.is_none() || link.socket.is_none() {
            return Ok(false);
        }
    }
    state
        .membership
        .refresh(window.app_handle(), &state)
        .await
        .require()?;
    let (socket, cancelled, ready) = {
        let intents = state.launch_intents.lock().unwrap();
        if !intents.current_document(&document, &origin) {
            return Err("主聊天页面已切换。".into());
        }
        let mut link = control.box_link.lock().unwrap();
        if link.connected.is_none() || link.socket.is_none() {
            return Err("盒子已断开，请重新连接后录音。".into());
        }
        if link.audio.phase != Phase::Idle {
            return Err("请先结束当前盒子音频操作。".into());
        }
        let (notify, ready) = oneshot::channel();
        let mic = Microphone::Classroom {
            id,
            events,
            ready: Some(notify),
        };
        let (socket, cancelled) = begin_recording(&mut link, Some(mic))?;
        (socket, cancelled, ready)
    };
    tauri::async_runtime::spawn(poll(Arc::clone(control.inner()), socket, cancelled));
    ready.await.map_err(|_| "盒子录音通道已关闭。".to_string())??;
    Ok(true)
}

fn stop_classroom_microphone(control: &Arc<Control>, id: Option<uuid::Uuid>) -> Result<(), String> {
    let mut link = control.box_link.lock().unwrap();
    if !matches!(&link.audio.microphone, Some(Microphone::Classroom { id: owner, .. })
        if id.is_none_or(|id| id == *owner))
    {
        return Ok(());
    }
    link.audio.microphone.take();
    let result = link.audio.send(&link.socket, operation_message("pcm_stop", json!({})));
    link.audio.cancel(None);
    result
}

/// The BLE press owns this lease even before it qualifies as a hold. Never
/// open a connection, take over playback or expose its samples to the webview.
pub(in crate::app) fn remote_microphone(control: &Arc<Control>) -> Option<BoxMicrophone> {
    let input = Arc::new(std::sync::Mutex::new(BoxPcm::default()));
    let (socket, cancelled) = {
        let mut link = control.box_link.lock().unwrap();
        link.connected.as_ref()?;
        link.socket.as_ref()?;
        begin_recording(&mut link, Some(Microphone::Remote(input.clone()))).ok()?
    };
    let control = control.clone();
    tokio::spawn(poll(control.clone(), socket, cancelled.clone()));
    Some(BoxMicrophone::new(&input, move || {
        let mut link = control.box_link.lock().unwrap();
        if !link.owns_audio(&cancelled) || link.socket.is_none() {
            return;
        }
        // Drain the stop handshake before another press can inherit an old
        // pcm_ack. No late bytes are retained or converted to a WAV.
        if let Err(error) = link.audio.send(&link.socket, operation_message("pcm_stop", json!({}))) {
            link.audio.cancel(Some(error));
            return;
        }
        link.audio.deadline = Some(Instant::now() + RESULT_TIMEOUT);
        link.audio.state(Phase::Stopping, Some("正在结束遥控器收音…".into()));
    }))
}

/// Manual AIChat speech shares the established box connection and its audio lease.
#[tauri::command]
pub(in crate::app) async fn bumi_box_read_aloud(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<crate::app::state::AppCore>>,
    control: tauri::State<'_, Arc<Control>>,
    document: String,
    token: String,
    request: ReadAloudRequest,
) -> Result<ReadAloudReply, String> {
    let origin = crate::app::launch::trusted_main_document_origin(&window, &state)?;
    let session_id = match &request {
        #[cfg(any(target_os = "macos", windows))]
        ReadAloudRequest::ActionCue { session_id, .. } => session_id,
        ReadAloudRequest::Status { session_id }
        | ReadAloudRequest::Play { session_id, .. }
        | ReadAloudRequest::StreamStart { session_id }
        | ReadAloudRequest::StreamChunk { session_id, .. }
        | ReadAloudRequest::StreamFinish { session_id }
        | ReadAloudRequest::Stop { session_id } => session_id,
    };
    let session_id = uuid::Uuid::parse_str(session_id).map_err(|_| "朗读会话参数无效。")?;
    {
        let mut intents = state.launch_intents.lock().unwrap();
        intents.authenticate(&token)?;
        intents.bind_document(&document, &origin)?;
    }
    if matches!(
        request,
        ReadAloudRequest::Status { .. }
            | ReadAloudRequest::Play { .. }
            | ReadAloudRequest::StreamStart { .. }
    ) {
        state
            .membership
            .refresh(window.app_handle(), &state)
            .await
            .require()?;
    }
    if !matches!(request, ReadAloudRequest::Stop { .. }) {
        if !state
            .launch_intents
            .lock()
            .unwrap()
            .current_document(&document, &origin)
        {
            return Err("主聊天页面已切换。".into());
        }
    }
    match request {
        #[cfg(any(target_os = "macos", windows))]
        ReadAloudRequest::ActionCue { samples, .. } => {
            state.membership.access().require()?;
            let pcm = pcm_bytes(samples, 16_000 * 5)?;
            let robot = live_bumi_link().ok_or("小布米已断开。")?;
            start_action_cue(control.inner(), session_id, pcm, robot, || {
                DanceMusic::load(&dance_music_path(&state.profile_dir))
                    .ok()
                    .flatten()
                    .map(|(_, pcm)| pcm)
            })?;
            Ok(read_aloud_reply("started", "动作语音已开始播放。"))
        }
        ReadAloudRequest::Status { .. } => {
            if let Err(error) = super::connect_for_read_aloud(control.inner()).await {
                return Ok(read_aloud_reply("unavailable", error));
            }
            if !state
                .launch_intents
                .lock()
                .unwrap()
                .current_document(&document, &origin)
            {
                return Err("主聊天页面已切换。".into());
            }
            let link = control.box_link.lock().unwrap();
            if link.connected.is_none() || link.socket.is_none() {
                return Ok(read_aloud_reply(
                    "unavailable",
                    link.disconnect_reason
                        .unwrap_or("请先在 Bumi 控制窗口连接感知盒子。"),
                ));
            }
            if link.audio.phase != Phase::Idle {
                return Ok(read_aloud_reply(
                    "unavailable",
                    "请先结束当前盒子音频操作。",
                ));
            }
            Ok(read_aloud_reply("ready", "感知盒子已连接。"))
        }
        ReadAloudRequest::Stop { .. } => {
            stop_read_aloud(control.inner(), Some(session_id));
            Ok(read_aloud_reply("stopped", "朗读已停止。"))
        }
        ReadAloudRequest::Play {
            samples,
            speech_gesture,
            ..
        } => {
            play_read_aloud(control.inner(), session_id, samples, speech_gesture).await
        }
        ReadAloudRequest::StreamStart { .. } => {
            start_read_aloud_stream(control.inner(), session_id, document)
        }
        ReadAloudRequest::StreamChunk { samples, .. } => {
            send_read_aloud_chunk(control.inner(), session_id, &document, samples).await
        }
        ReadAloudRequest::StreamFinish { .. } => {
            finish_read_aloud_stream(control.inner(), session_id, &document).await
        }
    }
}

struct ReadAloudLease {
    receipt: oneshot::Receiver<ReadAloudReply>,
    cancelled: watch::Receiver<()>,
    socket: Option<mpsc::Sender<Message>>,
}

enum ReadAloudStartError {
    Rejected(ReadAloudReply),
    Transport(String),
}

impl ReadAloudStartError {
    fn into_reply(self) -> Result<ReadAloudReply, String> {
        match self {
            Self::Rejected(reply) => Ok(reply),
            Self::Transport(error) => Err(error),
        }
    }
}

fn begin_read_aloud(
    link: &mut super::Link,
    session_id: uuid::Uuid,
) -> Result<ReadAloudLease, ReadAloudStartError> {
    if link.connected.is_none() || link.socket.is_none() {
        return Err(ReadAloudStartError::Rejected(read_aloud_reply(
            "unavailable",
            link.disconnect_reason
                .unwrap_or("请先在 Bumi 控制窗口连接感知盒子。"),
        )));
    }
    if link.audio.stopped_read_aloud.contains(&session_id) {
        return Err(ReadAloudStartError::Rejected(read_aloud_reply(
            "stopped",
            "朗读已停止。",
        )));
    }
    if link.audio.phase != Phase::Idle || link.audio.read_aloud.is_some() {
        return Err(ReadAloudStartError::Rejected(read_aloud_reply(
            "unavailable",
            "请先结束当前盒子音频操作。",
        )));
    }
    link.audio
        .send(&link.socket, operation_message("pcm_play_start", json!({})))
        .map_err(ReadAloudStartError::Transport)?;
    let (stop, cancelled) = watch::channel(());
    let (completed, receipt) = oneshot::channel();
    link.audio.operation = Some(stop);
    link.audio.live_frames = 0;
    link.audio.read_aloud = Some(ReadAloudPlayback {
        id: session_id,
        completed,
        failed: false,
        input_sent: false,
        pauses: SpeechPauses::default(),
    });
    link.audio
        .state(Phase::Playing, Some("机器人正在朗读…".into()));
    Ok(ReadAloudLease {
        receipt,
        cancelled,
        socket: link.socket.clone(),
    })
}

async fn play_read_aloud(
    control: &Arc<Control>,
    session_id: uuid::Uuid,
    samples: Vec<i16>,
    speech_gesture: bool,
) -> Result<ReadAloudReply, String> {
    let pcm = pcm_bytes(samples, MAX_PLAYING / 2)?;
    let ReadAloudLease {
        receipt,
        mut cancelled,
        socket,
    } = match begin_read_aloud(&mut control.box_link.lock().unwrap(), session_id) {
        Ok(lease) => lease,
        Err(error) => return error.into_reply(),
    };
    let worker = Arc::clone(control);
    tauri::async_runtime::spawn(async move {
        let outcome = play_file(&worker, &socket, pcm, &mut cancelled, speech_gesture).await;
        drop(socket);
        if let Err(error) = outcome {
            stop_after_error(&worker, Some(&cancelled), error);
        }
    });
    receipt.await.map_err(|_| "机器人朗读通道已关闭。".into())
}

fn start_read_aloud_stream(
    control: &Arc<Control>,
    session_id: uuid::Uuid,
    document: String,
) -> Result<ReadAloudReply, String> {
    let (input, mut chunks) = mpsc::channel(PLAYBACK_QUEUE_CHUNKS);
    let (mut cancelled, socket) = {
        let mut link = control.box_link.lock().unwrap();
        let lease = match begin_read_aloud(&mut link, session_id) {
            Ok(lease) => lease,
            Err(error) => return error.into_reply(),
        };
        link.audio.read_aloud_stream = Some(ReadAloudStream {
            document,
            input,
            receipt: lease.receipt,
            samples: 0,
            input_ended: false,
        });
        (lease.cancelled, lease.socket)
    };
    let worker = Arc::clone(control);
    tauri::async_runtime::spawn(async move {
        let outcome =
            play_pcm_stream(&worker, &socket, &mut chunks, &mut cancelled, "机器人朗读").await;
        if let Err(error) = outcome {
            stop_after_error(&worker, Some(&cancelled), error);
        }
    });
    Ok(read_aloud_reply("ready", "机器人朗读已就绪。"))
}

fn owns_read_aloud_stream(link: &super::Link, session_id: uuid::Uuid, document: &str) -> bool {
    link.audio
        .read_aloud
        .as_ref()
        .is_some_and(|playback| playback.id == session_id)
        && link
            .audio
            .read_aloud_stream
            .as_ref()
            .is_some_and(|stream| stream.document == document)
}

async fn send_read_aloud_chunk(
    control: &Arc<Control>,
    session_id: uuid::Uuid,
    document: &str,
    samples: Vec<i16>,
) -> Result<ReadAloudReply, String> {
    let length = samples.len();
    let pcm = pcm_bytes(samples, PLAYBACK_CHUNK_SAMPLES)?;
    let full = {
        let mut link = control.box_link.lock().unwrap();
        if !owns_read_aloud_stream(&link, session_id, document) {
            return Ok(read_aloud_reply("stopped", "当前没有匹配的机器人朗读。"));
        }
        let stream = link.audio.read_aloud_stream.as_mut().unwrap();
        if stream.input_ended || stream.samples + length > MAX_PLAYING / 2 {
            return Err("机器人朗读输入已结束或超过长度限制。".into());
        }
        stream
            .input
            .try_send(pcm)
            .map_err(|_| "机器人朗读音频通道暂时不可用。".to_string())?;
        stream.samples += length;
        stream.input_ended = length % (PCM_FRAME / 2) != 0;
        (stream.input.capacity() == 0).then(|| stream.input.clone())
    };
    // IPC submits one chunk at a time. Wake it on the first free slot, not
    // when the last queued chunk is playing and the buffer is already empty.
    if let Some(input) = full {
        if input.reserve().await.is_err() {
            return Ok(read_aloud_reply("failed", "机器人朗读音频发送已中断。"));
        }
    }
    Ok(read_aloud_reply("ready", "朗读音频已接收。"))
}

async fn finish_read_aloud_stream(
    control: &Arc<Control>,
    session_id: uuid::Uuid,
    document: &str,
) -> Result<ReadAloudReply, String> {
    let ReadAloudStream { input, receipt, .. } = {
        let mut link = control.box_link.lock().unwrap();
        if !owns_read_aloud_stream(&link, session_id, document) {
            return Ok(read_aloud_reply("stopped", "当前没有匹配的机器人朗读。"));
        }
        if link
            .audio
            .read_aloud_stream
            .as_ref()
            .is_some_and(|stream| stream.samples == 0)
        {
            return Err("机器人朗读没有收到音频。".into());
        }
        link.audio.read_aloud_stream.take().unwrap()
    };
    drop(input);
    receipt.await.map_err(|_| "机器人朗读通道已关闭。".into())
}

fn start_file_playback(control: &Arc<Control>, id: uuid::Uuid) -> Result<(), String> {
    let (input, mut chunks) = mpsc::channel(PLAYBACK_QUEUE_CHUNKS);
    let (mut cancelled, socket) = {
        let mut link = control.box_link.lock().unwrap();
        if link.connected.is_none() || link.socket.is_none() {
            return Err("请先连接感知盒子。".into());
        }
        if link.audio.phase != Phase::Idle {
            return Err("请先结束当前盒子音频操作。".into());
        }
        link.audio
            .send(&link.socket, operation_message("pcm_play_start", json!({})))?;
        let (stop, cancelled) = watch::channel(());
        link.audio.operation = Some(stop);
        link.audio.file_playback = Some(FilePlayback {
            id,
            input: Some(input),
            samples: 0,
            played_samples: 0,
            final_chunk_received: false,
            input_sent: false,
            stopping: None,
        });
        link.audio
            .state(Phase::Playing, Some("正在向盒子发送音频文件…".into()));
        (cancelled, link.socket.clone())
    };
    let worker = Arc::clone(control);
    tauri::async_runtime::spawn(async move {
        let outcome = play_pcm_stream(&worker, &socket, &mut chunks, &mut cancelled, "文件").await;
        if let Err(error) = outcome {
            stop_after_error(&worker, Some(&cancelled), error);
        }
    });
    Ok(())
}

async fn send_file_chunk(
    control: &Arc<Control>,
    id: uuid::Uuid,
    samples: Vec<i16>,
) -> Result<(), String> {
    let length = samples.len();
    let pcm = pcm_bytes(samples, PLAYBACK_CHUNK_SAMPLES)?;
    let full = {
        let mut link = control.box_link.lock().unwrap();
        let file = link
            .audio
            .file_playback
            .as_mut()
            .filter(|file| file.id == id)
            .ok_or("音频文件播放已停止。")?;
        let input = file.input.as_ref().ok_or("音频文件发送已结束。")?;
        if file.final_chunk_received {
            return Err("音频文件发送已结束。".into());
        }
        if file.samples + length > MAX_FILE_SAMPLES {
            return Err("盒子单次最多播放 20 分钟的音频文件。".into());
        }
        input
            .try_send(pcm)
            .map_err(|_| "盒子音频文件队列暂时不可用。")?;
        file.samples += length;
        file.final_chunk_received = length % (PCM_FRAME / 2) != 0;
        (input.capacity() == 0).then(|| input.clone())
    };
    if let Some(input) = full {
        drop(input.reserve().await.map_err(|_| "音频文件发送已停止。")?);
    }
    Ok(())
}

fn finish_file_playback(control: &Arc<Control>, id: uuid::Uuid) -> Result<(), String> {
    let mut link = control.box_link.lock().unwrap();
    let file = link
        .audio
        .file_playback
        .as_mut()
        .filter(|file| file.id == id)
        .ok_or("音频文件播放已停止。")?;
    if file.samples == 0 {
        return Err("盒子未收到音频文件数据。".into());
    }
    // Closing the producer lets the worker drain queued PCM before stopping.
    drop(file.input.take());
    Ok(())
}

async fn stop_file_playback(control: &Arc<Control>, id: uuid::Uuid) -> Result<usize, String> {
    let (samples, mut stopped, timeout_at) = {
        let mut link = control.box_link.lock().unwrap();
        let Some(file) = link.audio.file_playback.as_mut().filter(|file| file.id == id) else {
            return Ok(0);
        };
        let samples = file.played_samples;
        if let Some(stopping) = file.stopping.as_ref() {
            (samples, stopping.subscribe(), None)
        } else {
            let (stopping, stopped) = watch::channel(());
            let input_sent = file.input_sent;
            file.stopping = Some(stopping);
            drop(file.input.take());
            // Stop the PCM worker but keep its file lease until the firmware
            // returns the unscoped stop receipt or the bounded wait expires.
            link.audio.operation = None;
            if !input_sent {
                if let Err(error) = link
                    .audio
                    .send(&link.socket, operation_message("pcm_play_stop", json!({})))
                {
                    link.audio.cancel(Some(error.clone()));
                    return Err(error);
                }
            }
            (samples, stopped, Some(Instant::now() + RESULT_TIMEOUT))
        }
    };
    if let Some(timeout_at) = timeout_at {
        let worker = Arc::clone(control);
        let mut released = stopped.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = released.changed() => return,
                _ = sleep_until(timeout_at) => {}
            }
            let mut link = worker.box_link.lock().unwrap();
            if link.audio.file_playback.as_ref().is_some_and(|file| {
                file.stopping
                    .as_ref()
                    .is_some_and(|stopping| stopping.subscribe().same_channel(&released))
            }) {
                link.audio.cancel(Some("盒子未确认停止音频文件。".into()));
            }
        });
    }
    // Lease release drops the sender after publishing idle and the final position.
    let _ = stopped.changed().await;
    Ok(samples)
}

async fn play_pcm_stream(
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

fn stop_read_aloud(control: &Arc<Control>, id: Option<uuid::Uuid>) {
    let mut link = control.box_link.lock().unwrap();
    if let Some(id) = id {
        if !link.audio.stopped_read_aloud.contains(&id) {
            link.audio.stopped_read_aloud.push_back(id);
            if link.audio.stopped_read_aloud.len() > READ_ALOUD_STOP_HISTORY {
                link.audio.stopped_read_aloud.pop_front();
            }
        }
    }
    if !link
        .audio
        .read_aloud
        .as_ref()
        .is_some_and(|active| id.is_none_or(|id| active.id == id))
    {
        return;
    }
    let op = stop_operation(link.audio.phase);
    link.audio.cancel(None);
    if let Some(op) = op {
        let _ = link
            .audio
            .send(&link.socket, operation_message(op, json!({})));
    }
}

pub(in crate::app) fn invalidate_main_audio(control: &Arc<Control>) {
    control.box_link.lock().unwrap().audio.pending_cue = None;
    stop_read_aloud(control, None);
    let _ = stop_classroom_microphone(control, None);
}

impl Session {
    fn emit(&self, event: AudioEvent) {
        let _ = self.events.send(event);
    }

    fn remote(&self) -> bool {
        matches!(self.microphone, Some(Microphone::Remote(_)))
    }

    fn emit_state(&self, message: Option<String>) {
        self.emit(AudioEvent::State {
            phase: self.phase,
            remote: self.remote(),
            file_stream_id: self.file_playback.as_ref().map(|file| file.id.to_string()),
            message,
        });
    }

    fn state(&mut self, phase: Phase, message: Option<String>) {
        // Neither a recording nor another playback may inherit a late TTS result.
        self.pending_cue = None;
        self.phase = phase;
        self.emit_state(message);
    }

    pub(super) fn cancel(&mut self, message: Option<String>) {
        self.end_audio(message, false);
    }

    fn end_audio(&mut self, message: Option<String>, file_completed: bool) {
        if let Some(Microphone::Classroom { ready, events, .. }) = self.microphone.take() {
            let error = message.clone().unwrap_or_else(|| "盒子麦克风已断开。".into());
            if let Some(ready) = ready {
                let _ = ready.send(Err(error));
            } else {
                let _ = events.send(MicrophoneEvent::Error { error });
            }
        }
        if let Some(playback) = self.read_aloud.take() {
            let _ = playback.completed.send(read_aloud_reply(
                if playback.failed { "failed" } else { "stopped" },
                message.clone().unwrap_or_else(|| "朗读已停止。".into()),
            ));
        }
        self.operation = None;
        self.playing_cue = None;
        self.read_aloud_stream = None;
        self.deadline = None;
        self.pcm.clear();
        self.live_input = None;
        if let Some(request) = self.volume_request.take() {
            let _ = request
                .confirmed
                .send(Err("盒子连接或音频操作已结束，请重新设置音量。".into()));
        }
        self.state(Phase::Idle, message);
        if let Some(file) = self.file_playback.take() {
            self.emit(AudioEvent::FileEnded {
                stream_id: file.id.to_string(),
                samples: file.played_samples,
                completed: file_completed,
            });
        }
    }

    pub(super) fn fail_read_aloud(&mut self, message: impl Into<String>) {
        if let Some(playback) = self.read_aloud.take() {
            let _ = playback.completed.send(read_aloud_reply("failed", message));
        }
    }

    fn send(&self, socket: &Option<mpsc::Sender<Message>>, message: Value) -> Result<(), String> {
        socket
            .as_ref()
            .ok_or("请先连接感知盒子。")?
            .try_send(Message::Text(message.to_string()))
            .map_err(|_| "盒子音频通道暂时不可用，请重新连接。".into())
    }
}

impl super::Link {
    // disconnect() clears the socket before its monitor sends the final stop.
    // Revoke the press and poller immediately, retaining only the phase under
    // that monitor's cancellation identity.
    pub(super) fn detach_remote_microphone(&mut self) {
        self.audio.pending_cue = None;
        if self.audio.remote() {
            self.audio.microphone = None;
            self.audio.operation = self.connection.clone();
        }
    }

    pub(super) fn stop_console_audio(&mut self) {
        self.audio.events = Channel::new(|_| Ok(()));
        if self.audio.read_aloud.is_some() || self.audio.remote() {
            return;
        }
        if let Some(op) = stop_operation(self.audio.phase) {
            let _ = self.audio.send(&self.socket, operation_message(op, json!({})));
        }
        self.audio.cancel(None);
    }

    pub(super) fn owns_audio(&self, cancelled: &watch::Receiver<()>) -> bool {
        self.audio
            .operation
            .as_ref()
            .is_some_and(|operation| operation.subscribe().same_channel(cancelled))
    }
}

fn operation_message(op: &str, extra: Value) -> Value {
    let mut message = json!({"t": "audio", "op": op});
    if let (Some(target), Some(extra)) = (message.as_object_mut(), extra.as_object()) {
        target.extend(extra.clone());
    }
    message
}

pub(super) fn stop_operation(phase: Phase) -> Option<&'static str> {
    match phase {
        Phase::Starting | Phase::Capturing | Phase::Stopping => Some("pcm_stop"),
        Phase::Playing | Phase::Live => Some("pcm_play_stop"),
        Phase::Idle => None,
    }
}

/// The monitor has left its receive loop, so stop the firmware directly.
#[cfg(test)]
pub(super) async fn send_stopped<S: AsyncRead + AsyncWrite + Unpin>(
    control: &Arc<Control>,
    socket: &mut WebSocketStream<S>,
) {
    let op = {
        let mut link = control.box_link.lock().unwrap();
        let op = stop_operation(link.audio.phase);
        link.audio.cancel(None);
        op
    };
    if let Some(op) = op {
        let _ = socket
            .send(Message::Text(operation_message(op, json!({})).to_string()))
            .await;
    }
}

fn stop_after_error(
    control: &Arc<Control>,
    operation: Option<&watch::Receiver<()>>,
    message: String,
) {
    let mut link = control.box_link.lock().unwrap();
    if operation.is_some_and(|operation| !link.owns_audio(operation)) {
        return;
    }
    let op = stop_operation(link.audio.phase);
    if let Some(playback) = link.audio.read_aloud.as_mut() {
        playback.failed = true;
    }
    link.audio.cancel(Some(message));
    if let Some(op) = op {
        let _ = link.audio.send(&link.socket, operation_message(op, json!({})));
    }
}

pub(super) fn received(control: &Arc<Control>, message: Value) {
    if message.get("t").and_then(Value::as_str) != Some("audio") {
        return;
    }
    let op = message
        .get("op")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut link = control.box_link.lock().unwrap();
    match op.as_str() {
        "pcm_ack" => {
            if link.audio.phase != Phase::Starting {
                return;
            }
            let rate = message
                .get("rate")
                .and_then(Value::as_u64)
                .unwrap_or(16_000);
            if !(8_000..=48_000).contains(&rate) {
                drop(link);
                stop_after_error(control, None, "盒子返回了不支持的音频采样率。".into());
                return;
            }
            link.audio.rate = rate as u32;
            link.audio.deadline = None;
            if let Some(mic) = link.audio.microphone.as_mut() {
                if let Microphone::Classroom { ready, .. } = mic {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Ok(()));
                    }
                }
                link.audio.deadline = Some(Instant::now() + ACK_TIMEOUT);
            }
            let message = if link.audio.remote() {
                "正在与遥控器同步收音，松开语音键结束。"
            } else {
                "正在收音…"
            };
            link.audio.state(Phase::Capturing, Some(message.into()));
        }
        "pcm_result" => {
            if link.audio.phase == Phase::Stopping {
                finish_recording(&mut link);
            }
        }
        "pcm_play_stop" => {
            if !matches!(link.audio.phase, Phase::Playing | Phase::Live) {
                return;
            }
            if link.audio.playing_cue.is_some() && link.audio.deadline.is_some() {
                link.audio.cancel(Some("动作音频播放结束。".into()));
                return;
            }
            if let Some(file) = link.audio.file_playback.as_ref() {
                let no_samples = message.get("samples").and_then(Value::as_u64) == Some(0);
                let stopped = file.stopping.is_some();
                let completed = !stopped && file.input_sent && !no_samples;
                let status = if stopped {
                    "音频文件播放已停止。"
                } else if !file.input_sent {
                    "盒子提前停止接收音频文件，请检查连接后重试。"
                } else if no_samples {
                    "盒子回报播放了 0 个音频采样，请检查盒子后重试。"
                } else {
                    "盒子已确认音频文件播放结束。"
                };
                link.audio.end_audio(Some(status.into()), completed);
                return;
            }
            if link.audio.read_aloud.as_ref().is_some_and(|playback| playback.input_sent)
                && link.audio.deadline.is_some()
            {
                let playback = link.audio.read_aloud.take();
                link.audio.cancel(None);
                if let Some(playback) = playback {
                    let _ = playback
                        .completed
                        .send(read_aloud_reply("completed", "本句机器人朗读完成。"));
                }
            } else {
                let message = if let Some(playback) = link.audio.read_aloud.as_mut() {
                    playback.failed = true;
                    "盒子提前结束了朗读，请检查连接后重试。"
                } else {
                    "盒子提前停止接收音频，请检查连接后重试。"
                };
                link.audio.cancel(Some(message.into()));
            }
        }
        "error" => {
            let detail = message
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("盒子音频操作失败。");
            let message = format!("音频错误：{detail}");
            if let Some(request) = link.audio.volume_request.take() {
                let _ = request.confirmed.send(Err(message.clone()));
                link.audio.emit_state(Some(message));
            } else if link.audio.phase == Phase::Idle {
                link.audio.emit_state(Some(message));
            } else {
                drop(link);
                stop_after_error(control, None, message);
            }
        }
        "volume" => {
            if let Some(volume) = message
                .get("volume")
                .and_then(Value::as_u64)
                .filter(|v| *v <= 100)
            {
                if let Some(device) = link.connected.as_mut() {
                    device.volume = Some(volume as u8);
                }
                link.audio.emit(AudioEvent::Volume {
                    percent: volume as u8,
                });
                if link
                    .audio
                    .volume_request
                    .as_ref()
                    .is_some_and(|request| request.percent == volume as u8)
                {
                    if let Some(request) = link.audio.volume_request.take() {
                        let _ = request.confirmed.send(Ok(volume as u8));
                    }
                }
            }
        }
        _ => {}
    }
}

pub(super) fn received_bytes(control: &Arc<Control>, bytes: &[u8]) {
    if bytes.len() < 8 || bytes[0] != 1 || bytes[1] != 0x05 {
        return;
    }
    let payload = &bytes[8..];
    let mut link = control.box_link.lock().unwrap();
    if !matches!(link.audio.phase, Phase::Capturing | Phase::Stopping) {
        return;
    }
    if link.audio.remote() && link.audio.phase == Phase::Stopping {
        return;
    }
    let maximum = link.audio.rate.max(1) as usize * 2 * RECORD_SECONDS;
    if payload.len() % 2 != 0 || link.audio.pcm.len().saturating_add(payload.len()) > maximum {
        drop(link);
        stop_after_error(
            control,
            None,
            "盒子音频数据无效或已达到 5 分钟上限，请重新开始。".into(),
        );
        return;
    }
    let rate = link.audio.rate;
    if link.audio.microphone.is_some() {
        if payload.is_empty() {
            return;
        }
        if payload.len() > rate as usize * 2 {
            drop(link);
            stop_after_error(control, None, "盒子音频块过大。".into());
            return;
        }
        let samples = link.audio.resampler.resample(payload, rate);
        let error = match &link.audio.microphone {
            Some(Microphone::Remote(input)) => (!input.lock().unwrap().push(&samples))
                .then_some("盒子收音积压，已切换为遥控器收音。"),
            Some(Microphone::Classroom { events, .. }) if !samples.is_empty() => events
                .send(MicrophoneEvent::Audio { samples }).err().map(|_| "课堂录音通道已关闭。"),
            _ => None,
        };
        if let Some(error) = error {
            let owner = link.audio.operation.as_ref().map(watch::Sender::subscribe);
            drop(link);
            stop_after_error(control, owner.as_ref(), error.into());
            return;
        }
        link.audio.deadline = Some(Instant::now() + ACK_TIMEOUT);
    } else {
        link.audio.pcm.extend_from_slice(payload);
    }
}

fn finish_recording(link: &mut super::Link) {
    if link.audio.remote() {
        link.audio.cancel(Some("遥控器收音已结束。".into()));
        return;
    }
    let raw = std::mem::take(&mut link.audio.pcm);
    let rate = link.audio.rate;
    link.audio.cancel(None);
    if raw.is_empty() {
        link.audio.state(
            Phase::Idle,
            Some("没有收到盒子音频，请检查盒子麦克风。".into()),
        );
    } else {
        link.audio.emit(make_wav(raw, rate));
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(in crate::app) enum Request {
    Start,
    DanceMusicSave {
        name: String,
        data: String,
    },
    DanceMusicClear,
    Record {
        enabled: bool,
    },
    Play {
        live: bool,
        #[serde(default)]
        samples: Vec<i16>,
    },
    FileStart {
        stream_id: String,
    },
    FileChunk {
        stream_id: String,
        samples: Vec<i16>,
    },
    FileFinish {
        stream_id: String,
    },
    FileStop {
        stream_id: String,
    },
    Send {
        samples: Vec<i16>,
    },
    Stop,
    Volume {
        percent: u8,
    },
}

#[derive(Deserialize, Serialize)]
struct DanceMusic {
    name: String,
    data: String,
}

fn dance_music_path(profile: &Path) -> PathBuf {
    profile.join("bumi-dance-music.json")
}

impl DanceMusic {
    fn decode(&self) -> Result<Vec<u8>, String> {
        if self.name.trim().is_empty()
            || self.name.len() > 1024
            || self.name.chars().any(char::is_control)
            || self.data.len() > MAX_DANCE_MUSIC_BASE64
        {
            return Err("跳舞配乐名称无效或音频超过 5 分钟。".into());
        }
        let pcm = STANDARD.decode(&self.data).map_err(|_| "跳舞配乐数据无效。")?;
        if pcm.is_empty() || pcm.len() % 2 != 0 || pcm.len() > MAX_DANCE_MUSIC_BYTES {
            return Err("跳舞配乐数据无效或超过 5 分钟。".into());
        }
        Ok(pcm)
    }

    fn load(path: &Path) -> Result<Option<(String, Vec<u8>)>, String> {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("无法读取跳舞配乐：{error}")),
        };
        let limit = MAX_DANCE_MUSIC_BASE64 + 4096;
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("无法读取跳舞配乐：{error}"))?;
        if bytes.len() > limit {
            return Err("跳舞配乐超过大小限制。".into());
        }
        let music: Self = serde_json::from_slice(&bytes).map_err(|_| "已保存的跳舞配乐数据无效。")?;
        let pcm = music.decode()?;
        Ok(Some((music.name, pcm)))
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        self.decode()?;
        let bytes = serde_json::to_vec(self).map_err(|_| "无法保存跳舞配乐。")?;
        write_audio_file(path, &bytes).map_err(|error| format!("无法保存跳舞配乐：{error}"))
    }
}

// The bridge synthesizes a fixed phrase using the main document's selected
// voice. A request never owns the speaker while the network is busy.
struct ActionCue {
    id: uuid::Uuid,
    deadline: Instant,
    #[cfg(any(target_os = "macos", windows))]
    sound: ActionSound,
}

enum PlaybackCue {
    Voice(uuid::Uuid),
    #[cfg(any(target_os = "macos", windows))]
    Dance { id: uuid::Uuid, sound: ActionSound, robot: BumiLink },
}

impl PlaybackCue {
    fn id(&self) -> uuid::Uuid {
        match self {
            Self::Voice(id) => *id,
            #[cfg(any(target_os = "macos", windows))]
            Self::Dance { id, .. } => *id,
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn start_action_cue(
    control: &Arc<Control>,
    id: uuid::Uuid,
    mut pcm: Vec<u8>,
    robot: BumiLink,
    load_music: impl FnOnce() -> Option<Vec<u8>>,
) -> Result<(), String> {
    let sound = {
        let link = control.box_link.lock().unwrap();
        link.audio.pending_cue.as_ref()
            .filter(|cue| cue.id == id && Instant::now() < cue.deadline && cue.sound.current())
            .ok_or("动作语音已取消。")?
            .sound
    };
    let cue = if sound.action == "dance" {
        if let Some(music) = load_music() {
            // Speech, a brief pause, and music share one box playback lease.
            pcm.resize(pcm.len().next_multiple_of(PCM_FRAME) + PCM_FRAME * 6, 0);
            pcm.extend(music);
        }
        PlaybackCue::Dance { id, sound, robot }
    } else {
        PlaybackCue::Voice(id)
    };
    start_playback(control, false, pcm, Some(cue))
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Copy)]
pub(in crate::app::bumi) struct ActionSound {
    action: &'static str,
    stop: u64,
    manual: u64,
}

#[cfg(any(target_os = "macos", windows))]
impl super::super::Command {
    pub(in crate::app::bumi) fn action_sound(&self) -> Option<ActionSound> {
        use crate::remote_voice::teacher_keys;
        let action = match self {
            Self::Wave => "wave",
            Self::Handshake => "handshake",
            Self::Cheer => "cheer",
            Self::Dance => "dance",
            _ => return None,
        };
        Some(ActionSound {
            action,
            stop: teacher_keys::stop_revision(),
            manual: teacher_keys::manual_revision(),
        })
    }
}

#[cfg(any(target_os = "macos", windows))]
impl ActionSound {
    fn current(self) -> bool {
        use crate::remote_voice::teacher_keys;
        self.stop == teacher_keys::stop_revision() && self.manual == teacher_keys::manual_revision()
    }

    fn reserve(self, control: &Control) -> Option<uuid::Uuid> {
        let mut link = control.box_link.lock().unwrap();
        if link.connected.is_none() || link.socket.is_none() || link.audio.phase != Phase::Idle || !self.current() {
            return None;
        }
        let id = uuid::Uuid::new_v4();
        link.audio.pending_cue = Some(ActionCue {
            id, sound: self, deadline: Instant::now() + Duration::from_secs(2),
        });
        Some(id)
    }

    pub(in crate::app::bumi) fn request(self, app: &tauri::AppHandle, control: &Control) -> bool {
        let Some(id) = self.reserve(control) else { return false };
        // Never block a robot write or a subsequent stop on WebView IPC.
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let Some(main) = app.get_webview_window("main") else { return };
            let state = app.state::<Arc<crate::app::state::AppCore>>();
            if crate::app::launch::trusted_main_document_origin(&main, &state).is_err() { return; }
            // A later action or a microphone session may already have superseded this task.
            let control = app.state::<Arc<Control>>();
            if !control.box_link.lock().unwrap().audio.pending_cue.as_ref()
                .is_some_and(|cue| cue.id == id && Instant::now() < cue.deadline && self.current())
            {
                return;
            }
            let detail = json!({
                "event": "bumi-action-cue",
                "payload": { "sessionId": id.to_string(), "action": self.action }
            });
            let _ = main.eval(format!(
                "window.dispatchEvent(new CustomEvent('__aichat_desktop_event__', {{detail:{detail}}}))"
            ));
        });
        true
    }

}

#[cfg(any(target_os = "macos", windows))]
pub(in crate::app::bumi) fn finish_action(
    app: &tauri::AppHandle,
    control: &Control,
    sound: Option<ActionSound>,
    write: Result<super::super::Snapshot, String>,
) -> Result<super::super::Snapshot, String> {
    let mut result = write?;
    result.box_action_audio_requested = sound.map(|clip| clip.request(app, control));
    Ok(result)
}

fn start_playback(
    control: &Arc<Control>, live: bool, pcm: Vec<u8>, cue: Option<PlaybackCue>,
) -> Result<(), String> {
    let mut link = control.box_link.lock().unwrap();
    if let Some(cue) = &cue {
        let pending = link.audio.pending_cue.take_if(|pending| pending.id == cue.id())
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

#[tauri::command]
pub(in crate::app) async fn bumi_box_audio(
    window: WebviewWindow,
    control: tauri::State<'_, Arc<Control>>,
    request: Request,
    events: Channel<AudioEvent>,
) -> Result<Option<usize>, String> {
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err("只能在 Bumi 控制窗口使用盒子音频。".into());
    }
    if matches!(
        request,
        Request::Start
            | Request::DanceMusicSave { .. }
            | Request::DanceMusicClear
            | Request::Record { enabled: true, .. }
            | Request::Play { .. }
            | Request::FileStart { .. }
            | Request::Volume { .. }
    ) {
        crate::app::membership::require(window.app_handle())?;
    }
    let file_id = |stream_id: &str| {
        uuid::Uuid::parse_str(stream_id).map_err(|_| "音频文件播放会话参数无效。".to_string())
    };
    let track_path = || {
        let core = window.state::<Arc<crate::app::state::AppCore>>();
        dance_music_path(&core.profile_dir)
    };
    let result = match request {
        Request::Start => {
            let music = DanceMusic::load(&track_path());
            let mut link = control.box_link.lock().unwrap();
            if link.connected.is_none() || link.socket.is_none() {
                return Err("请先连接感知盒子。".into());
            }
            link.audio.events = events;
            link.audio.emit_state(None);
            if let Some(volume) = link.connected.as_ref().and_then(|device| device.volume) {
                link.audio.emit(AudioEvent::Volume { percent: volume });
            }
            match music {
                Ok(music) => link.audio.emit(AudioEvent::DanceMusic {
                    name: music.map(|(name, _)| name),
                }),
                Err(error) => link.audio.emit_state(Some(error)),
            }
            Ok(())
        }
        Request::DanceMusicSave { name, data } => {
            let music = DanceMusic { name, data };
            music.save(&track_path())?;
            let _ = events.send(AudioEvent::DanceMusic { name: Some(music.name) });
            Ok(())
        }
        Request::DanceMusicClear => {
            match fs::remove_file(track_path()) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("无法清除跳舞配乐：{error}")),
            }
            let _ = events.send(AudioEvent::DanceMusic { name: None });
            Ok(())
        }
        Request::Record { enabled } => {
            let (socket, cancelled) = {
                let mut link = control.box_link.lock().unwrap();
                if link.connected.is_none() || link.socket.is_none() {
                    return Err("请先连接感知盒子。".into());
                }
                if enabled {
                    begin_recording(&mut link, None)?
                } else {
                    if link.audio.remote() {
                        return Err("请松开遥控器语音键结束收音。".into());
                    }
                    if link.audio.microphone.is_some() {
                        return Err("请在课堂录音窗口停止盒子麦克风。".into());
                    }
                    if !matches!(link.audio.phase, Phase::Starting | Phase::Capturing) {
                        return Err("盒子当前没有正在收音。".into());
                    }
                    link.audio.deadline = Some(Instant::now() + RESULT_TIMEOUT);
                    link.audio
                        .state(Phase::Stopping, Some("正在停止收音…".into()));
                    link.audio
                        .send(&link.socket, operation_message("pcm_stop", json!({})))?;
                    return Ok(None);
                }
            };
            tauri::async_runtime::spawn(poll(Arc::clone(control.inner()), socket, cancelled));
            Ok(())
        }
        Request::Play { live, samples } => {
            let pcm = if live {
                Vec::new()
            } else {
                pcm_bytes(samples, MAX_PLAYING / 2)?
            };
            start_playback(control.inner(), live, pcm, None)
        }
        Request::FileStart { stream_id } => {
            start_file_playback(control.inner(), file_id(&stream_id)?)
        }
        Request::FileChunk { stream_id, samples } => {
            send_file_chunk(control.inner(), file_id(&stream_id)?, samples).await
        }
        Request::FileFinish { stream_id } => {
            finish_file_playback(control.inner(), file_id(&stream_id)?)
        }
        Request::FileStop { stream_id } => {
            return stop_file_playback(control.inner(), file_id(&stream_id)?)
                .await
                .map(Some);
        }
        Request::Send { samples } => {
            pcm_bytes(samples.clone(), MAX_LIVE_FRAME)?;
            let link = control.box_link.lock().unwrap();
            if link.audio.phase != Phase::Live {
                return Err("实时麦克风已停止。".into());
            }
            link.audio
                .live_input
                .as_ref()
                .ok_or("实时麦克风已停止，请重新开始。")?
                .try_send(samples)
                .map_err(|_| "实时音频队列已满，请稍后继续说话或重新开始。".into())
        }
        Request::Stop => {
            let file_id = {
                let mut link = control.box_link.lock().unwrap();
                if link.audio.read_aloud.is_some() || link.audio.microphone.is_some() {
                    return Ok(None);
                }
                if let Some(file) = link.audio.file_playback.as_ref() {
                    file.id
                } else {
                    let op = stop_operation(link.audio.phase);
                    link.audio.cancel(Some("音频操作已停止。".into()));
                    if let Some(op) = op {
                        link.audio
                            .send(&link.socket, operation_message(op, json!({})))?;
                    }
                    return Ok(None);
                }
            };
            stop_file_playback(control.inner(), file_id).await.map(|_| ())
        }
        Request::Volume { percent } => set_volume(control.inner(), percent).await,
    };
    result.map(|()| None)
}

fn begin_recording(
    link: &mut super::Link,
    microphone: Option<Microphone>,
) -> Result<(Option<mpsc::Sender<Message>>, watch::Receiver<()>), String> {
    if link.audio.phase != Phase::Idle {
        return Err("请先结束当前盒子音频操作。".into());
    }
    let (stop, cancelled) = watch::channel(());
    link.audio.operation = Some(stop);
    link.audio.pcm.clear();
    link.audio.microphone = microphone;
    link.audio.resampler = Resampler::default();
    link.audio.rate = 16_000;
    link.audio.deadline = Some(Instant::now() + ACK_TIMEOUT);
    link.audio
        .state(Phase::Starting, Some("正在请求盒子开麦…".into()));
    if let Err(error) = link
        .audio
        .send(&link.socket, operation_message("pcm_start", json!({})))
    {
        link.audio.cancel(Some(error.clone()));
        return Err(error);
    }
    Ok((link.socket.clone(), cancelled))
}

async fn set_volume(control: &Arc<Control>, percent: u8) -> Result<(), String> {
    if percent > 100 {
        return Err("音量范围为 0 到 100。".into());
    }
    let (id, confirmed) = {
        let mut link = control.box_link.lock().unwrap();
        if link.connected.is_none() || link.socket.is_none() {
            return Err("请先连接感知盒子。".into());
        }
        if link.audio.volume_request.is_some() {
            return Err("上一项盒子音量设置仍在等待确认。".into());
        }
        let id = link.audio.next_volume_request.wrapping_add(1);
        link.audio.next_volume_request = id;
        let (confirmed, result) = oneshot::channel();
        link.audio.volume_request = Some(VolumeRequest {
            id,
            percent,
            confirmed,
        });
        if let Err(error) = link.audio.send(
            &link.socket,
            operation_message("set_volume", json!({"volume": percent})),
        ) {
            link.audio.volume_request = None;
            return Err(error);
        }
        (id, result)
    };
    match tokio::time::timeout(RESULT_TIMEOUT, confirmed).await {
        Ok(Ok(result)) => result.map(|_| ()),
        Ok(Err(_)) => Err("盒子连接已断开，请重新设置音量。".into()),
        Err(_) => {
            let mut link = control.box_link.lock().unwrap();
            if link
                .audio
                .volume_request
                .as_ref()
                .is_some_and(|request| request.id == id)
            {
                link.audio.volume_request = None;
            }
            Err("等待盒子确认音量超时。请检查盒子连接后重试。".into())
        }
    }
}

async fn poll(
    control: Arc<Control>,
    socket: Option<mpsc::Sender<Message>>,
    mut cancelled: watch::Receiver<()>,
) {
    let mut interval = tokio::time::interval(Duration::from_millis(100));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    loop {
        tokio::select! { _ = cancelled.changed() => break, _ = interval.tick() => {} }
        let mut link = control.box_link.lock().unwrap();
        if !link.owns_audio(&cancelled) {
            break;
        }
        match link.audio.phase {
            Phase::Starting if link.audio.deadline.is_some_and(|at| at <= Instant::now()) => {
                link.audio
                    .send(&socket, operation_message("pcm_stop", json!({})))
                    .ok();
                link.audio
                    .cancel(Some("盒子开麦响应超时，请检查固件后重试。".into()));
                break;
            }
            Phase::Capturing if link.audio.microphone.is_some()
                && link.audio.deadline.is_some_and(|at| at <= Instant::now()) =>
            {
                drop(link);
                stop_after_error(&control, Some(&cancelled), "没有收到盒子麦克风音频。".into());
                break;
            }
            Phase::Capturing => {
                if link
                    .audio
                    .send(&socket, operation_message("pcm_pull", json!({"n": 10})))
                    .is_err()
                {
                    link.audio.cancel(Some("盒子音频连接已断开。".into()));
                    break;
                }
                let seconds = link.audio.pcm.len() as f64 / (link.audio.rate.max(1) as f64 * 2.0);
                if link.audio.microphone.is_none() {
                    link.audio.emit(AudioEvent::Progress { seconds });
                }
            }
            Phase::Stopping if link.audio.deadline.is_some_and(|at| at <= Instant::now()) => {
                if link.audio.remote() {
                    link.audio.cancel(Some("盒子停止收音应答超时。".into()));
                    break;
                }
                let has_audio = !link.audio.pcm.is_empty();
                finish_recording(&mut link);
                link.audio.state(
                    Phase::Idle,
                    Some(
                        if has_audio {
                            "盒子停止应答超时，已保存当前收到的音频。"
                        } else {
                            "盒子停止收音应答超时，请重新连接后重试。"
                        }
                        .into(),
                    ),
                );
                break;
            }
            Phase::Starting | Phase::Stopping => {}
            _ => break,
        }
    }
}

async fn play_file(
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

async fn send_playback_frames(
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
                && link.audio.read_aloud.as_mut()
                    .is_some_and(|playback| playback.pauses.resumed(frame) || *index == 0);
            (sent_at, phrase)
        };
        #[cfg(any(target_os = "macos", windows))]
        if _phrase {
            if *index == 0 {
                super::super::conversation_motion::box_started(control, cancelled.clone());
            } else {
                super::super::conversation_motion::box_phrase(control, cancelled);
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

async fn complete_pcm_playback(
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
            link.audio.emit_state(Some("音频文件已发送，正在等待盒子确认…".into()));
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

async fn play_live(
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

#[tauri::command]
pub(in crate::app) async fn bumi_box_save_recording(
    app: tauri::AppHandle,
    window: WebviewWindow,
    data: String,
) -> Result<bool, String> {
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err("只能在 Bumi 控制窗口保存盒子录音。".into());
    }
    crate::app::membership::require(window.app_handle())?;
    let wav = decode_wav(&data)?;
    let dialog = app
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("保存盒子录音")
        .set_file_name(format!(
            "box-recording-{}.wav",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ))
        .add_filter("WAV 音频", &["wav"]);
    let Some(destination) = dialog.blocking_save_file() else {
        return Ok(false);
    };
    let path = destination.into_path().map_err(|e| e.to_string())?;
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        return Err("请选择以 .wav 结尾的文件名。".into());
    }
    write_audio_file(&path, &wav).map_err(|e| format!("无法保存盒子录音：{e}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests;
