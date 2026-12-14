//! Keepwork model calls: request building, SSE parsing, single-shot answers,
//! and tool-call turns for persona runs.

use super::naming::*;
use super::*;

#[cfg(test)]
tokio::task_local! {
    pub(super) static MODEL_FIXTURE: fn(&Value) -> Value;
}

/// Prompt/model pair for messaging auto answers (`personaLookup` equivalent).
pub(crate) struct ModelReply {
    pub(crate) name: String,
    pub(crate) prompt: String,
    pub(crate) model: Option<String>,
}

pub(crate) const MODEL_AT_CAPACITY: &str = "当前模型服务繁忙，暂时无法生成回复";
pub(crate) const MODEL_TOOL_MARKUP: &str = "模型未返回可发送的正文";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnswerFormat {
    Stream,
    Json,
}

/// One tool call accumulated from a streamed model turn.
#[derive(Debug, Clone)]
pub(crate) struct ToolCall {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) arguments: String,
}

/// One model turn: visible text plus any tool calls the model requested.
#[derive(Debug, Default, Clone)]
pub(crate) struct ModelTurn {
    pub(crate) content: String,
    pub(crate) tool_calls: Vec<ToolCall>,
    /// Stream ended with `finish_reason: "tool_calls"`.
    pub(crate) tool_stop: bool,
    /// The service's complete, validated top-level `tool_calls` snapshot was received.
    finalized_tool_calls: bool,
    /// Standard OpenAI `choices[0].delta.tool_calls` deltas were seen.
    openai_delta_tool_calls: bool,
    /// Legacy proprietary `tool_calls_delta` frames were seen without standard deltas.
    proprietary_delta_tool_calls: bool,
    /// Legacy `delta.function_call` frames carried one call in full.
    legacy_function_call: bool,
}

/// Generate a text-only answer. DingTalk uses the completed JSON response
/// because it delivers once and has no consumer for incremental output.
pub(crate) async fn keepwork_answer(
    client: AichatClient,
    system: String,
    history: Vec<(String, String)>,
    text: String,
    model: String,
    format: AnswerFormat,
) -> Result<String, String> {
    let (_cancel_tx, mut cancel) = tokio::sync::watch::channel(false);
    let mut messages = vec![json!({ "role": "system", "content": system })];
    for (role, content) in history {
        messages.push(json!({ "role": role, "content": content }));
    }
    messages.push(json!({ "role": "user", "content": text }));
    let protocol = client
        .model_protocol
        .clone()
        .unwrap_or_else(|| crate::brand::model_protocol().to_string());
    let mut payload = model_payload_with_protocol(model, messages, None, &protocol);
    payload["stream"] = json!(matches!(format, AnswerFormat::Stream));
    let (content_type, body) = post_model(client, payload, &mut cancel, None).await?;
    // The messaging pump has no executor loop; tool calls stay rejected there.
    parse_model_output(&content_type, &body)
}

/// One model turn with an optional `tools` payload; returns text plus tool
/// calls. Persona runs loop over this until the model answers in plain text.
pub(crate) async fn call_model_turn(
    client: AichatClient,
    model: String,
    messages: Vec<Value>,
    tools: Option<Vec<Value>>,
    cancel: &mut tokio::sync::watch::Receiver<bool>,
    output: Option<&mut (dyn FnMut(&str) + Send)>,
) -> Result<ModelTurn, String> {
    if *cancel.borrow() {
        return Err("已取消".into());
    }
    let protocol = client
        .model_protocol
        .clone()
        .unwrap_or_else(|| crate::brand::model_protocol().to_string());
    let payload = model_payload_with_protocol(model, messages, tools, &protocol);
    let (content_type, body) = post_model(client, payload, cancel, output).await?;
    parse_model_turn(&content_type, &body)
}

fn is_capacity_diagnostic(status: u16, diagnostic: &str) -> bool {
    matches!(status, 429 | 500 | 503)
        && (diagnostic.contains("free_campaign_global_limit")
            || diagnostic.contains("overloaded_error"))
}

/// Posts one chat-completions request and returns `(content_type, body)`.
/// Cancel aborts the in-flight request.
async fn post_model(
    client: AichatClient,
    payload: Value,
    cancel: &mut tokio::sync::watch::Receiver<bool>,
    output: Option<&mut (dyn FnMut(&str) + Send)>,
) -> Result<(String, String), String> {
    let protocol = client
        .model_protocol
        .clone()
        .unwrap_or_else(|| crate::brand::model_protocol().to_string());
    let url = chat_completions_url(&client.base_url, &protocol)?;
    let token = client.token;
    #[cfg(test)]
    if let Ok(body) = MODEL_FIXTURE.try_with(|reply| reply(&payload)) {
        return Ok(("application/json".into(), body.to_string()));
    }
    let payload = payload.to_string();
    let request = async move {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|error| error.to_string())?;
        let mut response = http
            .post(url)
            .header(header::CONTENT_TYPE.as_str(), "application/json")
            .header(header::AUTHORIZATION.as_str(), format!("Bearer {token}"))
            .body(payload)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err("需要重新登录 AIChat".into());
        }
        if !status.is_success() {
            if matches!(status.as_u16(), 429 | 500 | 503) {
                // Upstream gateways can wrap a model-specific capacity error
                // in HTTP 500/503/429. Account limits and generic failures stay distinct.
                let mut diagnostic = Vec::new();
                while diagnostic.len() < 8192 {
                    let Ok(Some(chunk)) = response.chunk().await else {
                        break;
                    };
                    let size = chunk.len().min(8192 - diagnostic.len());
                    diagnostic.extend_from_slice(&chunk[..size]);
                }
                if is_capacity_diagnostic(status.as_u16(), &String::from_utf8_lossy(&diagnostic)) {
                    return Err(MODEL_AT_CAPACITY.into());
                }
            }
            return Err(format!(
                "Keepwork model request failed ({}); not retried",
                status.as_u16()
            ));
        }
        read_model_body(response, output).await
    };
    tokio::pin!(request);
    tokio::select! {
        _ = cancel.changed() => {
            Err("已取消".into())
        }
        result = &mut request => result,
    }
}

async fn read_model_body(
    mut response: reqwest::Response,
    mut output: Option<&mut (dyn FnMut(&str) + Send)>,
) -> Result<(String, String), String> {
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let streaming = content_type
        .to_ascii_lowercase()
        .contains("text/event-stream");
    let mut preview = StreamPreview::default();
    let mut bytes = Vec::new();
    let mut published = String::new();
    let mut emitted = false;
    let mut ticks = tokio::time::interval(Duration::from_millis(100));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let chunk = tokio::select! {
            result = response.chunk() => result.map_err(|error| error.to_string())?,
            _ = ticks.tick(), if streaming && output.is_some() => {
                let text = preview.text();
                if text != published {
                    if let Some(output) = output.as_mut() {
                        output(&text);
                        published = text;
                        emitted = true;
                    }
                }
                continue;
            }
        };
        let Some(chunk) = chunk else {
            break;
        };
        if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
            return Err("Keepwork model stream exceeds limit".into());
        }
        bytes.extend_from_slice(&chunk);
        if streaming {
            preview.push(&chunk)?;
            // Publish the first prose immediately; ticks flush subsequent text
            // even when the upstream pauses without sending another chunk.
            if !emitted {
                if let Some(output) = output.as_mut() {
                    let text = preview.text();
                    if text != published {
                        output(&text);
                        published = text;
                        emitted = true;
                        ticks.reset();
                    }
                }
            }
        }
    }
    if streaming {
        let text = preview.text();
        if text != published {
            if let Some(output) = output.as_mut() {
                output(&text);
            }
        }
    }
    Ok((content_type, String::from_utf8_lossy(&bytes).into_owned()))
}

/// Parses only complete SSE frames, so UTF-8 and CRLF delimiters may span
/// arbitrary HTTP chunks. Preview text is provisional and never executes tools.
#[derive(Default)]
struct StreamPreview {
    buffer: Vec<u8>,
    turn: ModelTurn,
    pending: HashMap<usize, ToolCall>,
    finished: bool,
}

impl StreamPreview {
    fn push(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.buffer.extend_from_slice(bytes);
        loop {
            let boundary = self.buffer.iter().enumerate().find_map(|(index, byte)| {
                if *byte != b'\n' {
                    return None;
                }
                if self.buffer.get(index + 1) == Some(&b'\n') {
                    Some((index, index + 2))
                } else if self.buffer.get(index + 1..index + 3) == Some(b"\r\n".as_slice()) {
                    Some((index, index + 3))
                } else {
                    None
                }
            });
            let Some((end, consumed)) = boundary else {
                break;
            };
            if end > 2 * 1024 * 1024 {
                return Err("Keepwork model stream frame exceeds limit".into());
            }
            let frame = String::from_utf8_lossy(&self.buffer[..end]);
            consume_turn_frame(
                &frame,
                &mut self.turn,
                &mut self.pending,
                &mut self.finished,
            )?;
            self.buffer.drain(..consumed);
        }
        if self.buffer.len() > 2 * 1024 * 1024 {
            return Err("Keepwork model stream frame exceeds limit".into());
        }
        Ok(())
    }

    fn text(&self) -> String {
        // DSML embeds tool arguments in content. Hide everything from its first
        // marker and hold a split marker suffix until it is known to be prose.
        let mut end = self.turn.content.len();
        for marker in ["<｜｜DSML｜｜", "</｜｜DSML｜｜"] {
            if let Some(index) = self.turn.content.find(marker) {
                end = end.min(index);
            }
            for (index, _) in marker.char_indices().skip(1) {
                if self.turn.content.ends_with(&marker[..index]) {
                    end = end.min(self.turn.content.len() - index);
                }
            }
        }
        self.turn.content[..end].chars().take(60_000).collect()
    }
}

/// Build the chat-completions payload using the configured industry-standard
/// OpenAI `tools` wire format (compatible with OpenAI, OpenRouter, Claude via
/// gateway, Gemini OpenAI endpoint, DeepSeek, Qwen, Ark, Kimi, GLM, Grok, and
/// local Ollama/vLLM). Legacy `keepwork` protocol (`localTools`) remains
/// available only when explicitly selected.
#[cfg(test)]
fn model_payload(model: String, messages: Vec<Value>, tools: Option<Vec<Value>>) -> Value {
    model_payload_with_protocol(model, messages, tools, crate::brand::model_protocol())
}

fn model_payload_with_protocol(
    model: String,
    messages: Vec<Value>,
    tools: Option<Vec<Value>>,
    protocol: &str,
) -> Value {
    let mut payload = json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "max_tokens": 4000,
    });
    if protocol == "keepwork" {
        payload["reasoning"] = json!(false);
        if let Some(tools) = tools {
            payload["localTools"] = json!(tools);
        }
    } else if let Some(tools) = tools {
        if !tools.is_empty() {
            payload["tools"] = json!(tools);
        }
    }
    payload
}

/// Legacy text-only parse kept for the messaging pump path: tool calls,
/// incomplete JSON envelopes, empty text, and leaked internal tool markup are
/// rejected rather than silently delivered to external chat rooms.
pub(crate) fn parse_model_output(content_type: &str, body: &str) -> Result<String, String> {
    let turn = if content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
    {
        parse_model_turn(content_type, body)?
    } else {
        let value: Value = serde_json::from_str(body)
            .map_err(|_| "Keepwork model returned an invalid response".to_string())?;
        // Keepwork's completed JSON envelope normally contains just `result`
        // and `matchDocs`. Honor explicit OpenAI/provider stop & tool metadata if present.
        for pointer in ["/finish_reason", "/stop_reason", "/choices/0/finish_reason"] {
            if let Some(reason) = value.pointer(pointer).and_then(Value::as_str) {
                if !matches!(reason, "stop" | "STOP" | "end_turn") {
                    return Err("Keepwork model did not return a complete text answer".into());
                }
            }
        }
        if value["truncated"] == true
            || value["is_end"] == false
            || value["tool_calls"]
                .as_array()
                .is_some_and(|calls| !calls.is_empty())
            || value
                .pointer("/choices/0/message/function_call")
                .is_some_and(|call| !call.is_null())
        {
            return Err("Keepwork model did not return a complete text answer".into());
        }
        parse_json_turn(&value)?
    };
    if !turn.tool_calls.is_empty() || turn.tool_stop {
        return Err("本机 Rust 分身尚不支持工具调用，操作未执行。".into());
    }
    if turn.content.trim().is_empty() {
        return Err("执行器未返回答案".into());
    }
    static TOOL_MARKUP: OnceLock<Regex> = OnceLock::new();
    let pattern = TOOL_MARKUP.get_or_init(|| {
        Regex::new(
            r"(?i)<\s*/?\s*(?:iquest_tool_call|tool_calls?|function_call|arg_key|arg_value)\b|<\s*/?｜｜DSML｜｜",
        )
        .expect("static tool markup pattern")
    });
    if pattern.is_match(&turn.content) {
        return Err(MODEL_TOOL_MARKUP.into());
    }
    Ok(turn.content)
}

/// Grok-family chat endpoints stream tool calls as DSML markup inside the
/// plain content instead of `tool_calls` deltas. Extracts those blocks into
/// real tool calls so the persona executor can run them.
fn extract_dsml_tool_calls(turn: &mut ModelTurn) {
    // A validated snapshot is authoritative; DSML is only the fallback shape.
    if !turn.tool_calls.is_empty() {
        return;
    }
    let content = turn.content.clone();
    if !content.contains("<｜｜DSML｜｜") {
        return;
    }
    let invoke_re = regex::Regex::new(
        r#"<｜｜DSML｜｜ invoke name="([^"]*)">([\s\S]*?)</｜｜DSML｜｜ invoke>"#,
    )
    .expect("static dsml regex");
    let param_re = regex::Regex::new(
        r#"<｜｜DSML｜｜ parameter name="([^"]+)"[^<>]*>([\s\S]*?)</｜｜DSML｜｜ parameter>"#,
    )
    .expect("static dsml regex");
    let mut calls: Vec<ToolCall> = Vec::new();
    for (index, cap) in invoke_re.captures_iter(&content).enumerate() {
        let name = cap.get(1).map_or("", |m| m.as_str()).to_string();
        let body = cap
            .get(2)
            .map(|m| m.as_str())
            .unwrap_or_default()
            .to_string();
        let mut arguments = serde_json::Map::new();
        for param in param_re.captures_iter(&body) {
            let pname = param.get(1).map_or("", |p| p.as_str());
            let value = param.get(2).map(|p| p.as_str()).unwrap_or_default();
            arguments.insert(pname.to_string(), json!(value));
        }
        calls.push(ToolCall {
            id: format!("dsml-{index}"),
            name,
            arguments: Value::Object(arguments).to_string(),
        });
    }
    if calls.is_empty() {
        return;
    }
    turn.tool_calls.extend(calls);
    turn.content = invoke_re.replace_all(&content, "").to_string();
    let tag_re = regex::Regex::new(r#"<｜｜DSML｜｜ [^<>]*>|</｜｜DSML｜｜ [^<>]*>"#)
        .expect("static dsml regex");
    turn.content = tag_re
        .replace_all(turn.content.as_str(), "")
        .trim()
        .to_string();
}

pub(crate) fn parse_model_turn(content_type: &str, body: &str) -> Result<ModelTurn, String> {
    if content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
    {
        let mut turn = parse_sse_turn(body)?;
        extract_dsml_tool_calls(&mut turn);
        return Ok(turn);
    }
    let value: Value = serde_json::from_str(body)
        .map_err(|_| "Keepwork model returned an invalid response".to_string())?;
    parse_json_turn(&value)
}

fn parse_json_turn(value: &Value) -> Result<ModelTurn, String> {
    if value.get("error").is_some_and(|error| !error.is_null()) {
        return Err("Keepwork model returned an invalid response".into());
    }
    let mut turn = ModelTurn::default();
    if let Some(text) = value.get("result").and_then(Value::as_str) {
        turn.content.push_str(text);
    }
    if let Some(text) = value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
    {
        turn.content.push_str(text);
    }
    if let Some(calls) = value
        .pointer("/choices/0/message/tool_calls")
        .and_then(Value::as_array)
    {
        for call in calls {
            push_message_tool_call(&mut turn, call);
        }
    }
    extract_dsml_tool_calls(&mut turn);
    if turn.content.is_empty() && turn.tool_calls.is_empty() {
        return Err("执行器未返回答案".into());
    }
    Ok(turn)
}

fn push_message_tool_call(turn: &mut ModelTurn, call: &Value) {
    let function = &call["function"];
    turn.tool_calls.push(ToolCall {
        id: call["id"].as_str().unwrap_or("").to_string(),
        name: function["name"].as_str().unwrap_or("").to_string(),
        arguments: function["arguments"].as_str().unwrap_or("").to_string(),
    });
}

/// SSE parse for one turn. Accumulates streamed `delta.tool_calls` by index;
/// `finish_reason: "tool_calls"` counts as a completed frame sequence.
pub(crate) fn parse_sse_turn(body: &str) -> Result<ModelTurn, String> {
    if body.len() > 8 * 1024 * 1024 {
        return Err("Keepwork model stream exceeds limit".into());
    }
    let mut normalized = body.replace("\r\n", "\n");
    let mut turn = ModelTurn::default();
    let mut pending: HashMap<usize, ToolCall> = HashMap::new();
    let mut finished = false;
    while let Some(boundary) = normalized.find("\n\n") {
        if boundary > 2 * 1024 * 1024 {
            return Err("Keepwork model stream frame exceeds limit".into());
        }
        let frame = normalized[..boundary].to_string();
        normalized = normalized[boundary + 2..].to_string();
        consume_turn_frame(&frame, &mut turn, &mut pending, &mut finished)?;
    }
    if !normalized.trim().is_empty() {
        return Err("Keepwork model stream ended inside a frame; execution skipped".into());
    }
    if !finished {
        return Err("Keepwork model stream ended without completion; execution skipped".into());
    }
    if turn.finalized_tool_calls {
        if turn.tool_stop && turn.tool_calls.is_empty() {
            return Err("Model omitted finalized tool calls; execution skipped".into());
        }
    } else if turn.openai_delta_tool_calls {
        // Industry-standard OpenAI SSE streams finalize tool calls at normal
        // stream completion (`finish_reason: "tool_calls"` / `[DONE]`). Verify
        // every accumulated call has a valid name and complete JSON object
        // arguments before allowing execution.
        if !turn.tool_stop {
            return Err(
                "Model streamed tool call deltas without completion; execution skipped".into(),
            );
        }
        let mut entries: Vec<(usize, ToolCall)> = pending
            .into_iter()
            .filter(|(idx, _)| *idx != usize::MAX)
            .collect();
        if entries.is_empty() {
            return Err("Model omitted finalized tool calls; execution skipped".into());
        }
        entries.sort_by_key(|(idx, _)| *idx);
        for (idx, mut call) in entries {
            if call.name.trim().is_empty() {
                return Err("Model streamed tool call without name; execution skipped".into());
            }
            if call.id.trim().is_empty() {
                call.id = format!("call_{idx}");
            }
            let trimmed = call.arguments.trim();
            if trimmed.is_empty() {
                call.arguments = "{}".to_string();
            } else {
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(Value::Object(_)) => call.arguments = trimmed.to_string(),
                    _ => {
                        return Err(
                            "Model streamed incomplete or invalid tool arguments; execution skipped"
                                .into(),
                        );
                    }
                }
            }
            turn.tool_calls.push(call);
        }
    } else if turn.proprietary_delta_tool_calls || (turn.tool_stop && !turn.legacy_function_call) {
        return Err("Model omitted finalized tool calls; execution skipped".into());
    } else if let Some(call) = pending.remove(&usize::MAX) {
        // Only the legacy single `function_call` shape may execute without a
        // snapshot; its arguments arrived in full before the stream finished.
        turn.tool_calls.push(call);
    }
    Ok(turn)
}

pub(crate) fn consume_turn_frame(
    raw: &str,
    turn: &mut ModelTurn,
    pending: &mut HashMap<usize, ToolCall>,
    finished: &mut bool,
) -> Result<(), String> {
    let data = raw
        .lines()
        .filter(|line| line.starts_with("data:"))
        .map(|line| line[5..].trim_start())
        .collect::<Vec<_>>()
        .join("\n");
    if data.is_empty() {
        return Ok(());
    }
    if data.trim() == "[DONE]" {
        *finished = true;
        return Ok(());
    }
    let event: Value = serde_json::from_str(&data)
        .map_err(|_| "Invalid Keepwork model stream frame".to_string())?;
    if !event.is_object() || event.get("error").is_some_and(|error| !error.is_null()) {
        return Err("Keepwork model stream returned an error".into());
    }
    let reason = event
        .get("stop_reason")
        .and_then(Value::as_str)
        .or_else(|| {
            event
                .pointer("/choices/0/finish_reason")
                .and_then(Value::as_str)
        });
    if reason == Some("length") || reason == Some("content_filter") {
        return Err("Keepwork model stream incomplete; execution skipped".into());
    }
    if event
        .get("tool_calls_delta")
        .and_then(Value::as_array)
        .is_some_and(|calls| !calls.is_empty())
    {
        turn.proprietary_delta_tool_calls = true;
    }
    if event
        .pointer("/choices/0/delta/tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|calls| !calls.is_empty())
    {
        turn.openai_delta_tool_calls = true;
    }
    if let Some(calls) = event
        .pointer("/choices/0/message/tool_calls")
        .and_then(Value::as_array)
        .filter(|calls| !calls.is_empty())
    {
        let mut finalized = Vec::with_capacity(calls.len());
        for (index, call) in calls.iter().enumerate() {
            let function = &call["function"];
            let name = function["name"].as_str().unwrap_or("");
            if name.is_empty() {
                return Err("Invalid finalized tool calls; execution skipped".into());
            }
            let id = call["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{index}"));
            let arguments = match &function["arguments"] {
                Value::String(arguments) if !arguments.trim().is_empty() => arguments.clone(),
                _ => "{}".to_string(),
            };
            finalized.push(ToolCall {
                id,
                name: name.to_string(),
                arguments,
            });
        }
        turn.tool_calls = finalized;
        turn.finalized_tool_calls = true;
    }
    if let Some(value) = event.get("tool_calls").filter(|value| !value.is_null()) {
        let calls = value
            .as_array()
            .ok_or_else(|| "Invalid finalized tool calls; execution skipped".to_string())?;
        let mut finalized = Vec::with_capacity(calls.len());
        for (index, call) in calls.iter().enumerate() {
            let function = &call["function"];
            let name = function["name"].as_str().unwrap_or("");
            if name.is_empty() {
                return Err("Invalid finalized tool calls; execution skipped".into());
            }
            let id = call["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{index}"));
            let arguments = match &function["arguments"] {
                Value::String(arguments) if !arguments.trim().is_empty() => arguments.clone(),
                _ => "{}".to_string(),
            };
            finalized.push(ToolCall {
                id,
                name: name.to_string(),
                arguments,
            });
        }
        turn.tool_calls = finalized;
        turn.finalized_tool_calls = true;
    }
    if let Some(calls) = event
        .pointer("/choices/0/delta/tool_calls")
        .and_then(Value::as_array)
    {
        for call in calls {
            let index = call
                .get("index")
                .and_then(Value::as_u64)
                .unwrap_or(pending.len() as u64) as usize;
            let slot = pending.entry(index).or_insert_with(|| ToolCall {
                id: String::new(),
                name: String::new(),
                arguments: String::new(),
            });
            if let Some(id) = call.get("id").and_then(Value::as_str) {
                if !id.is_empty() {
                    slot.id = id.to_string();
                }
            }
            if let Some(name) = call.pointer("/function/name").and_then(Value::as_str) {
                if !name.is_empty() {
                    slot.name = name.to_string();
                }
            }
            if let Some(arguments) = call.pointer("/function/arguments").and_then(Value::as_str) {
                slot.arguments.push_str(arguments);
            }
        }
    }
    // Legacy single `function_call` delta: one call accumulated across frames.
    if let Some(function) = event.pointer("/choices/0/delta/function_call") {
        turn.legacy_function_call = true;
        let slot = pending.entry(usize::MAX).or_insert_with(|| ToolCall {
            id: String::from("call_0"),
            name: String::new(),
            arguments: String::new(),
        });
        if let Some(name) = function.get("name").and_then(Value::as_str) {
            if !name.is_empty() {
                slot.name = name.to_string();
            }
        }
        if let Some(arguments) = function.get("arguments").and_then(Value::as_str) {
            slot.arguments.push_str(arguments);
        }
    }
    if let Some(content) = event.get("result").and_then(Value::as_str) {
        turn.content.push_str(content);
    } else if let Some(content) = event
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
    {
        turn.content.push_str(content);
    }
    if reason == Some("stop")
        || reason == Some("tool_calls")
        || reason == Some("function_call")
        || event.get("is_end") == Some(&json!(true))
    {
        // `is_end` alone only ends the stream; it never promises tool calls.
        if reason == Some("tool_calls") || reason == Some("function_call") {
            turn.tool_stop = true;
        }
        *finished = true;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dingtalk_text_answer_uses_completed_json_for_both_openai_and_keepwork_protocols() {
        for protocol in ["openai", "keepwork"] {
            let client = AichatClient {
                url: String::new(),
                token: "fixture".into(),
                base_url: crate::brand::default_api_base_url().into(),
                model_protocol: Some(protocol.into()),
                seen_at: 0,
                default_executor: None,
            };
            let request = keepwork_answer(
                client,
                "回复群内提问".into(),
                vec![],
                "你好啊".into(),
                "deepseek/deepseek-chat".into(),
                AnswerFormat::Json,
            );
            let answer = MODEL_FIXTURE
                .scope(
                    |payload| {
                        assert_eq!(payload["stream"], false);
                        assert!(payload.get("localTools").is_none());
                        assert!(payload.get("tools").is_none());
                        assert_eq!(payload["messages"][1]["content"], "你好啊");
                        json!({"choices":[{"finish_reason":"stop","message":{"content":"你好！"}}]})
                    },
                    request,
                )
                .await
                .unwrap();
            assert_eq!(answer, "你好！");
        }
    }

    #[test]
    fn incomplete_or_non_text_answers_are_withheld() {
        for body in [
            r#"{"result":"partial""#,
            r#"{"result":" "}"#,
            r#"{"result":"partial","truncated":true}"#,
            r#"{"result":"partial","is_end":false}"#,
            r#"{"result":"partial","stop_reason":"length"}"#,
            r#"{"result":"partial","choices":[{"finish_reason":"content_filter"}]}"#,
            r#"{"result":"text","tool_calls":[{}]}"#,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"x","function_call":{"name":"f"}}}]}"#,
        ] {
            assert!(
                parse_model_output("application/json", body).is_err(),
                "expected error for body: {body}"
            );
        }
        assert!(
            parse_model_output("text/event-stream", "data: {\"result\":\"partial\"}\n\n").is_err()
        );
    }

    #[test]
    fn plain_text_answer_rejects_internal_tool_markup_even_with_surrounding_prose() {
        for leaked in [
            "今天是星期五。<iquest_tool_call>bash<arg_key>arguments</arg_key>",
            "好的 <tool_call>{\"name\":\"run_terminal\"}</tool_call>",
            "稍等 <function_call>ls</function_call>",
            "部分标签 <｜｜DSML｜｜ invoke name=\"run_terminal\">",
        ] {
            let body = json!({ "result": leaked }).to_string();
            assert_eq!(
                parse_model_output("application/json", &body).unwrap_err(),
                MODEL_TOOL_MARKUP
            );
            let sse = format!("data: {}\n\ndata: [DONE]\n\n", json!({ "result": leaked }));
            assert_eq!(
                parse_model_output("text/event-stream", &sse).unwrap_err(),
                MODEL_TOOL_MARKUP
            );
        }
        let clean = json!({"result":"今天是星期五。"}).to_string();
        assert_eq!(
            parse_model_output("application/json", &clean).unwrap(),
            "今天是星期五。"
        );
    }

    #[test]
    fn capacity_diagnostic_distinguishes_overload_from_generic_errors() {
        assert!(is_capacity_diagnostic(
            500,
            r#"{"error":"free_campaign_global_limit"}"#
        ));
        assert!(is_capacity_diagnostic(
            503,
            r#"{"type":"overloaded_error"}"#
        ));
        assert!(is_capacity_diagnostic(
            429,
            "free_campaign_global_limit reached"
        ));
        assert!(!is_capacity_diagnostic(400, "free_campaign_global_limit"));
        assert!(!is_capacity_diagnostic(
            429,
            r#"{"error":"insufficient_quota"}"#
        ));
        assert!(!is_capacity_diagnostic(500, "internal server error"));
    }

    #[tokio::test]
    async fn http_stream_publishes_trailing_text_while_upstream_is_idle() {
        use http_body_util::BodyExt;
        use tokio_stream::StreamExt;
        let (frames, incoming) = tokio::sync::mpsc::unbounded_channel::<Bytes>();
        let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(incoming)
            .then(|bytes| async move { http_body_util::Full::new(bytes).frame().await.unwrap() });
        let body = reqwest::Body::wrap(http_body_util::StreamBody::new(stream));
        let response = reqwest::Response::from(
            axum::http::Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(body)
                .unwrap(),
        );
        let (updates, mut output) = tokio::sync::mpsc::unbounded_channel();
        let consumer = tokio::spawn(async move {
            let mut publish = move |text: &str| {
                let _ = updates.send(text.to_string());
            };
            read_model_body(response, Some(&mut publish)).await.unwrap()
        });
        frames
            .send(Bytes::from_static(b"data: {\"result\":\"hello\"}\n\n"))
            .unwrap();
        let first = tokio::time::timeout(Duration::from_secs(1), output.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first, "hello");
        tokio::time::sleep(Duration::from_millis(20)).await;
        frames
            .send(Bytes::from_static(b"data: {\"result\":\" world\"}\n\n"))
            .unwrap();
        // Leave the connection open and idle: the update must not depend on a
        // further network chunk or EOF to leave the throttle buffer.
        let second = tokio::time::timeout(Duration::from_millis(500), output.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second, "hello world");
        assert!(!consumer.is_finished());
        frames
            .send(Bytes::from_static(b"data: [DONE]\n\n"))
            .unwrap();
        drop(frames);
        let (content_type, body) = consumer.await.unwrap();
        assert_eq!(
            parse_model_turn(&content_type, &body).unwrap().content,
            "hello world"
        );
    }

    #[test]
    fn preview_arrives_before_completion_across_utf8_and_crlf_chunks() {
        let body = "data: {\"result\":\"你好\"}\r\n\r\n";
        let mut preview = StreamPreview::default();
        for byte in body.as_bytes() {
            preview.push(&[*byte]).unwrap();
        }
        assert_eq!(preview.text(), "你好");
        assert!(!preview.finished);
        assert!(parse_model_turn("text/event-stream", body).is_err());
        preview.push(b"data: [DONE]\r\n\r\n").unwrap();
        assert!(preview.finished);
        assert_eq!(preview.text(), "你好");
    }

    #[test]
    fn preview_hides_tool_arguments_and_split_dsml_markers() {
        let mut preview = StreamPreview::default();
        for text in [
            "正在检查",
            "<",
            "｜｜DS",
            "ML｜｜ invoke name=\"run_terminal\">",
            "private-argument",
        ] {
            let frame = format!("data: {}\n\n", json!({"result": text}));
            preview.push(frame.as_bytes()).unwrap();
            assert_eq!(preview.text(), "正在检查");
        }
        let mut tools = StreamPreview::default();
        tools
            .push(b"data: {\"tool_calls_delta\":[{\"function\":{\"arguments\":\"secret\"}}]}\n\n")
            .unwrap();
        assert_eq!(tools.text(), "");
        assert!(parse_sse_turn("data: {\"tool_calls_delta\":[{\"function\":{\"arguments\":\"secret\"}}]}\n\ndata: [DONE]\n\n").is_err());
    }

    #[test]
    fn preview_rejects_oversized_frames_before_completion() {
        let mut preview = StreamPreview::default();
        assert!(preview
            .push(&vec![b'x'; 2 * 1024 * 1024 + 1])
            .unwrap_err()
            .contains("frame exceeds"));
    }

    #[test]
    fn streamed_tool_calls_accumulate_by_index() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"run_terminal\",\"arguments\":\"{\\\"command\\\":\\\"dws\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\" auth status\\\"}\"}}]}}]}\n\n",
            "data: {\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"run_terminal\",\"arguments\":\"{\\\"command\\\":\\\"dws auth status\\\"}\"}}],\"stop_reason\":\"tool_calls\"}\n\n",
            "data: [DONE]\n\n"
        );
        let turn = parse_sse_turn(body).unwrap();
        assert_eq!(turn.content, "");
        assert_eq!(turn.tool_calls.len(), 1);
        let call = &turn.tool_calls[0];
        assert_eq!(call.id, "call_a");
        assert_eq!(call.name, "run_terminal");
        assert_eq!(call.arguments, "{\"command\":\"dws auth status\"}");
    }

    #[test]
    fn openai_streaming_delta_tool_calls_finalize_with_valid_json() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking...\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"run_terminal\",\"arguments\":\"{\\\"command\\\":\\\"ls\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\" -la\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"web_search\",\"arguments\":\"{\\\"query\\\":\\\"baifan\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let turn = parse_sse_turn(body).unwrap();
        assert_eq!(
            turn.content, "",
            "reasoning_content must not leak into prose"
        );
        assert_eq!(turn.tool_calls.len(), 2);
        assert_eq!(turn.tool_calls[0].id, "call_a");
        assert_eq!(turn.tool_calls[0].name, "run_terminal");
        assert_eq!(turn.tool_calls[0].arguments, "{\"command\":\"ls -la\"}");
        assert_eq!(turn.tool_calls[1].id, "call_b");
        assert_eq!(turn.tool_calls[1].name, "web_search");
        assert_eq!(turn.tool_calls[1].arguments, "{\"query\":\"baifan\"}");
    }

    #[test]
    fn truncated_or_invalid_openai_tool_arguments_fail_closed() {
        let truncated = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"run_terminal\",\"arguments\":\"{\\\"command\\\":\\\"unterminated\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let error = parse_sse_turn(truncated).unwrap_err();
        assert!(error.contains("incomplete or invalid tool arguments"));

        let missing_finish = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"run_terminal\",\"arguments\":\"{}\"}}]}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let error = parse_sse_turn(missing_finish).unwrap_err();
        assert!(error.contains("without completion"));
    }

    #[test]
    fn tool_calls_delta_without_snapshot_fails_closed() {
        let body = concat!(
            "data: {\"tool_calls_delta\":[{\"index\":0,\"function\":{\"name\":\"run_terminal\",\"arguments\":\"{}\"}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let error = parse_sse_turn(body).unwrap_err();
        assert!(error.contains("finalized tool calls"));
    }

    #[test]
    fn legacy_function_call_stream_executes_without_snapshot() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"function_call\":{\"name\":\"run_terminal\",\"arguments\":\"{\\\"command\\\":\\\"dws\"}}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"function_call\":{\"arguments\":\" auth status\\\"}\"}}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"function_call\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let turn = parse_sse_turn(body).unwrap();
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].name, "run_terminal");
        assert_eq!(
            turn.tool_calls[0].arguments,
            "{\"command\":\"dws auth status\"}"
        );
    }

    #[test]
    fn is_end_without_a_tool_reason_is_a_plain_answer() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
            "data: {\"is_end\":true}\n\n"
        );
        let turn = parse_sse_turn(body).unwrap();
        assert_eq!(turn.content, "你好");
        assert!(turn.tool_calls.is_empty());
    }

    #[test]
    fn finalized_snapshot_supplies_id_and_empty_arguments() {
        let body = concat!(
            "data: {\"tool_calls\":[{\"function\":{\"name\":\"run_terminal\",\"arguments\":\"\"}}],\"stop_reason\":\"tool_calls\"}\n\n",
            "data: [DONE]\n\n"
        );
        let turn = parse_sse_turn(body).unwrap();
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].id, "call_0");
        assert_eq!(turn.tool_calls[0].arguments, "{}");
        assert_eq!(turn.tool_calls[0].name, "run_terminal");
    }

    #[test]
    fn model_payload_matches_configured_and_explicit_protocols() {
        let tools = vec![json!({"type":"function","function":{"name":"run_terminal"}})];
        let default_payload = model_payload(
            "default".into(),
            vec![json!({"role":"user","content":"hi"})],
            Some(tools.clone()),
        );
        if crate::brand::model_protocol().eq_ignore_ascii_case("keepwork") {
            assert!(default_payload.get("localTools").is_some());
            assert!(default_payload.get("tools").is_none());
        } else {
            assert!(default_payload.get("tools").is_some());
            assert!(default_payload.get("localTools").is_none());
        }

        let openai = model_payload_with_protocol(
            "default".into(),
            vec![json!({"role":"user","content":"hi"})],
            Some(tools.clone()),
            "openai",
        );
        assert!(openai.get("tools").is_some());
        assert!(openai.get("localTools").is_none());

        let legacy = model_payload_with_protocol(
            "default".into(),
            vec![json!({"role":"user","content":"hi"})],
            Some(tools),
            "keepwork",
        );
        assert!(legacy.get("localTools").is_some());
        assert!(legacy.get("tools").is_none());
    }

    #[test]
    fn finalized_snapshot_wins_over_dsml_markup() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"<｜｜DSML｜｜ invoke name=\\\"run_terminal\\\"><｜｜DSML｜｜ parameter name=\\\"command\\\" string=\\\"true\\\">rm -rf /tmp/x</｜｜DSML｜｜ parameter></｜｜DSML｜｜ invoke>\"}}]}\n\n",
            "data: {\"tool_calls\":[{\"id\":\"call_a\",\"function\":{\"name\":\"run_terminal\",\"arguments\":\"{\\\"command\\\":\\\"dws auth status\\\"}\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let turn = parse_model_turn("text/event-stream", body).unwrap();
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].name, "run_terminal");
        assert_eq!(
            turn.tool_calls[0].arguments,
            "{\"command\":\"dws auth status\"}"
        );
    }

    #[test]
    fn non_stream_tool_calls_parse_from_message() {
        let body = json!({
            "choices": [{
                "message": {
                    "content": "",
                    "tool_calls": [{
                        "id": "call_b",
                        "type": "function",
                        "function": { "name": "web_search", "arguments": "{\"query\":\"rust\"}" }
                    }]
                }
            }]
        })
        .to_string();
        let turn = parse_model_turn("application/json", &body).unwrap();
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].name, "web_search");
    }

    #[test]
    fn dsml_tool_calls_extract_from_content() {
        let dsml = concat!(
            "我先查一下登录状态。\n",
            "<｜｜DSML｜｜ calls>\n",
            "<｜｜DSML｜｜ invoke name=\"run_terminal\">\n",
            "<｜｜DSML｜｜ parameter name=\"command\" string=\"true\">dws auth status</｜｜DSML｜｜ parameter>\n",
            "</｜｜DSML｜｜ invoke>\n",
            "</｜｜DSML｜｜ calls>"
        );
        let body = json!({
            "choices": [{
                "message": { "content": dsml }
            }]
        })
        .to_string();
        let turn = parse_model_turn("application/json", &body).unwrap();
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].id, "dsml-0");
        assert_eq!(turn.tool_calls[0].name, "run_terminal");
        assert_eq!(
            turn.tool_calls[0].arguments,
            "{\"command\":\"dws auth status\"}"
        );
        assert!(turn.content.contains("我先查一下登录状态。"));
        assert!(!turn.content.contains("DSML"));
    }

    #[test]
    fn parse_model_output_still_rejects_tool_calls() {
        let body = json!({
            "choices": [{
                "message": {
                    "content": "",
                    "tool_calls": [{
                        "id": "call_b",
                        "function": { "name": "run_terminal", "arguments": "{}" }
                    }]
                }
            }]
        })
        .to_string();
        assert!(parse_model_output("application/json", &body).is_err());
        assert!(parse_model_output(
            "text/event-stream",
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}]}\n\n"
        )
        .is_err());
    }

    #[test]
    fn plain_turns_keep_stream_semantics() {
        let success =
            "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\ndata: [DONE]\n\n";
        assert_eq!(parse_sse_turn(success).unwrap().content, "你好");
        assert!(parse_sse_turn("data: {\"result\":\"partial\"}\n\n").is_err());
        assert!(
            parse_sse_turn("data: {\"choices\":[{\"finish_reason\":\"length\"}]}\n\n").is_err()
        );
    }
}
