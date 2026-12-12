//! Windows classroom ownership. An interaction survives a quiet classroom,
//! loss of WebView focus and the end of playback. TV explicitly releases it.
use super::buttons::directions::{self, BumiLink};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::SeqCst},
    Mutex, OnceLock,
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const ACTIVE: u8 = 1;
const PET_EDIT: u8 = 2;
const MAIN_EDIT: u8 = 4;
const CONSOLE: u8 = 8;
const BLOCKED: u8 = 16;
const GUARD_OFF: u8 = 32;
static FLAGS: AtomicU8 = AtomicU8::new(GUARD_OFF);
static STOP: AtomicU64 = AtomicU64::new(0);
static COMPLETED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
#[derive(Default)]
struct EnterPress {
    held: AtomicU8,
    last_make: AtomicU64,
}
static ENTER: EnterPress = EnterPress {
    held: AtomicU8::new(0),
    last_make: AtomicU64::new(0),
};
static MENU: Mutex<(Option<usize>, Vec<String>)> = Mutex::new((None, vec![]));
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
static CONNECTION: Mutex<()> = Mutex::new(());
static DIRECTION: AtomicU8 = AtomicU8::new(0);
static ROBOT: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
static STOP_LISTENER: AtomicBool = AtomicBool::new(false);

fn interactive(flags: u8) -> bool {
    flags & (ACTIVE | PET_EDIT | MAIN_EDIT | BLOCKED) == ACTIVE
}
fn can_route(flags: u8) -> bool {
    flags & CONSOLE != 0 || (interactive(flags) && flags & GUARD_OFF == 0)
}
pub(crate) fn is_active() -> bool {
    FLAGS.load(SeqCst) & ACTIVE != 0
}
pub(crate) fn drive_allowed() -> bool {
    can_route(FLAGS.load(SeqCst)) && STOP_LISTENER.load(SeqCst)
}
pub(crate) fn capture_keys() -> bool {
    interactive(FLAGS.load(SeqCst))
}
pub(crate) fn menu_open() -> bool {
    MENU_OPEN.load(SeqCst)
}
pub(crate) fn menu(index: Option<usize>, names: Vec<String>) {
    let mut menu = MENU.lock().unwrap();
    let index = index.filter(|_| drive_allowed());
    MENU_OPEN.store(index.is_some(), SeqCst);
    *menu = (index, names);
}
pub(crate) fn direction(key: Option<&str>) {
    DIRECTION.store(
        match key {
            Some("up") => 1,
            Some("down") => 2,
            Some("left") => 3,
            Some("right") => 4,
            _ => 0,
        },
        SeqCst,
    );
}
pub(crate) fn snapshot() -> Value {
    let robot = ROBOT.load(SeqCst);
    let menu = MENU.lock().unwrap();
    let warning = robot
        && (!STOP_LISTENER.load(SeqCst)
            || FAILED.load(SeqCst) == stop_revision() && stop_revision() != 0);
    let can_drive =
        robot && drive_allowed() && READY.load(SeqCst) && stop_ready() && menu.0.is_none();
    let arrow = if can_drive {
        ["", "up", "down", "left", "right"][DIRECTION.load(SeqCst) as usize]
    } else {
        ""
    };
    let flags = FLAGS.load(SeqCst);
    json!({"active":is_active(),"capturing":interactive(flags) && flags & GUARD_OFF == 0,"robot":robot,"canDrive":can_drive,"warning":warning,
        "direction":arrow,"menuIndex":menu.0,"teachActions":menu.1})
}
pub(crate) fn stop_revision() -> u64 {
    STOP.load(SeqCst)
}
pub(crate) fn stop_completed(revision: u64, ok: bool) {
    if ok {
        COMPLETED.fetch_max(revision, SeqCst);
    } else {
        FAILED.fetch_max(revision, SeqCst);
    }
}
pub(crate) fn stop_ready() -> bool {
    COMPLETED.load(SeqCst) == stop_revision()
}
// Only the desktop host consumes these events. The standalone dictation
// companion shares the input code without linking Tauri or the robot host.
static STOPS: OnceLock<UnboundedSender<(BumiLink, u64)>> = OnceLock::new();

pub(crate) fn take_stop_receiver() -> Option<UnboundedReceiver<(BumiLink, u64)>> {
    let (sender, receiver) = unbounded_channel();
    STOPS.set(sender).ok()?;
    Some(receiver)
}

pub(crate) fn request_stop() -> bool {
    if let Some(link) = directions::live_bumi_link() {
        let revision = STOP.fetch_add(1, SeqCst) + 1;
        if STOPS
            .get()
            .is_none_or(|sender| sender.send((link, revision)).is_err())
        {
            stop_completed(revision, false);
        }
        true
    } else {
        false
    }
}
pub(crate) fn link_changed(link: &BumiLink) {
    let _guard = CONNECTION.lock().unwrap();
    if !link.is_live() {
        return;
    }
    READY.store(false, SeqCst);
    ROBOT.store(true, SeqCst);
    let revision = STOP.fetch_add(1, SeqCst) + 1;
    COMPLETED.fetch_max(revision, SeqCst);
    ENTER.held.store(0, SeqCst);
    ENTER.last_make.store(0, SeqCst);
    // Keep the same native listener while either voice input or a robot needs it.
    STOP_LISTENER.store(super::native_input::robot_listener(true).is_ok(), SeqCst);
}
pub(crate) fn update_robot(connected: bool, ready: Option<bool>) {
    let _guard = CONNECTION.lock().unwrap();
    if !connected && directions::live_bumi_link().is_none() && ROBOT.swap(false, SeqCst) {
        READY.store(false, SeqCst);
        STOP_LISTENER.store(false, SeqCst);
        let _ = super::native_input::robot_listener(false);
        direction(None);
        MENU_OPEN.store(false, SeqCst);
        *MENU.lock().unwrap() = (None, vec![]);
    }
    if let Some(ready) = ready {
        READY.store(connected && ready, SeqCst);
    }
}
fn transition(mask: u8, value: u8) {
    let previous = if value == 0 {
        FLAGS.fetch_and(!mask, SeqCst)
    } else {
        FLAGS.fetch_or(value, SeqCst)
    };
    let next = (previous & !mask) | value;
    if (can_route(previous) && !can_route(next)) || previous & ACTIVE != 0 && next & ACTIVE == 0 {
        direction(None);
        MENU_OPEN.store(false, SeqCst);
        *MENU.lock().unwrap() = (None, vec![]);
        if ROBOT.load(SeqCst) {
            request_stop();
            directions::clear_teacher_controls();
        }
    }
}
pub(crate) fn activate() {
    transition(ACTIVE, ACTIVE);
}
pub(crate) fn dismiss() {
    transition(ACTIVE | PET_EDIT | MAIN_EDIT, 0);
}
pub(crate) fn pet_edit(editing: bool) {
    transition(PET_EDIT, if editing { PET_EDIT } else { 0 });
}
pub(crate) fn main_edit(editing: bool) {
    transition(MAIN_EDIT, if editing { MAIN_EDIT } else { 0 });
}
pub(crate) fn blocked(blocked: bool) {
    transition(BLOCKED, if blocked { BLOCKED } else { 0 });
}
pub(crate) fn guard_changed(enabled: bool) {
    transition(GUARD_OFF, if enabled { 0 } else { GUARD_OFF });
}
pub(crate) fn console(active: bool) {
    transition(CONSOLE, if active { CONSOLE } else { 0 });
}

// Hook and Raw Input both see the same physical make. Distinguish the extended
// keypad key and let only the first observer enqueue a STOP. Never consume Enter here.
pub(crate) fn enter(stamp: u32, extended: bool, release: bool, raw: bool) {
    if ROBOT.load(SeqCst) && ENTER.first_make(stamp, extended, release, raw) {
        request_stop();
    }
}
impl EnterPress {
    fn first_make(&self, stamp: u32, extended: bool, release: bool, raw: bool) -> bool {
        let bit = if extended { 2 } else { 1 };
        if release {
            if !raw {
                self.held.fetch_and(!bit, SeqCst);
            }
            return false;
        }
        let identity = ((u64::from(stamp) + 1) << 1) | u64::from(extended);
        if !raw && self.held.fetch_or(bit, SeqCst) & bit != 0 {
            return false;
        }
        self.last_make.swap(identity, SeqCst) != identity
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_confirmation_stops_once_even_when_both_windows_sources_report_it() {
        for raw_first in [false, true] {
            let press = EnterPress::default();
            assert!(press.first_make(10, false, false, raw_first));
            assert!(!press.first_make(10, false, false, !raw_first));
            assert!(!press.first_make(20, false, false, false));
            assert!(press.first_make(20, true, false, false)); // keypad
            assert!(!press.first_make(21, false, true, false));
            assert!(press.first_make(30, false, false, false));
        }
    }
    #[test]
    fn only_explicit_interaction_or_manual_console_allows_movement() {
        assert!(!can_route(0));
        assert!(can_route(ACTIVE));
        for editing in [PET_EDIT, MAIN_EDIT, BLOCKED, GUARD_OFF] {
            assert!(!can_route(ACTIVE | editing));
        }
        assert!(can_route(CONSOLE));
        assert!(!interactive(CONSOLE));
    }
    #[test]
    fn quiet_and_blurred_do_not_release_interaction() {
        activate();
        pet_edit(true);
        assert!(!capture_keys());
        pet_edit(false);
        main_edit(false);
        assert!(capture_keys());
        dismiss();
        pet_edit(false);
        assert!(!is_active());
    }
}
