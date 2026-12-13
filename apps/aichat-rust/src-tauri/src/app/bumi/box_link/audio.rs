use super::pcm::{decode_wav, make_wav, pack_frame, pcm_bytes, write_wav};
#[cfg(test)]
use super::pcm::{enhance, resample_to_16k, samples};
use super::{trusted_page, Control};
#[cfg(test)]
use base64::{engine::general_purpose::STANDARD, Engine};
#[cfg(test)]
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(test)]
use std::fs;
use std::{
    collections::VecDeque,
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
const MAX_LIVE_FRAME: usize = 4096;
const RECORD_SECONDS: usize = 300;
pub(super) const MAX_RECORDING: usize = 16_000 * 2 * RECORD_SECONDS + 44;
const MAX_PLAYING: usize = 16_000 * 2 * 60 * 2;
const ACK_TIMEOUT: Duration = Duration::from_secs(3);
const RESULT_TIMEOUT: Duration = Duration::from_secs(3);
const READ_ALOUD_STOP_HISTORY: usize = 64;
const READ_ALOUD_CHUNK_SAMPLES: usize = PCM_FRAME / 2 * 10;
const READ_ALOUD_QUEUE_CHUNKS: usize = 4;
const READ_ALOUD_PREBUFFER_BYTES: usize = PCM_FRAME * 10;
const READ_ALOUD_PREBUFFER_WAIT: Duration = Duration::from_millis(300);
const READ_ALOUD_STREAM_IDLE: Duration = Duration::from_secs(30);
const READ_ALOUD_SEND_TIMEOUT: Duration = Duration::from_secs(10);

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
    Volume {
        percent: u8,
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
    stopped_read_aloud: VecDeque<uuid::Uuid>,
    microphone: Option<ClassroomMicrophone>,
}

pub(super) struct ReadAloudPlayback {
    pub(super) id: uuid::Uuid,
    pub(super) completed: oneshot::Sender<ReadAloudReply>,
    pub(super) failed: bool,
    input_sent: bool,
}

struct ReadAloudStream {
    document: String,
    input: mpsc::Sender<ReadAloudChunk>,
    receipt: oneshot::Receiver<ReadAloudReply>,
    samples: usize,
    input_ended: bool,
}

struct ReadAloudChunk {
    pcm: Vec<u8>,
    accepted: oneshot::Sender<()>,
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
            stopped_read_aloud: VecDeque::new(),
            microphone: None,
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

struct ClassroomMicrophone {
    id: uuid::Uuid,
    events: Channel<MicrophoneEvent>,
    ready: Option<oneshot::Sender<Result<(), String>>>,
    weight: u32,
    sum: i64,
}

impl ClassroomMicrophone {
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
        let (socket, cancelled) = begin_recording(&mut link)?;
        link.audio.microphone = Some(ClassroomMicrophone {
            id,
            events,
            ready: Some(notify),
            weight: 0,
            sum: 0,
        });
        (socket, cancelled, ready)
    };
    tauri::async_runtime::spawn(poll(Arc::clone(control.inner()), socket, cancelled));
    ready.await.map_err(|_| "盒子录音通道已关闭。".to_string())??;
    Ok(true)
}

fn stop_classroom_microphone(control: &Arc<Control>, id: Option<uuid::Uuid>) -> Result<(), String> {
    let mut link = control.box_link.lock().unwrap();
    if !link
        .audio
        .microphone
        .as_ref()
        .is_some_and(|mic| id.is_none_or(|id| mic.id == id))
    {
        return Ok(());
    }
    link.audio.microphone.take();
    let result = link.audio.send(&link.socket, operation_message("pcm_stop", json!({})));
    link.audio.cancel(None);
    result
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
                        .unwrap_or("请先在 Bumi 控制窗口连接视频语音盒子。"),
                ));
            }
            if link.audio.phase != Phase::Idle {
                return Ok(read_aloud_reply(
                    "unavailable",
                    "请先结束当前盒子音频操作。",
                ));
            }
            Ok(read_aloud_reply("ready", "视频语音盒子已连接。"))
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
                .unwrap_or("请先在 Bumi 控制窗口连接视频语音盒子。"),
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
    let (input, mut chunks) = mpsc::channel(READ_ALOUD_QUEUE_CHUNKS);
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
        let outcome = play_read_aloud_stream(&worker, &socket, &mut chunks, &mut cancelled).await;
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
    let pcm = pcm_bytes(samples, READ_ALOUD_CHUNK_SAMPLES)?;
    let (accepted, queued) = oneshot::channel();
    let queue_full = {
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
            .try_send(ReadAloudChunk { pcm, accepted })
            .map_err(|_| "机器人朗读音频通道暂时不可用。".to_string())?;
        stream.samples += length;
        stream.input_ended = length % (PCM_FRAME / 2) != 0;
        stream.input.capacity() == 0
    };
    // Let IPC fill the queue while the worker paces earlier frames. Once full,
    // return credit when the worker takes this chunk.
    if queue_full && queued.await.is_err() {
        return Ok(read_aloud_reply("failed", "机器人朗读音频发送已中断。"));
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

async fn play_read_aloud_stream(
    control: &Arc<Control>,
    socket: &Option<mpsc::Sender<Message>>,
    chunks: &mut mpsc::Receiver<ReadAloudChunk>,
    cancelled: &mut watch::Receiver<()>,
) -> Result<(), String> {
    let sender = socket.as_ref().ok_or("请先连接视频语音盒子。")?;
    let mut index = 0;
    let mut next_frame = Instant::now();
    let mut prebuffer = Vec::with_capacity(READ_ALOUD_PREBUFFER_BYTES);
    let mut prebuffer_deadline = None;
    let mut input_closed = false;
    loop {
        let chunk = tokio::select! {
            biased;
            _ = cancelled.changed() => return Ok(()),
            chunk = timeout(
                prebuffer_deadline.map_or(READ_ALOUD_STREAM_IDLE, |deadline: Instant| {
                    deadline.saturating_duration_since(Instant::now())
                }),
                chunks.recv(),
            ) => chunk,
        };
        let pcm = match chunk {
            Ok(Some(ReadAloudChunk { pcm, accepted })) => {
                // Release the producer before pacing this chunk so the next IPC
                // call can fill the bounded queue while these frames are playing.
                let _ = accepted.send(());
                if index != 0 {
                    pcm
                } else {
                    prebuffer.extend_from_slice(&pcm);
                    if prebuffer.len() < READ_ALOUD_PREBUFFER_BYTES {
                        prebuffer_deadline
                            .get_or_insert_with(|| Instant::now() + READ_ALOUD_PREBUFFER_WAIT);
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
            Err(_) => return Err("等待机器人朗读音频超时。".into()),
        };
        prebuffer_deadline = None;
        let sent = timeout(
            READ_ALOUD_SEND_TIMEOUT,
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
        .map_err(|_| "发送机器人朗读音频超时。")??;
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
    stop_read_aloud(control, None);
    let _ = stop_classroom_microphone(control, None);
}

impl Session {
    fn emit(&self, event: AudioEvent) {
        let _ = self.events.send(event);
    }

    fn state(&mut self, phase: Phase, message: Option<String>) {
        self.phase = phase;
        self.emit(AudioEvent::State { phase, message });
    }

    pub(super) fn cancel(&mut self, message: Option<String>) {
        if let Some(mut mic) = self.microphone.take() {
            let error = message.clone().unwrap_or_else(|| "盒子麦克风已断开。".into());
            if let Some(ready) = mic.ready.take() {
                let _ = ready.send(Err(error));
            } else {
                let _ = mic.events.send(MicrophoneEvent::Error { error });
            }
        }
        if let Some(playback) = self.read_aloud.take() {
            let _ = playback.completed.send(read_aloud_reply(
                if playback.failed { "failed" } else { "stopped" },
                message.clone().unwrap_or_else(|| "朗读已停止。".into()),
            ));
        }
        self.operation = None;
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
    }

    pub(super) fn fail_read_aloud(&mut self, message: impl Into<String>) {
        if let Some(playback) = self.read_aloud.take() {
            let _ = playback.completed.send(read_aloud_reply("failed", message));
        }
    }

    fn send(&self, socket: &Option<mpsc::Sender<Message>>, message: Value) -> Result<(), String> {
        socket
            .as_ref()
            .ok_or("请先连接视频语音盒子。")?
            .try_send(Message::Text(message.to_string()))
            .map_err(|_| "盒子音频通道暂时不可用，请重新连接。".into())
    }
}

impl super::Link {
    pub(super) fn stop_console_audio(&mut self) {
        self.audio.events = Channel::new(|_| Ok(()));
        if self.audio.read_aloud.is_some() {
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
                if let Some(ready) = mic.ready.take() {
                    let _ = ready.send(Ok(()));
                }
                link.audio.deadline = Some(Instant::now() + ACK_TIMEOUT);
            }
            link.audio.state(Phase::Capturing, Some("正在收音…".into()));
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
                if let Some(playback) = link.audio.read_aloud.as_mut() {
                    playback.failed = true;
                }
                link.audio
                    .cancel(Some("盒子提前结束了朗读，请检查连接后重试。".into()));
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
                link.audio.emit(AudioEvent::State {
                    phase: link.audio.phase,
                    message: Some(message),
                });
            } else if link.audio.phase == Phase::Idle {
                link.audio.emit(AudioEvent::State {
                    phase: Phase::Idle,
                    message: Some(message),
                });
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
    if let Some(mic) = link.audio.microphone.as_mut() {
        if payload.is_empty() {
            return;
        }
        if payload.len() > rate as usize * 2 {
            drop(link);
            stop_after_error(control, None, "盒子音频块过大。".into());
            return;
        }
        let samples = mic.resample(payload, rate);
        if !samples.is_empty() && mic.events.send(MicrophoneEvent::Audio { samples }).is_err() {
            drop(link);
            stop_after_error(control, None, "课堂录音通道已关闭。".into());
            return;
        }
        link.audio.deadline = Some(Instant::now() + ACK_TIMEOUT);
    } else {
        link.audio.pcm.extend_from_slice(payload);
    }
}

fn finish_recording(link: &mut super::Link) {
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
    Record {
        enabled: bool,
    },
    Play {
        live: bool,
        #[serde(default)]
        samples: Vec<i16>,
    },
    Send {
        samples: Vec<i16>,
    },
    Stop,
    Volume {
        percent: u8,
    },
}

#[tauri::command]
pub(in crate::app) async fn bumi_box_audio(
    window: WebviewWindow,
    control: tauri::State<'_, Arc<Control>>,
    request: Request,
    events: Channel<AudioEvent>,
) -> Result<(), String> {
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err("只能在 Bumi 控制窗口使用盒子音频。".into());
    }
    if matches!(
        request,
        Request::Start
            | Request::Record { enabled: true, .. }
            | Request::Play { .. }
            | Request::Volume { .. }
    ) {
        crate::app::membership::require(window.app_handle())?;
    }
    match request {
        Request::Start => {
            let mut link = control.box_link.lock().unwrap();
            if link.connected.is_none() || link.socket.is_none() {
                return Err("请先连接视频语音盒子。".into());
            }
            link.audio.events = events;
            let phase = link.audio.phase;
            link.audio.emit(AudioEvent::State {
                phase,
                message: None,
            });
            if let Some(volume) = link.connected.as_ref().and_then(|device| device.volume) {
                link.audio.emit(AudioEvent::Volume { percent: volume });
            }
            Ok(())
        }
        Request::Record { enabled } => {
            let (socket, cancelled) = {
                let mut link = control.box_link.lock().unwrap();
                if link.connected.is_none() || link.socket.is_none() {
                    return Err("请先连接视频语音盒子。".into());
                }
                if enabled {
                    begin_recording(&mut link)?
                } else {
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
                    return Ok(());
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
            let (mut cancelled, socket) = {
                let mut link = control.box_link.lock().unwrap();
                if link.connected.is_none() || link.socket.is_none() {
                    return Err("请先连接视频语音盒子。".into());
                }
                if link.audio.phase != Phase::Idle {
                    return Err("请先结束当前盒子音频操作。".into());
                }
                link.audio
                    .send(&link.socket, operation_message("pcm_play_start", json!({})))?;
                let (stop, cancelled) = watch::channel(());
                link.audio.operation = Some(stop);
                link.audio.live_frames = 0;
                link.audio.state(
                    if live { Phase::Live } else { Phase::Playing },
                    Some(
                        if live {
                            "盒子正在播放电脑麦克风音频…"
                        } else {
                            "盒子正在播放…"
                        }
                        .into(),
                    ),
                );
                (cancelled, link.socket.clone())
            };
            let control = Arc::clone(control.inner());
            let live_input = {
                let mut link = control.box_link.lock().unwrap();
                if !link.owns_audio(&cancelled) {
                    return Err("音频操作已停止。".into());
                }
                if live {
                    let (input, receive) = mpsc::channel(4);
                    link.audio.live_input = Some(input.clone());
                    let worker_control = Arc::clone(&control);
                    let worker_socket = socket.clone();
                    let worker_cancelled = cancelled.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = play_live(
                            &worker_control,
                            worker_socket,
                            receive,
                            worker_cancelled.clone(),
                        )
                        .await
                        {
                            stop_after_error(&worker_control, Some(&worker_cancelled), error);
                        }
                    });
                    Some(input)
                } else {
                    None
                }
            };
            if live_input.is_none() {
                tauri::async_runtime::spawn(async move {
                    let outcome = play_file(&control, &socket, pcm, &mut cancelled, false).await;
                    // A pending sender must not keep a disconnected link's monitor alive.
                    drop(socket);
                    if let Err(error) = outcome {
                        stop_after_error(&control, Some(&cancelled), error);
                    }
                });
            }
            Ok(())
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
            let mut link = control.box_link.lock().unwrap();
            if link.audio.read_aloud.is_some() || link.audio.microphone.is_some() {
                return Ok(());
            }
            let op = stop_operation(link.audio.phase);
            link.audio.cancel(Some("音频操作已停止。".into()));
            if let Some(op) = op {
                link.audio
                    .send(&link.socket, operation_message(op, json!({})))?;
            }
            Ok(())
        }
        Request::Volume { percent } => set_volume(control.inner(), percent).await,
    }
}

fn begin_recording(
    link: &mut super::Link,
) -> Result<(Option<mpsc::Sender<Message>>, watch::Receiver<()>), String> {
    if link.audio.phase != Phase::Idle {
        return Err("请先结束当前盒子音频操作。".into());
    }
    let (stop, cancelled) = watch::channel(());
    link.audio.operation = Some(stop);
    link.audio.pcm.clear();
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
            return Err("请先连接视频语音盒子。".into());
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
    let sender = socket.as_ref().ok_or("请先连接视频语音盒子。")?;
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
    let frame_duration = Duration::from_millis(20);
    let now = Instant::now();
    if now.saturating_duration_since(*next_frame) >= frame_duration {
        *next_frame = now;
    }
    for frame in pcm.chunks(PCM_FRAME) {
        if cancelled.has_changed().unwrap_or(true) {
            return Ok(false);
        }
        {
            let link = control.box_link.lock().unwrap();
            if !link.owns_audio(cancelled) {
                return Ok(false);
            }
        }
        let message = Message::Binary(pack_frame(frame, *index as u16, (*index * 20) as u32, 0x06));
        tokio::select! {
            _ = cancelled.changed() => return Ok(false),
            result = sender.send(message) =>
                result.map_err(|_| "播放失败，请重新连接盒子。".to_string())?,
        }
        // Only AI read-aloud sessions count, never playback of a recorded file.
        #[cfg(any(target_os = "macos", windows))]
        if *index == 0 && control.box_link.lock().unwrap().audio.read_aloud.is_some() {
            super::super::conversation_motion::box_started(control, cancelled.clone());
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
        *index += 1;
        *next_frame += frame_duration;
        tokio::select! {
            _ = cancelled.changed() => return Ok(false),
            _ = sleep_until(*next_frame) => {}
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
        if link.audio.read_aloud.is_some() {
            // Input completion and playback completion share this operation name.
            // Only a receipt after the last PCM frame can finish this sentence.
            link.audio.deadline = Some(Instant::now() + RESULT_TIMEOUT);
            true
        } else {
            link.audio.cancel(Some("盒子播放完成。".into()));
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
                if let Some(playback) = link.audio.read_aloud.as_mut() {
                    playback.failed = true;
                }
                link.audio
                    .cancel(Some("等待盒子朗读完成回执超时，请检查固件后重试。".into()));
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
    let sender = socket.as_ref().ok_or("请先连接视频语音盒子。")?;
    let mut index = 0_u64;
    loop {
        let samples = tokio::select! {
            _ = cancelled.changed() => return Ok(()),
            samples = input.recv() => match samples {
                Some(samples) => samples,
                None => return Ok(()),
            },
        };
        let started = Instant::now();
        for (block, frame) in pcm_bytes(samples, MAX_LIVE_FRAME)?
            .chunks(PCM_FRAME)
            .enumerate()
        {
            {
                let link = control.box_link.lock().unwrap();
                if !link.owns_audio(&cancelled) {
                    return Ok(());
                }
            }

            let message =
                Message::Binary(pack_frame(frame, index as u16, (index * 20) as u32, 0x06));
            tokio::select! {
                _ = cancelled.changed() => return Ok(()),
                result = sender.send(message) =>
                    result.map_err(|_| "播放失败，请重新连接盒子。".to_string())?,
            }
            index += 1;
            tokio::select! {
                _ = cancelled.changed() => return Ok(()),
                _ = sleep_until(started + Duration::from_millis((block as u64 + 1) * 20)) => {}
            }
        }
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
    write_wav(&path, &wav).map_err(|e| format!("无法保存盒子录音：{e}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests;
