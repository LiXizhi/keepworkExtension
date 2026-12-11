//! Passive Explorer signals for one authorized WeChat window. The monitor never
//! activates a window, opens the overflow panel, moves the pointer or reads a chat.
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{w, BOOL, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::Gdi::*,
        System::Com::*,
        UI::{Accessibility::*, HiDpi::*, WindowsAndMessaging::*},
    },
};

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    epoch: AtomicU64,
}

pub(super) struct Monitor {
    shared: Arc<Shared>,
    thread: thread::Thread,
}

impl Monitor {
    pub(super) fn start(hwnd: &str, pid: u32) -> Option<Self> {
        let address = hwnd.parse::<usize>().ok().filter(|n| *n != 0)?;
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name("wechat-attention".into())
            .spawn(move || unsafe { observe(HWND(address as *mut _), pid, &worker) })
            .ok()?;
        Some(Self {
            shared,
            thread: thread.thread().clone(),
        })
    }

    pub(super) fn latest_id(&self) -> u64 {
        self.shared.epoch.load(Ordering::Relaxed)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.thread.unpark();
    }
}

unsafe fn owner(hwnd: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    pid
}

unsafe fn wechat_executable(pid: u32) -> bool {
    use windows::Win32::{Foundation::CloseHandle, System::Threading::*};
    let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return false;
    };
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let read = QueryFullProcessImageNameW(
        process,
        PROCESS_NAME_WIN32,
        windows::core::PWSTR(path.as_mut_ptr()),
        &mut len,
    );
    let _ = CloseHandle(process);
    read.is_ok()
        && String::from_utf16_lossy(&path[..len as usize])
            .rsplit('\\')
            .next()
            .is_some_and(|file| {
                file.eq_ignore_ascii_case("Weixin.exe") || file.eq_ignore_ascii_case("WeChat.exe")
            })
}

// Explorer does not expose the owner PID on every button. Ignore its icon and
// badge for ambiguous multi-account installations; HWND-specific flashes remain usable.
unsafe fn unique_client(hwnd: HWND) -> bool {
    struct Clients {
        target: HWND,
        target_seen: bool,
        other_seen: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        let clients = &mut *(param.0 as *mut Clients);
        let mut name = [0; 96];
        let n = GetClassNameW(hwnd, &mut name) as usize;
        let class = String::from_utf16_lossy(&name[..n]);
        let qt = class
            .strip_prefix("Qt")
            .and_then(|s| s.strip_suffix("QWindowIcon"))
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()));
        let own_qt = qt && hwnd == clients.target;
        let other_qt = qt
            && owner(hwnd) != owner(clients.target)
            && GetWindow(hwnd, GW_OWNER).is_err()
            && wechat_executable(owner(hwnd));
        if own_qt
            || other_qt
            || matches!(
                class.as_ref(),
                "mmui::MainWindow"
                    | "WeChatMainWndForPC"
                    | "mmui::LoginWindow"
                    | "WeChatLoginWndForPC"
            )
        {
            if hwnd == clients.target {
                clients.target_seen = true;
            } else {
                clients.other_seen = true;
            }
        }
        true.into()
    }
    let mut state = Clients {
        target: hwnd,
        target_seen: false,
        other_seen: false,
    };
    EnumWindows(Some(visit), LPARAM(&mut state as *mut _ as isize)).is_ok()
        && state.target_seen
        && !state.other_seen
}

struct TrayIcon {
    root: HWND,
    element: IUIAutomationElement,
}

#[derive(Default)]
struct ShellState {
    tray: Option<TrayIcon>,
    task: Option<TrayIcon>,
}

fn app_name(name: &str) -> bool {
    ["微信", "WeChat", "Weixin"].iter().any(|prefix| {
        name.trim().strip_prefix(prefix).is_some_and(|tail| {
            tail.is_empty()
                || tail.starts_with(|c: char| c.is_whitespace() || ",，-([（：:".contains(c))
        })
    })
}

fn task_window(id: &str, hwnd: HWND) -> bool {
    id.strip_prefix("Window:")
        .and_then(|value| value.trim().strip_prefix("0x"))
        .and_then(|hex| usize::from_str_radix(hex, 16).ok())
        == Some(hwnd.0 as usize)
}

unsafe fn shell_buttons(uia: &IUIAutomation2, hwnd: HWND) -> ShellState {
    let mut shell = ShellState::default();
    let explorer = owner(GetShellWindow());
    if explorer == 0 || !unique_client(hwnd) {
        return shell;
    }
    let Ok(condition) = uia.CreateTrueCondition() else {
        return shell;
    };
    let Ok(cache) = uia.CreateCacheRequest() else {
        return shell;
    };
    if cache.AddProperty(UIA_AutomationIdPropertyId).is_err() {
        return shell;
    }
    let mut tray_count = 0;
    let mut task_count = 0;
    for class in [
        w!("Shell_TrayWnd"),
        w!("TopLevelWindowForOverflowXamlIsland"),
        w!("NotifyIconOverflowWindow"),
    ] {
        let Ok(root) = FindWindowW(class, PCWSTR::null()) else {
            continue;
        };
        if !IsWindowVisible(root).as_bool() || owner(root) != explorer {
            continue;
        }
        let Ok(items) = uia
            .ElementFromHandle(root)
            .and_then(|r| r.FindAllBuildCache(TreeScope_Descendants, &condition, &cache))
        else {
            continue;
        };
        for idx in 0..items.Length().unwrap_or(0).min(512) {
            let Ok(button) = items.GetElement(idx) else {
                continue;
            };
            let id = button.CachedAutomationId().unwrap_or_default().to_string();
            let tray = id == "NotifyItemIcon";
            let exact_window = task_window(&id, hwnd);
            if !tray && !exact_window && !id.starts_with("Appid:") && !id.starts_with("AppId:") {
                continue;
            }
            if button.CurrentProcessId().ok() != Some(explorer as i32)
                || !button.CurrentIsOffscreen().is_ok_and(|v| !v.as_bool())
                || (!exact_window && !button.CurrentName().is_ok_and(|v| app_name(&v.to_string())))
            {
                continue;
            }
            if tray {
                tray_count += 1;
                shell.tray = Some(TrayIcon {
                    root,
                    element: button,
                });
            } else {
                task_count += 1;
                shell.task = Some(TrayIcon {
                    root,
                    element: button,
                });
            }
        }
    }
    if tray_count > 1 {
        shell.tray = None;
    }
    if task_count > 1 {
        shell.task = None;
    }
    shell
}

fn unread_count(text: &str) -> Option<u32> {
    static COUNT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = COUNT.get_or_init(|| {
        regex::Regex::new(
            r"(?i)([0-9]{1,6})\s*(?:条(?:未读(?:消息)?|新消息)|(?:unread|new)\s+messages?\b)",
        )
        .unwrap()
    });
    pattern.captures(text)?.get(1)?.as_str().parse().ok()
}

unsafe fn button_count(button: &IUIAutomationElement) -> Option<u32> {
    if button.CurrentIsOffscreen().ok()?.as_bool() {
        return None;
    }
    let name = button.CurrentName().ok()?.to_string();
    if !app_name(&name) {
        return None;
    }
    if let Some(count) = unread_count(&name) {
        return Some(count);
    }
    let status = button.CurrentItemStatus().ok()?.to_string();
    let help = button.CurrentHelpText().ok()?.to_string();
    Some(
        unread_count(&status)
            .or_else(|| unread_count(&help))
            .unwrap_or(0),
    )
}

fn growing(last: &mut Option<u32>, current: Option<u32>) -> bool {
    let previous = std::mem::replace(last, current);
    previous.zip(current).is_some_and(|(old, new)| new > old)
}

// Ignore individual color changes. A blinking tray icon alternates between
// WeChat green and a flat empty center, twice at the very same coordinates.
#[derive(Default)]
struct Blink {
    rect: Option<RECT>,
    phase: Option<bool>,
    transitions: u8,
    changed: Option<Instant>,
}

impl Blink {
    fn sample(&mut self, observation: Option<(RECT, bool)>, now: Instant) -> bool {
        let Some((rect, present)) = observation else {
            *self = Self::default();
            return false;
        };
        let stale = self
            .changed
            .is_some_and(|last| now.duration_since(last) > Duration::from_secs(2));
        if self.rect != Some(rect) || stale {
            *self = Self {
                rect: Some(rect),
                ..Default::default()
            };
        }
        if self.phase == Some(present) {
            return false;
        }
        if self.phase.is_some() {
            self.transitions = self.transitions.saturating_add(1);
        } else if !present {
            return false;
        }
        self.phase = Some(present);
        self.changed = Some(now);
        self.transitions >= 4
    }
}

// Read the glyph only. On a wide taskbar button its text is to the right.
unsafe fn icon_phase(icon: &TrayIcon, task: bool) -> Option<(RECT, bool, bool)> {
    let rect = icon.element.CurrentBoundingRectangle().ok()?;
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w < 12 || (!task && w > 128) || !(12..=128).contains(&h) {
        return None;
    }
    let point = POINT {
        x: rect.left + (if task { w.min(h) } else { w }) / 2,
        y: rect.top + h / 2,
    };
    let mut mouse = POINT::default();
    GetCursorPos(&mut mouse).ok()?;
    if (rect.left - 2..=rect.right + 2).contains(&mouse.x)
        && (rect.top - 2..=rect.bottom + 2).contains(&mouse.y)
    {
        return None;
    }
    if GetAncestor(WindowFromPoint(point), GA_ROOT) != icon.root {
        return None;
    }
    let step = if task {
        (w.min(h) / 3).max(3)
    } else {
        (w.min(h) / 7).max(2)
    };
    let size = step * 2 + 1;
    let screen = GetDC(None);
    if screen.is_invalid() {
        return None;
    }
    let dc = CreateCompatibleDC(Some(screen));
    let bmp = CreateCompatibleBitmap(screen, size, size);
    let mut copied = false;
    let mut previous = HGDIOBJ::default();
    if !dc.is_invalid() && !bmp.is_invalid() {
        previous = SelectObject(dc, bmp.into());
        if !previous.is_invalid() {
            copied = BitBlt(
                dc,
                0,
                0,
                size,
                size,
                Some(screen),
                point.x - step,
                point.y - step,
                SRCCOPY,
            )
            .is_ok();
        }
    }
    ReleaseDC(None, screen);
    let mut green = 0;
    let mut badge_pixels = 0;
    let mut lo = [255_u8; 3];
    let mut hi = [0_u8; 3];
    let mut valid = copied;
    let divisions = if task { 8 } else { 2 };
    if copied {
        for y in 0..=divisions {
            for x in 0..=divisions {
                let color = GetPixel(dc, x * 2 * step / divisions, y * 2 * step / divisions).0;
                if color == u32::MAX {
                    valid = false;
                }
                let [r, g, b, _] = color.to_le_bytes();
                if g >= 100 && g.saturating_sub(r) >= 55 && g.saturating_sub(b) >= 22 {
                    green += 1;
                }
                // A red overlay occupies a corner of an otherwise green WeChat glyph.
                if task
                    && x >= 5
                    && !(3..=5).contains(&y)
                    && r >= 175
                    && r.saturating_sub(g) >= 95
                    && r.saturating_sub(b) >= 70
                {
                    badge_pixels += 1;
                }
                for (i, value) in [r, g, b].into_iter().enumerate() {
                    lo[i] = lo[i].min(value);
                    hi[i] = hi[i].max(value);
                }
            }
        }
    }
    if !previous.is_invalid() {
        SelectObject(dc, previous);
    }
    if !bmp.is_invalid() {
        let _ = DeleteObject(bmp.into());
    }
    if !dc.is_invalid() {
        let _ = DeleteDC(dc);
    }
    let flat = (0..3).all(|i| hi[i] - lo[i] <= 14);
    if !valid {
        None
    } else if green >= 2 {
        Some((rect, true, badge_pixels >= 3))
    } else if flat {
        Some((rect, false, false))
    } else {
        None
    }
}

fn new_task_badge(previous: &mut Option<(RECT, bool)>, observation: Option<(RECT, bool)>) -> bool {
    std::mem::replace(previous, observation)
        .zip(observation)
        .is_some_and(|((old_rect, was_red), (rect, red))| old_rect == rect && !was_red && red)
}

unsafe fn observe(target: HWND, pid: u32, shared: &Shared) {
    if owner(target) != pid || pid == 0 {
        return;
    }
    let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let registered = RegisterWindowMessageW(w!("SHELLHOOK"));
    let listener = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("STATIC"),
        PCWSTR::null(),
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        None,
        None,
    )
    .ok();
    if let Some(hwnd) = listener {
        let _ = RegisterShellHookWindow(hwnd);
    }
    let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
    let uia: Option<IUIAutomation2> = if com {
        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()
    } else {
        None
    };
    if let Some(uia) = &uia {
        let _ = uia.SetConnectionTimeout(400);
        let _ = uia.SetTransactionTimeout(400);
    }
    let mut buttons = ShellState::default();
    let mut refreshed = None;
    let mut counts = [None; 2];
    let mut blink = Blink::default();
    let mut previous_event: Option<Instant> = None;
    let mut sequence = 0;
    let mut task_badge = None;
    while !shared.stop.load(Ordering::Relaxed) && owner(target) == pid {
        let hidden = !IsWindowVisible(target).as_bool() || IsIconic(target).as_bool();
        let mut event = false;
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            // HSHELL_FLASH = HSHELL_REDRAW | HSHELL_HIGHBIT. lParam is the
            // flashing window, not the foreground window or an Explorer button.
            if Some(msg.hwnd) == listener && registered != 0 && msg.message == registered {
                event |= msg.wParam.0 == 0x8006 && msg.lParam.0 == target.0 as isize;
            } else {
                DispatchMessageW(&msg);
            }
        }
        let now = Instant::now();
        if hidden {
            if refreshed.is_none_or(|time| now.duration_since(time) >= Duration::from_secs(3)) {
                buttons = uia
                    .as_ref()
                    .map(|uia| shell_buttons(uia, target))
                    .unwrap_or_default();
                refreshed = Some(now);
                for (index, button) in [
                    buttons.tray.as_ref().map(|t| &t.element),
                    buttons.task.as_ref().map(|t| &t.element),
                ]
                .into_iter()
                .enumerate()
                {
                    event |= growing(&mut counts[index], button.and_then(|el| button_count(el)));
                }
            }
            let phase = buttons
                .tray
                .as_ref()
                .and_then(|icon| icon_phase(icon, false));
            event |= blink.sample(phase.map(|(rect, green, _)| (rect, green)), now);
            let badge = buttons
                .task
                .as_ref()
                .and_then(|icon| icon_phase(icon, true))
                .and_then(|(rect, green, red)| green.then_some((rect, red)));
            event |= new_task_badge(&mut task_badge, badge);
            if event {
                if previous_event
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(4))
                {
                    sequence += 1;
                    shared.epoch.store(sequence, Ordering::Relaxed);
                }
                previous_event = Some(now);
            }
        } else {
            shared.epoch.store(0, Ordering::Relaxed);
            task_badge = None;
            refreshed = None;
            counts = [None; 2];
            blink = Blink::default();
            buttons = ShellState::default();
        }
        thread::park_timeout(if hidden {
            Duration::from_millis(230)
        } else {
            Duration::from_millis(500)
        });
    }
    drop(buttons);
    drop(uia);
    if com {
        CoUninitialize();
    }
    if let Some(hwnd) = listener {
        let _ = DeregisterShellHookWindow(hwnd);
        let _ = DestroyWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a real authorized WeChat window and visible Explorer tray and taskbar buttons"]
    fn wechat_shell_locates_real_buttons_without_activating() {
        let address = std::env::var("KEEPWORK_TEST_WECHAT_HWND")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let pid = std::env::var("KEEPWORK_TEST_WECHAT_PID")
            .unwrap()
            .parse()
            .unwrap();
        let hwnd = HWND(address as *mut _);
        unsafe {
            assert_eq!(owner(hwnd), pid);
            assert!(wechat_executable(pid));
            assert!(unique_client(hwnd));
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
            let shell = shell_buttons(&uia, hwnd);
            assert!(shell.tray.is_some(), "WeChat tray button missing");
            assert!(shell.task.is_some(), "WeChat taskbar button missing");
            drop(shell);
            drop(uia);
            CoUninitialize();
        }
    }

    #[test]
    fn wechat_badge_growth_requires_a_known_baseline_and_unread_label() {
        assert_eq!(unread_count("微信，3 条未读消息"), Some(3));
        assert_eq!(unread_count("WeChat, 1 new message"), Some(1));
        assert_eq!(unread_count("微信 - 2 个正在运行的窗口"), None);
        let mut last = None;
        assert!(!growing(&mut last, Some(1)));
        assert!(growing(&mut last, Some(2)));
        assert!(!growing(&mut last, Some(2)));
        assert!(!growing(&mut last, None));
        assert!(!growing(&mut last, Some(3)));
    }

    #[test]
    fn wechat_task_badge_only_wakes_on_a_new_overlay_at_the_same_position() {
        let rect = RECT::default();
        let mut previous = None;
        for (red, wake) in [(true, false), (false, false), (true, true), (true, false)] {
            assert_eq!(new_task_badge(&mut previous, Some((rect, red))), wake);
        }
        assert!(!new_task_badge(&mut previous, None));
        assert!(!new_task_badge(&mut previous, Some((rect, true))));
    }

    #[test]
    fn wechat_tray_blink_requires_two_cycles_in_place() {
        let mut blink = Blink::default();
        let start = Instant::now();
        for (i, green) in [true, false, true, false, true].into_iter().enumerate() {
            assert_eq!(
                blink.sample(
                    Some((RECT::default(), green)),
                    start + Duration::from_millis(i as u64 * 400)
                ),
                i == 4
            );
        }
        assert!(!blink.sample(None, start + Duration::from_secs(2)));
        assert!(!blink.sample(
            Some((RECT::default(), false)),
            start + Duration::from_secs(3)
        ));
    }
}
