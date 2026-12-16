//! Read-only structural snapshot of an already open, authorized WeChat conversation.
use super::super::wechat::{contains_alias, mentions_nickname, GroupMessage};
use super::PersonaError;
use serde_json::{json, Value};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::*,
    System::{Com::*, Ole::*},
    UI::{Accessibility::*, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

pub(super) fn snapshot(input: &Value) -> Result<Value, PersonaError> {
    let unavailable = || PersonaError::bad("无法核对当前微信会话的消息控件");
    let private = input["action"] == "observe-private-state";
    let recipient = input["recipient"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(if private { Some("") } else { None })
        .ok_or_else(unavailable)?;
    let hwnd = input["window"]["hwnd"]
        .as_str()
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(unavailable)?;
    let pid = input["window"]["pid"].as_u64().ok_or_else(unavailable)?;
    let aliases: Vec<_> = input["groupAliases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let result = unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|_| unavailable())?;
        let hwnd = HWND(hwnd as *mut _);
        let result = if private {
            read_private_state(hwnd, pid, &input["contacts"])
        } else if input["action"] == "observe-group-notice" {
            read_group_notice(
                hwnd,
                pid,
                recipient,
                input["nickname"].as_str(),
                &aliases,
                input["includeOpenChat"] == true,
            )
        } else {
            let hash = (input["action"] == "verify-group-preview")
                .then(|| input["previewHash"].as_str())
                .flatten();
            read_snapshot(
                hwnd,
                pid,
                recipient,
                hash.map(|hash| (hash, aliases.as_slice())),
            )
        };
        CoUninitialize();
        result
    };
    result
        .map_err(|error| PersonaError::bad(format!("无法读取微信控件（{}）", error.code())))?
        .ok_or_else(unavailable)
}

fn badge_on_row(row: RECT, badge: RECT) -> bool {
    let mid_y = badge.top.saturating_add(badge.bottom) / 2;
    let mid_x = badge.left.saturating_add(badge.right) / 2;
    mid_y >= row.top
        && mid_y < row.bottom
        && mid_x >= row.left.saturating_sub(48)
        && mid_x <= row.right
}

fn private_row(label: &str, recipient: &str) -> Option<Value> {
    let rest = label.strip_prefix(recipient)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut unread = false;
    for line in rest.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if matches!(line, "置顶" | "置顶聊天" | "Pinned" | "Pinned chat") {
            continue;
        }
        let mut text = line;
        if let Some((count, tail)) = line.strip_prefix('[').and_then(|s| s.split_once("条]")) {
            if count.parse::<u32>().is_ok_and(|n| n > 0) {
                unread = true;
                text = tail.trim();
                if text.is_empty() {
                    continue;
                }
            }
        }
        return (text.chars().count() <= 1000).then(|| json!({"preview":text,"unread":unread}));
    }
    None
}

// Inspect only configured session rows. A preview is evidence of a change,
// never authority to reply until the actual incoming bubble is verified.
unsafe fn read_private_state(
    hwnd: HWND,
    pid: u64,
    contacts: &Value,
) -> windows::core::Result<Option<Value>> {
    use std::collections::{HashMap, HashSet};
    let Some(names) = contacts
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 50)
    else {
        return Ok(None);
    };
    let targets: HashSet<&str> = names.iter().filter_map(Value::as_str).collect();
    let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
    automation.SetConnectionTimeout(1500)?;
    automation.SetTransactionTimeout(2000)?;
    let root = automation.ElementFromHandle(hwnd)?;
    if root.CurrentProcessId()? as u64 != pid {
        return Ok(None);
    }
    let walker = automation.RawViewWalker()?;
    let mut stack = vec![root];
    let mut rows = HashMap::new();
    let mut seen = HashSet::new();
    let mut placed = Vec::new();
    let mut badges = Vec::new();
    let mut opened = None;
    let mut count = 0;
    while let Some(e) = stack.pop() {
        count += 1;
        if count > 1000 {
            return Ok(None);
        }
        let id = e.CurrentAutomationId()?.to_string();
        if e.CurrentProcessId()? as u64 != pid {
            continue;
        }
        let class = e.CurrentClassName().unwrap_or_default().to_string();
        if class == "mmui::XBadge" && e.CurrentIsOffscreen().is_ok_and(|value| !value.as_bool()) {
            if let Ok(rect) = e.CurrentBoundingRectangle() {
                badges.push(rect);
            }
        }
        if let Some(name) = id.strip_prefix("session_item_") {
            if !e.CurrentIsOffscreen()?.as_bool()
                && e.CurrentControlType()? == UIA_ListItemControlTypeId
            {
                let rect = e.CurrentBoundingRectangle().ok();
                if let Some(rect) = rect {
                    placed.push((rect.top, name.to_owned(), rect));
                }
                if targets.contains(name) {
                    if seen.insert(name.to_owned()) {
                        if let Some(row) = private_row(&e.CurrentName()?.to_string(), name) {
                            rows.insert(name.to_owned(), row);
                        }
                    } else {
                        rows.remove(name);
                        placed.retain(|(_, item, _)| item != name);
                    }
                }
            }
            continue;
        }
        if id == "chat_message_list" {
            continue;
        }
        if id.ends_with(".current_chat_name_label")
            && !e.CurrentIsOffscreen()?.as_bool()
            && e.CurrentControlType()? == UIA_TextControlTypeId
        {
            let name = e.CurrentName()?.to_string();
            if opened.replace(name).is_some() {
                return Ok(None);
            }
        }
        let mut child = walker.GetFirstChildElement(&e);
        while let Ok(el) = child {
            child = walker.GetNextSiblingElement(&el);
            stack.push(el);
        }
    }
    placed.sort_by_key(|(top, _, _)| *top);
    for (index, (_, name, rect)) in placed.iter().enumerate() {
        let Some(row) = rows.get_mut(name) else {
            continue;
        };
        if index < 4 {
            row["nearTop"] = json!(true);
        }
        if badges.iter().any(|badge| badge_on_row(*rect, *badge)) {
            row["unread"] = json!(true);
        }
    }
    let opened = opened.filter(|name| targets.contains(name.as_str()));
    let snapshot = match opened.as_deref() {
        Some(name) => read_snapshot(hwnd, pid, name, None)?,
        None => None,
    };
    Ok(Some(
        json!({"verified":true,"opened":opened,"rows":rows,"snapshot":snapshot}),
    ))
}

unsafe fn read_group_notice(
    hwnd: HWND,
    pid: u64,
    recipient: &str,
    nickname: Option<&str>,
    aliases: &[&str],
    include_open_chat: bool,
) -> windows::core::Result<Option<Value>> {
    let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
    automation.SetConnectionTimeout(1500)?;
    automation.SetTransactionTimeout(2000)?;
    let root = automation.ElementFromHandle(hwnd)?;
    if root.CurrentProcessId()? as u64 != pid {
        return Ok(None);
    }
    let walker = automation.RawViewWalker()?;
    let target_id = format!("session_item_{recipient}");
    let mut stack = vec![root];
    let mut row = None;
    let mut group_open = false;
    let mut count = 0;
    while let Some(element) = stack.pop() {
        count += 1;
        if count > 1000 {
            return Ok(None);
        }
        let automation_id = element
            .CurrentAutomationId()
            .unwrap_or_default()
            .to_string();
        if automation_id.ends_with(".current_chat_name_label")
            && element.CurrentProcessId()? as u64 == pid
            && element.CurrentControlType()? == UIA_TextControlTypeId
            && !element.CurrentIsOffscreen()?.as_bool()
            && element.CurrentName()? == recipient
        {
            group_open = true;
        }
        if automation_id == target_id
            && element.CurrentProcessId()? as u64 == pid
            && !element.CurrentIsOffscreen()?.as_bool()
            && element.CurrentControlType()? == UIA_ListItemControlTypeId
            && row.replace(element.clone()).is_some()
        {
            return Ok(None);
        }
        let mut child = walker.GetFirstChildElement(&element);
        while let Ok(element) = child {
            child = walker.GetNextSiblingElement(&element);
            stack.push(element);
        }
    }
    let Some(row) = row else {
        return Ok(None);
    };
    let name = row.CurrentName()?.to_string();
    if row.CurrentAutomationId()? != target_id.as_str() || row.CurrentIsOffscreen()?.as_bool() {
        return Ok(None);
    }
    let mut notice = group_notice_with_aliases(&name, recipient, group_open, nickname, aliases);
    // Read both views inside the same pair of signed-window checks. Reject
    // mixed snapshots if the session preview advanced during enumeration.
    if include_open_chat
        && group_open
        && (nickname.is_some() || !aliases.is_empty())
        && notice["groupMentionBadge"].is_null()
    {
        let Some(chat) = read_snapshot(hwnd, pid, recipient, None)? else {
            return Ok(None);
        };
        if row.CurrentName()? != name.as_str() || row.CurrentIsOffscreen()?.as_bool() {
            return Ok(None);
        }
        notice["openChat"] = chat;
    }
    Ok(Some(notice))
}

#[cfg(test)]
pub(in crate::personas) fn group_notice_from_row(
    name: &str,
    recipient: &str,
    group_open: bool,
    nickname: Option<&str>,
) -> Value {
    group_notice_with_aliases(name, recipient, group_open, nickname, &[])
}

pub(in crate::personas) fn group_notice_with_aliases(
    name: &str,
    recipient: &str,
    group_open: bool,
    nickname: Option<&str>,
    aliases: &[&str],
) -> Value {
    let mention_badge = group_mention_badge(name, recipient);
    let preview = group_row_preview(name, recipient);
    let mention_preview = mention_badge.filter(|count| *count <= 20).and(preview);
    let mut notice = json!({"verified":true,"recipient":recipient,"groupMentionBadge":mention_badge,"mentionPreview":mention_preview.map(|(_,body)| body),"mentionSender":mention_preview.and_then(|(sender,_)| sender),"noticeKey":mention_preview.map(|_| name),"groupOpen":group_open});
    if let (None, Some((Some(sender), body))) = (mention_badge, preview) {
        if nickname.is_none() && aliases.is_empty() {
            return notice;
        }
        let alias = contains_alias(body, aliases);
        if alias {
            notice["aliasMention"] = json!(true);
        }
        // The session list omits native quotes. A changed sender/body is a
        // candidate for inspection only; never authorize a reply from it.
        let candidate = json!({"sender":sender,"text":body});
        let count = group_row_content(name, recipient).and_then(|(count, _)| count);
        if !group_open && nickname.is_some_and(|name| mentions_nickname(body, name)) {
            notice["nicknameMention"] = candidate;
        } else if nickname.is_some()
            || alias
            || group_open
            || count.is_some_and(|n| (2..=20).contains(&n))
        {
            notice["quoteCandidate"] = candidate;
        } else {
            // Record a baseline without opening unrelated conversations.
            notice["noticeKey"] = json!(format!("{sender}\n{body}"));
        }
        notice["rowUnread"] = json!(count.is_some());
        notice["rowUnreadCount"] = json!(count);
    }
    notice
}

unsafe fn read_snapshot(
    hwnd: HWND,
    pid: u64,
    recipient: &str,
    notice_hash: Option<(&str, &[&str])>,
) -> windows::core::Result<Option<Value>> {
    let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
    automation.SetConnectionTimeout(1500)?;
    automation.SetTransactionTimeout(2000)?;
    let root = automation.ElementFromHandle(hwnd)?;
    if root.CurrentProcessId()? as u64 != pid {
        return Ok(None);
    }
    let walker = automation.RawViewWalker()?;
    let header_id = "content_view.top_content_view.title_h_view.left_v_view.left_content_v_view.left_ui_.big_title_line_h_view.current_chat_name_label";
    let mut stack = vec![root];
    let mut header = None;
    let mut transcript = None;
    let session_id = format!("session_item_{recipient}");
    let mut session = None;
    let mut duplicate_session = false;
    let mut group_title = false;
    let mut count = 0;
    while let Some(element) = stack.pop() {
        count += 1;
        if count > 1000 {
            return Ok(None);
        }
        let id = element
            .CurrentAutomationId()
            .unwrap_or_default()
            .to_string();
        if id.ends_with(".current_chat_count_label")
            && element.CurrentProcessId()? as u64 == pid
            && (notice_hash.is_some() || !element.CurrentIsOffscreen()?.as_bool())
            && element.CurrentControlType()? == UIA_TextControlTypeId
        {
            let text = element.CurrentName()?.to_string();
            group_title |= text
                .trim_matches(|c: char| c.is_whitespace() || c == '(' || c == ')')
                .parse::<u32>()
                .is_ok_and(|count| count > 1);
        }
        if id == session_id
            && element.CurrentProcessId()? as u64 == pid
            && (notice_hash.is_some() || !element.CurrentIsOffscreen()?.as_bool())
            && element.CurrentControlType()? == UIA_ListItemControlTypeId
        {
            duplicate_session |= session.replace(element.clone()).is_some();
        }
        if (id == header_id || id == "chat_message_list")
            && element.CurrentProcessId()? as u64 == pid
            && (notice_hash.is_some() || !element.CurrentIsOffscreen()?.as_bool())
        {
            let kind = element.CurrentControlType()?;
            let slot = if id == header_id && kind == UIA_TextControlTypeId {
                Some(&mut header)
            } else if id == "chat_message_list" && kind == UIA_ListControlTypeId {
                Some(&mut transcript)
            } else {
                None
            };
            if slot.is_some_and(|slot| slot.replace(element.clone()).is_some()) {
                return Ok(None);
            }
        }
        let mut child = walker.GetFirstChildElement(&element);
        while let Ok(element) = child {
            child = walker.GetNextSiblingElement(&element);
            stack.push(element);
        }
    }
    let (Some(header), Some(transcript)) = (header, transcript) else {
        return Ok(None);
    };
    if header.CurrentName()? != recipient {
        return Ok(None);
    }
    let session = session.filter(|_| !duplicate_session);
    let session_label = || {
        session
            .as_ref()?
            .CurrentName()
            .ok()
            .map(|name| name.to_string())
    };
    let label = session_label();
    if let Some((hash, aliases)) = notice_hash {
        let Some(row) = label else { return Ok(None) };
        if !group_title || transcript.CurrentClassName()? != "mmui::RecyclerListView" {
            return Ok(None);
        }
        let last = walker.GetLastChildElement(&transcript)?;
        if last.CurrentProcessId()? as u64 != pid
            || last.CurrentControlType()? != UIA_ListItemControlTypeId
            || last.CurrentClassName()? != "mmui::ChatTextItemView"
            || !last
                .CurrentAutomationId()?
                .to_string()
                .ends_with("chat_bubble_item_view")
        {
            return Ok(None);
        }
        let bubble = last.CurrentName()?.to_string();
        // The exact one-unread row and matching sender preview establish
        // incoming direction even while the desktop avatar pixels are unavailable.
        let confirmed = !contains_alias(&bubble, aliases)
            && ordinary_group_preview(recipient, &row, &bubble, hash)
            && session_label().as_ref() == Some(&row)
            && header.CurrentName()? == recipient
            && runtime_id(&last)? == runtime_id(&walker.GetLastChildElement(&transcript)?)?
            && last.CurrentName()? == bubble.as_str();
        return Ok(Some(json!({"ordinaryGroupNotice":confirmed})));
    }
    let mention_badge = label
        .as_deref()
        .and_then(|row| group_mention_badge(row, recipient));
    let transcript_id = runtime_id(&transcript)?;
    let mut bubble_ids = Vec::new();
    let mut directions = Vec::new();
    let mut questions = Vec::new();
    let mut child = walker.GetFirstChildElement(&transcript);
    while let Ok(element) = child {
        child = walker.GetNextSiblingElement(&element);
        if element.CurrentProcessId()? as u64 == pid
            && !element.CurrentIsOffscreen()?.as_bool()
            && element
                .CurrentAutomationId()?
                .to_string()
                .ends_with("chat_bubble_item_view")
            && element.CurrentControlType()? == UIA_ListItemControlTypeId
        {
            bubble_ids.push(runtime_id(&element)?);
            let direction = element
                .CurrentBoundingRectangle()
                .ok()
                .and_then(|row| avatar_direction(hwnd, row));
            // Keep the text when the avatar side cannot be classified. An already
            // open private chat still has to answer that new bubble.
            let question = if direction != Some("outgoing")
                && element.CurrentClassName()? == "mmui::ChatTextItemView"
            {
                let text = element.CurrentName()?.to_string();
                (!text.trim().is_empty() && text.chars().count() <= 1_000).then_some(text)
            } else {
                None
            };
            directions.push(direction);
            questions.push(question);
        }
        if bubble_ids.len() > 100 {
            return Ok(None);
        }
    }
    if header.CurrentName()? != recipient || transcript_id != runtime_id(&transcript)? {
        return Ok(None);
    }
    let latest_sender = if group_title && label.is_some() && label == session_label() {
        label
            .as_deref()
            .and_then(|row| latest_group_sender(row, recipient, questions.last()?.as_deref()?))
    } else {
        None
    };
    Ok(Some(
        json!({"verified":true,"recipient":recipient,"transcriptId":transcript_id,"bubbleIds":bubble_ids,"directions":directions,"questions":questions,"groupMentionBadge":mention_badge,"isGroup":group_title,"latestSender":latest_sender}),
    ))
}

fn ordinary_group_preview(recipient: &str, row: &str, bubble: &str, hash: &str) -> bool {
    use base64::Engine;
    use sha2::{Digest, Sha256};

    let Some((Some(1), content)) = group_row_content(row, recipient) else {
        return false;
    };
    let Some((Some(sender), text)) = group_row_preview(row, recipient) else {
        return false;
    };
    let lowered = content.to_lowercase();
    if bubble != text
        || text.len() > 4000
        || text.contains(['@', '＠', '…', '[', ']', '\r', '\n'])
        || text.contains("...")
        || content.contains(['@', '＠'])
        || [
            "提到了你",
            "提及了你",
            "mentioned you",
            "mentioned everyone",
        ]
        .iter()
        .any(|s| lowered.contains(*s))
    {
        return false;
    }
    let matches = |preview: &str| {
        let mut digest = Sha256::new();
        digest.update(b"group-preview\0\0");
        digest.update(preview.as_bytes());
        base64::engine::general_purpose::STANDARD.encode(digest.finalize()) == hash
    };
    matches(text) || matches(&format!("{sender}: {text}")) || matches(&format!("{sender}：{text}"))
}

#[cfg(test)]
#[test]
fn wechat_unrelated_group_requires_one_exact_incoming_message_and_full_popup() {
    let hash = "/Nhu18IT+8T+y9Lp2XfzFTrLWUO7PcSwD/Zt3j0OOcM=";
    let row = "工作群\n[1条]\n小陈: 午饭见\n12:01";
    assert!(ordinary_group_preview("工作群", row, "午饭见", hash));
    assert!(!ordinary_group_preview("群", row, "午饭见", hash));
    assert!(!ordinary_group_preview("工作群", row, "过期消息", hash));
    assert!(!ordinary_group_preview(
        "工作群",
        row,
        "午饭见",
        "different popup"
    ));
    for altered in [
        row.replace("[1条]", "[2条]"),
        row.replace("[1条]", ""),
        row.replace("小陈:", "[有人@我] 小陈:"),
        row.replace("小陈:", "其他人:"),
        row.replace("小陈: ", ""),
        row.replace("午饭见", "午饭见…"),
    ] {
        assert!(!ordinary_group_preview("工作群", &altered, "午饭见", hash));
    }
}

// Only the first preview line of the exact session row can attribute a bubble.
// WeChat may put the unread count and mention badge on separate lines.
fn group_row_content<'a>(row: &'a str, recipient: &str) -> Option<(Option<u32>, &'a str)> {
    let rest = row.strip_prefix(recipient)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut raw = rest.trim_start();
    if let Some((pin, tail)) = raw.split_once('\n') {
        if matches!(pin.trim(), "置顶" | "置顶聊天" | "Pinned" | "Pinned chat") {
            raw = tail.trim_start();
        }
    }
    if let Some((count, tail)) = raw.strip_prefix('[').and_then(|s| s.split_once("条]")) {
        if let Some(count) = count.parse::<u32>().ok().filter(|&n| n > 0) {
            return Some((Some(count), tail.trim_start()));
        }
    }
    Some((None, raw))
}

fn group_row_preview<'a>(row: &'a str, recipient: &str) -> Option<(Option<&'a str>, &'a str)> {
    let (_, raw) = group_row_content(row, recipient)?;
    let raw = raw
        .strip_prefix("[有人@我]")
        .unwrap_or(raw)
        .trim_start()
        .lines()
        .next()?
        .trim();
    let parts = raw.find([':', '：']).and_then(|index| {
        let (name, tail) = raw.split_at(index);
        let body = tail
            .strip_prefix(": ")
            .or_else(|| tail.strip_prefix('：'))?
            .trim();
        (!body.is_empty()).then_some((name.trim(), body))
    });
    let (sender, body) = match parts {
        Some((name, text)) => {
            let clock = name.len() <= 2
                && text.len() == 2
                && name.parse::<u8>().is_ok_and(|hour| hour < 24)
                && text.parse::<u8>().is_ok_and(|minute| minute < 60);
            let sender = (!name.is_empty()
                && !clock
                && name.encode_utf16().count() <= 100
                && !name.starts_with(['[', '@', '＠'])
                && !name.chars().any(char::is_control))
            .then_some(name);
            (sender, text)
        }
        None => (None, raw),
    };
    (!body.is_empty() && body.chars().count() <= 1_000).then_some((sender, body))
}

fn latest_group_sender<'a>(row: &'a str, recipient: &str, question: &str) -> Option<&'a str> {
    let (sender, body) = group_row_preview(row, recipient)?;
    let message = GroupMessage::parse(question)?;
    sender.filter(|_| super::super::wechat::group_preview_matches(body, message.body))
}

// WeChat surfaces this as a conversation-level summary. The badge is
// diagnostic evidence only: it does not identify an individual bubble.
fn group_mention_badge(row: &str, recipient: &str) -> Option<u32> {
    let (count, rest) = group_row_content(row, recipient)?;
    count.filter(|_| rest.starts_with("[有人@我]"))
}

unsafe fn runtime_id(element: &IUIAutomationElement) -> windows::core::Result<Vec<i32>> {
    let array = element.GetRuntimeId()?;
    let result = (|| {
        let lower = SafeArrayGetLBound(array, 1)?;
        let upper = SafeArrayGetUBound(array, 1)?;
        (lower..=upper)
            .map(|index| {
                let mut value = 0_i32;
                SafeArrayGetElement(array, &index, (&mut value as *mut i32).cast())?;
                Ok(value)
            })
            .collect()
    })();
    let destroyed = SafeArrayDestroy(array);
    destroyed?;
    result
}

// The Qt provider reports a full-width row and omits sender identity.
// Inspect only the mirrored avatar slots, never export pixels or guess when
// the window is obscured, the slots disagree, or the theme is inconclusive.
unsafe fn avatar_direction(hwnd: HWND, row: RECT) -> Option<&'static str> {
    let dpi = i32::try_from(GetDpiForWindow(hwnd)).ok()?;
    if !(96..=240).contains(&dpi) {
        return None;
    }
    let scale = |value| (value * dpi + 48) / 96;
    let width = row.right.checked_sub(row.left)?;
    let height = scale(38);
    if width < scale(180) || row.bottom.checked_sub(row.top)? < height {
        return None;
    }
    let bands = [row.left + scale(20), row.right - scale(52)];
    let top = row.top + scale(6);
    let band_width = scale(52) - scale(20);
    let band_height = height - scale(6);
    if !bands
        .iter()
        .all(|&x| band_is_visible(hwnd, x, top, band_width, band_height))
    {
        return None;
    }
    let screen = GetDC(None);
    if screen.is_invalid() {
        return None;
    }
    let colors = bands.map(|x| avatar_colors(screen, x, top, band_width, band_height));
    ReleaseDC(None, screen);
    match colors {
        [Some(left), Some(right)]
            if bands
                .iter()
                .all(|&x| band_is_visible(hwnd, x, top, band_width, band_height)) =>
        {
            direction(left, right)
        }
        _ => None,
    }
}

unsafe fn band_is_visible(hwnd: HWND, x: i32, y: i32, width: i32, height: i32) -> bool {
    // Check the exact pixels that the classifier will sample, including points
    // between the corners where a tooltip or floating window may cover the band.
    (0..width).step_by(2).all(|column| {
        (0..height).step_by(2).all(|row| {
            let target = WindowFromPoint(POINT {
                x: x + column,
                y: y + row,
            });
            target == hwnd || GetAncestor(target, GA_ROOT) == hwnd
        })
    })
}

unsafe fn avatar_colors(screen: HDC, x: i32, y: i32, width: i32, height: i32) -> Option<usize> {
    let memory = CreateCompatibleDC(Some(screen));
    if memory.is_invalid() {
        return None;
    }
    let bitmap = CreateCompatibleBitmap(screen, width, height);
    if bitmap.is_invalid() {
        let _ = DeleteDC(memory);
        return None;
    }
    let previous = SelectObject(memory, bitmap.into());
    let result = if !previous.is_invalid()
        && BitBlt(memory, 0, 0, width, height, Some(screen), x, y, SRCCOPY).is_ok()
    {
        let mut colors = std::collections::HashSet::new();
        for column in (0..width).step_by(2) {
            for row in (0..height).step_by(2) {
                colors.insert(GetPixel(memory, column, row).0);
            }
        }
        (!colors.contains(&u32::MAX)).then_some(colors.len())
    } else {
        None
    };
    if !previous.is_invalid() {
        SelectObject(memory, previous);
    }
    let _ = DeleteObject(bitmap.into());
    let _ = DeleteDC(memory);
    result
}

fn direction(left: usize, right: usize) -> Option<&'static str> {
    match (left, right) {
        (20.., 1..=4) => Some("incoming"),
        (1..=4, 20..) => Some("outgoing"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{direction, group_mention_badge, group_row_preview, latest_group_sender};

    #[test]
    fn nickname_mentions_are_bound_to_the_exact_group_and_sender_prefixed_body() {
        for (row, matches) in [
            ("群\n[1条]\n甲: @小林 问题\n22:30", true),
            ("群\n置顶\n甲：问题 ＠小林\u{2005}请看", true),
            ("群\n甲: 问题 @小林", true),
            ("群\n甲: 普通消息", false),
            ("群\n甲: @小林子 问题", false),
            ("群\n甲: a@小林 问题", false),
            ("群\n@小林: 问题", false),
            ("群\n@小林 问题", false),
            ("群副本\n[1条]\n甲: @小林 问题", false),
        ] {
            let notice = super::group_notice_from_row(row, "群", false, Some("小林"));
            assert_eq!(notice["nicknameMention"].is_object(), matches, "{row}");
            assert!(
                super::group_notice_from_row(row, "群", false, None)["nicknameMention"].is_null()
            );
        }
    }

    #[test]
    fn recognizes_wechat_group_badge_only_in_the_expected_row_envelope() {
        assert_eq!(
            group_mention_badge("测试 [2条] [有人@我] 小陈: 测试正文", "测试"),
            Some(2)
        );
        assert_eq!(
            group_mention_badge("测试\n[1条]\n[有人@我] 小陈: 测试正文", "测试"),
            Some(1)
        );
        assert_eq!(
            group_mention_badge("测试 [2条] 小陈: 引用 [有人@我]", "测试"),
            None
        );
        assert_eq!(
            group_mention_badge("测试副本 [1条] [有人@我]", "测试"),
            None
        );
        assert_eq!(group_mention_badge("测试 [0条] [有人@我]", "测试"), None);
    }

    #[test]
    fn reads_mention_preview_from_either_session_row_layout() {
        assert_eq!(
            group_row_preview("测试\n[1条]\n[有人@我]\n小陈: 测试正文", "测试"),
            Some((Some("小陈"), "测试正文"))
        );
        assert_eq!(
            group_row_preview(
                "测试\n[1条]\n[有人@我] SZ-测试成员: 方块怎么放置？\u{2005}@独角戏\n22:01",
                "测试"
            ),
            Some((Some("SZ-测试成员"), "方块怎么放置？\u{2005}@独角戏"))
        );
        assert_eq!(
            group_row_preview("测试 [2条] [有人@我] 未提供发言人", "测试"),
            Some((None, "未提供发言人"))
        );
    }

    #[test]
    fn matches_group_sender_only_to_the_current_incoming_text() {
        let question = "@独角戏 开会啦：今晚 22:10";
        let row = format!("测试\n置顶聊天\nSZ-群友：{question}\n22:01");
        assert_eq!(latest_group_sender(&row, "测试", question), Some("SZ-群友"));
        assert_eq!(
            latest_group_sender(&row, "测试", "@独角戏\u{2005}开会啦：今晚 22:10"),
            Some("SZ-群友")
        );
        assert_eq!(latest_group_sender(&row, "测试", "另一条消息"), None);
        assert_eq!(latest_group_sender(&row, "另一群", question), None);
        assert_eq!(
            latest_group_sender("测试\n@独角戏：提问", "测试", "提问"),
            None
        );
        assert_eq!(
            latest_group_sender("测试\n备注: 提问", "测试", "备注: 提问"),
            None
        );
        assert_eq!(latest_group_sender("测试\n22:01", "测试", "01"), None);
        assert_eq!(latest_group_sender("测试\n22：01", "测试", "01"), None);
        assert_eq!(
            latest_group_sender("测试\n未标明发言人\n伪造：提问", "测试", "提问"),
            None
        );
    }

    #[test]
    fn quote_author_is_distinct_from_the_incoming_sender() {
        let raw = "你真棒啊\n引用 独角戏 的消息 : 【分身代答】Live Model (活动模型)";
        let row = "测试群\nQZ-001: 你真棒啊\n22:30";
        assert_eq!(latest_group_sender(row, "测试群", raw), Some("QZ-001"));
        assert_eq!(latest_group_sender(row, "测试群", "其他内容"), None);
        assert_eq!(
            latest_group_sender(
                "测试群\nQZ-001: 你真棒啊 引用 独角戏 的消息 : 旧文",
                "测试群",
                raw
            ),
            None
        );
        assert_eq!(
            latest_group_sender(row, "测试群", "你真棒啊\n引用 独角戏 的消息 : "),
            None
        );
        let notice = super::group_notice_from_row(row, "测试群", false, Some("独角戏"));
        assert!(notice["nicknameMention"].is_null());
        assert_eq!(notice["quoteCandidate"]["sender"], "QZ-001");
        assert!(
            super::group_notice_from_row(row, "测试群", false, None)["quoteCandidate"].is_null()
        );
    }

    #[test]
    fn avatar_direction_requires_one_textured_side_and_one_blank_side() {
        assert_eq!(direction(118, 1), Some("incoming"));
        assert_eq!(direction(1, 104), Some("outgoing"));
        for (left, right) in [(1, 1), (1, 0), (114, 78), (118, 5), (19, 1)] {
            assert_eq!(direction(left, right), None);
        }
    }
}
#[cfg(test)]
#[test]
fn wechat_private_row_reads_plain_and_unread_previews_for_exact_contact() {
    for (label, unread) in [
        ("合成乙\n最新消息\n22:01\n", false),
        ("合成乙\n[2条] 最新消息\n22:01", true),
        ("合成乙\n[2条]\n最新消息\n22:01", true),
    ] {
        assert_eq!(
            private_row(label, "合成乙"),
            Some(json!({"preview":"最新消息","unread":unread}))
        );
    }
    assert!(private_row("合成乙副本\n最新消息", "合成乙").is_none());
}

#[test]
fn wechat_private_badge_can_sit_just_left_of_the_session_row() {
    let row = RECT {
        left: 1041,
        top: 841,
        right: 1281,
        bottom: 906,
    };
    let badge = RECT {
        left: 1014,
        top: 860,
        right: 1031,
        bottom: 877,
    };
    assert!(badge_on_row(row, badge));
    let other = RECT {
        left: 1041,
        top: 451,
        right: 1281,
        bottom: 516,
    };
    assert!(!badge_on_row(other, badge));
}

// Opt-in diagnostic; no activation, clicking, generation or sending.
#[cfg(test)]
#[test]
#[ignore = "requires an authorized open WeChat group with an incoming alias followed by another message"]
fn wechat_real_visible_alias_before_tail() {
    let var = |name| std::env::var(name).unwrap();
    let alias = var("KEEPWORK_TEST_WECHAT_ALIAS");
    let result = snapshot(&json!({"action":"observe-group-notice","window":{
        "pid":var("KEEPWORK_TEST_WECHAT_PID").parse::<u64>().unwrap(),
        "hwnd":var("KEEPWORK_TEST_WECHAT_HWND")
    },"recipient":var("KEEPWORK_TEST_WECHAT_GROUP"),"includeOpenChat":true,"groupAliases":[alias]}))
    .unwrap();
    assert_eq!(result["groupOpen"], true);
    let chat = &result["openChat"];
    assert_eq!(chat["isGroup"], true);
    let messages = chat["questions"].as_array().unwrap();
    let index = messages
        .iter()
        .rposition(|m| {
            m.as_str()
                .and_then(GroupMessage::parse)
                .is_some_and(|msg| msg.body.contains(&alias))
        })
        .expect("alias message not visible");
    eprintln!(
        "later bubbles: {}, direction: {}, tail sender visible: {}",
        messages.len() - 1 - index,
        chat["directions"][index],
        chat["latestSender"].is_string()
    );
    assert!(index + 1 < messages.len());
    assert_eq!(chat["directions"][index], "incoming");
}

#[cfg(test)]
#[test]
#[ignore = "requires a visible unread nickname mention in a closed group on the interactive desktop"]
fn wechat_closed_group_nickname_notice_on_real_window() {
    let var = |name| std::env::var(name).unwrap();
    let group = var("KEEPWORK_TEST_WECHAT_GROUP");
    let result = snapshot(&json!({"action":"observe-group-notice","window":{
        "pid":var("KEEPWORK_TEST_WECHAT_PID").parse::<u64>().unwrap(),
        "hwnd":var("KEEPWORK_TEST_WECHAT_HWND")
    },"recipient":group,"nickname":var("KEEPWORK_TEST_WECHAT_NICKNAME")}))
    .unwrap();
    assert_eq!(result["verified"], true);
    assert_eq!(result["groupOpen"], false);
    assert_eq!(result["rowUnread"], true);
    assert!(result["groupMentionBadge"].is_null());
    assert!(result["nicknameMention"]["sender"].is_string());
    assert!(result["nicknameMention"]["text"].is_string());
}

#[cfg(test)]
#[test]
#[ignore = "requires an interactive WeChat window with the specified private session rows visible"]
fn wechat_private_rows_visible_on_real_window() {
    let hwnd = std::env::var("KEEPWORK_TEST_WECHAT_HWND")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let pid = std::env::var("KEEPWORK_TEST_WECHAT_PID")
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let contacts: Vec<String> =
        serde_json::from_str(&std::env::var("KEEPWORK_TEST_WECHAT_CONTACTS").unwrap()).unwrap();
    assert!(!contacts.is_empty());
    let result = snapshot(&json!({"action":"observe-private-state","window":{"pid":pid,"hwnd":hwnd.to_string()},"contacts":contacts})).unwrap();
    assert_eq!(result["verified"], true);
    for name in contacts {
        assert!(result["rows"][name]["preview"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()));
    }
}

// No selection, wake, generation or sending. The group and incoming text must
// both match the opt-in test environment. Do not log conversation contents.
#[cfg(test)]
#[test]
#[ignore = "requires a visible incoming native quote of the configured nickname"]
fn wechat_incoming_quote_on_real_window() {
    let var = |name| std::env::var(name).unwrap();
    let group = var("KEEPWORK_TEST_WECHAT_GROUP");
    let nickname = var("KEEPWORK_TEST_WECHAT_NICKNAME");
    let notice = snapshot(&json!({"action":"observe-group-notice","includeOpenChat":true,"nickname":nickname,"window":{
        "pid":var("KEEPWORK_TEST_WECHAT_PID").parse::<u64>().unwrap(),
        "hwnd":var("KEEPWORK_TEST_WECHAT_HWND")
    },"recipient":group}))
    .unwrap();
    assert!(notice["verified"] == true && notice["groupOpen"] == true);
    let result = &notice["openChat"];
    assert!(result["verified"] == true && result["isGroup"] == true);
    assert!(notice["quoteCandidate"]["sender"] == result["latestSender"]);
    let i = result["questions"].as_array().unwrap().len() - 1;
    let raw = result["questions"][i].as_str().unwrap();
    let message = GroupMessage::parse(raw).unwrap();
    assert!(message.body == var("KEEPWORK_TEST_WECHAT_BODY"));
    assert!(message.quote.is_some_and(|(author, _)| author == nickname));
    assert!(result["latestSender"].is_string());
    assert!(result["directions"][i] == "incoming");
}
