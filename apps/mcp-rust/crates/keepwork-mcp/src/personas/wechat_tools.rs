//! Owner-initiated WeChat turns have one possible operation. Neither history,
//! retrieved text nor a second model call can supply another recipient or send.
use super::model::{call_model_turn, classify_wechat, ToolCall};
use super::wechat::PersonaWechat;
use super::wechat_command::{self, SendCommand};
use super::{json, AichatClient, OnceLock, Regex, Value};

pub(super) enum Task {
    Usage,
    Command(SendCommand),
    Model(Turn),
    Semantic(SemanticTurn),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Read,
    Send,
}

pub(super) struct Turn {
    action: Action,
    // Unambiguous wordings work even if the model doesn't emit tool calls.
    explicit: Option<(String, String)>,
    direct_read: bool,
}

const ROUTE_PROMPT: &str = r#"只分类主人当前输入，不调用工具。返回 JSON 对象，action 为 send、read、compose、chat 或 clarify。send 的 text 必须逐字摘取本轮正文。新联系人优先于当前联系人，即使请求未写微信或发送动词和正文紧连，也要识别其明确给出的新联系人。recipient 必须填写用户输入中的名字或简称原文。示例：「给叶定邦发消息，这是测试」返回 {"action":"send","recipient":"叶定邦","text":"这是测试"}；「给传输转发消息明天见」返回 {"action":"send","recipient":"传输","text":"明天见"}。当前联系人及 composeMode 由应用提供。当主人用代词指代当前联系人，或 composeMode 为 true、已有当前联系人且输入是直接对联系人说的话时，send 的 recipient 填 null，例如「告诉他明天见」和「你打算去哪里吃饭」。查询消息用 read，recipient 遵循相同规则。如果 composeMode 为 true 且已有当前联系人，默认返回 compose，程序会把整条输入原样发给当前联系人。包括问候、陈述、带标点的话和向联系人提问。例如「你好啊」和「这次是真实内容，刚刚都是机器人发的」都返回 compose。只有查聊天记录、明确指定收件人或要求提取部分正文时优先用 read 或 send；明确要求不要发、要求其他平台操作、或明确对助手下达其他任务时返回 chat。发送或读取请求缺少必要信息才返回 clarify。未进入会话撰写模式的普通聊天返回 chat。"#;

pub(super) struct SemanticTurn {
    compose: bool,
    can_read: bool,
    send_grant: bool,
}

fn semantic_args<'a>(
    route: &'a Value,
    text: &'a str,
    recent: Option<&'a str>,
    compose: bool,
) -> Result<Option<(Action, &'a str, &'a str)>, String> {
    let clarify = || "请明确要发送的原文或要读取的微信会话。".to_owned();
    let action = match route["action"].as_str() {
        Some("chat") => return Ok(None),
        Some("compose")
            if compose && !text.trim().is_empty() && text.encode_utf16().count() <= 12000 =>
        {
            return Ok(Some((Action::Send, recent.ok_or_else(clarify)?, text)))
        }
        Some("send") => Action::Send,
        Some("read") => Action::Read,
        _ => return Err(clarify()),
    };
    let recipient = match route.get("recipient") {
        Some(Value::Null) => recent.ok_or_else(clarify)?,
        Some(Value::String(name))
            if !name.trim().is_empty()
                && name.encode_utf16().count() <= 100
                && text.contains(name.as_str())
                && !name.chars().any(char::is_control)
                && !matches!(
                    name.as_str(),
                    "他" | "她" | "他们" | "她们" | "对方" | "联系人" | "好友" | "所有人" | "大家"
                ) =>
        {
            match name.as_str() {
                "传输" | "传输助手" => "文件传输助手",
                name => name,
            }
        }
        _ => return Err(clarify()),
    };
    let body = if action == Action::Send {
        route["text"]
            .as_str()
            .filter(|body| {
                !body.trim().is_empty()
                    && body.encode_utf16().count() <= 12000
                    && text.contains(body)
            })
            .ok_or_else(clarify)?
    } else {
        ""
    };
    Ok(Some((action, recipient, body)))
}

impl SemanticTurn {
    pub(super) async fn run(
        self,
        service: &PersonaWechat,
        spec: &super::store::RunSpec,
        client: AichatClient,
        cancel: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<Option<String>, String> {
        if service.view(&spec.owner, &spec.id)["status"] != "已连接" {
            return Err("请在微信面板确认已连接所选窗口。".into());
        }
        let recent = if spec.context_mode == "isolated" {
            None
        } else {
            service.recent_recipient(&spec.owner, &spec.id)
        };
        let context = json!({"composeMode":self.compose,"currentRecipient":recent});
        let messages = vec![
            json!({"role":"system","content":format!("{ROUTE_PROMPT}\n应用提供的上下文数据：{context}")}),
            json!({"role":"user","content":spec.text}),
        ];
        let route = classify_wechat(client, messages, cancel).await?;
        let current = service.recent_recipient(&spec.owner, &spec.id);
        let recent = recent
            .as_deref()
            .filter(|name| current.as_deref() == Some(*name));
        let Some((action, recipient, body)) =
            semantic_args(&route, &spec.text, recent, self.compose)?
        else {
            return Ok(None);
        };
        if *cancel.borrow() {
            return Err("已取消".into());
        }
        let operation = async {
            match action {
                Action::Read if !self.can_read => {
                    Err("请在微信面板授权读取指定会话的可见消息。".into())
                }
                Action::Read => service
                    .read_chat(&spec.owner, &spec.id, recipient)
                    .await
                    .map_err(|e| e.message),
                Action::Send => service
                    .send(&spec.owner, &spec.id, recipient, body, self.send_grant)
                    .await
                    .map_err(|e| e.message),
            }
        };
        tokio::select! {
            biased;
            _ = cancel.changed() => Err("微信操作已中止。若正在发送，请先检查会话再决定是否重发。".into()),
            result = operation => result.map(Some),
        }
    }
}

fn request_text(text: &str) -> &str {
    let mut text = text.trim();
    for prefix in ["请你", "请", "麻烦", "帮我"] {
        text = text.strip_prefix(prefix).unwrap_or(text).trim_start();
    }
    text
}

impl Task {
    pub(super) fn from_input(input: &Value) -> Option<Self> {
        if input["ownerComposer"] != true {
            return None;
        }
        let text = request_text(input["text"].as_str()?);
        if text.starts_with("/微信") {
            return Some(
                wechat_command::from_composer(input)
                    .map(Self::Command)
                    .unwrap_or(Self::Usage),
            );
        }
        if input["wechatContextVersion"] == 1 {
            return Some(Self::Semantic(SemanticTurn {
                compose: input["wechatComposeMode"] == true,
                can_read: input["chatReadVersion"] == 1,
                send_grant: input["sendGrantVersion"] == 1,
            }));
        }
        if let Some(command) = wechat_command::from_composer(input) {
            return Some(Self::Command(command));
        }
        static FILE_TRANSFER_READ: OnceLock<Regex> = OnceLock::new();
        let file_transfer_read = FILE_TRANSFER_READ.get_or_init(|| {
            Regex::new(r"^(?:微信\s*)?(?:文件)?传输助手\s*(?:的\s*)?(?:最近|最新)(?:消息|聊天记录)[。？?]?$").unwrap()
        });
        static RECENT_CONTACT_READ: OnceLock<Regex> = OnceLock::new();
        let recent_contact = RECENT_CONTACT_READ.get_or_init(|| {
            Regex::new(r"^(?:和|与|跟)[ \t]*([^\s：:，,。？！?]{1,100}?)[ \t]*(?:的[ \t]*)?(?:最近|最新)[ \t]*(?:的[ \t]*)?(?:消息|聊天记录)[。？?]?$").unwrap()
        });
        let direct_recipient = if file_transfer_read.is_match(text) {
            Some("文件传输助手")
        } else {
            recent_contact
                .captures(text)
                .and_then(|captures| captures.get(1))
                .map(|name| name.as_str())
        };
        if let Some(recipient) = direct_recipient {
            return (input["chatReadVersion"].as_u64() == Some(1)
                && !matches!(
                    recipient,
                    "他" | "她" | "对方" | "联系人" | "好友" | "大家" | "所有人"
                ))
            .then_some(Self::Model(Turn {
                action: Action::Read,
                explicit: Some((recipient.into(), String::new())),
                direct_read: true,
            }));
        }
        if !text.contains("微信") && !text.to_ascii_lowercase().contains("wechat") {
            return None;
        }
        static SEND: OnceLock<Regex> = OnceLock::new();
        static READ: OnceLock<Regex> = OnceLock::new();
        static INTENT: OnceLock<Regex> = OnceLock::new();
        let send = SEND.get_or_init(|| Regex::new(r"^(?:发(?:送)?(?:一条|条|个)?消息给|发微信给)\s*(?:微信)?(?:上的?)?(?:联系人|好友)?\s*([^\r\n：:]{1,100}?)\s*(?:说\s*[：:]?|[：:])\s*([\s\S]+)$").unwrap());
        let read = READ.get_or_init(|| Regex::new(r"^(?:看(?:一下|看)?|查(?:看|一下|查)?|读(?:取|一下)?|翻一下)\s*微信(?:上的?)?(?:联系人|好友)?\s*(.{1,100}?)\s*(?:给我回复的消息|给我发的消息|回复我的消息|的(?:最新|最近)?(?:回复|消息|聊天记录))[。？?]?$").unwrap());
        let (action, explicit) = if let Some(c) = send.captures(text) {
            (Action::Send, Some((c[1].trim().into(), c[2].trim().into())))
        } else if let Some(c) = read.captures(text) {
            (Action::Read, Some((c[1].trim().into(), String::new())))
        } else {
            // An unstructured quote, exception or compound request cannot establish
            // authority for a model-selected recipient. Ask for one clear request.
            if [
                "不要",
                "别看",
                "别发",
                "不要读",
                "不用",
                "除了",
                "如果",
                "例如",
                "比如",
                "示例",
                "假设",
            ]
            .iter()
            .any(|part| text.contains(part))
            {
                return None;
            }
            let intent = INTENT.get_or_init(|| Regex::new(r"(?i)^(?:在微信|用微信|通过微信|给|向|把|发|转告|看|读|查|找|总结|read\b|check\b|send\b)").unwrap());
            if !intent.is_match(text) {
                return None;
            }
            let action = if text.starts_with(['看', '查', '读', '找', '总'])
                || text.to_ascii_lowercase().starts_with("read ")
                || text.to_ascii_lowercase().starts_with("check ")
            {
                Action::Read
            } else if text.contains('发')
                || text.contains("转告")
                || text.to_ascii_lowercase().starts_with("send ")
            {
                Action::Send
            } else {
                return None;
            };
            (action, None)
        };
        let version = match action {
            Action::Read => "chatReadVersion",
            Action::Send => "sendGrantVersion",
        };
        (input[version].as_u64() == Some(1)).then_some(Self::Model(Turn {
            action,
            explicit,
            direct_read: false,
        }))
    }
}

impl Turn {
    fn name(&self) -> &'static str {
        match self.action {
            Action::Read => "wechat_read_chat",
            Action::Send => "wechat_send_message",
        }
    }

    fn definition(&self) -> Value {
        let mut properties =
            json!({"recipient":{"type":"string","description":"本轮用户原文指定的微信联系人名称"}});
        let mut required = vec!["recipient"];
        let description = match self.action {
            Action::Read => "读取已授权微信窗口中指定会话当前可见的文字消息。",
            Action::Send => {
                properties["text"] =
                    json!({"type":"string","description":"用户在本轮明确要求发送的逐字原文"});
                required.push("text");
                "在本轮明确要求发送时，向指定微信会话发送用户给出的原文。"
            }
        };
        json!({"type":"function","function":{"name":self.name(),"description":description,"parameters":{
            "type":"object","properties":properties,"required":required,"additionalProperties":false}}})
    }

    fn arguments(&self, calls: &[ToolCall], input: &str) -> Result<(String, String), String> {
        let clarify = "请明确要读取的微信联系人，或提供要发送的会话全名和完整正文。";
        let call = match calls {
            [] => return self.explicit.clone().ok_or_else(|| clarify.to_owned()),
            [call] if call.name == self.name() => call,
            _ => return Err("本轮只支持一次明确的微信读取或发送，请分别提出请求。".into()),
        };
        let args: Value = serde_json::from_str(&call.arguments).map_err(|_| clarify)?;
        let recipient = args["recipient"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or(clarify)?;
        let text = if self.action == Action::Send {
            args["text"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
                .ok_or(clarify)?
        } else {
            ""
        };
        if let Some((expected, body)) = &self.explicit {
            if !expected.eq_ignore_ascii_case(recipient) || text != body {
                return Err(clarify.into());
            }
            return Ok((expected.clone(), body.clone()));
        } else if !input
            .to_ascii_lowercase()
            .contains(&recipient.to_ascii_lowercase())
            || !input.contains(text)
        {
            return Err(clarify.into());
        }
        Ok((recipient.into(), text.into()))
    }

    pub(super) async fn run(
        &self,
        service: &PersonaWechat,
        spec: &super::store::RunSpec,
        client: Option<AichatClient>,
        model: String,
        cancel: &mut tokio::sync::watch::Receiver<bool>,
    ) -> (Result<String, String>, u32, u32) {
        let state = service.view(&spec.owner, &spec.id);
        if state["connectionMode"] != "windows" || state["status"] != "已连接" {
            let status = state["status"].as_str().unwrap_or("未绑定");
            return (
                Err(format!(
                    "当前分身的 Windows 微信状态为「{status}」，请先在微信面板检查连接。"
                )),
                0,
                0,
            );
        }
        if self.action == Action::Read && state["windowsChatReadGranted"] != true {
            return (
                Err("请重新选择微信窗口并勾选「允许读取指定会话的可见消息」。".into()),
                0,
                0,
            );
        }
        let mut calls = Vec::new();
        if let Some(client) = client.filter(|_| !self.direct_read) {
            let messages = vec![
                json!({"role":"system","content":"仅解析当前用户的微信操作。对明确的请求调用提供的工具一次，逐字提取联系人与正文；遇到讨论、示例、否定或歧义时不要调用工具。"}),
                json!({"role":"user","content":spec.text}),
            ];
            match call_model_turn(
                client,
                model,
                messages,
                Some(vec![self.definition()]),
                cancel,
                None,
            )
            .await
            {
                Ok(turn) => calls = turn.tool_calls,
                Err(err) if self.explicit.is_none() => return (Err(err), 0, 0),
                Err(_) => {}
            }
        }
        if *cancel.borrow() {
            return (Err("已取消".into()), 0, 0);
        }
        let (recipient, text) = match self.arguments(&calls, &spec.text) {
            Ok(args) => args,
            Err(err) => return (Err(err), calls.len() as u32, 0),
        };
        let operation = async {
            match self.action {
                Action::Read => service.read_chat(&spec.owner, &spec.id, &recipient).await,
                // Only independently parsed, exact owner input can exercise a session send grant.
                Action::Send => {
                    service
                        .send(
                            &spec.owner,
                            &spec.id,
                            &recipient,
                            &text,
                            self.explicit.is_some(),
                        )
                        .await
                }
            }
        };
        let result = tokio::select! {
            biased;
            _=cancel.changed()=>Err("微信操作已中止。若正在发送，请先检查会话再决定是否重发。".into()),
            result=operation=>result.map_err(|e| e.message),
        };
        (result, 1, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_send_cannot_substitute_a_recipient_body_or_an_extra_call() {
        let text = "发消息给微信联系人小林说 周五见";
        let Some(Task::Model(turn)) =
            Task::from_input(&json!({"text":text,"ownerComposer":true,"sendGrantVersion":1}))
        else {
            panic!("missing turn")
        };
        let call = |name: &str, body: &str| ToolCall {
            id: "call".into(),
            name: "wechat_send_message".into(),
            arguments: json!({"recipient":name,"text":body}).to_string(),
        };
        for calls in [
            vec![call("其他人", "周五见")],
            vec![call("小林", "改写过的消息")],
            vec![call("小林", "周五见"), call("小林", "周五见")],
        ] {
            assert!(turn.arguments(&calls, text).is_err());
        }
        assert_eq!(
            turn.arguments(&[], text).unwrap(),
            ("小林".into(), "周五见".into())
        );
        assert!(Task::from_input(
            &json!({"text":"请解释怎么给微信好友发消息","ownerComposer":true,"sendGrantVersion":1})
        )
        .is_none());
    }
}
