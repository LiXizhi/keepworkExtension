use super::{trusted_page, Control};
use base64::{engine::general_purpose::STANDARD, Engine};
#[cfg(test)]
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fs,
    io::Write,
    path::Path,
    sync::Arc,
    time::Duration,
};
use tauri::{ipc::Channel, Manager, WebviewWindow};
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
const MAX_RECORDING: usize = 16_000 * 2 * RECORD_SECONDS + 44;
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
        ReadAloudRequest::Play { samples, .. } => {
            play_read_aloud(control.inner(), session_id, samples).await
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
        let outcome = play_file(&worker, &socket, pcm, &mut cancelled).await;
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

pub(in crate::app) fn invalidate_read_aloud(control: &Arc<Control>) {
    stop_read_aloud(control, None);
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
    link.audio.pcm.extend_from_slice(payload);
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

fn resample_to_16k(raw: &[u8], rate: u32) -> Vec<u8> {
    if rate == 16_000 {
        return raw.to_vec();
    }
    let input = samples(raw);
    if input.is_empty() {
        return Vec::new();
    }
    let output_len = (input.len() as u64 * 16_000 / rate as u64) as usize;
    let mut output = Vec::with_capacity(output_len * 2);
    for index in 0..output_len {
        let position = index as f64 * (input.len() - 1) as f64 / (output_len - 1).max(1) as f64;
        let left = position.floor() as usize;
        let right = (left + 1).min(input.len() - 1);
        let fraction = position - left as f64;
        let value = input[left] as f64 * (1.0 - fraction) + input[right] as f64 * fraction;
        output.extend_from_slice(&(value.round() as i16).to_le_bytes());
    }
    output
}

fn make_wav(raw: Vec<u8>, rate: u32) -> AudioEvent {
    let pcm = enhance(&resample_to_16k(&raw, rate));
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&16_000_u32.to_le_bytes());
    wav.extend_from_slice(&32_000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    AudioEvent::Recording {
        wav: STANDARD.encode(wav),
        seconds: pcm.len() as f64 / 32_000.0,
    }
}

fn samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|value| i16::from_le_bytes([value[0], value[1]]))
        .collect()
}

/// Match the demo's trim, high-pass filter and bounded normalization gain.
fn enhance(raw: &[u8]) -> Vec<u8> {
    let mut input = samples(raw);
    if input.len() > 12_800 {
        input.drain(..6_400);
    }
    if input.len() < 1_600 {
        return raw.to_vec();
    }
    let mean = input.iter().map(|value| *value as f64).sum::<f64>() / input.len() as f64;
    let alpha = 1.0 / (1.0 + 2.0 * std::f64::consts::PI * 100.0 / 16_000.0);
    let mut previous_input = 0.0;
    let mut previous_output = 0.0;
    let mut peak = 0.0_f64;
    let mut output = Vec::with_capacity(input.len());
    for sample in input {
        let value = sample as f64 - mean;
        previous_output = alpha * (previous_output + value - previous_input);
        previous_input = value;
        peak = peak.max(previous_output.abs());
        output.push(previous_output);
    }
    let scale = (0.7079 * 32_767.0 / peak.max(1.0)).min(15.8489);
    output
        .into_iter()
        .flat_map(|value| ((value * scale).round().clamp(-32_768.0, 32_767.0) as i16).to_le_bytes())
        .collect()
}

fn pack_frame(payload: &[u8], sequence: u16, timestamp: u32, kind: u8) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 8);
    frame.extend_from_slice(&[1, kind]);
    frame.extend_from_slice(&sequence.to_le_bytes());
    frame.extend_from_slice(&timestamp.to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

fn pcm_bytes(samples: Vec<i16>, maximum: usize) -> Result<Vec<u8>, String> {
    if samples.is_empty() || samples.len() > maximum {
        return Err("盒子音频数据无效或超出大小限制。".into());
    }
    Ok(samples.into_iter().flat_map(i16::to_le_bytes).collect())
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
                    (link.socket.clone(), cancelled)
                } else {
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
                    let outcome = play_file(&control, &socket, pcm, &mut cancelled).await;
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
            if link.audio.read_aloud.is_some() {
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
                link.audio.emit(AudioEvent::Progress { seconds });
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
) -> Result<(), String> {
    let sender = socket.as_ref().ok_or("请先连接视频语音盒子。")?;
    if send_playback_frames(
        control,
        sender,
        &pcm,
        cancelled,
        &mut 0,
        &mut Instant::now(),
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

fn decode_wav(data: &str) -> Result<Vec<u8>, String> {
    if data.len() > MAX_RECORDING.div_ceil(3) * 4 {
        return Err("盒子录音超过大小限制。".into());
    }
    let bytes = STANDARD.decode(data).map_err(|_| "盒子录音数据无效。")?;
    if bytes.len() < 48
        || bytes.len() > MAX_RECORDING
        || &bytes[..4] != b"RIFF"
        || &bytes[8..12] != b"WAVE"
        || &bytes[12..16] != b"fmt "
        || &bytes[36..40] != b"data"
        || u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize != bytes.len() - 8
        || u32::from_le_bytes(bytes[16..20].try_into().unwrap()) != 16
        || u16::from_le_bytes(bytes[20..22].try_into().unwrap()) != 1
        || u16::from_le_bytes(bytes[22..24].try_into().unwrap()) != 1
        || u32::from_le_bytes(bytes[24..28].try_into().unwrap()) != 16_000
        || u32::from_le_bytes(bytes[28..32].try_into().unwrap()) != 32_000
        || u16::from_le_bytes(bytes[32..34].try_into().unwrap()) != 2
        || u16::from_le_bytes(bytes[34..36].try_into().unwrap()) != 16
        || u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize != bytes.len() - 44
    {
        return Err("请保存由盒子收音生成的 16 kHz 单声道 WAV。".into());
    }
    Ok(bytes)
}

fn write_wav(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_file_name(format!(".keepwork-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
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
                async move { play_file(&worker, &Some(sender), pcm, &mut cancelled).await },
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
        let reply = play_read_aloud(&control, uuid::Uuid::new_v4(), samples).await.unwrap();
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
            play_file(&worker, &Some(sender), vec![0; 640], &mut cancelled).await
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
            play_file(&worker, &Some(sender), vec![0; 640], &mut cancelled).await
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
            play_file(&worker, &Some(sender), vec![0; 1280], &mut cancelled).await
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
}
