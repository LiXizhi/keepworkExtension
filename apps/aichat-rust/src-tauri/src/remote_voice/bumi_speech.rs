//! Select the recipient of a complete utterance. Motion authorization and command
//! parsing remain with the Bumi capture that owned the physical press.
fn without_address(text: &str) -> Option<&str> {
    let text = text.trim();
    let rest = text
        .strip_prefix("小布米")
        .or_else(|| text.strip_prefix("布米"))
        .or_else(|| {
            text.get(..4)
                .filter(|prefix| prefix.eq_ignore_ascii_case("bumi"))
                .map(|_| &text[4..])
        })?;
    Some(
        rest.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '，' | ',' | '：' | ':')
        }),
    )
}

fn imperative(text: &str) -> &str {
    let text = text
        .trim()
        .trim_end_matches(['。', '.', '！', '!'])
        .trim_end();
    text.strip_prefix("请你")
        .or_else(|| text.strip_prefix('请'))
        .unwrap_or(text)
        .trim_start()
}

pub(crate) fn normalized_command(text: &str) -> &str {
    imperative(without_address(text).unwrap_or(text))
}

pub(crate) fn is_stop(text: &str) -> bool {
    let mut phrase = imperative(without_address(text).unwrap_or(text));
    for prefix in ["先", "马上", "立即", "赶快"] {
        if let Some(rest) = phrase.strip_prefix(prefix) {
            phrase = rest.trim_start();
            break;
        }
    }
    let phrase = phrase
        .strip_suffix("一下")
        .or_else(|| phrase.strip_suffix('吧'))
        .unwrap_or(phrase);
    matches!(
        phrase,
        "停止"
            | "停"
            | "停下"
            | "停下来"
            | "停止移动"
            | "停止跟随"
            | "停止行走"
            | "别走了"
            | "不要走了"
            | "取消导航"
    )
}

pub(crate) fn is_forward_step(text: &str) -> bool {
    matches!(
        imperative(without_address(text).unwrap_or(text)),
        "向前走一步" | "往前走一步" | "向前走1步" | "往前走1步"
    )
}

pub(crate) fn is_motion_instruction(text: &str) -> bool {
    let instruction = imperative(without_address(text).unwrap_or(text));
    if instruction.contains(['?', '？']) || instruction.ends_with(['吗', '么', '呢']) {
        return false;
    }
    // These verbs identify the intended recipient only. In particular, a single
    // step still has to match the controller's complete single-step grammar.
    [
        "向前",
        "向后",
        "向左",
        "向右",
        "往前",
        "往后",
        "往左",
        "往右",
        "前进",
        "后退",
        "左转",
        "右转",
        "左移",
        "右移",
        "走到",
        "走去",
        "前往",
        "靠近",
        "沿着",
        "绕开",
        "绕过",
        "从左侧绕",
        "从右侧绕",
        "跟着",
        "跟随",
        "看看",
        "看一下",
        "识别",
        "挥手",
        "握手",
        "握个手",
        "欢呼",
        "跳舞",
        "跳个舞",
        "跳支舞",
        "跳一支舞",
        "进入行走模式",
        "进入全身行走模式",
    ]
    .iter()
    .any(|prefix| instruction.starts_with(prefix))
        || is_stop(text)
}

pub(crate) fn is_addressed_command(text: &str) -> bool {
    without_address(text).is_some() && is_motion_instruction(text)
}

pub(crate) fn is_addressed_forward_step(text: &str) -> bool {
    without_address(text).is_some() && is_forward_step(text)
}

/// Background navigation accepts a single addressed destination, with no
/// gestures, distance estimates or other clauses attached to the movement.
pub(crate) fn addressed_destination(text: &str) -> Option<&str> {
    if text.len() > 480 || text.chars().any(char::is_control) { return None; }
    let phrase = imperative(without_address(text)?);
    let destination = ["走到", "走去", "前往"].iter()
        .find_map(|verb| phrase.strip_prefix(verb))?.trim();
    let target = ["旁边", "身旁", "附近", "旁", "处"].iter()
        .find_map(|suffix| destination.strip_suffix(suffix))?.trim();
    let target = target.strip_suffix('的').unwrap_or(target).trim();
    let lower = target.to_ascii_lowercase();
    let measured = lower.strip_suffix('远').unwrap_or(&lower).trim_end();
    let distance = ["毫米", "厘米", "公分", "米", "mm", "cm", "m"].iter()
        .find_map(|unit| measured.strip_suffix(unit))
        .is_some_and(|amount| amount.trim_end().ends_with(|ch: char| {
            ch.is_ascii_digit() || "０１２３４５６７８９零〇一二两三四五六七八九十百千万半几".contains(ch)
        }) || amount.ends_with("多少") || amount.ends_with("若干"));
    if distance {
        return None;
    }
    if target.is_empty() || target.chars().count() > 64
        || target.contains(['，', ',', '。', '！', '!', '？', '?', '；', ';'])
        || ["不要", "别走", "别去", "然后", "接着", "并且", "能不能", "可不可以", "要不要"]
            .iter().any(|word| target.contains(word)) {
        return None;
    }
    Some(target)
}

pub(crate) fn addressed_forward_steps(text: &str) -> Option<u64> {
    let phrase = imperative(without_address(text)?);
    let amount = ["向前走", "往前走", "向前", "往前", "前进"].iter()
        .find_map(|prefix| phrase.strip_prefix(prefix))?
        .strip_suffix('步')?;
    let count = match amount {
        "二" | "两" => 2, "三" | "散" => 3, "四" => 4, "五" => 5,
        "六" => 6, "七" => 7, "八" => 8, "九" => 9, "十" => 10,
        value => value.parse().ok()?,
    };
    (2..=10).contains(&count).then_some(count)
}

pub(crate) fn needs_motion_feedback(text: &str) -> bool {
    is_addressed_forward_step(text) || addressed_forward_steps(text).is_some() || addressed_destination(text).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_addressed_single_destinations_start_pet_navigation() {
        assert_eq!(addressed_destination("小布米，走到灭火器的旁边。"), Some("灭火器"));
        assert_eq!(addressed_destination("小布米，走到红色灭火器处。"), Some("红色灭火器"));
        assert_eq!(addressed_destination("小布米，走到距离灭火器5厘米处。"), None);
        assert_eq!(addressed_destination("小布米，走到灭火器的５厘米处。"), None);
        assert_eq!(addressed_destination("小布米，走到2米旁边。"), None);
        assert_eq!(addressed_destination("Bumi, 请前往门附近"), Some("门"));
        for text in ["走到灭火器旁边", "小布米，走到门旁边吗？", "小布米，走到的旁边",
            "小布米，走到门然后走到花盆旁边", "小布米，向前走一步", "小布米，前往门附近\n然后停下"] {
            assert_eq!(addressed_destination(text), None, "{text}");
        }
    }
    #[test]
    fn chat_and_bumi_share_one_record_key() {
        for text in [
            "小布米向前走一步。",
            "小布米，向前走一步",
            "Bumi, 请挥手",
            "小布米，走到灭火器旁边",
        ] {
            assert!(is_addressed_command(text), "{text}");
        }
        for text in [
            "今天天气怎么样",
            "小布米今天怎么样",
            "小布米，向前走一步吗？",
            "他说小布米向前走一步",
            "向前走一步",
        ] {
            assert!(!is_addressed_command(text), "{text}");
        }
        assert!(is_stop("停下来！"));
        assert!(!is_stop("停止了吗？"));
    }
}
