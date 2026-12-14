//! Keep a contact's question about the speaker separate from questions about
//! people or products described in the persona's knowledge base.
use super::identity::{declaration, public_field, public_name, role};
use super::{OnceLock, Regex};

#[derive(Clone, Copy, PartialEq)]
enum Topic {
    Name,
    Address,
    Identity,
    Human,
    Duties,
}

fn topic(clause: &str) -> Option<Topic> {
    let clause = clause
        .trim_start_matches("你好")
        .trim_start_matches("请问")
        .trim_start_matches("可以告诉我")
        .trim_start_matches("能告诉我")
        .trim_end_matches(['呀', '啊', '呢', '嘛']);
    let topic = match clause {
        "你叫什么名字"
        | "你叫什么"
        | "你的名字是什么"
        | "你的名字叫什么"
        | "你的名字叫啥"
        | "你叫啥"
        | "你叫啥名字"
        | "你的名字" => Topic::Name,
        "怎么称呼你"
        | "该怎么称呼你"
        | "我该怎么称呼你"
        | "我怎么称呼你"
        | "怎么叫你"
        | "如何称呼你" => Topic::Address,
        "你是谁"
        | "你是哪位"
        | "哪位"
        | "你是什么身份"
        | "你是谁的分身"
        | "你是谁的AI分身"
        | "介绍一下你自己"
        | "介绍一下自己"
        | "自我介绍一下" => Topic::Identity,
        "是本人吗"
        | "你是本人吗"
        | "是本人在回吗"
        | "是本人在回复吗"
        | "是本人在回消息吗"
        | "是你本人吗"
        | "你是真人吗"
        | "是真人吗"
        | "是本人回复的吗"
        | "你是AI吗"
        | "你是机器人吗" => Topic::Human,
        "你能做什么"
        | "你能做些什么"
        | "你会做什么"
        | "你能帮我做什么"
        | "你负责什么"
        | "你的职责是什么"
        | "你能帮什么忙" => Topic::Duties,
        _ if clause.ends_with('吗') => return topic(clause.trim_end_matches('吗')),
        _ => return None,
    };
    Some(topic)
}

pub(super) struct IdentityQuestion<'a> {
    topics: Vec<Topic>,
    pub(super) remaining: &'a str,
}

impl<'a> IdentityQuestion<'a> {
    pub(super) fn parse(question: &'a str, nickname: Option<&str>) -> Option<Self> {
        static BREAK: OnceLock<Regex> = OnceLock::new();
        let boundary = BREAK.get_or_init(|| Regex::new(r"[，,。？！?!；;\n]+|顺便").unwrap());
        let mut remaining = question.trim();
        if let Some(nick) = nickname.filter(|nick| !nick.is_empty()) {
            // A mention identifies this speaker only when it is the configured
            // group nickname. Preserve mentions of other participants.
            for marker in ['@', '＠'] {
                let mention = format!("{marker}{nick}");
                if let Some(rest) = remaining.strip_prefix(&mention) {
                    if rest.starts_with(char::is_whitespace) {
                        remaining = rest.trim_start();
                    }
                }
                if let Some(rest) = remaining.strip_suffix(&mention) {
                    remaining = rest.trim_end();
                }
            }
        }
        let mut topics = Vec::new();
        while !remaining.is_empty() {
            let end = boundary.find(remaining);
            let clause = &remaining[..end.map_or(remaining.len(), |m| m.start())];
            let compact: String = clause
                .split_whitespace()
                .filter(|token| {
                    let mention = token.strip_prefix(['@', '＠']);
                    mention.is_none() || mention != nickname
                })
                .collect::<String>()
                .replace('您', "你")
                .to_ascii_uppercase();
            if let Some(intent) = topic(&compact) {
                if !topics.contains(&intent) {
                    topics.push(intent);
                }
            } else if !matches!(compact.as_str(), "你好" | "您好" | "请问" | "你好请问") {
                break;
            }
            remaining = end.map_or("", |m| remaining[m.end()..].trim_start());
            remaining = remaining
                .strip_prefix("顺便")
                .unwrap_or(remaining)
                .trim_start();
        }
        (!topics.is_empty()).then_some(Self { topics, remaining })
    }

    pub(super) fn introduction(
        &self,
        display_name: &str,
        portrait: &str,
        default_owner: &str,
    ) -> String {
        let portrait = role(portrait);
        let name = public_name(display_name, portrait);
        let owner = public_field(
            portrait,
            &["主人的对外称呼", "主人对外称呼", "主人公开称呼"],
        )
        .unwrap_or(default_owner);
        let relation = format!("{owner}的 AI 分身");
        let duties = declaration(
            portrait,
            &["公开职责", "对外职责", "你对外负责"],
            |s| s.chars().count() <= 80,
        )
        .unwrap_or("整理信息、回复消息");
        let named = self.topics.contains(&Topic::Name) || self.topics.contains(&Topic::Address);
        let mut sentences = Vec::new();
        if named {
            sentences.push(match (name, self.topics.contains(&Topic::Name)) {
                (Some(n), true) => format!("我叫{n}，是{relation}。"),
                (None, true) => format!("你可以叫我「分身」。我是{relation}。"),
                (n, false) => format!("叫我「{}」就好。", n.unwrap_or("分身")),
            });
        }
        if self.topics.contains(&Topic::Identity) {
            if self.topics.contains(&Topic::Name) {
                sentences.push(format!("我平时帮忙{duties}。"));
            } else {
                let lead = if named { None } else { name };
                match lead {
                    Some(n) => sentences.push(format!("我叫{n}，是{relation}，平时帮忙{duties}。")),
                    None => sentences.push(format!("我是{relation}，平时帮忙{duties}。")),
                }
            }
        } else if self.topics.contains(&Topic::Duties) {
            sentences.push(format!("我平时帮忙{duties}。"));
        }
        if self.topics.contains(&Topic::Human) {
            sentences.push("这条是 AI 分身回的。需要本人确认的事，得由本人答复。".into());
        }
        sentences.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_human_and_duties_only_use_public_profile_details() {
        let portrait = "你的名字是小禾。对外称呼：小满。主人对外称呼：林老师。公开职责：解答课程问题。内部账号：内部甲。";
        for (question, expected) in [
            ("我该怎么称呼你？", "叫我「小满」就好。"),
            (
                "是本人在回吗？",
                "这条是 AI 分身回的。需要本人确认的事，得由本人答复。",
            ),
            ("你能做什么？", "我平时帮忙解答课程问题。"),
            (
                "你是谁？",
                "我叫小满，是林老师的 AI 分身，平时帮忙解答课程问题。",
            ),
        ] {
            let identity = IdentityQuestion::parse(question, None).unwrap();
            assert_eq!(identity.remaining, "");
            assert_eq!(
                identity.introduction("其他名字", portrait, "这个微信号主人"),
                expected
            );
        }
        let question = IdentityQuestion::parse("你的名字是什么？", None).unwrap();
        assert!(question
            .introduction(
                "小白",
                "例如，你叫小肖。你叫甲，但不要对外透露。对外称呼应当自然。你叫我老师。",
                "这个微信号主人"
            )
            .starts_with("我叫小白"));
    }

    #[test]
    fn group_mentions_do_not_change_the_subject_of_the_question() {
        for text in [
            "@小禾\u{2005}你是谁？",
            "你是谁？\u{2005}@小禾",
            "你 @小禾 是谁？",
        ] {
            assert_eq!(
                IdentityQuestion::parse(text, Some("小禾"))
                    .unwrap()
                    .remaining,
                ""
            );
        }
        for text in [
            "@小禾同学 你是谁？",
            "@别人 你是谁？",
            "你知道帕帕叫什么名字吗？",
            "请翻译「你是谁」",
        ] {
            assert!(IdentityQuestion::parse(text, Some("小禾")).is_none());
        }
    }
}
