//! Keyboard activity for the lifetime of one automatic-reply binding.
//! Only the arrival of a keyboard WM_INPUT matters. Never read its payload.
use std::{
    cell::Cell,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::{HANDLE, HWND, WAIT_TIMEOUT},
        System::Threading::{CreateEventW, ResetEvent, SetEvent, WaitForSingleObject},
        UI::{
            Accessibility::*,
            Input::{KeyboardAndMouse::GetAsyncKeyState, *},
            WindowsAndMessaging::*,
        },
    },
};

const QUIET: Duration = Duration::from_secs(2);

pub(super) fn deferred(reply: &serde_json::Value) -> bool {
    reply["typingDeferred"] == true && reply["notSent"] == true && reply["verified"] != true
}

// Shared with the short-lived window helper. Signaled means stop, including
// when the monitor is starting up or being torn down.
pub(super) struct Signal {
    pub(super) name: String,
    event: OwnedHandle,
    stop: AtomicBool,
}

impl Signal {
    fn new() -> Option<Arc<Self>> {
        let name = format!(r"Local\Keepwork.Wechat.Typing.{}", uuid::Uuid::new_v4());
        let handle = unsafe { CreateEventW(None, true, true, &HSTRING::from(&name)).ok()? };
        Some(Arc::new(Self {
            name,
            event: unsafe { OwnedHandle::from_raw_handle(handle.0) },
            stop: AtomicBool::new(false),
        }))
    }

    pub(super) fn busy(&self) -> bool {
        unsafe { WaitForSingleObject(HANDLE(self.event.as_raw_handle()), 0) != WAIT_TIMEOUT }
    }

    pub(super) fn set(&self, busy: bool) {
        let handle = HANDLE(self.event.as_raw_handle());
        unsafe {
            if busy {
                let _ = SetEvent(handle);
            } else {
                let _ = ResetEvent(handle);
            }
        }
    }
}

pub(super) struct Monitor {
    pub(super) signal: Arc<Signal>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Monitor {
    pub(super) fn start() -> Option<Self> {
        let signal = Signal::new()?;
        let shared = signal.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("wechat-typing".into())
            .spawn(move || {
                unsafe { observe(&shared, tx) };
                shared.set(true);
            })
            .ok()?;
        let monitor = Self {
            signal,
            worker: Some(worker),
        };
        rx.recv().ok()?;
        Some(monitor)
    }

    #[cfg(test)]
    pub(super) fn simulated() -> Option<Self> {
        let signal = Signal::new()?;
        signal.set(false);
        Some(Self {
            signal,
            worker: None,
        })
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.signal.stop.store(true, Ordering::Release);
        // Raw Input registration is process-wide. Finish removal before a
        // replacement binding can register its message-only window.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.signal.set(true);
    }
}

#[derive(Default)]
struct Activity {
    last: Option<Instant>,
}

impl Activity {
    fn observe(&mut self, message: u32, now: Instant) -> bool {
        if message != WM_INPUT {
            return false;
        }
        self.last = Some(now);
        true
    }

    fn blocked(&self, now: Instant, held: bool, composing: bool) -> bool {
        held || self
            .last
            .is_some_and(|last| now.duration_since(last) < QUIET || composing)
    }
}

// Out-of-context WinEvents run on the subscribing thread. Only a visible
// composition window following keyboard activity extends the quiet period.
// Merely focusing an edit control or enabling an IME must not do so.
thread_local! {
    static IME: Cell<Option<(HWND, HWND, Instant)>> = const { Cell::new(None) };
}

unsafe extern "system" fn ime_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    IME.with(|ime| {
        if event == EVENT_OBJECT_IME_SHOW {
            ime.set(Some((hwnd, GetForegroundWindow(), Instant::now())));
        } else if ime.get().is_some_and(|(window, _, _)| window == hwnd) {
            ime.set(None);
        }
    });
}

unsafe fn composing(last: Option<Instant>) -> bool {
    IME.with(|ime| {
        ime.get().is_some_and(|(window, owner, shown)| {
            last.is_some_and(|last| shown.saturating_duration_since(last) < QUIET)
                && owner == GetForegroundWindow()
                && IsWindowVisible(window).as_bool()
        })
    })
}

unsafe fn observe(signal: &Signal, ready: std::sync::mpsc::SyncSender<()>) {
    let Ok(hwnd) = CreateWindowExW(
        Default::default(),
        w!("STATIC"),
        None,
        Default::default(),
        0,
        0,
        0,
        0,
        Some(HWND_MESSAGE),
        None,
        None,
        None,
    ) else {
        return;
    };
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6, // Generic desktop keyboard only, no mouse.
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    };
    let size = std::mem::size_of::<RAWINPUTDEVICE>() as u32;
    if RegisterRawInputDevices(&[device], size).is_err() {
        let _ = DestroyWindow(hwnd);
        return;
    }
    let hook = SetWinEventHook(
        EVENT_OBJECT_IME_SHOW,
        EVENT_OBJECT_IME_HIDE,
        None,
        Some(ime_event),
        0,
        0,
        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
    );
    let _ = ready.send(());
    let mut activity = Activity::default();
    let mut busy = true;
    while !signal.stop.load(Ordering::Acquire) {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.hwnd == hwnd && activity.observe(msg.message, Instant::now()) && !busy {
                signal.set(true);
                busy = true;
            }
            DispatchMessageW(&msg);
        }
        if busy && !activity.blocked(Instant::now(), false, false) {
            // High bit only, no key identities retained. Skip mouse buttons.
            let held = (8..=254).any(|key| GetAsyncKeyState(key) < 0);
            if !activity.blocked(Instant::now(), held, composing(activity.last)) {
                busy = false;
                signal.set(false);
            }
        }
        MsgWaitForMultipleObjectsEx(None, 50, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
    }
    if !hook.is_invalid() {
        let _ = UnhookWinEvent(hook);
    }
    let _ = RegisterRawInputDevices(
        &[RAWINPUTDEVICE {
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
            ..device
        }],
        size,
    );
    let _ = DestroyWindow(hwnd);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wechat_keyboard_monitor_can_register_and_shut_down_cleanly() {
        for _ in 0..2 {
            let monitor = Monitor::start().expect("keyboard-only input registration");
            let signal = monitor.signal.clone();
            drop(monitor);
            assert!(signal.busy());
        }
    }

    #[test]
    fn wechat_keyboard_quiet_period_and_composition() {
        let mut a = Activity::default();
        let t = Instant::now();
        assert!(!a.blocked(t, false, true), "focus without input");
        assert!(!a.observe(WM_LBUTTONDOWN, t));
        assert!(!a.observe(WM_SETFOCUS, t));
        assert!(!a.blocked(t, false, false));
        assert!(a.observe(WM_INPUT, t));
        assert!(a.blocked(t + Duration::from_millis(1999), false, false));
        assert!(a.observe(WM_INPUT, t + Duration::from_secs(1)));
        assert!(!a.observe(WM_MOUSEMOVE, t + QUIET));
        assert!(!a.observe(WM_SETFOCUS, t + QUIET));
        assert!(a.blocked(t + QUIET, false, false));
        let end = t + Duration::from_secs(3);
        assert!(a.blocked(end, true, false));
        assert!(a.blocked(end, false, true));
        assert!(!a.blocked(end, false, false));
    }
}
