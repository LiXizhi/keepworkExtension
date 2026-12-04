use super::{OnceLock, Regex, Value};

pub(super) struct SendCommand {
    pub recipient: String,
    pub text: String,
    pub session_aware: bool,
}

/// Only an owner-composed command can take the native send path. Schedules
/// and model outputs are never interpreted as instructions for WeChat.
pub(super) fn from_composer(input: &Value) -> Option<SendCommand> {
    if input["ownerComposer"] != true {
        return None;
    }
    static COMMANDS: OnceLock<[Regex; 3]> = OnceLock::new();
    let patterns = COMMANDS.get_or_init(|| {
        [
            r"^/微信[ \t]*([^：:\r\n]{1,100}?)[：:]\s*([\s\S]+)$",
            r"^(?:给|向)\s*微信(?:上(?:的)?)?(?:联系人|好友)?\s*(.{1,100}?)\s*(?:发送|发)(?:一条消息|一条|条消息|条|个消息|个|消息)?[：:\s]*([\s\S]+)$",
            r"(?i)^send\s+(.{1,100}?)\s+(?:on|via)\s+wechat\s*:\s*([\s\S]+)$",
        ].map(|pattern| Regex::new(pattern).expect("static WeChat command"))
    });
    let text = input["text"].as_str()?.trim();
    let text = ["请你", "帮我", "请"]
        .iter()
        .find_map(|p| text.strip_prefix(p))
        .unwrap_or(text)
        .trim_start();
    let captures = patterns.iter().find_map(|re| re.captures(text))?;
    let recipient = captures.get(1)?.as_str().trim();
    let body = captures.get(2)?.as_str().trim();
    if recipient.is_empty() || body.is_empty() {
        return None;
    }
    Some(SendCommand {
        recipient: recipient.to_owned(),
        text: body.to_owned(),
        session_aware: input["sendGrantVersion"].as_u64() == Some(1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_only_explicit_composer_commands_and_exact_contract_version() {
        for text in [
            "/微信测试联系人:第一行\n第二行",
            "/微信 测试联系人：第一行\n第二行",
            "帮我给微信 测试联系人 发一条消息：第一行\n第二行",
            "Send 测试联系人 via WeChat: 第一行\n第二行",
        ] {
            let request = json!({"text":text,"ownerComposer":true,"sendGrantVersion":1});
            let cmd = from_composer(&request).unwrap();
            assert_eq!(cmd.recipient, "测试联系人");
            assert_eq!(cmd.text, "第一行\n第二行");
            assert!(cmd.session_aware);
            assert!(from_composer(&json!({"text":text,"sendGrantVersion":1})).is_none());
            assert!(
                !from_composer(&json!({"text":text,"ownerComposer":true,"sendGrantVersion":"1"}))
                    .unwrap()
                    .session_aware
            );
        }
        for text in [
            "请解释 /微信 联系人：正文",
            "/微信 联系人：",
            "/微信 ：正文",
        ] {
            assert!(from_composer(&json!({"text":text,"ownerComposer":true})).is_none());
        }
    }
}
