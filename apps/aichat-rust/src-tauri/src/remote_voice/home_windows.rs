//! Observe RC003 Home, TV and Menu on a private message-only Raw Input window.
//! The RC003 keyboard hook and device events can run on separate threads, so a
//! dedicated message pump keeps both progressing during Tauri UI work.
use super::buttons::{record_activity, ButtonStatus};
use std::collections::{HashSet, VecDeque};
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HidD_GetAttributes, HidD_GetProductString, HIDD_ATTRIBUTES,
};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentThreadId, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_APPS, VK_BROWSER_BACK, VK_DOWN, VK_ESCAPE, VK_HOME, VK_LEFT, VK_OEM_3,
    VK_RETURN, VK_RIGHT, VK_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows_sys::Win32::UI::Input::*;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const KEYBOARD: (u16, u16) = (1, 6);
const SUBCLASS_ID: usize = 0x4b57484d;
const SHORT_PRESS: Duration = Duration::from_secs(1);
const KEY_HOLD_BUDGET_MS: u64 = 10_000;
const KEY_RELEASE_GRACE_MS: u64 = 250;
const RAW_KEY_WAIT_MS: u64 = 24;
const VK_TABLE_LEN: usize = 256;
const TV_SCAN_CODE: u32 = 0x29;

static EPOCH: OnceLock<Instant> = OnceLock::new();
static UNIQUE_REMOTE: AtomicBool = AtomicBool::new(false);
static RAW_INPUT_SIGNAL: OnceLock<usize> = OnceLock::new();
static KEY_HELD: [AtomicBool; VK_TABLE_LEN] = [const { AtomicBool::new(false) }; VK_TABLE_LEN];
static KEY_SUPPRESS_UNTIL_MS: [AtomicU64; VK_TABLE_LEN] =
    [const { AtomicU64::new(0) }; VK_TABLE_LEN];
static RAW_TV_STAMP: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static PET_OK_WINDOW: AtomicUsize = AtomicUsize::new(0);
static MAIN_WINDOW: AtomicUsize = AtomicUsize::new(0);
static PET_WINDOW: AtomicUsize = AtomicUsize::new(0);
static DEMO_OWNS_OK: AtomicBool = AtomicBool::new(false);

pub(super) fn demo_owns_ok() -> bool {
    DEMO_OWNS_OK.load(Ordering::Acquire)
}

pub(crate) async fn narration_enter_allowed(event_ms: Option<u64>) -> bool {
    if super::teacher_keys::owns_robot_keys() { return false; }
    if !demo_owns_ok() { return true; }
    let Some(event_ms) = event_ms else { return false; };
    // A classroom or robot owns its remote's OK. Only a known ordinary
    // keyboard can control narration alongside that capture.
    tokio::time::sleep(Duration::from_millis(40)).await;
    keyboard_enter_at(&mut PET_ENTER_MAKES.lock().unwrap(), event_ms)
}

// Match WebView2's event time, not the next IPC request. A toolbar Enter,
// IME composition or repeat need not invoke the draft's submit handler.
static PET_ENTER_MAKES: Mutex<VecDeque<(u64, bool)>> = Mutex::new(VecDeque::new());

pub(crate) fn set_pet_window(pet: HWND) {
    PET_WINDOW.store(pet as usize, Ordering::Release);
    clear_pet_enter_makes();
}

pub(crate) fn clear_pet_enter_makes() {
    PET_ENTER_MAKES.lock().unwrap().clear();
}

pub(crate) fn set_main_window(main: HWND) {
    MAIN_WINDOW.store(main as usize, Ordering::Release);
}

fn owns_foreground_window(foreground: usize, main: usize, pet: usize) -> bool {
    foreground != 0 && (foreground == main || foreground == pet)
}

pub(crate) fn chat_is_foreground() -> bool {
    owns_foreground_window(
        unsafe { GetForegroundWindow() } as usize,
        MAIN_WINDOW.load(Ordering::Acquire),
        PET_WINDOW.load(Ordering::Acquire),
    )
}

pub(super) fn pet_is_foreground() -> bool {
    let pet = PET_WINDOW.load(Ordering::Acquire);
    pet != 0 && unsafe { GetForegroundWindow() as usize == pet }
}

fn message_millis(stamp: u32) -> Option<u64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    // Raw Input and the hook expose the system message tick, which can
    // precede observation if either message pump was busy.
    let lag = (unsafe { GetTickCount() }.wrapping_sub(stamp) as i32).max(0) as u32;
    Some((now.as_millis() as u64).saturating_sub(u64::from(lag)))
}

pub(super) fn remember_pet_enter(stamp: u32, remote: bool) {
    let Some(millis) = message_millis(stamp) else { return };
    let mut makes = PET_ENTER_MAKES.lock().unwrap();
    if makes.len() == 64 { makes.pop_front(); }
    makes.push_back((millis, remote));
}

fn keyboard_enter_at(makes: &mut VecDeque<(u64, bool)>, event_ms: u64) -> bool {
    // Windows message ticks are coarse. A remote edge in the matching tick
    // interval vetoes submission even if a second keyboard also pressed Enter.
    if makes.iter().any(|(at, remote)| *remote && at.abs_diff(event_ms) <= 32) {
        return false;
    }
    let keyboard = makes.iter().enumerate()
        .filter_map(|(index, (at, remote))| {
            let distance = at.abs_diff(event_ms);
            (!remote && distance <= 32).then_some((distance, index))
        })
        .min();
    if let Some((_, index)) = keyboard {
        makes.remove(index);
        return true;
    }
    false
}

pub(crate) async fn keyboard_enter_allowed(event_ms: u64) -> bool {
    if !pet_is_foreground() { return false; }
    if !has_unique_remote() { return true; }
    // Allow the independent Raw Input pump to observe the make. Unknown or
    // ambiguous provenance cannot submit a draft.
    tokio::time::sleep(Duration::from_millis(40)).await;
    let allowed = pet_is_foreground()
        && keyboard_enter_at(&mut PET_ENTER_MAKES.lock().unwrap(), event_ms);
    #[cfg(feature = "dev-bins")]
    let _ = SMOKE_ENTER_DECISION.compare_exchange(
        1, if allowed { 3 } else { 2 }, Ordering::AcqRel, Ordering::Acquire,
    );
    allowed
}
#[cfg(test)]
static RAW_KEY_WAIT_TEST: Mutex<Option<mpsc::SyncSender<()>>> = Mutex::new(None);
#[cfg(test)]
static SUPPRESSION_TEST: Mutex<()> = Mutex::new(());

pub(super) fn has_unique_remote() -> bool {
    UNIQUE_REMOTE.load(Ordering::Acquire)
}

/// Supply the Raw Input edge corresponding to the isolated smoke window's
/// posted key. The fixture has its own process and never opens an HID device.
#[cfg(feature = "dev-bins")]
pub(crate) fn smoke_pet_enter_make(remote: bool) {
    SMOKE_ENTER_DECISION.store(1, Ordering::Release);
    UNIQUE_REMOTE.store(true, Ordering::Release);
    remember_pet_enter(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() }, remote);
}

#[cfg(feature = "dev-bins")]
static SMOKE_ENTER_DECISION: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

#[cfg(feature = "dev-bins")]
pub(crate) fn smoke_pet_enter_decision() -> Option<bool> {
    match SMOKE_ENTER_DECISION.load(Ordering::Acquire) {
        2 => Some(false),
        3 => Some(true),
        _ => None,
    }
}

#[cfg(feature = "dev-bins")]
pub(crate) fn smoke_remote_ok_release() -> Option<bool> {
    let mut presses = RemotePresses::default();
    presses.choice = SourceChoice::Unique {
        handles: vec![1], physical: "fixture".into(), label: "fixture".into(),
    };
    let now = Instant::now();
    presses.input_edge(1, VK_RETURN, false, now, false);
    presses.input_edge(1, VK_RETURN, true, now, false);
    presses.ok_released.map(|_| presses.dismiss_on_release)
}

pub(crate) fn set_pet_voice_ok(pet: HWND) {
    PET_OK_WINDOW.store(pet as usize, Ordering::Release);
}

pub(super) fn pet_owns_ok() -> bool {
    let pet = PET_OK_WINDOW.load(Ordering::Acquire) as HWND;
    !pet.is_null() && unsafe {
        IsWindowVisible(pet) != 0 && IsIconic(pet) == 0
            && GetForegroundWindow() == pet
    }
}

fn monotonic_ms() -> u64 {
    let base = *EPOCH.get_or_init(Instant::now);
    Instant::now().saturating_duration_since(base).as_millis() as u64 + 1
}

/// Virtual keys on the RC003 that must not trigger global OS/browser actions
/// while Keepwork owns remote voice input. The Hook mode also handles the D-pad and OK.
pub(super) fn is_suppressed_remote_vk(vk: u16) -> bool {
    matches!(
        vk,
        VK_HOME
            | VK_ESCAPE
            | VK_LEFT
            | VK_UP
            | VK_RIGHT
            | VK_DOWN
            | VK_BROWSER_BACK
            | VK_VOLUME_MUTE
            | VK_VOLUME_DOWN
            | VK_VOLUME_UP
    )
}

fn is_observed_remote_vk(vk: u16) -> bool {
    is_suppressed_remote_vk(vk) || matches!(vk, VK_APPS | VK_OEM_3 | VK_RETURN)
}

pub(super) fn is_tv_scan_code(scan: u32, extended: bool) -> bool {
    scan == TV_SCAN_CODE && !extended
}

fn remote_key(vk: u16, scan: u32, extended: bool) -> u16 {
    if extended && scan == 0x5d {
        VK_APPS
    } else if is_tv_scan_code(scan, extended) {
        VK_OEM_3
    } else if vk == VK_OEM_3 {
        0 // An unrelated scan code can produce the same VK in another layout.
    } else {
        vk
    }
}

fn pressed_remote_keys(held: impl Fn(u16) -> bool) -> Vec<String> {
    let mut keys = Vec::new();
    if held(VK_BROWSER_BACK) || held(VK_ESCAPE) {
        keys.push("back".into());
    }
    for (vk, key) in [
        (VK_HOME, "home"),
        (VK_APPS, "menu"),
        (VK_OEM_3, "tv"),
        (VK_UP, "up"),
        (VK_DOWN, "down"),
        (VK_LEFT, "left"),
        (VK_RIGHT, "right"),
        (VK_RETURN, "ok"),
    ] {
        if held(vk) {
            keys.push(key.into());
        }
    }
    if [VK_VOLUME_MUTE, VK_VOLUME_DOWN, VK_VOLUME_UP]
        .into_iter()
        .any(|vk| held(vk))
    {
        keys.push("volume".into());
    }
    keys
}

fn raw_input_signal() -> Option<HANDLE> {
    let signal =
        *RAW_INPUT_SIGNAL.get_or_init(|| unsafe { CreateEventW(null(), 1, 0, null()) as usize });
    (signal != 0).then_some(signal as HANDLE)
}

fn record_remote_key(vk: u16, release: bool, stamp: u32) {
    if !is_observed_remote_vk(vk) {
        return;
    }
    if vk != VK_OEM_3 {
        if vk != VK_APPS {
            note_remote_key_at(vk, release, monotonic_ms());
        }
        return;
    }
    RAW_TV_STAMP[usize::from(release)].store(u64::from(stamp) + 1, Ordering::Release);
    #[cfg(feature = "tv-probe")]
    if vk == VK_OEM_3 {
        eprintln!("TV RAW release={release} stamp={stamp}");
    }
    if let Some(signal) = raw_input_signal() {
        unsafe { SetEvent(signal) };
    }
}

#[cfg(test)]
fn wait_for_tv_edge(stamp: u32, release: bool, deadline: Instant) -> bool {
    wait_for_raw_edge(&RAW_TV_STAMP[usize::from(release)], stamp, deadline)
}

fn wait_for_raw_edge(stamp_slot: &AtomicU64, stamp: u32, deadline: Instant) -> bool {
    let take = || {
        stamp_slot
            .compare_exchange(u64::from(stamp) + 1, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    };
    let Some(signal) = raw_input_signal() else {
        return false;
    };
    loop {
        if !has_unique_remote() {
            return false;
        }
        if take() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        #[cfg(test)]
        if let Some(ready) = RAW_KEY_WAIT_TEST.lock().unwrap().take() {
            let _ = ready.send(());
        }
        unsafe {
            ResetEvent(signal);
        }
        if has_unique_remote() && take() {
            return true;
        }
        let remaining = deadline.saturating_duration_since(now);
        let wait = remaining.as_millis().clamp(1, u128::from(u32::MAX)) as u32;
        if unsafe { WaitForSingleObject(signal, wait) } == WAIT_FAILED {
            return false;
        }
    }
}

fn note_remote_key_at(vk: u16, release: bool, now_ms: u64) {
    let idx = vk as usize;
    if idx >= VK_TABLE_LEN {
        return;
    }
    if !release {
        KEY_SUPPRESS_UNTIL_MS[idx]
            .store(now_ms.saturating_add(KEY_HOLD_BUDGET_MS), Ordering::Release);
        KEY_HELD[idx].store(true, Ordering::Release);
    } else {
        KEY_HELD[idx].store(false, Ordering::Release);
        let grace = now_ms.saturating_add(KEY_RELEASE_GRACE_MS);
        let mut current = KEY_SUPPRESS_UNTIL_MS[idx].load(Ordering::Acquire);
        while current != 0 {
            match KEY_SUPPRESS_UNTIL_MS[idx].compare_exchange_weak(
                current,
                current.min(grace),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
    }
}

pub(super) fn clear_menu_suppression() {
    PET_ENTER_MAKES.lock().unwrap().clear();
    UNIQUE_REMOTE.store(false, Ordering::Release);
    for stamp in RAW_TV_STAMP.iter() {
        stamp.store(0, Ordering::Release);
    }
    for idx in 0..VK_TABLE_LEN {
        KEY_HELD[idx].store(false, Ordering::Release);
        KEY_SUPPRESS_UNTIL_MS[idx].store(0, Ordering::Release);
    }
}

fn suppress_key_keydown_at(vk: u16, now_ms: u64) -> bool {
    let idx = vk as usize;
    idx < VK_TABLE_LEN
        && KEY_HELD[idx].load(Ordering::Acquire)
        && now_ms <= KEY_SUPPRESS_UNTIL_MS[idx].load(Ordering::Acquire)
}

fn take_key_keyup_at(vk: u16, now_ms: u64) -> bool {
    let idx = vk as usize;
    if idx >= VK_TABLE_LEN {
        return false;
    }
    KEY_HELD[idx].store(false, Ordering::Release);
    let prev = KEY_SUPPRESS_UNTIL_MS[idx].swap(0, Ordering::AcqRel);
    prev != 0 && now_ms <= prev
}

pub(super) fn should_suppress_tv_edge(stamp: u32, release: bool) -> bool {
    // Verify this exact edge even when the remote key is held. A regular
    // keyboard shares the scan code and may be pressed or released in between.
    has_unique_remote()
        && wait_for_raw_edge(
            &RAW_TV_STAMP[usize::from(release)],
            stamp,
            Instant::now() + Duration::from_millis(RAW_KEY_WAIT_MS),
        )
}

pub(super) fn should_suppress_key_keydown(vk: u16) -> bool {
    suppress_key_keydown_at(vk, monotonic_ms())
}

pub(super) fn take_key_keyup_suppression(vk: u16) -> bool {
    take_key_keyup_at(vk, monotonic_ms())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemoteButton {
    Clear,
    Home,
}

#[derive(Clone, Copy, Default)]
struct KeyEdge {
    await_release: bool,
    down: Option<Instant>,
    discard: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum SourceChoice {
    #[default]
    None,
    Unique {
        handles: Vec<usize>,
        physical: String,
        label: String,
    },
    Ambiguous,
}

impl SourceChoice {
    fn bluetooth_address(&self) -> Option<String> {
        let Self::Unique { physical, .. } = self else {
            return None;
        };
        physical
            .rsplit('_')
            .next()
            .and_then(super::paired::canonical_mac)
    }

    fn matches_voice_source(&self, source: &str) -> bool {
        let Some(expected) = super::paired::canonical_mac(source) else {
            return false;
        };
        self.bluetooth_address() == Some(expected)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteCandidate {
    handle: usize,
    physical: String,
    label: String,
}

fn classify_candidates(candidates: Vec<RemoteCandidate>) -> SourceChoice {
    if candidates.is_empty() {
        return SourceChoice::None;
    }
    if candidates.len() == 1 {
        let item = candidates.into_iter().next().unwrap();
        return SourceChoice::Unique {
            handles: vec![item.handle],
            physical: item.physical,
            label: item.label,
        };
    }
    let first = &candidates[0];
    if first.physical.is_empty() {
        return SourceChoice::Ambiguous;
    }
    let mut handles = Vec::with_capacity(candidates.len());
    for candidate in &candidates {
        if candidate.physical != first.physical || handles.contains(&candidate.handle) {
            return SourceChoice::Ambiguous;
        }
        handles.push(candidate.handle);
    }
    handles.sort_unstable();
    SourceChoice::Unique {
        handles,
        physical: first.physical.clone(),
        label: first.label.clone(),
    }
}

fn extract_physical_id(raw_name: &str) -> String {
    let trimmed = raw_name.trim_matches('\0').trim();
    let body = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\??\"))
        .unwrap_or(trimmed);
    let mut parts = body.split('#');
    let Some(bus) = parts.next() else {
        return String::new();
    };
    let Some(device_id) = parts.next() else {
        return String::new();
    };
    let normalized = format!("{bus}#{device_id}").to_ascii_lowercase();
    let meaningful = normalized
        .chars()
        .filter(|ch| ch.is_ascii_hexdigit() && *ch != '0')
        .count();
    if meaningful >= 6 {
        normalized
    } else {
        String::new()
    }
}

#[derive(Default)]
struct RemotePresses {
    choice: SourceChoice,
    home: KeyEdge,
    clear: KeyEdge,
    ok_down: bool,
    focus_ok_down: Option<Instant>,
    dismiss_on_release: bool,
    ok_released: Option<Instant>,
    expired_clear: bool,
    // Carry the TV make through the release queue. A second tap can already
    // be down when the worker processes the first one.
    pending: VecDeque<(RemoteButton, Instant, Option<u64>)>,
    tv_make_ms: Option<u64>,
    dispatched_tv_ms: Option<u64>,
    demo_mode: bool,
    visual_held: HashSet<u16>,
    raw_held: HashSet<(usize, u16)>,
    menu_startup: MenuStartup,
}

#[derive(Default, PartialEq, Eq)]
enum MenuStartup {
    #[default]
    Unknown,
    AwaitRelease,
    Released,
}

impl RemotePresses {
    fn select(&mut self, choice: SourceChoice, home_held: bool, clear_held: bool) -> bool {
        if self.choice == choice {
            return false;
        }
        super::buttons::source_changed();
        let same_physical = match (&self.choice, &choice) {
            (
                SourceChoice::Unique { physical: old, .. },
                SourceChoice::Unique { physical: next, .. },
            ) => !old.is_empty() && old == next,
            _ => false,
        };
        let preserve_home = same_physical && (self.home.await_release || self.home.down.is_some());
        let preserve_clear =
            same_physical && (self.clear.await_release || self.clear.down.is_some());
        let clear_lost = !same_physical;
        if !self.visual_held.is_empty() {
            record_activity(Vec::new());
        }
        *self = Self {
            choice,
            home: KeyEdge {
                await_release: home_held || preserve_home,
                down: None,
                discard: false,
            },
            clear: KeyEdge {
                await_release: clear_held || preserve_clear,
                down: None,
                discard: false,
            },
            ok_down: false,
            focus_ok_down: None,
            dismiss_on_release: false,
            ok_released: None,
            expired_clear: false,
            pending: VecDeque::new(),
            tv_make_ms: None,
            dispatched_tv_ms: None,
            demo_mode: self.demo_mode,
            visual_held: HashSet::new(),
            raw_held: HashSet::new(),
            menu_startup: MenuStartup::Unknown,
        };
        clear_lost
    }

    fn has_handle(&self, device: usize) -> bool {
        matches!(&self.choice, SourceChoice::Unique { handles, .. } if handles.contains(&device))
    }

    fn raw_key_held(&self, key: u16) -> bool {
        self.raw_held.iter().any(|&(_, vk)| vk == key)
    }

    fn directions_released(
        &mut self,
        menu_switch: bool,
        include_ok: bool,
        include_back: bool,
        system_held: impl Fn(u16) -> bool,
    ) -> bool {
        let SourceChoice::Unique { handles, .. } = &self.choice else {
            return false;
        };
        // Multiple keyboard collections must share a physical Bluetooth address.
        if handles.len() != 1 && self.choice.bluetooth_address().is_none() {
            return false;
        }
        if menu_switch && self.raw_key_held(VK_APPS) {
            return false;
        }
        if menu_switch && self.menu_startup == MenuStartup::Unknown && system_held(VK_APPS) {
            // The desktop Menu flag can stay down after a filtered key-up. Allow
            // fresh directions and voice, but never act on an unknown Menu make.
            self.menu_startup = MenuStartup::AwaitRelease;
        }
        [
            VK_UP,
            VK_DOWN,
            VK_LEFT,
            VK_RIGHT,
            VK_RETURN,
            VK_BROWSER_BACK,
            VK_ESCAPE,
        ]
        .into_iter()
        .all(|key| {
            (!include_ok && key == VK_RETURN)
                || (!include_back && matches!(key, VK_BROWSER_BACK | VK_ESCAPE))
                || (!self.raw_key_held(key) && !system_held(key))
        })
    }

    fn visual_edge(&mut self, key: u16, release: bool) -> bool {
        let changed = if release {
            self.visual_held.remove(&key)
        } else {
            self.visual_held.insert(key)
        };
        changed && record_activity(pressed_remote_keys(|vk| self.visual_held.contains(&vk)))
    }

    fn input_edge(&mut self, device: usize, key: u16, release: bool, now: Instant, claimed: bool) -> bool {
        let skip_ok = key == VK_RETURN && (super::teacher_keys::menu_open() || super::teacher_keys::owns_robot_keys() || claimed || super::reply_keys_windows::armed() || !chat_is_foreground());
        self.observe_edge(device, key, release, now, skip_ok)
    }

    #[cfg(test)]
    fn edge(&mut self, device: usize, key: u16, release: bool, now: Instant) -> bool {
        self.observe_edge(device, key, release, now, super::reply_keys_windows::armed())
    }

    fn observe_edge(&mut self, device: usize, key: u16, release: bool, now: Instant, skip_ok: bool) -> bool {
        if !self.has_handle(device) || !is_observed_remote_vk(key) {
            return false;
        }
        // Mirrored reports describe one physical press. Stop on the first break,
        // and ignore further makes until all contributing handles have released.
        if release {
            self.raw_held.remove(&(device, key));
        } else {
            let already_down = self.raw_key_held(key);
            self.raw_held.insert((device, key));
            if already_down {
                return false;
            }
        }
        if key == VK_APPS {
            if release && !self.raw_key_held(key) {
                self.menu_startup = MenuStartup::Released;
            }
            if self.menu_startup == MenuStartup::AwaitRelease {
                // An actual make may be an autorepeat from a Menu hold predating
                // capture. End any motion and wait for release before rearming.
                if !release {
                    super::buttons::source_changed();
                }
                return false;
            }
        }
        if key == VK_RETURN {
            if release {
                if std::mem::take(&mut self.ok_down) && !self.demo_mode {
                    self.ok_released = Some(now);
                    self.dismiss_on_release = self.focus_ok_down.take()
                        .is_some_and(|down| now.saturating_duration_since(down) < SHORT_PRESS);
                }
            } else if !self.visual_held.contains(&key) {
                // Bind to the initial make. A key pressed in another app or
                // claimed by narration cannot send a draft on release.
                self.ok_down = !self.demo_mode && !skip_ok;
                self.focus_ok_down = (self.ok_down && pet_is_foreground() && !pet_owns_ok()
                    && !super::teacher_keys::menu_open())
                    .then_some(now);
            }
        }
        self.visual_edge(key, release);
        self.tap_edge(key, release, now)
    }

    fn tap_edge(&mut self, key: u16, release: bool, now: Instant) -> bool {
        let (button, slot) = match key {
            VK_HOME => (RemoteButton::Home, &mut self.home),
            // Windows translates the RC003 TV key (HID usage 0x35) to VK_OEM_3.
            // Menu remains reserved for Bumi and Home+Menu pairing.
            VK_OEM_3 => (RemoteButton::Clear, &mut self.clear),
            _ => return false,
        };
        if slot.await_release {
            if release {
                slot.await_release = false;
            }
        } else if release {
            let started = slot.down.take();
            if !slot.discard
                && !self.demo_mode
                && started.is_some_and(|down| {
                    now.checked_duration_since(down)
                        .is_some_and(|elapsed| elapsed < SHORT_PRESS)
                })
            {
                self.expire(now);
                if self.pending.len() < 64 {
                    let make = if button == RemoteButton::Clear { self.tv_make_ms.take() } else { None };
                    self.pending.push_back((button, now, make));
                }
                if button == RemoteButton::Clear {
                    self.expired_clear = false;
                }
            }
        } else if slot.down.is_none() {
            slot.down = Some(now);
            slot.discard = self.demo_mode;
        }
        button == RemoteButton::Clear
    }

    fn button_armed(&self, button: RemoteButton) -> bool {
        matches!(self.choice, SourceChoice::Unique { .. })
            && match button {
                RemoteButton::Home => !self.home.await_release,
                RemoteButton::Clear => !self.clear.await_release,
            }
    }

    fn expire(&mut self, now: Instant) {
        while self.pending.front().is_some_and(|(_, time, _)| {
            now.checked_duration_since(*time)
                .is_none_or(|elapsed| elapsed >= SHORT_PRESS)
        }) {
            if let Some((button, _, _)) = self.pending.pop_front() {
                if button == RemoteButton::Clear && self.button_armed(RemoteButton::Clear) {
                    self.expired_clear = true;
                }
            }
        }
    }

    fn poll(&mut self, wanted: RemoteButton, now: Instant) -> bool {
        if !matches!(self.choice, SourceChoice::Unique { .. }) {
            self.pending.clear();
            return false;
        }
        self.expire(now);
        while let Some(&(front, _, make)) = self.pending.front() {
            let armed = self.button_armed(front);
            if armed && front != wanted {
                // Preserve physical release order between Clear and Home so
                // switching windows never redirects an earlier Clear.
                return false;
            }
            self.pending.pop_front();
            if armed && front == wanted {
                if wanted == RemoteButton::Clear {
                    self.expired_clear = false;
                    self.dispatched_tv_ms = make;
                }
                return true;
            }
        }
        false
    }

    fn set_demo_mode(&mut self, active: bool) {
        if self.demo_mode != active {
            self.demo_mode = active;
            self.ok_down = false;
            self.focus_ok_down = None;
            self.dismiss_on_release = false;
            self.ok_released = None;
            self.pending.clear();
            self.expired_clear = false;
            self.home.discard = true;
            self.clear.discard = true;
        }
    }

    fn status(&self) -> ButtonStatus {
        match &self.choice {
            SourceChoice::Unique { label, .. } => ButtonStatus {
                supported: true,
                ready: !self.clear.await_release,
                home_ready: !self.home.await_release,
                clear_key: "TV 键".into(),
                device: label.clone(),
                error: if self.clear.await_release {
                    "启动时 TV 键尚未释放，请先松开 TV 键，再重新短按。".into()
                } else if self.expired_clear {
                    "清空按键等待过久，已丢弃这次操作；请确认光标后重新短按 TV 键。".into()
                } else {
                    String::new()
                },
            },
            SourceChoice::None => ButtonStatus {
                supported: true,
                ready: false,
                home_ready: false,
                clear_key: "TV 键".into(),
                device: String::new(),
                error: "未找到唯一的 RC003 蓝牙键盘，TV 清空键暂不可用；可说“清除提示词”。"
                    .into(),
            },
            SourceChoice::Ambiguous => ButtonStatus {
                supported: true,
                ready: false,
                home_ready: false,
                clear_key: "TV 键".into(),
                device: String::new(),
                error: "发现多个遥控器键盘来源，已停用 TV 清空键；请只连接一只遥控器，或说“清除提示词”。"
                    .into(),
            },
        }
    }
}

struct StandaloneSink {
    thread_id: u32,
    cancelled: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
struct Monitor {
    standalone: Option<StandaloneSink>,
    presses: RemotePresses,
}

static MONITOR: std::sync::LazyLock<Mutex<Monitor>> =
    std::sync::LazyLock::new(|| Mutex::new(Monitor::default()));

fn keyboard_registration() -> Option<RAWINPUTDEVICE> {
    let mut count = 0;
    let size = size_of::<RAWINPUTDEVICE>() as u32;
    unsafe {
        if GetRegisteredRawInputDevices(null_mut(), &mut count, size) == u32::MAX
            || !(1..=256).contains(&count)
        {
            return None;
        }
        let mut entries = vec![RAWINPUTDEVICE::default(); count as usize];
        let got = GetRegisteredRawInputDevices(entries.as_mut_ptr(), &mut count, size);
        entries
            .get(..got as usize)?
            .iter()
            .find(|d| (d.usUsagePage, d.usUsage) == KEYBOARD)
            .copied()
    }
}

fn remote_candidate(device: HANDLE) -> Option<RemoteCandidate> {
    unsafe {
        let mut count = 0;
        if GetRawInputDeviceInfoW(device, RIDI_DEVICENAME, null_mut(), &mut count) == u32::MAX
            || !(1..=32768).contains(&count)
        {
            return None;
        }
        let mut name = vec![0u16; count as usize + 1];
        if GetRawInputDeviceInfoW(
            device,
            RIDI_DEVICENAME,
            name.as_mut_ptr().cast(),
            &mut count,
        ) == u32::MAX
        {
            return None;
        }
        // Metadata-only access also works for system-owned keyboard collections.
        let file = CreateFileW(
            name.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        );
        if file == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut attrs = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        let ok = HidD_GetAttributes(file, &mut attrs)
            && attrs.VendorID == 0x2717
            && attrs.ProductID == 0x32b8;
        let mut product_buf = [0u16; 128];
        let product = if ok
            && HidD_GetProductString(
                file,
                product_buf.as_mut_ptr().cast(),
                (product_buf.len() * size_of::<u16>()) as u32,
            ) {
            let end = product_buf
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(product_buf.len());
            String::from_utf16_lossy(&product_buf[..end])
                .trim()
                .to_owned()
        } else {
            String::new()
        };
        CloseHandle(file);
        if !ok {
            return None;
        }
        let end = name.iter().position(|&ch| ch == 0).unwrap_or(name.len());
        let raw_name = String::from_utf16_lossy(&name[..end]);
        let label = if product.is_empty() {
            "HID · Xiaomi RC003".into()
        } else {
            let trimmed: String = product.chars().take(80).collect();
            format!("HID · {trimmed}")
        };
        Some(RemoteCandidate {
            handle: device as usize,
            physical: extract_physical_id(&raw_name),
            label,
        })
    }
}

fn discover_source() -> SourceChoice {
    unsafe {
        let mut count = 0;
        let size = size_of::<RAWINPUTDEVICELIST>() as u32;
        if GetRawInputDeviceList(null_mut(), &mut count, size) == u32::MAX
            || !(1..=1024).contains(&count)
        {
            return SourceChoice::None;
        }
        let mut entries = vec![RAWINPUTDEVICELIST::default(); count as usize];
        let got = GetRawInputDeviceList(entries.as_mut_ptr(), &mut count, size);
        let Some(slice) = entries.get(..got as usize) else {
            return SourceChoice::None;
        };
        let candidates: Vec<RemoteCandidate> = slice
            .iter()
            .filter(|r| r.dwType == RIM_TYPEKEYBOARD)
            .filter_map(|r| remote_candidate(r.hDevice))
            .collect();
        classify_candidates(candidates)
    }
}

fn refresh_source(presses: &mut RemotePresses) {
    let home_held = unsafe { GetAsyncKeyState(VK_HOME.into()) < 0 };
    let clear_held = unsafe { GetAsyncKeyState(VK_OEM_3.into()) < 0 };
    if presses.select(discover_source(), home_held, clear_held) {
        clear_menu_suppression();
    }
    UNIQUE_REMOTE.store(
        matches!(presses.choice, SourceChoice::Unique { .. }),
        Ordering::Release,
    );
}

unsafe fn handle_input(presses: &mut RemotePresses, raw: HRAWINPUT) {
    if !matches!(presses.choice, SourceChoice::Unique { .. }) {
        return;
    }
    let header_size = size_of::<RAWINPUTHEADER>() as u32;
    let mut size = header_size;
    let mut header = RAWINPUTHEADER::default();
    if GetRawInputData(
        raw,
        RID_HEADER,
        (&raw mut header).cast(),
        &mut size,
        header_size,
    ) != header_size
        || header.dwType != RIM_TYPEKEYBOARD
    {
        return;
    }
    let remote = presses.has_handle(header.hDevice as usize);
    let pet_keyboard = pet_is_foreground();
    let narration_keyboard = super::reply_keys_windows::armed() && chat_is_foreground()
        && (demo_owns_ok() || super::buttons::directions::owns_background_remote());
    if !remote && !pet_keyboard && !narration_keyboard { return; }
    let mut input = RAWINPUT::default();
    size = size_of::<RAWINPUT>() as u32;
    let got = GetRawInputData(
        raw,
        RID_INPUT,
        (&raw mut input).cast(),
        &mut size,
        header_size,
    );
    if got == u32::MAX || got < header_size + size_of::<RAWKEYBOARD>() as u32 {
        return;
    }
    let key = input.data.keyboard;
    let release = key.Flags & RI_KEY_BREAK as u16 != 0;
    if (pet_keyboard || narration_keyboard) && key.VKey == VK_RETURN && !release {
        remember_pet_enter(GetMessageTime() as u32, remote);
    }
    // Only the focused pet compares a keyboard Enter against remote OK.
    // Other hardware never participates in remote control or key logging.
    if !remote {
        return;
    }
    #[cfg(feature = "tv-probe")]
    if key.VKey == VK_OEM_3 && u32::from(key.MakeCode) != TV_SCAN_CODE {
        eprintln!("TV RAW OEM_3 scan=0x{:x} flags=0x{:x}", key.MakeCode, key.Flags);
    }
    let vk = remote_key(
        key.VKey,
        u32::from(key.MakeCode),
        key.Flags & (RI_KEY_E0 | RI_KEY_E1) as u16 != 0,
    );
    if vk == VK_RETURN && !release && !presses.raw_key_held(vk) {
        super::teacher_keys::enter(GetMessageTime() as u32, key.Flags & RI_KEY_E0 as u16 != 0, false, true);
    }
    record_remote_key(vk, release, GetMessageTime() as u32);
    if vk == VK_OEM_3 && !release && !presses.raw_key_held(vk) {
        presses.tv_make_ms = message_millis(GetMessageTime() as u32);
    }
    let before = presses.pending.len();
    let claimed = vk == VK_RETURN && !release && super::reply_keys_windows::owned_raw_make(GetMessageTime() as u32);
    presses.input_edge(header.hDevice as usize, vk, release, Instant::now(), claimed);
    if vk == VK_OEM_3 {
        crate::remote_voice::trace_home("raw-tv",
            format_args!("release={release} queued={} pet_focus={pet_keyboard}", presses.pending.len() > before));
    }
    if vk == VK_HOME {
        crate::remote_voice::trace_home(
            "raw-home",
            format_args!("release={release} queued={}", presses.pending.len() > before),
        );
    }
}

unsafe extern "system" fn observe(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if matches!(message, WM_INPUT | WM_INPUT_DEVICE_CHANGE | WM_NCDESTROY) {
        if let Ok(mut monitor) = MONITOR.lock() {
            if message == WM_NCDESTROY {
                clear_menu_suppression();
                record_activity(Vec::new());
                monitor.presses = RemotePresses::default();
                RemoveWindowSubclass(hwnd, Some(observe), SUBCLASS_ID);
            } else if monitor.standalone.is_some() {
                if message == WM_INPUT_DEVICE_CHANGE {
                    // A fast unplug/replug can reuse the same numeric handle
                    // before enumeration catches up. Discard its old edges first.
                    if wparam == GIDC_REMOVAL as usize
                        && monitor.presses.has_handle(lparam as usize)
                    {
                        monitor.presses.select(SourceChoice::None, false, false);
                        clear_menu_suppression();
                    }
                    refresh_source(&mut monitor.presses);
                } else {
                    handle_input(&mut monitor.presses, lparam as HRAWINPUT);
                }
            }
        }
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}

fn keyboard_registration_after_stop(
    current: Option<RAWINPUTDEVICE>,
    owned: HWND,
    previous: Option<RAWINPUTDEVICE>,
) -> Option<RAWINPUTDEVICE> {
    current.filter(|registration| {
        registration.hwndTarget == owned
            && registration.dwFlags == RIDEV_INPUTSINK | RIDEV_DEVNOTIFY
    })?;
    // Restore the host target before destroying the sink window. With no prior
    // registration, remove ours instead of retaining a destroyed window handle.
    Some(previous.unwrap_or(RAWINPUTDEVICE {
        usUsagePage: KEYBOARD.0,
        usUsage: KEYBOARD.1,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: null_mut(),
    }))
}

fn spawn_standalone_sink() -> Result<StandaloneSink, String> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel_thread = Arc::clone(&cancelled);
    let startup_tid = Arc::new(AtomicU32::new(0));
    let report_tid = Arc::clone(&startup_tid);
    let (sender, receiver) = mpsc::sync_channel(1);
    let thread = thread::spawn(move || unsafe {
        let mut msg = MSG::default();
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
        let tid = GetCurrentThreadId();
        report_tid.store(tid, Ordering::Release);
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if hwnd.is_null() {
            let _ = sender.send(Err("无法创建遥控器按键监听窗口".to_owned()));
            return;
        }
        if SetWindowSubclass(hwnd, Some(observe), SUBCLASS_ID, 0) == 0 {
            DestroyWindow(hwnd);
            let _ = sender.send(Err("无法注册遥控器按键消息回调".to_owned()));
            return;
        }
        // Raw Input has one keyboard registration per process. Keep the host's
        // complete target so a stop or reconnect restores its device events.
        let previous = keyboard_registration();
        let target = RAWINPUTDEVICE {
            usUsagePage: KEYBOARD.0,
            usUsage: KEYBOARD.1,
            dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
            hwndTarget: hwnd,
        };
        if RegisterRawInputDevices(&target, 1, size_of::<RAWINPUTDEVICE>() as u32) == 0 {
            RemoveWindowSubclass(hwnd, Some(observe), SUBCLASS_ID);
            DestroyWindow(hwnd);
            let _ = sender.send(Err("无法启用遥控器按键监听".to_owned()));
            return;
        }
        let _ = sender.send(Ok(tid));
        while !cancel_thread.load(Ordering::Acquire) && GetMessageW(&mut msg, null_mut(), 0, 0) > 0
        {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Some(restore) =
            keyboard_registration_after_stop(keyboard_registration(), hwnd, previous)
        {
            RegisterRawInputDevices(&restore, 1, size_of::<RAWINPUTDEVICE>() as u32);
        }
        RemoveWindowSubclass(hwnd, Some(observe), SUBCLASS_ID);
        DestroyWindow(hwnd);
    });
    match receiver.recv_timeout(Duration::from_secs(2)) {
        Ok(Ok(thread_id)) => Ok(StandaloneSink {
            thread_id,
            cancelled,
            thread,
        }),
        Ok(Err(err)) => {
            let _ = thread.join();
            Err(err)
        }
        Err(_) => {
            cancelled.store(true, Ordering::Release);
            let tid = startup_tid.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
            Err("启动遥控器按键监听超时".into())
        }
    }
}

/// Kept as a startup hook for the macOS/Windows shared bootstrap. The listener
/// owns its Windows message window and must not depend on Tao's current target.
pub fn install() {}

pub struct HomeListener(());

// The worker waits for the window-thread route before polling another button.
pub(crate) fn take_tv_make_ms() -> Option<u64> {
    MONITOR.lock().ok()?.presses.dispatched_tv_ms.take()
}

pub(crate) fn pet_tv_held(event_ms: u64) -> bool {
    MONITOR.lock().is_ok_and(|monitor| {
        let presses = &monitor.presses;
        presses.clear.down.is_some() && !presses.clear.discard && !presses.demo_mode
            && presses.tv_make_ms.is_some_and(|at| at.abs_diff(event_ms) <= 32)
    })
}

#[cfg(feature = "dev-bins")]
pub(crate) fn smoke_tv_edge(release: bool) -> Result<(), String> {
    let mut monitor = MONITOR.lock().unwrap();
    if monitor.standalone.is_some() { return Err("TV fixture requires an isolated listener".into()); }
    let presses = &mut monitor.presses;
    if !release {
        presses.choice = SourceChoice::Unique {
            handles: vec![1], physical: "fixture".into(), label: "fixture".into(),
        };
        presses.tv_make_ms = message_millis(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() });
    }
    let key = remote_key(VK_OEM_3, 0x29, false);
    presses.input_edge(1, key, release, Instant::now(), false);
    if release && !presses.poll(RemoteButton::Clear, Instant::now()) {
        return Err("Selected RC003 did not queue TV".into());
    }
    Ok(())
}

impl HomeListener {
    pub fn start() -> Result<Self, String> {
        let mut monitor = MONITOR.lock().map_err(|_| "遥控器按键监听不可用")?;
        if monitor.standalone.is_some() {
            return Err("另一个遥控器按键监听正在运行".into());
        }
        let sink = spawn_standalone_sink()?;
        monitor.standalone = Some(sink);
        refresh_source(&mut monitor.presses);
        Ok(Self(()))
    }

    pub(super) fn poll(&self) -> bool {
        MONITOR
            .lock()
            .is_ok_and(|mut monitor| monitor.presses.poll(RemoteButton::Home, Instant::now()))
    }

    pub(super) fn take_ok(&self) -> Option<(Instant, bool)> {
        let mut monitor = MONITOR.lock().ok()?;
        let release = monitor.presses.ok_released.take()?;
        Some((release, std::mem::take(&mut monitor.presses.dismiss_on_release)))
    }

    pub(super) fn poll_clear(&self) -> bool {
        MONITOR
            .lock()
            .is_ok_and(|mut monitor| monitor.presses.poll(RemoteButton::Clear, Instant::now()))
    }

    pub(super) fn set_demo_mode(&self, active: bool) {
        DEMO_OWNS_OK.store(active, Ordering::Release);
        if let Ok(mut monitor) = MONITOR.lock() {
            monitor.presses.set_demo_mode(active);
        }
    }

    pub(super) fn directions_released(
        &self,
        menu_switch: bool,
        include_ok: bool,
        include_back: bool,
    ) -> bool {
        // Windows can report an autorepeat as an ordinary make. Use global
        // key state only as a veto at arming, never as a source of movement.
        MONITOR.lock().is_ok_and(|mut monitor| {
            monitor.presses.directions_released(
                menu_switch,
                include_ok,
                include_back,
                |key| unsafe { GetAsyncKeyState(key.into()) < 0 },
            )
        })
    }

    pub(super) fn matches_voice_source(&self, source: &str) -> bool {
        MONITOR
            .lock()
            .is_ok_and(|monitor| monitor.presses.choice.matches_voice_source(source))
    }

    pub fn status(&self) -> ButtonStatus {
        MONITOR
            .lock()
            .map(|monitor| monitor.presses.status())
            .unwrap_or_else(|_| ButtonStatus {
                supported: true,
                ready: false,
                home_ready: false,
                clear_key: "TV 键".into(),
                device: String::new(),
                error: "遥控器按键状态不可用".into(),
            })
    }
}

impl Drop for HomeListener {
    fn drop(&mut self) {
        DEMO_OWNS_OK.store(false, Ordering::Release);
        clear_menu_suppression();
        let standalone = if let Ok(mut monitor) = MONITOR.lock() {
            monitor.presses = RemotePresses::default();
            monitor.standalone.take()
        } else {
            None
        };
        if let Some(sink) = standalone {
            sink.cancelled.store(true, Ordering::Release);
            unsafe {
                PostThreadMessageW(sink.thread_id, WM_QUIT, 0, 0);
            }
            let _ = sink.thread.join();
        }
    }
}

#[cfg(test)]
pub(super) struct SuppressionTest {
    _guard: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for SuppressionTest {
    fn drop(&mut self) {
        *RAW_KEY_WAIT_TEST
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = None;
    }
}

#[cfg(test)]
pub(super) fn suppression_test() -> SuppressionTest {
    let guard = SUPPRESSION_TEST
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    clear_menu_suppression();
    SuppressionTest { _guard: guard }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_main_and_pet_foreground_can_queue_a_chat_ok() {
        let now = Instant::now();
        for (foreground, expected) in [(0, false), (1, true), (2, true), (3, false)] {
            let ours = owns_foreground_window(foreground, 1, 2);
            let mut presses = RemotePresses::default();
            presses.select(unique(11), false, false);
            presses.observe_edge(11, VK_RETURN, false, now, !ours);
            // A foreground change before break cannot claim a previously external make.
            presses.observe_edge(11, VK_RETURN, true, now, false);
            assert_eq!(presses.ok_released.is_some(), expected);
        }
        assert!(!owns_foreground_window(0, 0, 0));
    }

    #[test]
    fn sink_stop_restores_the_host_registration_and_preserves_newer_owners() {
        let owned = 1 as HWND;
        let old = RAWINPUTDEVICE {
            usUsagePage: KEYBOARD.0,
            usUsage: KEYBOARD.1,
            dwFlags: RIDEV_DEVNOTIFY,
            hwndTarget: 2 as HWND,
        };
        let current = RAWINPUTDEVICE {
            dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
            hwndTarget: owned,
            ..old
        };
        let restored = keyboard_registration_after_stop(Some(current), owned, Some(old));
        assert!(restored.is_some_and(|registration| {
            registration.hwndTarget == old.hwndTarget && registration.dwFlags == old.dwFlags
        }));

        let removed = keyboard_registration_after_stop(Some(current), owned, None).unwrap();
        assert_eq!(removed.dwFlags, RIDEV_REMOVE);
        assert!(removed.hwndTarget.is_null());

        let newer = RAWINPUTDEVICE {
            hwndTarget: 3 as HWND,
            ..current
        };
        assert!(keyboard_registration_after_stop(Some(newer), owned, Some(old)).is_none());
        assert!(keyboard_registration_after_stop(None, owned, Some(old)).is_none());
    }

    fn unique(handle: usize) -> SourceChoice {
        SourceChoice::Unique {
            handles: vec![handle],
            physical: format!("hid#dev_{handle:012x}"),
            label: "HID · Xiaomi RC003".into(),
        }
    }

    #[test]
    fn only_distinct_short_home_and_tv_presses_on_the_selected_remote_fire() {
        let now = Instant::now();
        let mut presses = RemotePresses::default();
        presses.select(unique(11), true, true);
        assert!(!presses.status().ready);
        assert!(!presses.status().home_ready);

        presses.edge(11, VK_HOME, false, now); // held during activation
        presses.edge(11, VK_HOME, true, now);
        assert!(presses.status().home_ready);
        assert!(!presses.status().ready);

        presses.edge(11, VK_OEM_3, false, now); // held during activation
        presses.edge(11, VK_OEM_3, true, now);
        assert!(presses.status().ready);

        // Menu belongs to Bumi and pairing, including on the selected remote.
        presses.edge(11, VK_APPS, false, now);
        presses.edge(11, VK_APPS, true, now);
        assert!(!presses.poll(RemoteButton::Clear, now));

        // Other keyboards and unrelated keys never queue actions.
        presses.edge(12, VK_HOME, false, now);
        presses.edge(12, VK_HOME, true, now);
        presses.edge(12, VK_OEM_3, false, now);
        presses.edge(12, VK_OEM_3, true, now);
        presses.edge(11, 0xf1, false, now);
        presses.edge(11, 0xf1, true, now);
        assert!(!presses.poll(RemoteButton::Home, now));
        assert!(!presses.poll(RemoteButton::Clear, now));

        for _ in 0..3 {
            presses.edge(11, VK_HOME, false, now);
            presses.edge(11, VK_HOME, false, now);
            presses.edge(11, VK_HOME, true, now);
        }
        for _ in 0..3 {
            assert!(presses.poll(RemoteButton::Home, now));
        }
        assert!(!presses.poll(RemoteButton::Home, now));

        for _ in 0..2 {
            presses.edge(11, VK_OEM_3, false, now);
            presses.edge(11, VK_OEM_3, false, now);
            presses.edge(11, VK_OEM_3, true, now);
        }
        assert!(presses.poll(RemoteButton::Clear, now));
        assert!(presses.poll(RemoteButton::Clear, now));
        assert!(!presses.poll(RemoteButton::Clear, now));

        // Long holds (>= 1s) and expired taps (>= 1s) do not fire.
        presses.edge(11, VK_OEM_3, false, now);
        presses.edge(11, VK_OEM_3, true, now + SHORT_PRESS);
        assert!(!presses.poll(RemoteButton::Clear, now + SHORT_PRESS));

        presses.edge(11, VK_OEM_3, false, now);
        presses.edge(11, VK_OEM_3, true, now);
        assert!(!presses.poll(RemoteButton::Clear, now + SHORT_PRESS));
        assert!(presses.status().error.contains("等待过久"));

        presses.edge(11, VK_OEM_3, false, now + SHORT_PRESS);
        presses.edge(
            11,
            VK_OEM_3,
            true,
            now + SHORT_PRESS + Duration::from_millis(50),
        );
        assert!(presses.poll(
            RemoteButton::Clear,
            now + SHORT_PRESS + Duration::from_millis(60)
        ));
        assert_eq!(presses.status().error, "");

        presses.edge(11, VK_OEM_3, false, now);
        presses.edge(11, VK_OEM_3, true, now);
        presses.select(SourceChoice::None, false, false);
        presses.select(unique(13), false, false);
        presses.edge(13, VK_OEM_3, true, now);
        assert!(!presses.poll(RemoteButton::Clear, now));
    }

    #[test]
    fn release_order_between_clear_and_home_is_preserved() {
        let now = Instant::now();
        let mut presses = RemotePresses::default();
        presses.select(unique(21), false, false);

        presses.edge(21, VK_OEM_3, false, now);
        presses.edge(21, VK_OEM_3, true, now + Duration::from_millis(40));
        presses.edge(21, VK_HOME, false, now + Duration::from_millis(50));
        presses.edge(21, VK_HOME, true, now + Duration::from_millis(90));

        // Home is polled first in the BLE loop, so it must wait for the earlier Clear.
        assert!(!presses.poll(RemoteButton::Home, now + Duration::from_millis(100)));
        assert!(presses.poll(RemoteButton::Clear, now + Duration::from_millis(100)));
        assert!(presses.poll(RemoteButton::Home, now + Duration::from_millis(100)));
    }

    #[test]
    fn candidate_classification_unites_same_ble_instance_and_blocks_multiple_remotes() {
        let name_a = r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev_VID&012717_PID&32b8_REV&00a4_e85540e13e8a#9&1b6dd9c6&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";
        let name_b = r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev_VID&012717_PID&32b8_REV&00a4_aabbccddeeff#9&22222222&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";
        let phys_a = extract_physical_id(name_a);
        let phys_b = extract_physical_id(name_b);
        assert!(!phys_a.is_empty() && phys_a != phys_b);

        let same_device = classify_candidates(vec![
            RemoteCandidate {
                handle: 1,
                physical: phys_a.clone(),
                label: "HID · Xiaomi RC003".into(),
            },
            RemoteCandidate {
                handle: 2,
                physical: phys_a,
                label: "HID · Xiaomi RC003".into(),
            },
        ]);
        assert!(same_device.matches_voice_source("E8:55:40:E1:3E:8A"));
        assert!(!same_device.matches_voice_source("AA:BB:CC:DD:EE:FF"));
        assert!(!same_device.matches_voice_source(""));
        assert!(!SourceChoice::Ambiguous.matches_voice_source("E8:55:40:E1:3E:8A"));
        assert!(matches!(
            same_device,
            SourceChoice::Unique { ref handles, .. } if handles == &[1, 2]
        ));

        let two_remotes = classify_candidates(vec![
            RemoteCandidate {
                handle: 1,
                physical: extract_physical_id(name_a),
                label: "HID · Xiaomi RC003".into(),
            },
            RemoteCandidate {
                handle: 2,
                physical: phys_b,
                label: "HID · Xiaomi RC003".into(),
            },
        ]);
        assert_eq!(two_remotes, SourceChoice::Ambiguous);
    }

    #[test]
    fn bumi_arms_one_rc003_across_keyboard_handles_and_stops_on_first_break() {
        use super::super::buttons::directions::{Directions, Motion};

        let now = Instant::now();
        let physical = "hid#{00001812-0000-1000-8000-00805f9b34fb}_dev_vid&012717_pid&32b8_rev&00a4_e85540e13e8a";
        let source = |ids: &[usize], physical: &str| {
            classify_candidates(
                ids.iter()
                    .map(|&handle| RemoteCandidate {
                        handle,
                        physical: physical.into(),
                        label: "RC003".into(),
                    })
                    .collect(),
            )
        };
        let mut presses = RemotePresses::default();
        let released =
            |presses: &mut RemotePresses| presses.directions_released(true, true, true, |_| false);
        let mut drive = Directions::for_capture(false, false, true, true);
        let mut motion = |presses: &RemotePresses| {
            drive.update_at(
                &pressed_remote_keys(|vk| presses.visual_held.contains(&vk)),
                now,
            );
            drive.motion_at(now)
        };
        presses.select(source(&[2, 1], physical), false, false);
        assert!(released(&mut presses));
        assert!(!presses.directions_released(true, true, true, |vk| vk == VK_RETURN));
        assert!(presses.choice.matches_voice_source("E8:55:40:E1:3E:8A"));
        presses.edge(3, VK_UP, false, now);
        assert_eq!(motion(&presses), None);
        presses.edge(2, VK_UP, false, now);
        assert_eq!(motion(&presses), Some(Motion::Forward));
        presses.edge(1, VK_UP, false, now);
        presses.select(source(&[1, 2], physical), false, false);
        assert_eq!(motion(&presses), Some(Motion::Forward));
        presses.edge(2, VK_UP, true, now);
        assert_eq!(motion(&presses), None);
        presses.edge(1, VK_UP, false, now); // trailing repeat from the other collection
        assert_eq!(motion(&presses), None);
        assert!(!released(&mut presses));
        presses.edge(1, VK_UP, true, now);
        assert!(released(&mut presses));
        presses.edge(1, VK_DOWN, false, now);
        assert_eq!(motion(&presses), Some(Motion::Backward));
        presses.edge(1, VK_DOWN, true, now);
        assert_eq!(motion(&presses), None);

        presses.select(source(&[1, 2], "hid#vid_2717&pid_32b8"), false, false);
        assert!(!released(&mut presses));
        presses.select(SourceChoice::Ambiguous, false, false);
        assert!(!released(&mut presses));
        presses.select(SourceChoice::None, false, false);
        assert!(!released(&mut presses));
    }

    #[test]
    fn global_menu_down_allows_fresh_directions_and_voice_but_waits_for_device_menu_release() {
        let now = Instant::now();
        let mut presses = RemotePresses::default();
        presses.select(unique(11), false, false);
        let arm = |presses: &mut RemotePresses| {
            presses.directions_released(true, true, true, |key| key == VK_APPS)
        };
        assert!(arm(&mut presses));
        assert!(presses.choice.matches_voice_source("00:00:00:00:00:0B"));
        presses.edge(11, VK_UP, false, now);
        assert!(presses.visual_held.contains(&VK_UP));
        presses.edge(11, VK_UP, true, now);
        assert!(presses.visual_held.is_empty());

        presses.edge(11, VK_APPS, false, now);
        presses.edge(11, VK_APPS, false, now);
        assert!(presses.visual_held.is_empty());
        assert!(!arm(&mut presses));
        presses.edge(12, VK_APPS, true, now);
        assert!(!arm(&mut presses));
        presses.edge(11, VK_APPS, true, now);
        assert!(arm(&mut presses));
        presses.edge(11, VK_APPS, false, now);
        assert!(presses.visual_held.contains(&VK_APPS));
        assert!(!arm(&mut presses));
        presses.edge(11, VK_APPS, true, now);
        assert!(arm(&mut presses));
    }

    #[tokio::test]
    #[ignore = "live Windows HID: requires a paired RC003 with all controls released"]
    async fn live_bumi_direction_reader_arms_and_matches_paired_voice_source() {
        use super::super::buttons::directions::DirectionReader;
        use super::super::paired::{paired_remote, Probe};

        // Use the physical robot capture's button policy with no robot transport.
        let listener = super::super::buttons::Buttons::new();
        listener.start().expect("opening real HID listener");
        {
            let monitor = MONITOR.lock().unwrap();
            if let SourceChoice::Unique { handles, .. } = &monitor.presses.choice {
                eprintln!(
                    "[live] keyboard handles={} Home ready={} raw Menu held={} Windows Menu held={}",
                    handles.len(),
                    monitor.presses.status().home_ready,
                    monitor.presses.raw_key_held(VK_APPS),
                    unsafe { GetAsyncKeyState(VK_APPS.into()) < 0 },
                );
            }
        }
        let (reader, _edges, _initial) =
            DirectionReader::open(false, false, true, true, None, None)
                .expect("opening Windows Bumi direction reader");
        reader.state().expect("checking armed direction reader");
        eprintln!("[live] RC003 direction reader armed and current");
        let probe = tokio::time::timeout(Duration::from_secs(10), paired_remote(""))
            .await
            .expect("timed out reading paired voice source")
            .expect("paired voice source");
        let Probe::Available(source) = probe else {
            panic!("Windows did not select a unique paired voice source");
        };
        assert!(
            reader.matches_voice_source(&source),
            "HID and paired voice source differ"
        );
        eprintln!("[live] RC003 HID and paired voice addresses match");
        drop(listener);
    }

    #[test]
    fn home_suppression_covers_both_raw_and_keyup_arrival_orders() {
        let _guard = suppression_test();
        assert!(!should_suppress_key_keydown(VK_HOME));
        assert!(!take_key_keyup_at(VK_HOME, 100));

        // Order A: keyup arrives while raw press is still held (before raw break).
        note_remote_key_at(VK_HOME, false, 1_000);
        assert!(suppress_key_keydown_at(VK_HOME, 1_050));
        assert!(take_key_keyup_at(VK_HOME, 1_100));
        note_remote_key_at(VK_HOME, true, 1_105);
        assert!(!take_key_keyup_at(VK_HOME, 1_110));

        // Order B: raw break arrives slightly before keyup.
        note_remote_key_at(VK_HOME, false, 2_000);
        note_remote_key_at(VK_HOME, true, 2_080);
        assert!(!suppress_key_keydown_at(VK_HOME, 2_085));
        assert!(take_key_keyup_at(VK_HOME, 2_090));
        assert!(!take_key_keyup_at(VK_HOME, 2_095));

        // Expired grace window never swallows a later ordinary keyboard Home keyup.
        note_remote_key_at(VK_HOME, false, 3_000);
        note_remote_key_at(VK_HOME, true, 3_050);
        assert!(!take_key_keyup_at(VK_HOME, 3_050 + KEY_RELEASE_GRACE_MS + 1));
    }

    #[test]
    fn selected_remote_ok_reports_one_release_and_discards_stale_or_demo_presses() {
        let now = Instant::now();
        let mut presses = RemotePresses::default();
        presses.select(unique(1), false, false);
        presses.edge(2, VK_RETURN, false, now);
        presses.edge(2, VK_RETURN, true, now);
        presses.edge(1, VK_RETURN, true, now);
        assert_eq!(presses.ok_released.take(), None);

        presses.edge(1, VK_RETURN, false, now);
        presses.edge(1, VK_RETURN, false, now);
        assert_eq!(presses.ok_released.take(), None);
        presses.edge(1, VK_RETURN, true, now);
        assert_eq!(presses.ok_released.take(), Some(now));
        presses.edge(1, VK_RETURN, true, now);
        assert_eq!(presses.ok_released.take(), None);

        presses.set_demo_mode(true);
        presses.edge(1, VK_RETURN, false, now);
        presses.set_demo_mode(false);
        presses.edge(1, VK_RETURN, false, now);
        presses.edge(1, VK_RETURN, true, now);
        assert_eq!(presses.ok_released.take(), None);

        presses.edge(1, VK_RETURN, false, now);
        presses.select(unique(2), false, false);
        presses.edge(2, VK_RETURN, true, now);
        assert_eq!(presses.ok_released.take(), None);
    }

    #[test]
    fn focused_pet_enter_requires_matching_keyboard_input_and_never_reuses_it() {
        let mut makes = VecDeque::from([(1000, false), (1100, true), (1110, false)]);
        assert!(keyboard_enter_at(&mut makes, 1002));
        assert!(!keyboard_enter_at(&mut makes, 1002), "a consumed keyboard make is not reusable");
        assert!(!keyboard_enter_at(&mut makes, 1105), "remote and keyboard in the same tick");
        assert!(!keyboard_enter_at(&mut makes, 1300), "unknown event or stale evidence");
    }

    #[test]
    fn remote_navigation_keys_are_suppressed_independently_while_ok_stays_native() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
        let _guard = suppression_test();
        for vk in [
            VK_HOME,
            VK_LEFT,
            VK_RIGHT,
            VK_UP,
            VK_DOWN,
            VK_ESCAPE,
            VK_BROWSER_BACK,
        ] {
            assert!(is_suppressed_remote_vk(vk));
        }
        assert!(!is_suppressed_remote_vk(VK_RETURN));

        note_remote_key_at(VK_HOME, false, 5_000);
        assert!(suppress_key_keydown_at(VK_HOME, 5_020));
        assert!(!suppress_key_keydown_at(VK_LEFT, 5_020));
        note_remote_key_at(VK_HOME, true, 5_050);
        assert!(take_key_keyup_at(VK_HOME, 5_060));
        assert!(!take_key_keyup_at(VK_HOME, 5_070));
    }

    #[test]
    fn pressed_visual_keys_release_independently() {
        let held = [VK_HOME, VK_LEFT, VK_RETURN, VK_VOLUME_UP];
        assert_eq!(
            pressed_remote_keys(|vk| held.contains(&vk)),
            ["home", "left", "ok", "volume"]
        );
        for (code, key) in [
            (VK_APPS, "menu"),
            (VK_OEM_3, "tv"),
            (VK_UP, "up"),
            (VK_DOWN, "down"),
            (VK_LEFT, "left"),
            (VK_RIGHT, "right"),
            (VK_RETURN, "ok"),
        ] {
            assert_eq!(pressed_remote_keys(|vk| vk == code), [key]);
        }
        assert!(pressed_remote_keys(|_| false).is_empty());
        assert!(is_observed_remote_vk(VK_RETURN));
        assert!(!is_suppressed_remote_vk(VK_RETURN));
    }

    #[test]
    fn only_tv_queues_clear_not_back_escape_or_menu() {
        let now = Instant::now();
        let mut presses = RemotePresses::default();
        presses.select(unique(11), false, false);
        for key in [VK_BROWSER_BACK, VK_ESCAPE, 0x08 /* Backspace */] {
            presses.edge(11, key, false, now);
            presses.edge(11, key, true, now);
            assert!(!presses.poll(RemoteButton::Clear, now));
        }
        presses.edge(11, VK_APPS, false, now);
        presses.edge(11, VK_APPS, false, now);
        presses.edge(11, VK_APPS, true, now);
        assert!(!presses.poll(RemoteButton::Clear, now));
        presses.edge(11, VK_OEM_3, false, now);
        presses.edge(11, VK_OEM_3, true, now);
        assert!(presses.poll(RemoteButton::Clear, now));
        presses.edge(11, VK_HOME, false, now);
        presses.edge(11, VK_HOME, true, now);
        assert!(presses.poll(RemoteButton::Home, now));
    }

    #[test]
    fn tv_startup_release_does_not_block_home_and_tv_suppression_is_device_scoped() {
        let _guard = suppression_test();
        let now = Instant::now();
        let mut presses = RemotePresses::default();
        presses.select(unique(11), false, true);
        assert!(presses.status().home_ready);
        assert!(!presses.status().ready);
        assert!(presses.status().error.contains("TV 键"));

        // Home still works while the initial TV hold is being discarded.
        presses.edge(11, VK_HOME, false, now);
        presses.edge(11, VK_HOME, true, now);
        assert!(presses.poll(RemoteButton::Home, now));
        presses.edge(11, VK_OEM_3, true, now);
        assert!(!presses.poll(RemoteButton::Clear, now));
        assert!(presses.status().ready);

        assert!(!suppress_key_keydown_at(VK_OEM_3, 100));
        assert!(!take_key_keyup_at(VK_OEM_3, 100));
        assert!(is_observed_remote_vk(VK_OEM_3));
        assert!(!is_suppressed_remote_vk(VK_OEM_3));
    }

    #[test]
    fn menu_accepts_the_extended_applications_scan_code() {
        assert_eq!(remote_key(0, 0x5d, true), VK_APPS);
        assert_eq!(remote_key(0, 0x5d, false), 0);
    }

    #[test]
    fn tv_hook_can_wait_for_later_raw_down_and_up_edges() {
        let _guard = suppression_test();
        UNIQUE_REMOTE.store(true, Ordering::Release);
        for (stamp, release) in [(100, false), (110, true)] {
            let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
            *RAW_KEY_WAIT_TEST.lock().unwrap() = Some(ready_sender);
            let raw = thread::spawn(move || {
                ready_receiver.recv_timeout(Duration::from_secs(1)).unwrap();
                record_remote_key(VK_OEM_3, release, stamp);
            });
            let suppressed =
                wait_for_tv_edge(stamp, release, Instant::now() + Duration::from_secs(1));
            raw.join().unwrap();
            assert!(suppressed);
        }
    }

    #[test]
    fn tv_uses_physical_scan_and_cannot_reuse_a_different_or_consumed_edge() {
        let _guard = suppression_test();
        assert_eq!(remote_key(0xdf, 0x29, false), VK_OEM_3);
        assert_eq!(remote_key(VK_OEM_3, 0x2b, false), 0);
        assert!(!is_tv_scan_code(0x29, true));
        assert!(!should_suppress_tv_edge(100, false));
        UNIQUE_REMOTE.store(true, Ordering::Release);
        record_remote_key(VK_OEM_3, false, 100);
        record_remote_key(VK_OEM_3, true, 110);
        assert!(!wait_for_tv_edge(101, false, Instant::now()));
        assert!(!wait_for_tv_edge(100, true, Instant::now()));
        assert!(should_suppress_tv_edge(100, false));
        assert!(should_suppress_tv_edge(110, true));
        assert!(!wait_for_tv_edge(100, false, Instant::now()));
        record_remote_key(VK_OEM_3, false, 120);
        clear_menu_suppression();
        UNIQUE_REMOTE.store(true, Ordering::Release);
        assert!(!wait_for_tv_edge(120, false, Instant::now()));
    }

    #[test]
    fn first_raw_input_preserves_tv_clear_and_all_other_key_contracts() {
        let _guard = suppression_test();
        let now = Instant::now();
        let mut presses = RemotePresses::default();
        presses.select(unique(11), false, false);
        UNIQUE_REMOTE.store(true, Ordering::Release);
        presses.edge(11, VK_OEM_3, false, now);
        presses.edge(11, VK_OEM_3, true, now + Duration::from_millis(50));
        assert!(is_observed_remote_vk(VK_APPS));
        assert!(!is_suppressed_remote_vk(VK_APPS));
        for key in [VK_HOME, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN] {
            assert!(is_suppressed_remote_vk(key));
            record_remote_key(key, false, 100);
            assert!(suppress_key_keydown_at(key, monotonic_ms()));
            let _ = presses.edge(11, key, false, now);
            let _ = presses.edge(11, key, true, now + Duration::from_millis(50));
            record_remote_key(key, true, 110);
            assert!(take_key_keyup_at(key, monotonic_ms()));
        }
        let after_releases = now + Duration::from_millis(100);
        assert!(presses.poll(RemoteButton::Clear, after_releases));
        assert!(presses.poll(RemoteButton::Home, after_releases));
        assert!(is_observed_remote_vk(VK_RETURN));
        assert!(!is_suppressed_remote_vk(VK_RETURN));
        record_remote_key(VK_RETURN, false, 200);
        // The hook only applies this state to a background robot session.
        // Desktop OK/Enter remains native; the robot must not type into its UI.
        assert!(suppress_key_keydown_at(VK_RETURN, monotonic_ms()));
        assert!(should_suppress_key_keydown(VK_RETURN));
        assert!(take_key_keyup_at(VK_RETURN, monotonic_ms()));
    }

    #[test]
    fn demo_mode_discards_queued_taps_and_releases_after_exit() {
        let now = Instant::now();
        let mut presses = RemotePresses::default();
        presses.select(unique(11), false, false);
        presses.edge(11, VK_HOME, false, now);
        presses.edge(11, VK_HOME, true, now);
        presses.set_demo_mode(true);
        assert!(!presses.poll(RemoteButton::Home, now));
        presses.edge(11, VK_HOME, false, now);
        presses.edge(11, VK_HOME, true, now);
        assert!(!presses.poll(RemoteButton::Home, now));
        presses.edge(11, VK_OEM_3, false, now);
        presses.set_demo_mode(false);
        presses.edge(11, VK_OEM_3, true, now);
        assert!(!presses.poll(RemoteButton::Clear, now));
        presses.edge(11, VK_OEM_3, false, now);
        presses.edge(11, VK_OEM_3, true, now);
        assert!(presses.poll(RemoteButton::Clear, now));
    }
}
