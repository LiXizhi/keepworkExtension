//! Shared Keepwork Doubao S2S 3.0 Pro realtime voice protocol engine & Mac tool router.
//!
//! Zero external dependencies beyond `serde_json` so it links cleanly into both
//! iOS (`libaichat_rust_lib.a`) and Android (`libkeepwork_mobile.so`).

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::ffi::{c_char, c_int, CStr, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealtimeState {
    Idle,
    Starting,
    Listening,
    Thinking,
    Speaking,
    Interrupted,
    Paused,
    Ended,
    Failed,
}

impl RealtimeState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Starting => "starting",
            Self::Listening => "listening",
            Self::Thinking => "thinking",
            Self::Speaking => "speaking",
            Self::Interrupted => "interrupted",
            Self::Paused => "paused",
            Self::Ended => "ended",
            Self::Failed => "failed",
        }
    }
}

pub struct RealtimeSession {
    protocol: String,
    model: String,
    voice: String,
    instructions: String,
    enable_mac_tools: bool,
    state: RealtimeState,
    client_create_sent: bool,
    history_restored: bool,
    muted: bool,
    playback_generation: u64,
    active_audio_generation: Option<u64>,
    round_id: u64,
    current_user_item_id: String,
    current_user_text: String,
    current_ai_text: String,
    seen_tool_calls: HashSet<String>,
    pending_mutating_tool_calls: HashSet<String>,
    pending_context_turns: Vec<(String, String)>,
    idle_silence_warn_ms: Option<u64>,
    idle_silence_pause_ms: Option<u64>,
    max_session_ms: Option<u64>,
    session_started_ms: Option<u64>,
    last_activity_ms: Option<u64>,
    silence_warned: bool,
    session_limit_warned: bool,
}

impl RealtimeSession {
    pub fn from_config(cfg: &Value) -> Self {
        let protocol = cfg
            .get("protocol")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("doubao-s2s3")
            .to_string();
        let model = cfg
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("1.2.6.1")
            .to_string();
        let voice = cfg
            .get("voice")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("zh_female_vv_jupiter_bigtts")
            .to_string();
        let instructions = cfg
            .get("instructions")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("你是白饭军团的实时语音伙伴，用自然简洁的中文回复用户。当用户要求操控或查看他的 Mac 电脑应用、界面、截图或派发编程任务时，请调用对应的 Mac 工具。")
            .replace('\\', "/");
        let enable_mac_tools = cfg
            .get("enableMacTools")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let warn_secs = cfg
            .get("idleSilenceWarnSecs")
            .and_then(Value::as_u64)
            .unwrap_or(120);
        let pause_secs = cfg
            .get("idleSilencePauseSecs")
            .and_then(Value::as_u64)
            .unwrap_or(180);
        let idle_silence_warn_ms = (warn_secs > 0).then_some(warn_secs.saturating_mul(1000));
        let idle_silence_pause_ms = (pause_secs > 0).then(|| {
            let effective = if warn_secs > 0 {
                pause_secs.max(warn_secs.saturating_add(1))
            } else {
                pause_secs
            };
            effective.saturating_mul(1000)
        });
        let max_session_mins = cfg
            .get("maxSessionMins")
            .and_then(Value::as_u64)
            .unwrap_or(30);
        let max_session_ms =
            (max_session_mins > 0).then_some(max_session_mins.saturating_mul(60_000));
        let started_at_ms = cfg.get("startedAtMs").and_then(Value::as_u64);
        let mut pending_context_turns = Vec::new();
        if let Some(arr) = cfg.get("contextTurns").and_then(Value::as_array) {
            let mut i = 0;
            while i + 1 < arr.len() {
                let u = arr[i]
                    .get("content")
                    .or_else(|| arr[i].get("Content"))
                    .and_then(Value::as_str);
                let a = arr[i + 1]
                    .get("content")
                    .or_else(|| arr[i + 1].get("Content"))
                    .and_then(Value::as_str);
                if let (Some(ut), Some(at)) = (u, a) {
                    if !ut.is_empty() && !at.is_empty() {
                        pending_context_turns.push((ut.to_string(), at.to_string()));
                    }
                }
                i += 2;
            }
        }
        Self {
            protocol,
            model,
            voice,
            instructions,
            enable_mac_tools,
            state: RealtimeState::Idle,
            client_create_sent: false,
            history_restored: false,
            muted: false,
            playback_generation: 0,
            active_audio_generation: None,
            round_id: 1,
            current_user_item_id: String::new(),
            current_user_text: String::new(),
            current_ai_text: String::new(),
            seen_tool_calls: HashSet::new(),
            pending_mutating_tool_calls: HashSet::new(),
            pending_context_turns,
            idle_silence_warn_ms,
            idle_silence_pause_ms,
            max_session_ms,
            session_started_ms: started_at_ms,
            last_activity_ms: started_at_ms,
            silence_warned: false,
            session_limit_warned: false,
        }
    }

    fn mark_activity(&mut self, now_ms: Option<u64>) {
        self.last_activity_ms = now_ms;
        self.silence_warned = false;
    }

    pub fn mac_tool_definitions() -> Vec<Value> {
        vec![
            json!({
                "type": "function",
                "name": "mac_control",
                "description": "操控用户已配对的 Mac 电脑：查看或打开应用(mac_apps)、读取或点击界面控件(mac_ui)、截取屏幕或执行点击/滚动/打字/快捷键(computer_use)。只读和白名单应用导航会立即执行，写入类操作会自动推送审批卡片给手机端确认。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "tool": {
                            "type": "string",
                            "enum": ["mac_apps", "mac_ui", "computer_use"],
                            "description": "目标控制层：优先使用 mac_apps 和 mac_ui，必要时用 computer_use"
                        },
                        "action": {
                            "type": "string",
                            "description": "具体动作，如 list_running_apps / open_app / focus_app / run_shortcut / snapshot_tree / press_element / set_value / screenshot / click / right_click / scroll / type / key"
                        },
                        "app": { "type": "string", "description": "Mac 应用名称或 Bundle ID，例如 Safari / 备忘录 / 微信" },
                        "id": { "type": "string", "description": "mac_ui 返回的控件路径 ID，例如 0.2.1" },
                        "text": { "type": "string", "description": "要输入的文本内容" },
                        "value": { "type": "string", "description": "要写入控件的文本值" },
                        "key": { "type": "string", "description": "按键名称，如 enter / tab / c / v / k" },
                        "modifiers": { "type": "array", "items": { "type": "string" }, "description": "修饰键，如 cmd / shift / ctrl / alt" },
                        "x": { "type": "number", "description": "屏幕逻辑横坐标" },
                        "y": { "type": "number", "description": "屏幕逻辑纵坐标" },
                        "dy": { "type": "number", "description": "垂直滚动像素（负值向下）" },
                        "name": { "type": "string", "description": "macOS 快捷指令名称" }
                    },
                    "required": ["tool", "action"]
                }
            }),
            json!({
                "type": "function",
                "name": "mac_agent_task",
                "description": "将复杂编码、文件整理、命令行测试等任务派发给 Mac 上已配对的 AI Agent CLI（如 Codex / Claude Code / Antigravity）。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "prompt": { "type": "string", "description": "清晰的自然语言任务指令" },
                        "workspaceId": { "type": "string", "description": "可选工作区 ID" }
                    },
                    "required": ["prompt"]
                }
            }),
        ]
    }

    pub fn should_send_uplink(&self) -> bool {
        self.history_restored
            && !self.muted
            && !matches!(
                self.state,
                RealtimeState::Idle
                    | RealtimeState::Starting
                    | RealtimeState::Paused
                    | RealtimeState::Ended
                    | RealtimeState::Failed
            )
    }

    fn build_session_create(&self) -> Value {
        let tools = if self.enable_mac_tools {
            Self::mac_tool_definitions()
        } else {
            Vec::new()
        };
        json!({
            "type": "session.create",
            "session": {
                "model": self.model,
                "instructions": self.instructions,
                "audio": {
                    "input": {
                        "format": {
                            "type": "pcm",
                            "sample_rate": 16000
                        }
                    },
                    "output": {
                        "format": {
                            "type": "pcm",
                            "sample_rate": 24000
                        },
                        "voice": self.voice
                    }
                },
                "tools": tools
            }
        })
    }

    fn envelope(&self, tx: Vec<Value>, actions: Vec<Value>) -> Value {
        json!({
            "protocol": self.protocol,
            "state": self.state.as_str(),
            "muted": self.muted,
            "playbackGeneration": self.playback_generation,
            "roundId": self.round_id,
            "shouldSendUplink": self.should_send_uplink(),
            "tx": tx,
            "actions": actions,
        })
    }

    pub fn feed_server_json(&mut self, msg: &Value) -> Value {
        let mut tx: Vec<Value> = Vec::new();
        let mut actions: Vec<Value> = Vec::new();
        let msg_type = msg.get("type").and_then(Value::as_str).unwrap_or("");

        match msg_type {
            "gateway.ready" => {
                let client_init = msg
                    .get("client_session_init")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                if client_init && !self.client_create_sent && !self.history_restored {
                    self.client_create_sent = true;
                    self.state = RealtimeState::Starting;
                    tx.push(self.build_session_create());
                }
            }
            "session.created" | "session.updated" => {
                if !self.history_restored {
                    for (user_text, assistant_text) in self.pending_context_turns.drain(..) {
                        tx.push(json!({
                            "type": "conversation.item.create",
                            "items": [
                                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": user_text }] },
                                { "type": "message", "role": "assistant", "content": [{ "type": "input_text", "text": assistant_text }] }
                            ]
                        }));
                    }
                    if self.muted {
                        tx.push(json!({ "type": "input_audio_mute.commit" }));
                    }
                    self.history_restored = true;
                    self.state = RealtimeState::Listening;
                    actions.push(json!({ "type": "session_ready" }));
                }
            }
            "conversation.item.input_audio_transcription.started" => {
                self.current_user_item_id = msg
                    .get("item_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                self.current_user_text.clear();
            }
            "conversation.item.input_audio_transcription.delta" => {
                self.mark_activity(None);
                let item_id = msg.get("item_id").and_then(Value::as_str).unwrap_or("");
                if item_id != self.current_user_item_id {
                    self.current_user_item_id = item_id.to_string();
                    self.current_user_text.clear();
                }
                if let Some(delta) = msg
                    .get("delta")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.current_user_text = delta.to_string();
                    actions.push(json!({
                        "type": "subtitle",
                        "isUser": true,
                        "definite": false,
                        "roundId": self.round_id,
                        "text": self.current_user_text,
                    }));
                }
            }
            "conversation.item.input_audio_transcription.completed" => {
                self.mark_activity(None);
                let final_text = msg
                    .get("text")
                    .or_else(|| msg.get("transcript"))
                    .and_then(Value::as_str)
                    .unwrap_or(&self.current_user_text)
                    .to_string();
                if !final_text.is_empty() {
                    actions.push(json!({
                        "type": "subtitle",
                        "isUser": true,
                        "definite": true,
                        "roundId": self.round_id,
                        "text": final_text,
                    }));
                }
                self.current_user_text.clear();
                self.current_user_item_id.clear();
                if self.state == RealtimeState::Listening {
                    self.state = RealtimeState::Thinking;
                }
            }
            "conversation.item.created" => {
                if msg.pointer("/item/role").and_then(Value::as_str) == Some("user") {
                    let text = msg
                        .pointer("/item/content")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|c| {
                                    c.get("transcript")
                                        .or_else(|| c.get("text"))
                                        .and_then(Value::as_str)
                                })
                                .collect::<Vec<_>>()
                                .join("")
                        })
                        .unwrap_or_default();
                    if !text.is_empty() {
                        actions.push(json!({
                            "type": "subtitle",
                            "isUser": true,
                            "definite": true,
                            "roundId": self.round_id,
                            "text": text,
                        }));
                    }
                }
            }
            "response.output_text.delta" => {
                if let Some(delta) = msg.get("delta").and_then(Value::as_str) {
                    self.current_ai_text.push_str(delta);
                    actions.push(json!({
                        "type": "subtitle",
                        "isUser": false,
                        "definite": false,
                        "roundId": self.round_id,
                        "text": self.current_ai_text,
                    }));
                }
            }
            "response.output_text.done" => {
                if let Some(text) = msg.get("text").and_then(Value::as_str) {
                    self.current_ai_text = text.to_string();
                }
            }
            "response.output_audio.started" => {
                self.mark_activity(None);
                self.playback_generation += 1;
                self.active_audio_generation = Some(self.playback_generation);
                self.state = RealtimeState::Speaking;
                actions.push(json!({
                    "type": "stop_and_flush_playback",
                    "generation": self.playback_generation,
                }));
            }
            "response.output_audio.delta" => {
                // Fence stale late audio chunks arriving after barge-in/cancel.
                if let Some(active_gen) = self.active_audio_generation {
                    if active_gen == self.playback_generation {
                        if let Some(delta) = msg
                            .get("delta")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            actions.push(json!({
                                "type": "audio_pcm24k_b64",
                                "generation": active_gen,
                                "delta": delta,
                            }));
                        }
                    }
                }
            }
            "response.output_audio.done" => {
                self.mark_activity(None);
                if !self.current_ai_text.is_empty() {
                    actions.push(json!({
                        "type": "subtitle",
                        "isUser": false,
                        "definite": true,
                        "roundId": self.round_id,
                        "text": self.current_ai_text,
                    }));
                }
                let completed_round = self.round_id;
                self.round_id += 1;
                self.current_ai_text.clear();
                self.active_audio_generation = None;
                if self.state == RealtimeState::Speaking {
                    self.state = RealtimeState::Listening;
                }
                actions.push(json!({
                    "type": "playback_done",
                    "roundId": completed_round,
                }));
            }
            "response.canceled" => {
                self.playback_generation += 1;
                self.active_audio_generation = None;
                self.current_ai_text.clear();
                self.state = RealtimeState::Interrupted;
                actions.push(json!({
                    "type": "stop_and_flush_playback",
                    "generation": self.playback_generation,
                    "reason": "server_canceled",
                }));
            }
            "response.function_call_arguments.done" => {
                self.mark_activity(None);
                if let Some(items) = msg.get("items").and_then(Value::as_array) {
                    for item in items {
                        let call_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if call_id.is_empty()
                            || name.is_empty()
                            || self.seen_tool_calls.contains(call_id)
                        {
                            continue;
                        }
                        self.seen_tool_calls.insert(call_id.to_string());
                        if matches!(
                            name,
                            "mac_control"
                                | "mac_agent_task"
                                | "dispatch_coding_agent"
                                | "mac_apps"
                                | "mac_ui"
                                | "computer_use"
                        ) {
                            self.pending_mutating_tool_calls.insert(call_id.to_string());
                        }
                        let parsed_args = match item.get("arguments") {
                            Some(Value::String(raw)) => {
                                serde_json::from_str::<Value>(raw).unwrap_or_else(|_| json!({}))
                            }
                            Some(obj @ Value::Object(_)) => obj.clone(),
                            _ => json!({}),
                        };
                        actions.push(json!({
                            "type": "mac_tool_call",
                            "call_id": call_id,
                            "name": name,
                            "arguments": parsed_args,
                        }));
                    }
                }
            }
            "error" => {
                let message = msg
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .or_else(|| msg.get("message").and_then(Value::as_str))
                    .unwrap_or("豆包实时语音服务返回错误");
                let code = msg.pointer("/error/code").cloned().unwrap_or(Value::Null);
                actions.push(json!({
                    "type": "error",
                    "message": message,
                    "code": code,
                }));
            }
            _ => {}
        }

        self.envelope(tx, actions)
    }

    pub fn feed_local_event(&mut self, event: &Value) -> Value {
        let mut tx: Vec<Value> = Vec::new();
        let mut actions: Vec<Value> = Vec::new();
        let event_type = event.get("type").and_then(Value::as_str).unwrap_or("");

        match event_type {
            "local_barge_in" => {
                // Spoken interruption during playback: immediately invalidate active generation,
                // flush local playback buffer, and notify gateway to cancel superseded generation.
                self.playback_generation += 1;
                self.active_audio_generation = None;
                self.current_ai_text.clear();
                self.state = RealtimeState::Interrupted;
                actions.push(json!({
                    "type": "stop_and_flush_playback",
                    "generation": self.playback_generation,
                    "reason": "local_barge_in",
                }));
                tx.push(json!({ "type": "response.cancel" }));
            }
            "set_muted" => {
                let next_muted = event.get("muted").and_then(Value::as_bool).unwrap_or(false);
                if next_muted != self.muted {
                    self.muted = next_muted;
                    if self.history_restored {
                        tx.push(json!({
                            "type": if next_muted { "input_audio_mute.commit" } else { "input_audio_unmute.commit" }
                        }));
                    }
                }
            }
            "send_text" => {
                if let Some(text) = event
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.mark_activity(event.get("nowMs").and_then(Value::as_u64));
                    self.state = RealtimeState::Thinking;
                    tx.push(json!({
                        "type": "speech_text_buffer.commit",
                        "text": text,
                    }));
                }
            }
            "tool_result" => {
                let call_id = event
                    .get("call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if !call_id.is_empty() {
                    self.pending_mutating_tool_calls.remove(call_id);
                    self.mark_activity(event.get("nowMs").and_then(Value::as_u64));
                    let result_str = match event.get("result") {
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                        None => "{}".to_string(),
                    };
                    tx.push(json!({
                        "type": "conversation.item.create",
                        "items": [
                            {
                                "call_id": call_id,
                                "role": "tool",
                                "content": [{ "type": "input_text", "text": result_str }]
                            }
                        ]
                    }));
                }
            }
            "voice_activity" => {
                if let Some(now_ms) = event.get("nowMs").and_then(Value::as_u64) {
                    if self.session_started_ms.is_none() {
                        self.session_started_ms = Some(now_ms);
                    }
                    self.mark_activity(Some(now_ms));
                } else {
                    self.mark_activity(None);
                }
            }
            "tick_idle" => {
                if let Some(now_ms) = event.get("nowMs").and_then(Value::as_u64) {
                    let active_session = self.history_restored
                        && !matches!(
                            self.state,
                            RealtimeState::Idle
                                | RealtimeState::Starting
                                | RealtimeState::Paused
                                | RealtimeState::Ended
                                | RealtimeState::Failed
                        );
                    if active_session {
                        let started = *self.session_started_ms.get_or_insert(now_ms);
                        let last_act = *self.last_activity_ms.get_or_insert(now_ms);
                        let elapsed_ms = now_ms.saturating_sub(started);
                        if let Some(max_ms) = self.max_session_ms {
                            if elapsed_ms >= max_ms {
                                self.playback_generation += 1;
                                self.active_audio_generation = None;
                                self.state = RealtimeState::Ended;
                                actions.push(json!({
                                    "type": "stop_and_flush_playback",
                                    "generation": self.playback_generation,
                                    "reason": "max_session_reached",
                                }));
                                actions.push(json!({
                                    "type": "session_limit_reached",
                                    "maxSessionMins": max_ms / 60_000,
                                }));
                                actions.push(json!({
                                    "type": "close_transport",
                                    "reason": "max_session_reached",
                                }));
                                return self.envelope(tx, actions);
                            }
                            let warn_at = max_ms.saturating_sub(60_000);
                            if elapsed_ms >= warn_at && !self.session_limit_warned {
                                self.session_limit_warned = true;
                                actions.push(json!({
                                    "type": "session_limit_warning",
                                    "remainingSecs": max_ms.saturating_sub(elapsed_ms) / 1000,
                                }));
                            }
                        }
                        if self.state == RealtimeState::Listening {
                            let idle_ms = now_ms.saturating_sub(last_act);
                            if let Some(pause_ms) = self.idle_silence_pause_ms {
                                if idle_ms >= pause_ms {
                                    self.playback_generation += 1;
                                    self.active_audio_generation = None;
                                    self.state = RealtimeState::Paused;
                                    actions.push(json!({
                                        "type": "stop_and_flush_playback",
                                        "generation": self.playback_generation,
                                        "reason": "idle_silence",
                                    }));
                                    actions.push(json!({ "type": "pause_capture" }));
                                    actions.push(json!({
                                        "type": "idle_silence_paused",
                                        "idleSecs": idle_ms / 1000,
                                    }));
                                    actions.push(json!({
                                        "type": "close_transport",
                                        "reason": "idle_silence",
                                    }));
                                    return self.envelope(tx, actions);
                                }
                            }
                            if let Some(warn_ms) = self.idle_silence_warn_ms {
                                if idle_ms >= warn_ms && !self.silence_warned {
                                    self.silence_warned = true;
                                    let pause_in = self
                                        .idle_silence_pause_ms
                                        .map(|p| p.saturating_sub(idle_ms) / 1000)
                                        .unwrap_or(0);
                                    actions.push(json!({
                                        "type": "idle_silence_warning",
                                        "idleSecs": idle_ms / 1000,
                                        "pauseInSecs": pause_in,
                                    }));
                                }
                            }
                        }
                    }
                }
            }
            "network_reconnected" => {
                // Reset transport handshake flags while preserving `seen_tool_calls`
                // so in-flight or previously seen write tools are NEVER replayed blindly.
                self.client_create_sent = false;
                self.history_restored = false;
                self.playback_generation += 1;
                self.active_audio_generation = None;
                self.state = RealtimeState::Starting;
                self.mark_activity(event.get("nowMs").and_then(Value::as_u64));
                if !self.pending_mutating_tool_calls.is_empty() {
                    let mut dropped: Vec<String> =
                        self.pending_mutating_tool_calls.drain().collect();
                    dropped.sort();
                    actions.push(json!({
                        "type": "reconnect_tool_guard",
                        "droppedCallIds": dropped,
                    }));
                }
            }
            "pause_interruption" => {
                // Phone call, competing recorder, or network loss: stop playback & capture,
                // require deliberate user resume (never silent auto-resume).
                self.playback_generation += 1;
                self.active_audio_generation = None;
                self.state = RealtimeState::Paused;
                actions.push(json!({
                    "type": "stop_and_flush_playback",
                    "generation": self.playback_generation,
                    "reason": event.get("reason").and_then(Value::as_str).unwrap_or("interrupted"),
                }));
                actions.push(json!({ "type": "pause_capture" }));
            }
            "resume_by_user" => {
                if self.state == RealtimeState::Paused && self.history_restored {
                    self.state = RealtimeState::Listening;
                    self.mark_activity(event.get("nowMs").and_then(Value::as_u64));
                    actions.push(json!({ "type": "resume_capture" }));
                }
            }
            "stop_by_user" => {
                self.playback_generation += 1;
                self.active_audio_generation = None;
                self.state = RealtimeState::Ended;
                actions.push(json!({
                    "type": "stop_and_flush_playback",
                    "generation": self.playback_generation,
                    "reason": "user_stopped",
                }));
                actions.push(json!({ "type": "close_transport" }));
            }
            _ => {}
        }

        self.envelope(tx, actions)
    }
}

fn sessions() -> &'static Mutex<BTreeMap<u64, RealtimeSession>> {
    static MAP: OnceLock<Mutex<BTreeMap<u64, RealtimeSession>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn next_handle_id() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

fn to_raw_c_json(val: &Value) -> *mut c_char {
    CString::new(val.to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// # Safety
/// `config_json` must be null or point to a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn kw_realtime_create(config_json: *const c_char) -> u64 {
    let cfg = if config_json.is_null() {
        json!({})
    } else {
        CStr::from_ptr(config_json)
            .to_str()
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .unwrap_or_else(|| json!({}))
    };
    let id = next_handle_id();
    if let Ok(mut guard) = sessions().lock() {
        guard.insert(id, RealtimeSession::from_config(&cfg));
        id
    } else {
        0
    }
}

/// # Safety
/// `server_json` must be null or point to a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn kw_realtime_feed_server_json(
    handle: u64,
    server_json: *const c_char,
) -> *mut c_char {
    if handle == 0 || server_json.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(raw) = CStr::from_ptr(server_json).to_str() else {
        return std::ptr::null_mut();
    };
    let Ok(msg) = serde_json::from_str::<Value>(raw) else {
        return std::ptr::null_mut();
    };
    let result = sessions()
        .lock()
        .ok()
        .and_then(|mut map| map.get_mut(&handle).map(|s| s.feed_server_json(&msg)));
    result.map_or(std::ptr::null_mut(), |v| to_raw_c_json(&v))
}

/// # Safety
/// `event_json` must be null or point to a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn kw_realtime_feed_local_event(
    handle: u64,
    event_json: *const c_char,
) -> *mut c_char {
    if handle == 0 || event_json.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(raw) = CStr::from_ptr(event_json).to_str() else {
        return std::ptr::null_mut();
    };
    let Ok(event) = serde_json::from_str::<Value>(raw) else {
        return std::ptr::null_mut();
    };
    let result = sessions()
        .lock()
        .ok()
        .and_then(|mut map| map.get_mut(&handle).map(|s| s.feed_local_event(&event)));
    result.map_or(std::ptr::null_mut(), |v| to_raw_c_json(&v))
}

#[no_mangle]
pub extern "C" fn kw_realtime_should_send_uplink(handle: u64) -> c_int {
    if handle == 0 {
        return 0;
    }
    let allowed = sessions()
        .lock()
        .ok()
        .and_then(|map| map.get(&handle).map(RealtimeSession::should_send_uplink))
        .unwrap_or(false);
    if allowed {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn kw_realtime_destroy(handle: u64) {
    if handle == 0 {
        return;
    }
    if let Ok(mut map) = sessions().lock() {
        map.remove(&handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_shared_realtime_voice_fixture_scenarios() {
        let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/ai-pet/fixtures/realtime-voice-scenarios.json");
        let raw = std::fs::read_to_string(&fixture_path).expect("read realtime fixture");
        let doc: Value = serde_json::from_str(&raw).expect("parse fixture");
        let scenarios = doc["scenarios"].as_array().expect("scenarios array");
        assert!(scenarios.len() >= 4);

        for scenario in scenarios {
            let sid = scenario["id"].as_str().unwrap();
            let mut session =
                RealtimeSession::from_config(scenario.get("config").unwrap_or(&json!({})));
            for step in scenario["steps"].as_array().unwrap() {
                let out = if let Some(rx) = step.get("rx") {
                    session.feed_server_json(rx)
                } else if let Some(local) = step.get("localEvent") {
                    session.feed_local_event(local)
                } else {
                    panic!("unknown step in {sid}");
                };
                if let Some(expect_state) = step.get("expectState").and_then(Value::as_str) {
                    assert_eq!(out["state"], expect_state, "scenario {sid} state mismatch");
                }
                if let Some(expect_gen) = step.get("expectGeneration").and_then(Value::as_u64) {
                    assert_eq!(
                        out["playbackGeneration"], expect_gen,
                        "scenario {sid} gen mismatch"
                    );
                }
                if let Some(expect_muted) = step.get("expectMuted").and_then(Value::as_bool) {
                    assert_eq!(out["muted"], expect_muted, "scenario {sid} muted mismatch");
                }
                if let Some(expect_tx) = step.get("expectTxTypes").and_then(Value::as_array) {
                    let actual_tx: Vec<&str> = out["tx"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|v| v["type"].as_str())
                        .collect();
                    let want: Vec<&str> = expect_tx.iter().filter_map(Value::as_str).collect();
                    assert_eq!(actual_tx, want, "scenario {sid} tx mismatch");
                }
                if let Some(expect_audio) = step.get("expectAudioEmit").and_then(Value::as_bool) {
                    let has_audio = out["actions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a["type"] == "audio_pcm24k_b64");
                    assert_eq!(
                        has_audio, expect_audio,
                        "scenario {sid} audio emit mismatch"
                    );
                }
                if let Some(expect_action) = step.get("expectAction").and_then(Value::as_str) {
                    assert!(
                        out["actions"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|a| a["type"] == expect_action),
                        "scenario {sid} missing action {expect_action}"
                    );
                }
                if let Some(expect_no_action) = step.get("expectNoAction").and_then(Value::as_str) {
                    assert!(
                        !out["actions"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|a| a["type"] == expect_no_action),
                        "scenario {sid} unexpectedly emitted action {expect_no_action}"
                    );
                }
                if let Some(expect_uplink) =
                    step.get("expectShouldSendUplink").and_then(Value::as_bool)
                {
                    assert_eq!(
                        out["shouldSendUplink"], expect_uplink,
                        "scenario {sid} shouldSendUplink mismatch"
                    );
                }
                if let Some(expect_call) = step.get("expectMacToolCallId").and_then(Value::as_str) {
                    assert!(
                        out["actions"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|a| a["type"] == "mac_tool_call" && a["call_id"] == expect_call),
                        "scenario {sid} missing mac_tool_call {expect_call}"
                    );
                }
            }
        }
    }

    #[test]
    fn interruption_pauses_uplink_until_deliberate_user_resume() {
        let mut s = RealtimeSession::from_config(&json!({}));
        s.feed_server_json(&json!({ "type": "gateway.ready", "client_session_init": true }));
        s.feed_server_json(&json!({ "type": "session.created" }));
        assert!(s.should_send_uplink());

        let paused =
            s.feed_local_event(&json!({ "type": "pause_interruption", "reason": "phone_call" }));
        assert_eq!(paused["state"], "paused");
        assert_eq!(paused["shouldSendUplink"], false);

        let resumed = s.feed_local_event(&json!({ "type": "resume_by_user" }));
        assert_eq!(resumed["state"], "listening");
        assert_eq!(resumed["shouldSendUplink"], true);
    }
}
