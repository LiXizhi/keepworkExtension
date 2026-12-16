//! A visible, connected Bumi owns the five controls independently of chat.
//! Ownership suppresses forwarding even when motion itself is unavailable.
use super::buttons::{directions::{self, BumiLink}, TeachAction};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::SeqCst},
    Mutex, OnceLock,
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const ACTIVE: u8 = 1;
const PET_EDIT: u8 = 2;
const MAIN_EDIT: u8 = 4;
const BLOCKED: u8 = 16;
const GUARD_OFF: u8 = 32;
const ROBOT_VISIBLE: u8 = 64;
static FLAGS: AtomicU8 = AtomicU8::new(GUARD_OFF);
static STOP: AtomicU64 = AtomicU64::new(0);
static COMPLETED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
#[derive(Default)]
struct EnterPress {
    held: AtomicU8,
    last_make: AtomicU64,
    last_break: AtomicU64,
}
static ENTER: EnterPress = EnterPress {
    held: AtomicU8::new(0),
    last_make: AtomicU64::new(0),
    last_break: AtomicU64::new(0),
};
static MENU: Mutex<(Option<usize>, Vec<TeachAction>)> = Mutex::new((None, vec![]));
pub(crate) static MENU_CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
static NEXT_CHOICE: AtomicU64 = AtomicU64::new(1);
static CHOICE: Mutex<Option<Shortcut>> = Mutex::new(None);
static GREETING: Mutex<Option<Shortcut>> = Mutex::new(None);
static MANUAL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn manual_revision() -> u64 { MANUAL.load(SeqCst) }

pub(crate) fn manual_input() {
    MANUAL.fetch_add(1, SeqCst);
    MENU_CHANGED.notify_one();
}

// Resolve the displayed row on the physical make, before the library
// can change. Only this fixed list of commands can leave the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MenuAction {
    Lesson(usize),
    Wave,
    Handshake,
    Cheer,
    Teach(TeachAction),
    Dance,
}

impl MenuAction {
    fn at(index: usize, robot: bool, library: &[TeachAction]) -> Option<Self> {
        Some(match index {
            0 | 1 => Self::Lesson(index),
            _ if !robot => return None,
            2 => Self::Wave,
            3 => Self::Handshake,
            4 => Self::Cheer,
            i if i == 5 + library.len() => Self::Dance,
            i => Self::Teach(library.get(i.checked_sub(5)?)?.clone()),
        })
    }
}

#[derive(Clone)]
pub(crate) struct Shortcut {
    pub action: MenuAction,
    pub ticket: u64,
    tap: MenuTap,
    manual: u64,
}

impl Shortcut {
    pub(crate) fn take() -> Option<Self> {
        let choice = CHOICE.lock().unwrap().take()?;
        if !choice.tap.still_current() || !choice.current() { return None; }
        if choice.action == MenuAction::Lesson(0) && choice.tap.robot {
            *GREETING.lock().unwrap() = Some(choice.clone());
        }
        Some(choice)
    }
    pub(crate) fn current(&self) -> bool {
        self.tap.revision == stop_revision() && self.tap.robot == connected()
            && self.manual == manual_revision() && !menu_open()
            && FLAGS.load(SeqCst) & (ROBOT_VISIBLE | BLOCKED) == ROBOT_VISIBLE
    }
    pub(crate) fn greeting(ticket: u64) -> bool {
        let mut slot = GREETING.lock().unwrap();
        if slot.as_ref().map(|s| s.ticket) != Some(ticket) { return false; }
        let choice = slot.take().unwrap();
        choice.current() && choice.tap.started.elapsed() < std::time::Duration::from_secs(4)
    }
}

pub(crate) fn choose_shortcut() {
    let mut menu = MENU.lock().unwrap();
    let Some(action) = menu.0.and_then(|i| MenuAction::at(i, connected(), &menu.1)) else { return };
    *CHOICE.lock().unwrap() = Some(Shortcut {
        action, ticket: NEXT_CHOICE.fetch_add(1, SeqCst),
        tap: MenuTap::new(), manual: manual_revision(),
    });
    *menu = (None, vec![]);
    MENU_OPEN.store(false, SeqCst);
    MENU_CHANGED.notify_one();
}

static MENU_OPEN: AtomicBool = AtomicBool::new(false);
static CONNECTION: Mutex<()> = Mutex::new(());
static DIRECTION: AtomicU8 = AtomicU8::new(0);
static ROBOT: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
static GAIT: Mutex<(Option<i8>, bool, bool)> = Mutex::new((None, false, false));
static STOP_LISTENER: AtomicBool = AtomicBool::new(false);

fn interactive(flags: u8) -> bool {
    flags & (ACTIVE | PET_EDIT | MAIN_EDIT | BLOCKED) == ACTIVE
}
fn owns_controls(connected: bool, flags: u8) -> bool {
    connected && flags & ROBOT_VISIBLE != 0
}
pub(crate) fn connected() -> bool {
    ROBOT.load(SeqCst)
}
pub(crate) fn owns_robot_keys() -> bool {
    owns_controls(connected(), FLAGS.load(SeqCst))
}
pub(crate) fn is_active() -> bool {
    FLAGS.load(SeqCst) & ACTIVE != 0
}
pub(crate) fn drive_allowed() -> bool {
    let flags = FLAGS.load(SeqCst);
    owns_controls(connected(), flags) && flags & BLOCKED == 0
        && STOP_LISTENER.load(SeqCst) && !menu_open()
}
pub(crate) fn capture_keys() -> bool {
    interactive(FLAGS.load(SeqCst))
}
pub(crate) fn menu_open() -> bool {
    MENU_OPEN.load(SeqCst)
}
pub(crate) fn menu(index: Option<usize>, actions: Vec<TeachAction>) {
    let mut menu = MENU.lock().unwrap();
    let index = index.filter(|_| FLAGS.load(SeqCst) & (ROBOT_VISIBLE | BLOCKED) == ROBOT_VISIBLE);
    MENU_OPEN.store(index.is_some(), SeqCst);
    *menu = (index, actions);
    MENU_CHANGED.notify_one();
}
// The menu is a pet UI operation. It must work before a gait or an RC003
// motion capture exists. A reconnect, hide or newer stop invalidates a reveal.
#[derive(Clone, Copy)]
pub(crate) struct MenuTap {
    robot: bool,
    revision: u64,
    started: std::time::Instant,
}
static REVEAL: Mutex<Option<MenuTap>> = Mutex::new(None);

impl MenuTap {
    fn new() -> Self {
        Self { robot: connected(), revision: stop_revision(), started: std::time::Instant::now() }
    }
    pub(crate) fn take_reveal() -> Option<Self> {
        REVEAL.lock().unwrap().take()
    }
    pub(crate) fn still_current(&self) -> bool {
        self.valid(connected(), stop_revision())
    }
    fn valid(&self, live: bool, revision: u64) -> bool {
        live == self.robot && self.revision == revision && self.started.elapsed() < std::time::Duration::from_secs(1)
    }
    pub(crate) fn dispatch(self) {
        let link = directions::live_bumi_link();
        if !self.still_current() || self.robot != link.is_some() { return; }
        let library = link.map(|l| l.teach_actions.borrow().to_vec()).unwrap_or_default();
        menu(Some(0), library);
    }
}

pub(crate) fn toggle_menu() {
    *CHOICE.lock().unwrap() = None;
    *GREETING.lock().unwrap() = None;
    if menu_open() {
        menu(None, vec![]);
        return;
    }
    if FLAGS.load(SeqCst) & BLOCKED != 0 || (connected() && !request_stop()) { return; }
    let tap = MenuTap::new();
    if FLAGS.load(SeqCst) & ROBOT_VISIBLE != 0 {
        tap.dispatch();
    } else {
        *REVEAL.lock().unwrap() = Some(tap);
        MENU_CHANGED.notify_one();
    }
}

pub(crate) fn navigate_menu(direction: &str) {
    let mut menu = MENU.lock().unwrap();
    if let Some(index) = menu.0 {
        let count = if connected() { 6 + menu.1.len() } else { 2 };
        menu.0 = Some(menu_selection(index, count, direction));
        MENU_CHANGED.notify_one();
    }
}
fn menu_selection(index: usize, count: usize, direction: &str) -> usize {
    match direction {
        "up" => index.saturating_sub(1),
        "down" => (index + 1).min(count.saturating_sub(1)),
        _ => index,
    }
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
    let (status, gait_confirmed, recovering) = *GAIT.lock().unwrap();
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
        "robotStatus":status,"gaitConfirmed":gait_confirmed,"gesturePending":recovering,
        "direction":arrow,"quickMenu":true,"menuIndex":menu.0,"teachActions":menu.1.iter().map(|a| &a.name).collect::<Vec<_>>()})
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
    queue_stop().is_some()
}

fn queue_stop() -> Option<u64> {
    if let Some(link) = directions::live_bumi_link() {
        let revision = STOP.fetch_add(1, SeqCst) + 1;
        if STOPS
            .get()
            .is_none_or(|sender| sender.send((link, revision)).is_err())
        {
            stop_completed(revision, false);
        }
        menu(None, vec![]);
        direction(None);
        directions::clear_teacher_controls();
        Some(revision)
    } else {
        None
    }
}
pub(crate) fn link_changed(link: &BumiLink) {
    let _guard = CONNECTION.lock().unwrap();
    if !link.is_live() {
        return;
    }
    READY.store(false, SeqCst);
    *GAIT.lock().unwrap() = (None, false, false);
    menu(None, vec![]);
    ROBOT.store(true, SeqCst);
    let revision = STOP.fetch_add(1, SeqCst) + 1;
    COMPLETED.fetch_max(revision, SeqCst);
    ENTER.held.store(0, SeqCst);
    ENTER.last_make.store(0, SeqCst);
    ENTER.last_break.store(0, SeqCst);
    // Keep the same native listener while either voice input or a robot needs it.
    #[cfg(windows)]
    STOP_LISTENER.store(super::native_input::robot_listener(true).is_ok(), SeqCst);
}
#[cfg(target_os = "macos")]
pub(crate) fn mac_listener(ready: bool) {
    if STOP_LISTENER.swap(ready, SeqCst) && !ready && connected() {
        request_stop();
    }
}

pub(crate) fn robot_visible(visible: bool) {
    transition(ROBOT_VISIBLE, if visible { ROBOT_VISIBLE } else { 0 });
}
pub(crate) fn update_robot(connected: bool, remote: bool, gait: Option<(Option<i8>, bool, bool)>) {
    let _guard = CONNECTION.lock().unwrap();
    if !connected && directions::live_bumi_link().is_none() && ROBOT.swap(false, SeqCst) {
        READY.store(false, SeqCst);
        *GAIT.lock().unwrap() = (None, false, false);
        #[cfg(windows)]
        {
            STOP_LISTENER.store(false, SeqCst);
            let _ = super::native_input::robot_listener(false);
        }
        direction(None);
        MENU_OPEN.store(false, SeqCst);
        *MENU.lock().unwrap() = (None, vec![]);
    }
    let mut state = GAIT.lock().unwrap();
    if let Some(gait) = gait {
        *state = gait;
    }
    READY.store(connected && remote && state.1, SeqCst);
}
fn transition(mask: u8, value: u8) {
    let previous = if value == 0 {
        FLAGS.fetch_and(!mask, SeqCst)
    } else {
        FLAGS.fetch_or(value, SeqCst)
    };
    let next = (previous & !mask) | value;
    if previous & ROBOT_VISIBLE != 0 && (next & ROBOT_VISIBLE == 0
        || (previous & BLOCKED == 0 && next & BLOCKED != 0)) {
        direction(None);
        MENU_OPEN.store(false, SeqCst);
        *MENU.lock().unwrap() = (None, vec![]);
        if ROBOT.load(SeqCst) {
            request_stop();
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

// Outside the menu, OK stops first and toggles only the current narration. The hook
// alone commits a row. Still account for both reports of the same press,
// including a late Raw Input make after the hook has closed the menu.
pub(crate) fn enter(stamp: u32, extended: bool, release: bool, raw: bool) {
    if ENTER.stop_edge(stamp, extended, release, raw, menu_open()) {
        stop_and_toggle();
    }
}

fn stop_and_toggle() {
    if owns_robot_keys() {
        if let Some(revision) = queue_stop() {
            super::reply_keys_windows::robot_ok(revision);
        }
    }
}
impl EnterPress {
    fn stop_edge(&self, stamp: u32, extended: bool, release: bool, raw: bool, menu: bool) -> bool {
        self.first_make(stamp, extended, release, raw) && !menu
    }

    fn first_make(&self, stamp: u32, extended: bool, release: bool, raw: bool) -> bool {
        let bit = if extended { 2 } else { 1 };
        let identity = ((u64::from(stamp) + 1) << 1) | u64::from(extended);
        if release {
            if !raw {
                self.last_break.store(identity, SeqCst);
                self.held.fetch_and(!bit, SeqCst);
            }
            return false;
        }
        if raw {
            if self.held.load(SeqCst) & bit != 0 { return false; }
            // A delayed Raw Input make can arrive after hook key-up, when the
            // menu is already closed. Only deduplicate inside the observed
            // press. A new stop immediately after release must still win.
            let down = self.last_make.load(SeqCst);
            let up = self.last_break.load(SeqCst);
            if down != 0 && up != 0 && (down ^ identity) & 1 == 0 && (up ^ identity) & 1 == 0 {
                let start = ((down >> 1) - 1) as u32;
                let end = ((up >> 1) - 1) as u32;
                if stamp.wrapping_sub(start) <= end.wrapping_sub(start) { return false; }
            }
        }
        if !raw && self.held.fetch_or(bit, SeqCst) & bit != 0 {
            return false;
        }
        self.last_break.store(0, SeqCst);
        self.last_make.swap(identity, SeqCst) != identity
    }
}

// Both native adapters supply these bits in the same order. Only the Windows
// adapter needs to deduplicate hook and Raw Input reports before calling us.
const RIGHT: u8 = 8;
const OK: u8 = 16;
pub(super) const MENU_BIT: u8 = 32;
const ARROWS: [(u8, &str); 4] = [(1, "up"), (2, "down"), (4, "left"), (RIGHT, "right")];

#[derive(Debug, PartialEq, Eq)]
enum Control {
    Ignore,
    Menu,
    Confirm,
    Navigate(&'static str),
    Arrows { enabled: bool, pressed: u8 },
}

fn classify(before: u8, held: u8, visible: bool, menu: bool, demo: bool) -> Control {
    let changed = before ^ held;
    if changed == 0 || demo { return Control::Ignore; }
    let make = held & changed;
    if make & MENU_BIT != 0 { return Control::Menu; }
    if menu && before == 0 && matches!(make, RIGHT | OK) { return Control::Confirm; }
    if changed & 15 == 0 { return Control::Ignore; }
    if menu && before == 0 {
        if let Some((_, name)) = ARROWS.iter().find(|(bit, _)| *bit == make) {
            return Control::Navigate(name);
        }
    }
    Control::Arrows {
        enabled: visible && !menu && held & (MENU_BIT | OK) == 0,
        pressed: held & 15,
    }
}

pub(super) fn control_edge(before: u8, held: u8, visible: bool, menu: bool, demo: bool) {
    match classify(before, held, visible, menu, demo) {
        Control::Ignore => {}
        Control::Menu => toggle_menu(),
        Control::Confirm => choose_shortcut(),
        Control::Navigate(name) => {
            navigate_menu(name);
            directions::robot_arrows(&[name.into()], false);
        }
        Control::Arrows { enabled, pressed } => {
            let arrows: Vec<String> = ARROWS.iter().filter(|(bit, _)| pressed & bit != 0)
                .map(|(_, name)| String::from(*name)).collect();
            if enabled && held & !before != 0 { manual_input(); }
            direction(if enabled && arrows.len() == 1 { Some(&arrows[0]) } else { None });
            directions::robot_arrows(&arrows, enabled);
        }
    }
}

// RemoteButton in buttons_macos.m has Menu before the four arrows and OK.
#[cfg(any(target_os = "macos", test))]
fn hid_controls(mask: u32) -> u8 {
    ((mask >> 3) & 31) as u8 | if mask & (1 << 2) != 0 { MENU_BIT } else { 0 }
}

#[cfg(target_os = "macos")]
static MAC_HELD: AtomicU8 = AtomicU8::new(0);
#[cfg(target_os = "macos")]
static MAC_CLAIM: AtomicU8 = AtomicU8::new(0);

#[cfg(target_os = "macos")]
pub(super) fn mac_control_held() -> bool {
    MAC_CLAIM.load(SeqCst) != 0
}

#[cfg(target_os = "macos")]
pub(super) fn hid_report(mask: u32, demo: bool) {
    let held = hid_controls(mask);
    let before = MAC_HELD.swap(held, SeqCst);
    let menu = menu_open();
    let visible = owns_robot_keys();
    let ready = STOP_LISTENER.load(SeqCst) && !demo;
    // Remember ownership across a menu confirmation, including its release.
    MAC_CLAIM.fetch_and(held, SeqCst);
    if before == held { return; }
    if !ready {
        // Release any motion latch even when a demo or lost listener owns key-up.
        if (before ^ held) & 15 != 0 {
            direction(None);
            directions::robot_arrows(&[], false);
        }
        return;
    }
    if visible || menu {
        MAC_CLAIM.fetch_or(held & !before, SeqCst);
    }
    if held & !before & OK != 0 && !menu { stop_and_toggle(); }
    control_edge(before, held, visible, menu, demo);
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
    fn windows_hook_and_mac_hid_apply_identical_classroom_edges() {
        use Control::*;
        for (win, hid) in [(1, 3), (2, 4), (4, 5), (8, 6), (16, 7), (32, 2)] {
            let mac = hid_controls(1 << hid);
            assert_eq!(win, mac);
            for key in [win, mac] {
                assert_eq!(classify(key, key, true, true, false), Ignore);
                assert_eq!(classify(0, key, true, true, true), Ignore);
                let pressed = classify(0, key, true, true, false);
                match key {
                    RIGHT | OK => assert_eq!(pressed, Confirm),
                    MENU_BIT => assert_eq!(pressed, Menu),
                    1 => assert_eq!(pressed, Navigate("up")),
                    2 => assert_eq!(pressed, Navigate("down")),
                    _ => assert_eq!(pressed, Navigate("left")),
                }
                assert_ne!(classify(2, 2 | key, true, true, false), Confirm);
                assert_ne!(classify(key, 0, true, true, false), Confirm);
                assert_ne!(classify(0, key, true, false, false), Confirm);
                if key < OK {
                    for visible in [false, true] {
                        assert_eq!(classify(0, key, visible, false, false),
                            Arrows { enabled: visible, pressed: key });
                    }
                }
            }
        }
        // Back, TV, Home and volume must never become motion.
        assert_eq!(hid_controls(1 | 2 | (1 << 12) | (7 << 8)), 0);
    }

    #[test]
    fn robot_arrows_follow_visibility_independently_of_conversation_focus() {
        for flags in 0..=u8::MAX {
            assert!(!owns_controls(false, flags));
            assert_eq!(owns_controls(true, flags), flags & ROBOT_VISIBLE != 0);
        }
        assert!(!interactive(ACTIVE | MAIN_EDIT));
        assert!(!interactive(ROBOT_VISIBLE));
    }
    #[test]
    fn hidden_menu_needs_no_motion_capture_but_cannot_survive_stop_or_disconnect() {
        let tap = MenuTap { robot: true, revision: 5, started: std::time::Instant::now() };
        assert!(tap.valid(true, 5));
        assert!(!tap.valid(false, 5));
        assert!(!tap.valid(true, 6));
        let offline = MenuTap { robot: false, ..tap };
        assert!(offline.valid(false, 5));
        assert!(!offline.valid(true, 5));
        assert_eq!(menu_selection(0, 2, "up"), 0);
        assert_eq!(menu_selection(0, 2, "down"), 1);
        assert_eq!(menu_selection(1, 2, "down"), 1);
        assert_eq!(menu_selection(1, 6, "down"), 2);
        assert_eq!(menu_selection(5, 6, "down"), 5);
        assert_eq!(menu_selection(5, 8, "down"), 6);
        assert_eq!(menu_selection(7, 8, "down"), 7);
    }

    #[test]
    fn ok_confirms_menu_without_a_late_stop_and_the_next_ok_stops() {
        for raw_first in [false, true] {
            let press = EnterPress::default();
            assert!(!press.stop_edge(10, false, false, raw_first, true));
            assert!(!press.stop_edge(10, false, false, !raw_first, raw_first));
            assert!(!press.stop_edge(11, false, false, true, false));
            assert!(!press.stop_edge(11, false, false, false, false));
            assert!(!press.stop_edge(12, false, true, false, false));
            assert!(press.stop_edge(13, false, false, false, false));
        }
    }

    #[test]
    fn late_raw_menu_confirmation_does_not_stop_the_selected_gesture() {
        for start in [100_u32, u32::MAX - 8] {
            let press = EnterPress::default();
            assert!(!press.stop_edge(start, false, false, false, true));
            assert!(!press.stop_edge(start.wrapping_add(20), false, true, false, false));
            assert!(!press.stop_edge(start.wrapping_add(9), false, false, true, false));
            assert!(press.stop_edge(start.wrapping_add(21), false, false, true, false));
            assert!(!press.stop_edge(start.wrapping_add(21), false, false, false, false));
        }
    }

    #[test]
    fn menu_rows_match_the_pet_and_freeze_custom_action_identity() {
        use MenuAction::*;
        let mut library = vec![TeachAction { id: 42, name: "示范".into(), duration: None, time: None }];
        for robot in [false, true] {
            assert_eq!(MenuAction::at(0, robot, &library), Some(Lesson(0)));
            assert_eq!(MenuAction::at(1, robot, &library), Some(Lesson(1)));
        }
        assert_eq!(MenuAction::at(2, false, &library), None);
        assert_eq!(MenuAction::at(2, true, &library), Some(Wave));
        assert_eq!(MenuAction::at(3, true, &library), Some(Handshake));
        assert_eq!(MenuAction::at(4, true, &library), Some(Cheer));
        let chosen = MenuAction::at(5, true, &library);
        assert_eq!(chosen, Some(Teach(library[0].clone())));
        library[0].id = 43;
        assert_ne!(chosen, MenuAction::at(5, true, &library));
        assert_eq!(MenuAction::at(6, true, &library), Some(Dance));
        assert_eq!(MenuAction::at(5, true, &[]), Some(Dance));
        assert_eq!(MenuAction::at(7, true, &library), None);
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
