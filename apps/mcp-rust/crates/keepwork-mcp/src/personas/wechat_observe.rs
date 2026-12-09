//! Read-only structural snapshot of an already open, authorized WeChat conversation.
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
    let recipient = input["recipient"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(unavailable)?;
    let hwnd = input["window"]["hwnd"]
        .as_str()
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(unavailable)?;
    let pid = input["window"]["pid"].as_u64().ok_or_else(unavailable)?;
    let result = unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|_| unavailable())?;
        let hwnd = HWND(hwnd as *mut _);
        let result = if input["action"] == "observe-group-notice" {
            read_group_notice(hwnd, pid, recipient)
        } else {
            read_snapshot(hwnd, pid, recipient)
        };
        CoUninitialize();
        result
    };
    result
        .map_err(|error| PersonaError::bad(format!("无法读取微信控件（{}）", error.code())))?
        .ok_or_else(unavailable)
}

unsafe fn read_group_notice(
    hwnd: HWND,
    pid: u64,
    recipient: &str,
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
            && element.CurrentName()?.to_string() == recipient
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
    if row.CurrentAutomationId()?.to_string() != target_id || row.CurrentIsOffscreen()?.as_bool() {
        return Ok(None);
    }
    let mention_badge = group_mention_badge(&name, recipient);
    let mention_preview = mention_badge
        .filter(|count| *count <= 20)
        .and_then(|_| mention_preview(&name, recipient));
    Ok(Some(
        json!({"verified":true,"recipient":recipient,"groupMentionBadge":mention_badge,"mentionPreview":mention_preview,"noticeKey":mention_preview.map(|_| name.as_str()),"groupOpen":group_open}),
    ))
}

unsafe fn read_snapshot(
    hwnd: HWND,
    pid: u64,
    recipient: &str,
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
            && !element.CurrentIsOffscreen()?.as_bool()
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
            && !element.CurrentIsOffscreen()?.as_bool()
            && element.CurrentControlType()? == UIA_ListItemControlTypeId
        {
            duplicate_session |= session.replace(element.clone()).is_some();
        }
        if (id == header_id || id == "chat_message_list")
            && element.CurrentProcessId()? as u64 == pid
            && !element.CurrentIsOffscreen()?.as_bool()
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
    if header.CurrentName()?.to_string() != recipient {
        return Ok(None);
    }
    let mention_badge = if duplicate_session {
        None
    } else {
        session
            .and_then(|element| element.CurrentName().ok())
            .and_then(|name| group_mention_badge(&name.to_string(), recipient))
    };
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
            let question = if direction == Some("incoming")
                && element.CurrentClassName()?.to_string() == "mmui::ChatTextItemView"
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
    if header.CurrentName()?.to_string() != recipient || transcript_id != runtime_id(&transcript)? {
        return Ok(None);
    }
    Ok(Some(
        json!({"verified":true,"recipient":recipient,"transcriptId":transcript_id,"bubbleIds":bubble_ids,"directions":directions,"questions":questions,"groupMentionBadge":mention_badge,"isGroup":group_title}),
    ))
}

// Session rows put `[有人@我]` on its own line or at the start of the sender
// line. The preview used to identify the bubble is the message after the
// sender prefix, not the badge itself.
fn mention_preview<'a>(name: &'a str, recipient: &str) -> Option<&'a str> {
    let lines: Vec<&str> = name
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.first().copied() != Some(recipient) {
        return None;
    }
    let raw = lines
        .iter()
        .copied()
        .find_map(|line| {
            let rest = line.strip_prefix("[有人@我]")?.trim();
            (!rest.is_empty()).then_some(rest)
        })
        .or_else(|| {
            lines
                .iter()
                .position(|line| *line == "[有人@我]")
                .and_then(|index| lines.get(index + 1).copied())
        })?;
    let body = raw
        .split_once(": ")
        .or_else(|| raw.split_once('：'))
        .map(|(_, text)| text.trim())
        .filter(|text| !text.is_empty())
        .unwrap_or(raw);
    (body.chars().count() <= 1_000).then_some(body)
}

// WeChat surfaces this as a conversation-level summary. The badge is
// diagnostic evidence only: it does not identify an individual bubble.
fn group_mention_badge(row: &str, recipient: &str) -> Option<u32> {
    let after_name = row.strip_prefix(recipient)?;
    if !after_name.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let (count, rest) = after_name
        .trim_start()
        .strip_prefix('[')?
        .split_once("条]")?;
    let count: u32 = count.parse().ok()?;
    if count == 0 || !rest.trim_start().starts_with("[有人@我]") {
        return None;
    }
    Some(count)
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
    use super::{direction, group_mention_badge, mention_preview};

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
            mention_preview("测试\n[1条]\n[有人@我]\n小陈: 测试正文", "测试"),
            Some("测试正文")
        );
        assert_eq!(
            mention_preview(
                "测试\n[1条]\n[有人@我] SZ-罗锡林: 方块怎么放置？\u{2005}@独角戏\n22:01",
                "测试"
            ),
            Some("方块怎么放置？\u{2005}@独角戏")
        );
        assert_eq!(
            mention_preview(
                "测试\nSZ-罗锡林: 方块怎么放置？\u{2005}@独角戏\n22:01",
                "测试"
            ),
            None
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
