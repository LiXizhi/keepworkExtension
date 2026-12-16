//! RC003 movement controls have their own bounded queue. A capture can claim
//! the Menu button for Bumi while dictation keeps receiving its other keys.
use super::{platform, shared_listener, TeachAction};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};

#[derive(Clone)]
pub(crate) struct BumiLink {
    pub(crate) id: String,
    pub(crate) device_name: String,
    pub(crate) window: watch::Receiver<()>,
    pub(crate) disconnected: watch::Receiver<()>,
    pub(crate) lost: Arc<AtomicBool>,
    pub(crate) teach_actions: watch::Receiver<Arc<[TeachAction]>>,
}

impl BumiLink {
    pub(crate) fn is_live(&self) -> bool {
        matches!(self.disconnected.has_changed(), Ok(false))
            && self.window.has_changed().is_ok()
            && !self.lost.load(Ordering::Acquire)
    }
}

struct SimulatorLink {
    id: u64,
    window: watch::Receiver<()>,
}

#[derive(Default)]
struct BumiConnections {
    bluetooth: Option<BumiLink>,
    simulator: Option<SimulatorLink>,
}

pub(crate) enum BumiConnection {
    Bluetooth(BumiLink),
    Simulator,
}

impl BumiConnections {
    fn active(&self) -> Option<BumiConnection> {
        if self
            .simulator
            .as_ref()
            .is_some_and(|link| link.window.has_changed().is_ok())
        {
            return Some(BumiConnection::Simulator);
        }
        self.live_bluetooth()
            .cloned()
            .map(BumiConnection::Bluetooth)
    }

    fn live_bluetooth(&self) -> Option<&BumiLink> {
        self.bluetooth.as_ref().filter(|link| link.is_live())
    }

    fn close_simulator(&mut self, window: &watch::Receiver<()>, id: Option<u64>) {
        if self.simulator.as_ref().is_some_and(|link| {
            link.window.same_channel(window) && id.is_none_or(|id| link.id == id)
        }) {
            self.simulator = None;
        }
    }
}

static BUMI_CONNECTIONS: Mutex<BumiConnections> = Mutex::new(BumiConnections {
    bluetooth: None,
    simulator: None,
});

pub(crate) fn set_bumi_link(link: BumiLink) {
    BUMI_CONNECTIONS.lock().unwrap().bluetooth = Some(link.clone());
    crate::remote_voice::teacher_keys::link_changed(&link);
}

pub(crate) fn open_bumi_simulator(window: watch::Receiver<()>, id: u64) {
    BUMI_CONNECTIONS.lock().unwrap().simulator = Some(SimulatorLink { id, window });
}

pub(crate) fn close_bumi_simulator(window: &watch::Receiver<()>, id: Option<u64>) {
    BUMI_CONNECTIONS.lock().unwrap().close_simulator(window, id);
}

pub(crate) fn active_bumi_connection() -> Option<BumiConnection> {
    BUMI_CONNECTIONS.lock().unwrap().active()
}

pub(crate) fn connected_bumi_name() -> Option<String> {
    BUMI_CONNECTIONS
        .lock()
        .unwrap()
        .live_bluetooth()
        .map(|link| link.device_name.clone())
}

pub(crate) fn owns_live_bumi_link(window: &watch::Receiver<()>) -> bool {
    BUMI_CONNECTIONS
        .lock()
        .unwrap()
        .live_bluetooth()
        .is_some_and(|link| link.window.same_channel(window))
}

pub(crate) fn live_bumi_link() -> Option<BumiLink> {
    BUMI_CONNECTIONS.lock().unwrap().live_bluetooth().cloned()
}

pub(crate) fn bumi_robot_is_connected() -> bool {
    active_bumi_connection().is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Motion {
    Forward,
    Backward,
    TurnLeft,
    TurnRight,
    StrafeLeft,
    StrafeRight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StrafePulse {
    pub(crate) motion: Motion,
    pub(crate) started: Instant,
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

impl Side {
    fn motion(self, strafe: bool) -> Motion {
        match (self, strafe) {
            (Self::Left, false) => Motion::TurnLeft,
            (Self::Right, false) => Motion::TurnRight,
            (Self::Left, true) => Motion::StrafeLeft,
            (Self::Right, true) => Motion::StrafeRight,
        }
    }
}

// An ordinary RC003 double press can hold the first key for over 150 ms.
const TURN_HOLD: Duration = Duration::from_millis(200);
const DOUBLE_PRESS: Duration = Duration::from_millis(280);
const TURN_PULSE: Duration = Duration::from_millis(250);
const ROBOT_STRAFE_PULSE: Duration = Duration::from_millis(1_200);
const SIMULATOR_STRAFE_PULSE: Duration = Duration::from_millis(370);

#[derive(Clone, Copy)]
enum Horizontal {
    Pressed(Side, Instant),
    Tapped(Side, Instant),
    Strafe(Side, Instant),
}

#[derive(Clone)]
struct ClassroomKeys {
    horizontal: Option<Horizontal>,
    lateral: bool,
    menu_changes_lateral: bool,
    dedicated_menu: bool,
    menu_pressed: Option<Instant>,
    menu_index: Option<usize>,
    teach_actions: Option<Arc<[TeachAction]>>,
    strafe_duration: Duration,
}

impl ClassroomKeys {
    fn update(&mut self, key: Option<&str>, conflicted: bool, now: Instant) {
        use Horizontal::*;
        if conflicted {
            self.horizontal = None;
            self.menu_pressed = None;
            return;
        }
        if self.menu_changes_lateral
            && !self.dedicated_menu
            && key == Some("menu")
            && self.menu_index.is_none()
        {
            self.menu_pressed = Some(now);
            self.horizontal = None;
            return;
        }
        if let Some(pressed) = self.menu_pressed.take() {
            if key.is_none() {
                if now.duration_since(pressed) >= Duration::from_millis(600) {
                    self.menu_index = Some(0);
                } else {
                    self.lateral = !self.lateral;
                    self.teach_actions = None;
                }
            }
        }
        match key {
            Some("menu") => self.menu_index = self.menu_index.is_none().then_some(0),
            Some("ok" | "back") => self.menu_index = None,
            Some("up") => self.menu_index = self.menu_index.map(|index| index.saturating_sub(1)),
            Some("down") => {
                let last = 3 + self
                    .teach_actions
                    .as_ref()
                    .map_or(0, |actions| actions.len());
                self.menu_index = self.menu_index.map(|index| (index + 1).min(last));
            }
            _ => {}
        }
        self.horizontal = if self.menu_index.is_some() {
            None
        } else {
            self.teach_actions = None;
            match (key, self.horizontal) {
                _ if self.lateral => None,
                (Some("left"), Some(Tapped(Side::Left, start))) if now <= start + DOUBLE_PRESS => {
                    Some(Strafe(Side::Left, now))
                }
                (Some("right"), Some(Tapped(Side::Right, start)))
                    if now <= start + DOUBLE_PRESS =>
                {
                    Some(Strafe(Side::Right, now))
                }
                (Some("left"), _) => Some(Pressed(Side::Left, now)),
                (Some("right"), _) => Some(Pressed(Side::Right, now)),
                (None, Some(Pressed(side, start))) if now < start + TURN_HOLD => {
                    Some(Tapped(side, start))
                }
                (None, Some(pulse @ Strafe(..))) => Some(pulse),
                _ => None,
            }
        };
    }

    fn motion_at(&self, key: Option<&str>, now: Instant) -> Option<Motion> {
        if self.menu_index.is_some() {
            return None;
        }
        match (key, self.horizontal) {
            (Some("up"), _) => Some(Motion::Forward),
            (Some("down"), _) => Some(Motion::Backward),
            (Some("left"), _) if self.lateral => Some(Motion::StrafeLeft),
            (Some("right"), _) if self.lateral => Some(Motion::StrafeRight),
            (_, Some(Horizontal::Pressed(side, at))) if now >= at + TURN_HOLD => {
                Some(side.motion(false))
            }
            (_, Some(Horizontal::Tapped(side, at)))
                if now >= at + DOUBLE_PRESS && now < at + DOUBLE_PRESS + TURN_PULSE =>
            {
                Some(side.motion(false))
            }
            (_, Some(Horizontal::Strafe(side, at))) if now < at + self.strafe_duration => {
                Some(side.motion(true))
            }
            _ => None,
        }
    }

    fn next_deadline(&self, now: Instant) -> Option<Instant> {
        match self.horizontal? {
            Horizontal::Pressed(_, at) => Some(at + TURN_HOLD).filter(|at| *at > now),
            Horizontal::Tapped(_, at) if now < at + DOUBLE_PRESS => Some(at + DOUBLE_PRESS),
            Horizontal::Tapped(_, at) => {
                Some(at + DOUBLE_PRESS + TURN_PULSE).filter(|at| *at > now)
            }
            Horizontal::Strafe(_, at) => Some(at + self.strafe_duration).filter(|at| *at > now),
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Directions {
    pub(crate) keys: Vec<String>,
    pub(crate) revision: u64,
    pub(crate) strafe: bool,
    menu_switch: bool,
    simulation: bool,
    background: bool,
    classroom: Option<ClassroomKeys>,
    conflicted: bool,
    revoked: bool,
    // A fresh make must follow any stop or loss of control. Never turn
    // a held slide key into a robot movement when the teacher opens the pet.
    teacher_blocked: bool,
    teacher_managed: bool,
    pub(crate) teacher_epoch: u64,
}

impl Directions {
    pub(crate) fn for_capture(
        menu_switch: bool,
        simulation: bool,
        classroom_keys: bool,
        background: bool,
    ) -> Self {
        Self {
            menu_switch,
            simulation,
            background,
            classroom: classroom_keys.then(|| ClassroomKeys {
                horizontal: None,
                lateral: false,
                menu_changes_lateral: false,
                dedicated_menu: false,
                menu_pressed: None,
                menu_index: None,
                teach_actions: None,
                strafe_duration: if simulation {
                    SIMULATOR_STRAFE_PULSE
                } else {
                    ROBOT_STRAFE_PULSE
                },
            }),
            ..Self::default()
        }
    }

    #[cfg(test)]
    fn update(&mut self, keys: &[String]) -> bool {
        self.update_at(keys, Instant::now())
    }

    pub(crate) fn update_at(&mut self, keys: &[String], now: Instant) -> bool {
        let directions: Vec<_> = keys
            .iter()
            .filter(|k| {
                matches!(k.as_str(), "up" | "down" | "left" | "right")
                    || (self.menu_switch && k.as_str() == "menu")
                    || ((self.simulation || self.classroom.is_some())
                        && matches!(k.as_str(), "ok" | "menu"))
                    || ((self.background || self.classroom.is_some()) && k.as_str() == "back")
            })
            .cloned()
            .collect();
        if directions == self.keys {
            return false;
        }
        self.conflicted = directions.len() > 1 || (self.conflicted && !directions.is_empty());
        if let Some(classroom) = &mut self.classroom {
            self.conflicted |= !self.keys.is_empty() && !directions.is_empty();
            classroom.update(directions.first().map(String::as_str), self.conflicted, now);
        }
        if self.menu_switch && self.keys.is_empty() && keys.len() == 1 && directions == ["menu"] {
            self.strafe = !self.strafe;
        }
        self.keys = directions;
        self.revision += 1;
        true
    }

    pub(crate) fn permits(&self, direction: &str) -> bool {
        !self.revoked
            && !self.conflicted
            && self.keys.len() == 1
            && self.keys[0] == direction
            && !matches!(direction, "menu" | "ok" | "back")
    }

    fn cancel_teacher_keys(&mut self, held: bool) -> bool {
        self.teacher_blocked = held;
        let changed = !self.keys.is_empty()
            || self.classroom.as_ref().is_some_and(|c| {
                c.horizontal.is_some() || c.menu_pressed.is_some() || c.menu_index.is_some()
            });
        if changed {
            self.keys.clear();
            self.conflicted = false;
            if let Some(c) = &mut self.classroom {
                c.horizontal = None;
                c.menu_pressed = None;
                c.menu_index = None;
                c.teach_actions = None;
            }
            self.revision += 1;
        }
        changed
    }

    fn teacher_edge(
        &mut self,
        keys: &[String],
        now: Instant,
        active: bool,
        ready: bool,
        epoch: u64,
    ) -> bool {
        let held = keys.iter().any(|k| {
            matches!(
                k.as_str(),
                "up" | "down" | "left" | "right" | "menu" | "ok" | "back"
            )
        });
        // Menu and OK are handled before the motion feed. Never convert
        // navigation or a held key into movement after a stop or a reveal.
        if !active || self.teacher_blocked || !ready
            || (self.teacher_epoch != epoch && (!self.keys.is_empty()
                || self.next_motion_deadline(now).is_some() || self.motion_at(now).is_some()))
        {
            return self.cancel_teacher_keys(held);
        }
        self.teacher_epoch = epoch;
        self.update_at(keys, now)
    }

    fn set_lateral(&mut self, lateral: bool) -> bool {
        let Some(classroom) = &mut self.classroom else {
            return false;
        };
        if classroom.lateral == lateral {
            return false;
        }
        classroom.lateral = lateral;
        classroom.horizontal = None;
        // A mode change must not reinterpret a key that is already held.
        self.conflicted |= !self.keys.is_empty();
        self.revision += 1;
        true
    }

    pub(crate) fn motion_at(&self, now: Instant) -> Option<Motion> {
        if self.revoked || self.conflicted {
            return None;
        }
        self.classroom
            .as_ref()?
            .motion_at(self.keys.first().map(String::as_str), now)
    }

    pub(crate) fn next_motion_deadline(&self, now: Instant) -> Option<Instant> {
        self.classroom.as_ref()?.next_deadline(now)
    }

    pub(crate) fn strafe_pulse(&self, now: Instant) -> Option<StrafePulse> {
        let Horizontal::Strafe(side, started) = self.classroom.as_ref()?.horizontal? else {
            return None;
        };
        let motion = side.motion(true);
        (self.motion_at(now) == Some(motion)).then_some(StrafePulse { motion, started })
    }

    pub(crate) fn lateral_mode(&self) -> Option<bool> {
        let classroom = self.classroom.as_ref()?;
        classroom.menu_changes_lateral.then_some(classroom.lateral)
    }

    pub(crate) fn menu_index(&self) -> Option<usize> {
        self.classroom.as_ref()?.menu_index
    }

    pub(crate) fn menu_teach_actions(&self) -> Option<&Arc<[TeachAction]>> {
        self.classroom.as_ref()?.teach_actions.as_ref()
    }
}

struct Feed {
    state: Mutex<Directions>,
    sender: broadcast::Sender<(Instant, Directions)>,
    link: Option<BumiLink>,
}

struct Feeds {
    robot: Weak<Feed>,
    simulator: Weak<Feed>,
    // A passive browser observer must never displace either desktop capture.
    observer: Weak<Feed>,
}

impl Feeds {
    fn live(&self) -> impl Iterator<Item = Arc<Feed>> + '_ {
        [&self.robot, &self.simulator, &self.observer]
            .into_iter()
            .filter_map(Weak::upgrade)
    }

    fn record(&self, keys: &[String], now: Instant) -> bool {
        let mut menu_owned = false;
        // Paired feeds must interpret the same buttons as the same actions.
        let simulator = self.simulator.upgrade();
        let (lateral, dedicated_menu) = self.robot.upgrade().map_or((None, false), |robot| {
            let state = robot.state.lock().unwrap();
            let dedicated_menu = state.teacher_managed;
            (state.lateral_mode(), dedicated_menu)
        });
        let paired_mode = lateral.is_some();
        for feed in self.live() {
            let observing = self.observer.ptr_eq(&Arc::downgrade(&feed));
            let mut state = feed.state.lock().unwrap();
            if state.simulation {
                if let Some(classroom) = &mut state.classroom {
                    if !paired_mode && classroom.menu_changes_lateral {
                        classroom.lateral = false;
                        classroom.menu_pressed = None;
                    }
                    classroom.menu_changes_lateral = paired_mode;
                    classroom.dedicated_menu = dedicated_menu;
                    if observing {
                        classroom.lateral = lateral.unwrap_or(false);
                    }
                }
            }
            if simulator.is_none() && keys == ["menu"] && state.keys.is_empty() {
                if let Some(classroom) = state
                    .classroom
                    .as_mut()
                    .filter(|keys| keys.menu_index.is_none())
                {
                    // Keep indices stable until the menu closes, even if the library is refreshed.
                    classroom.teach_actions = feed
                        .link
                        .as_ref()
                        .filter(|link| link.is_live())
                        .and_then(|link| {
                            let actions = link.teach_actions.borrow();
                            (!actions.is_empty()).then(|| Arc::clone(&actions))
                        });
                }
            }
            // The classroom controller already owns the physical robot. Keep
            // raw samples for the guide, simulator and diagnostic captures.
            if state.teacher_managed {
                menu_owned |= !state.revoked && feed.link.as_ref().is_some_and(BumiLink::is_live);
                continue;
            }
            let changed = state.update_at(keys, now);
            if changed {
                let _ = feed.sender.send((now, state.clone()));
            }
            menu_owned |= !observing && (state.menu_switch || state.simulation || state.classroom.is_some())
                && !state.revoked
                && feed.link.as_ref().is_none_or(BumiLink::is_live);
        }
        menu_owned
    }

    fn attach(&mut self, feed: &Arc<Feed>, simulation: bool) -> Result<(), String> {
        let (slot, peer) = if simulation {
            (&mut self.simulator, &self.robot)
        } else {
            (&mut self.robot, &self.simulator)
        };
        if let Some(peer) = peer.upgrade() {
            let state = peer.state.lock().unwrap();
            let mut joining = feed.state.lock().unwrap();
            if !state.revoked && state.classroom.is_some() && joining.classroom.is_some() {
                let now = Instant::now();
                if !state.keys.is_empty()
                    || state.motion_at(now).is_some()
                    || state.next_motion_deadline(now).is_some()
                    || state.menu_teach_actions().is_some()
                {
                    return Err("请关闭动作菜单，松开遥控器并等当前动作结束后重试。".into());
                }
                joining.classroom.as_mut().unwrap().menu_index = state.menu_index();
            }
        }
        *slot = Arc::downgrade(feed);
        Ok(())
    }
}

static ACTIVE: Mutex<Feeds> = Mutex::new(Feeds {
    robot: Weak::new(),
    simulator: Weak::new(),
    observer: Weak::new(),
});

// The diagram keeps physical labels. Simulator and diagnostic captures use the
// same logical Back as the pet. Windows Browser Back / Escape are not RC003 TV.
fn capture_keys(keys: &[String], physical_back: bool) -> std::borrow::Cow<'_, [String]> {
    if !keys.iter().any(|k| matches!(k.as_str(), "tv" | "back")) {
        return std::borrow::Cow::Borrowed(keys);
    }
    let mut mapped = Vec::with_capacity(keys.len());
    let mut back = false;
    for key in keys {
        match key.as_str() {
            "back" if !physical_back => continue,
            "tv" | "back" => back = true,
            _ => mapped.push(key.clone()),
        }
    }
    if back { mapped.push("back".into()); }
    std::borrow::Cow::Owned(mapped)
}

/// Returns whether this report belongs to a capture that owns the Menu key.
pub(super) fn record(keys: &[String]) -> bool {
    let controls = capture_keys(keys, cfg!(target_os = "macos"));
    if ACTIVE.lock().unwrap().record(&controls, Instant::now()) {
        return true;
    }
    // Windows TV is the desktop Clear key. Menu stays dedicated to Bumi and
    // pairing; reserve it from make to break for an active robot or simulator.
    #[cfg(windows)]
    return bumi_robot_is_connected();
    #[cfg(not(windows))]
    false
}

pub(in super::super) fn source_changed() {
    let now = Instant::now();
    for feed in ACTIVE.lock().unwrap().live() {
        let mut state = feed.state.lock().unwrap();
        state.revoked = true;
        let _ = feed.sender.send((now, state.clone()));
    }
}

pub(crate) fn robot_arrows(keys: &[String], enabled: bool) {
    use crate::remote_voice::teacher_keys;
    let Some(feed) = ACTIVE.lock().unwrap().robot.upgrade() else { return };
    let mut state = feed.state.lock().unwrap();
    if !state.teacher_managed || state.revoked || !feed.link.as_ref().is_some_and(BumiLink::is_live) {
        return;
    }
    let now = Instant::now();
    let revision = teacher_keys::stop_revision();
    if state.teacher_edge(keys, now, enabled && teacher_keys::drive_allowed(),
                          teacher_keys::stop_ready(), revision) {
        let _ = feed.sender.send((now, state.clone()));
    }
}

pub(crate) fn clear_teacher_controls() {
    if let Some(feed) = ACTIVE.lock().unwrap().robot.upgrade() {
        let mut state = feed.state.lock().unwrap();
        let held = state.teacher_blocked || !state.keys.is_empty();
        if state.cancel_teacher_keys(held) {
            let _ = feed.sender.send((Instant::now(), state.clone()));
        }
    }
}

pub(crate) fn owns_background_remote() -> bool {
    ACTIVE.lock().unwrap().robot.upgrade().is_some_and(|feed| {
        let state = feed.state.lock().unwrap();
        state.background && !state.revoked && feed.link.as_ref().is_some_and(BumiLink::is_live)
    })
}

#[cfg(target_os = "macos")]
#[no_mangle]
extern "C" fn keepwork_bumi_owns_remote() -> bool {
    use crate::remote_voice::teacher_keys;
    teacher_keys::owns_robot_keys() || teacher_keys::menu_open() || teacher_keys::mac_control_held()
}

// Windows can retain a stale global VK_HOME after a filtered release.
// Its startup latch belongs to Home alone. Keep the unique HID source and
// the separate direction/OK/Back release checks in DirectionReader::open.
fn controls_ready(status: &super::ButtonStatus) -> bool {
    !status.device.is_empty()
        && (cfg!(windows) || status.home_ready)
        && ((status.ready && status.error.is_empty())
            || status.error.starts_with("启动时 TV 键尚未释放"))
}

pub(crate) struct DirectionReader {
    listener: Arc<platform::Listener>,
    feed: Arc<Feed>,
    pub(crate) device: String,
}

type Edges = broadcast::Receiver<(Instant, Directions)>;

impl DirectionReader {
    #[cfg(windows)]
    pub(crate) fn matches_voice_source(&self, source: &str) -> bool {
        self.listener.matches_voice_source(source)
    }
    #[cfg(windows)]
    pub(crate) fn observe() -> Result<(Self, Edges, Directions), &'static str> {
        let listener = shared_listener().map_err(|_| "unavailable")?;
        let (sender, edges) = broadcast::channel(32);
        let state = Directions::for_capture(false, true, true, false);
        let feed = Arc::new(Feed {
            state: Mutex::new(state.clone()),
            sender,
            link: None,
        });
        ACTIVE.lock().unwrap().observer = Arc::downgrade(&feed);
        let status = platform::status(&listener);
        if !controls_ready(&status) {
            return Err("unavailable");
        }
        if !platform::directions_released(&listener, true, true, true) || !edges.is_empty() {
            return Err("held");
        }
        Ok((Self { device: status.device, listener, feed }, edges, state))
    }

    pub(crate) fn open(
        menu_switch: bool,
        simulation: bool,
        classroom_keys: bool,
        background: bool,
        lateral: Option<bool>,
        link: Option<BumiLink>,
    ) -> Result<(Self, Edges, Directions), String> {
        let listener = shared_listener().map_err(|error| format!("无法读取遥控方向键。{error}"))?;
        let (sender, edges) = broadcast::channel(32);
        let mut state =
            Directions::for_capture(menu_switch, simulation, classroom_keys, background);
        if let (Some(classroom), Some(lateral)) = (&mut state.classroom, lateral) {
            classroom.menu_changes_lateral = true;
            classroom.lateral = lateral;
        }
        state.teacher_managed = !simulation && link.is_some();
        let feed = Arc::new(Feed {
            state: Mutex::new(state),
            sender,
            link,
        });
        // Install before sampling. Any change during startup makes the caller
        // release and retry instead of replaying a key held at registration.
        ACTIVE.lock().unwrap().attach(&feed, simulation)?;
        let status = platform::status(&listener);
        if !controls_ready(&status) {
            return Err(
                "未找到可用的唯一 RC003 蓝牙遥控器。请检查配对和输入监控权限，然后重试。".into(),
            );
        }
        let include_ok = simulation || classroom_keys;
        let released = platform::directions_released(
            &listener,
            menu_switch || include_ok,
            include_ok,
            background || classroom_keys,
        );
        let state = feed.state.lock().unwrap().clone();
        if !released || !edges.is_empty() || state.revoked {
            let buttons = if background || classroom_keys {
                "方向键、确认键、菜单键和返回键"
            } else if include_ok {
                "方向键、确认键和菜单键"
            } else if menu_switch {
                "方向键和菜单键"
            } else {
                "方向键"
            };
            return Err(format!(
                "请只连接一只 RC003，松开全部{buttons}，再重新启用。"
            ));
        }
        Ok((
            Self {
                device: status.device,
                listener,
                feed,
            },
            edges,
            state,
        ))
    }

    pub(crate) fn set_lateral(&self, lateral: bool) -> Result<(), String> {
        let mut state = self.feed.state.lock().unwrap();
        if state.revoked {
            return Err("遥控器按键来源已变化，请重新启用。".into());
        }
        if state.set_lateral(lateral) {
            let _ = self.feed.sender.send((Instant::now(), state.clone()));
        }
        Ok(())
    }

    pub(crate) fn state(&self) -> Result<Directions, String> {
        let status = platform::status(&self.listener);
        let state = self.feed.state.lock().unwrap().clone();
        if state.revoked || status.device != self.device || !controls_ready(&status) {
            return Err("遥控器已断开或按键来源已变化，请重新启用。".into());
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn classroom_capture_uses_tv_on_windows_and_either_back_key_on_mac() {
        for (mac, button, closes) in [(false, "back", false), (false, "tv", true),
                                      (true, "back", true), (true, "tv", true)] {
            let mut state = Directions::for_capture(false, true, true, false);
            state.update(&keys(&["menu"]));
            state.update(&[]);
            assert_eq!(state.menu_index(), Some(0));
            state.update(&capture_keys(&keys(&[button]), mac));
            assert_eq!(state.menu_index().is_none(), closes);
            assert!(state.motion_at(Instant::now()).is_none());
        }
        assert_eq!(&*capture_keys(&keys(&["back", "tv"]), true), ["back"]);
    }

    #[test]
    fn classroom_does_not_borrow_a_held_slide_key_or_resume_after_stop() {
        let mut state = Directions::for_capture(false, false, true, true);
        let now = Instant::now();
        let up = keys(&["up"]);
        // WPS had the make. Opening the pet cannot start a held movement.
        assert!(!state.teacher_edge(&up, now, false, true, 1));
        assert!(!state.teacher_edge(&up, now, true, true, 1));
        assert!(state.motion_at(now).is_none());
        state.teacher_edge(&[], now, true, true, 1);
        assert!(state.teacher_edge(&up, now, true, true, 1));
        assert_eq!(state.motion_at(now), Some(Motion::Forward));
        // Keyboard Enter has stopped the robot without a remote release.
        assert!(state.teacher_edge(&up, now, true, true, 2));
        assert!(state.motion_at(now).is_none());
        assert!(!state.teacher_edge(&up, now, true, true, 2));
        state.teacher_edge(&[], now, true, true, 2);
        assert!(state.teacher_edge(&up, now, true, true, 2));
        assert_eq!(state.motion_at(now), Some(Motion::Forward));
    }

    #[test]
    fn dedicated_menu_and_ok_never_replay_raw_keys_into_a_live_robot() {
        let (_window, window) = watch::channel(());
        let (_disconnect, disconnected) = watch::channel(());
        let (_library, teach_actions) = watch::channel::<Arc<[TeachAction]>>(Arc::from([]));
        let mut state = Directions::for_capture(false, false, true, true);
        state.teacher_managed = true;
        let robot = Arc::new(Feed {
            state: Mutex::new(state),
            sender: broadcast::channel(32).0,
            link: Some(BumiLink {
                id: "original".into(), device_name: "Bumi".into(), window,
                disconnected, lost: Default::default(), teach_actions,
            }),
        });
        let feeds = Feeds {
            robot: Arc::downgrade(&robot), simulator: Weak::new(), observer: Weak::new(),
        };
        for key in ["menu", "down", "ok", "up"] {
            assert!(feeds.record(&keys(&[key]), Instant::now()));
            feeds.record(&[], Instant::now());
        }
        let state = robot.state.lock().unwrap();
        assert_eq!(state.revision, 0);
        assert!(state.menu_index().is_none());
        assert!(state.motion_at(Instant::now()).is_none());
    }

    #[test]
    fn tv_discards_pending_turn_and_stop_prevents_held_arrows_from_restarting() {
        let mut state = Directions::for_capture(false, false, true, true);
        state.classroom.as_mut().unwrap().menu_changes_lateral = true;
        let now = Instant::now();
        state.teacher_edge(&keys(&["left"]), now, true, true, 1);
        state.teacher_edge(&[], now, true, true, 1);
        assert!(state.next_motion_deadline(now).is_some());
        assert!(state.cancel_teacher_keys(false));
        assert!(state.motion_at(now + DOUBLE_PRESS).is_none());
        let held = keys(&["up"]);
        assert!(state.teacher_edge(&held, now, true, true, 2));
        assert!(state.cancel_teacher_keys(true));
        assert!(!state.teacher_edge(&held, now, true, true, 3));
        assert!(state.motion_at(now).is_none());
        state.teacher_edge(&[], now, true, true, 3);
        // A key pressed during a failed/pending stop must be released too.
        let down = keys(&["down"]);
        assert!(!state.teacher_edge(&down, now, true, false, 4));
        assert!(!state.teacher_edge(&down, now, true, true, 4));
        assert!(state.motion_at(now).is_none());
    }

    #[test]
    fn direction_capture_ignores_stale_windows_home_and_startup_tv_only() {
        let status = |home_ready, ready, error: &str| super::super::ButtonStatus {
            supported: true,
            ready,
            home_ready,
            clear_key: "TV 键".into(),
            device: "RC003".into(),
            error: error.into(),
        };
        assert!(controls_ready(&status(true, true, "")));
        assert!(controls_ready(&status(true, false, "启动时 TV 键尚未释放")));
        assert_eq!(controls_ready(&status(false, true, "")), cfg!(windows));
        assert_eq!(controls_ready(&status(false, false, "启动时 TV 键尚未释放")), cfg!(windows));
        assert!(!controls_ready(&status(false, false, "遥控器按键状态不可用")));
        assert!(!controls_ready(&status(
            true,
            false,
            "遥控器按键状态不可用"
        )));
        assert!(!controls_ready(&status(
            true,
            false,
            "未找到唯一的 RC003 蓝牙键盘"
        )));
        assert!(!controls_ready(&status(true, true, "清空按键等待过久")));
        assert!(!controls_ready(&super::super::ButtonStatus {
            device: String::new(),
            ..status(true, true, "")
        }));
    }

    #[test]
    fn web_observer_does_not_claim_menu_or_occupy_desktop_capture_slots() {
        let observer = Arc::new(Feed {
            state: Mutex::new(Directions::for_capture(false, true, true, false)),
            sender: broadcast::channel(32).0,
            link: None,
        });
        let feeds = Feeds {
            robot: Weak::new(),
            simulator: Weak::new(),
            observer: Arc::downgrade(&observer),
        };
        let at = Instant::now();
        assert!(!feeds.record(&keys(&["up"]), at));
        assert_eq!(observer.state.lock().unwrap().motion_at(at), Some(Motion::Forward));
        assert!(!feeds.record(&[], at));
        assert!(!feeds.record(&keys(&["menu"]), at));
        assert_eq!(observer.state.lock().unwrap().menu_index(), Some(0));
        drop(observer);
        assert_eq!(feeds.live().count(), 0);
    }

    #[test]
    fn one_rc003_report_reaches_both_consumers_without_replaying_a_previous_press() {
        fn feed(simulation: bool) -> (Arc<Feed>, Edges) {
            let (sender, edges) = broadcast::channel(16);
            (
                Arc::new(Feed {
                    state: Mutex::new(Directions::for_capture(
                        false,
                        simulation,
                        true,
                        !simulation,
                    )),
                    sender,
                    link: None,
                }),
                edges,
            )
        }

        for classroom_first in [false, true] {
            let mut feeds = Feeds {
                robot: Weak::new(),
                simulator: Weak::new(),
                observer: Weak::new(),
            };
            let (first, mut first_edges) = feed(classroom_first);
            let (second, mut second_edges) = feed(!classroom_first);
            feeds.attach(&first, classroom_first).unwrap();
            let at = Instant::now();
            assert!(feeds.record(&keys(&["menu"]), at));
            assert!(feeds.attach(&second, !classroom_first).is_err());
            feeds.record(&[], at);
            feeds.record(&keys(&["down"]), at);
            feeds.record(&[], at);
            feeds.attach(&second, !classroom_first).unwrap();
            assert_eq!(second.state.lock().unwrap().menu_index(), Some(1));
            assert!(second_edges.is_empty());
            while first_edges.try_recv().is_ok() {}

            for report in [
                keys(&["down"]),
                keys(&[]),
                keys(&["ok"]),
                keys(&[]),
                keys(&["up"]),
                keys(&[]),
            ] {
                assert!(feeds.record(&report, at));
                let (first_at, first_state) = first_edges.try_recv().unwrap();
                let (second_at, second_state) = second_edges.try_recv().unwrap();
                assert_eq!((first_at, second_at), (at, at));
                assert_eq!(first_state.keys, second_state.keys);
                assert_eq!(first_state.menu_index(), second_state.menu_index());
                assert_eq!(first_state.motion_at(at), second_state.motion_at(at));
            }
            drop(first);
            feeds.record(&keys(&["up"]), at);
            assert_eq!(
                second_edges.try_recv().unwrap().1.motion_at(at),
                Some(Motion::Forward)
            );
        }
    }

    #[test]
    fn robot_menu_keeps_its_library_until_closed_and_shares_builtin_indices_with_the_simulator() {
        let (_window, owner) = watch::channel(());
        let (_disconnect, disconnected) = watch::channel(());
        let action = |id| TeachAction {
            id,
            name: "测试".into(),
            duration: None,
            time: None,
        };
        let (library, teach_actions) =
            watch::channel::<Arc<[TeachAction]>>(Arc::from([action(1), action(2)]));
        let robot = Arc::new(Feed {
            state: Mutex::new(Directions::for_capture(false, false, true, true)),
            sender: broadcast::channel(32).0,
            link: Some(BumiLink {
                id: "robot".into(),
                device_name: "Bumi".into(),
                window: owner,
                disconnected,
                lost: Default::default(),
                teach_actions,
            }),
        });
        let simulator = Arc::new(Feed {
            state: Mutex::new(Directions::for_capture(false, true, true, false)),
            sender: broadcast::channel(32).0,
            link: None,
        });
        let mut feeds = Feeds {
            robot: Weak::new(),
            simulator: Weak::new(),
            observer: Weak::new(),
        };
        feeds.attach(&robot, false).unwrap();
        let press = |feeds: &Feeds, key| {
            feeds.record(&keys(&[key]), Instant::now());
            feeds.record(&[], Instant::now());
        };
        press(&feeds, "menu");
        library.send_replace(Arc::from([action(9)]));
        for _ in 0..7 {
            press(&feeds, "down");
        }
        {
            let state = robot.state.lock().unwrap();
            assert_eq!(state.menu_index(), Some(5));
            assert_eq!(state.menu_teach_actions().unwrap()[1].id, 2);
        }
        assert!(feeds.attach(&simulator, true).is_err());
        press(&feeds, "back");
        press(&feeds, "menu");
        assert_eq!(
            robot.state.lock().unwrap().menu_teach_actions().unwrap()[0].id,
            9
        );
        press(&feeds, "back");
        feeds.attach(&simulator, true).unwrap();
        press(&feeds, "menu");
        for _ in 0..5 {
            press(&feeds, "down");
        }
        for feed in [&robot, &simulator] {
            let state = feed.state.lock().unwrap();
            assert_eq!(state.menu_index(), Some(3));
            assert!(state.menu_teach_actions().is_none());
        }
    }

    #[test]
    fn remote_link_expires_on_disconnect_loss_or_window_close() {
        for reason in ["disconnect", "link loss", "window close"] {
            let (window, owner) = watch::channel(());
            let (disconnect, disconnected) = watch::channel(());
            let lost = Arc::new(AtomicBool::new(false));
            let link = BumiLink {
                id: reason.into(),
                device_name: "Bumi test robot".into(),
                window: owner,
                disconnected,
                lost: Arc::clone(&lost),
                teach_actions: watch::channel(Arc::from([])).1,
            };
            assert!(link.is_live());
            let capture = link.clone();
            match reason {
                "disconnect" => disconnect.send(()).unwrap(),
                "link loss" => lost.store(true, Ordering::Release),
                _ => drop(window),
            }
            assert!(!capture.is_live(), "{reason} must also revoke the capture");
        }
    }

    #[test]
    fn simulator_connection_takes_priority_and_restores_the_live_bluetooth_link() {
        let (_window, owner) = watch::channel(());
        let (disconnect, disconnected) = watch::channel(());
        let (simulator_window, simulator_owner) = watch::channel(());
        let mut connections = BumiConnections::default();
        assert!(connections.active().is_none());
        connections.simulator = Some(SimulatorLink {
            id: 2,
            window: simulator_owner.clone(),
        });
        assert!(matches!(
            connections.active(),
            Some(BumiConnection::Simulator)
        ));
        assert!(connections.live_bluetooth().is_none());

        connections.bluetooth = Some(BumiLink {
            id: "real-robot".into(),
            device_name: "Bumi test robot".into(),
            window: owner.clone(),
            disconnected,
            lost: Arc::new(AtomicBool::new(false)),
            teach_actions: watch::channel(Arc::from([])).1,
        });
        connections.close_simulator(&simulator_owner, Some(1));
        connections.close_simulator(&owner, Some(2));
        assert!(matches!(
            connections.active(),
            Some(BumiConnection::Simulator)
        ));
        assert!(connections.live_bluetooth().is_some());

        connections.close_simulator(&simulator_owner, Some(2));
        assert!(matches!(
            connections.active(),
            Some(BumiConnection::Bluetooth(link)) if link.id == "real-robot"
        ));
        connections.simulator = Some(SimulatorLink {
            id: 3,
            window: simulator_owner,
        });
        disconnect.send(()).unwrap();
        assert!(matches!(
            connections.active(),
            Some(BumiConnection::Simulator)
        ));
        assert!(connections.live_bluetooth().is_none());
        drop(simulator_window);
        assert!(connections.active().is_none());
    }

    #[test]
    fn menu_switches_once_per_press_only_when_requested() {
        let mut state = Directions {
            menu_switch: true,
            ..Directions::default()
        };
        let menu = keys(&["menu"]);
        assert!(!state.strafe);
        assert!(state.update(&menu));
        assert!(state.strafe);
        assert!(!state.permits("menu"));
        assert!(!state.update(&menu));
        assert!(state.update(&[]));
        assert!(state.strafe);
        assert!(state.update(&menu));
        assert!(!state.strafe);
        assert_eq!(state.revision, 3);

        let mut legacy = Directions::default();
        assert!(!legacy.update(&menu));
        assert!(legacy.update(&keys(&["menu", "left"])));
        assert!(legacy.permits("left"));
        assert!(!legacy.strafe);
    }

    #[test]
    fn simulator_reports_ok_and_menu_without_authorizing_motion_or_switching_mode() {
        let mut simulator = Directions {
            simulation: true,
            ..Directions::default()
        };
        assert!(simulator.update(&keys(&["ok"])));
        assert_eq!(simulator.keys, ["ok"]);
        assert!(!simulator.permits("ok"));
        assert!(!simulator.update(&keys(&["ok"])));
        assert!(simulator.update(&[]));
        assert!(simulator.update(&keys(&["menu"])));
        assert_eq!(simulator.keys, ["menu"]);
        assert!(!simulator.strafe);
        assert!(!simulator.permits("menu"));
        assert!(simulator.update(&[]));
        assert!(simulator.update(&keys(&["left"])));
        assert_eq!(simulator.keys, ["left"]);

        let mut legacy = Directions::default();
        assert!(!legacy.update(&keys(&["ok"])));
        assert!(legacy.keys.is_empty());
    }

    #[test]
    fn menu_direction_chords_block_motion_until_all_controls_are_released() {
        for remaining in ["left", "menu"] {
            let left = keys(&["left"]);
            let mut state = Directions {
                menu_switch: true,
                ..Directions::default()
            };
            state.update(&left);
            assert!(state.permits("left"));
            state.update(&keys(&["menu", "left"]));
            assert!(!state.permits("left"));
            state.update(&keys(&[remaining]));
            assert!(!state.permits(remaining));
            assert!(!state.strafe);
            state.update(&[]);
            state.update(&left);
            assert!(state.permits("left"));
        }
    }

    #[test]
    fn simultaneous_directions_require_full_release_before_another_move() {
        let mut state = Directions::default();
        state.update(&keys(&["voice", "up"]));
        assert!(state.permits("up"));
        assert!(!state.update(&keys(&["up"])));
        state.update(&keys(&["left", "up"]));
        state.update(&keys(&["left"]));
        assert!(!state.permits("left"));
        state.update(&[]);
        state.update(&keys(&["left"]));
        assert!(state.permits("left"));
        state.revoked = true;
        assert!(!state.permits("left"));
    }

    fn classroom_keys() -> Directions {
        Directions::for_capture(false, false, true, false)
    }

    #[test]
    fn classroom_double_press_moves_laterally_through_release_without_yaw() {
        // Replay timings captured from both physical RC003 buttons.
        for (key, motion, first_release, second_press, second_release) in [
            ("left", Motion::StrafeLeft, 167, 270, 435),
            ("right", Motion::StrafeRight, 150, 271, 435),
        ] {
            let mut state = classroom_keys();
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);
            assert!(state.update_at(&keys(&[key]), start));
            assert_eq!(state.next_motion_deadline(start), Some(at(200)));
            assert!(!state.update_at(&keys(&[key]), at(50)));
            assert_eq!(state.motion_at(at(first_release - 1)), None);
            assert!(state.update_at(&[], at(first_release)));
            assert_eq!(state.motion_at(at(second_press - 1)), None);
            assert_eq!(
                state.next_motion_deadline(at(second_press - 1)),
                Some(at(280))
            );
            assert!(state.update_at(&keys(&[key]), at(second_press)));
            let pulse = state.strafe_pulse(at(second_press)).unwrap();
            assert_eq!(pulse.motion, motion);
            assert!(state.update_at(&[], at(second_release)));
            assert_eq!(state.strafe_pulse(at(second_release)), Some(pulse));
            let stop = second_press + 1_200;
            assert_eq!(state.motion_at(at(stop - 1)), Some(motion));
            assert_eq!(state.next_motion_deadline(at(stop - 1)), Some(at(stop)));
            assert_eq!(state.motion_at(at(stop)), None);
            assert_eq!(state.next_motion_deadline(at(stop)), None);
        }
    }

    #[test]
    fn simulator_keeps_its_side_step_duration_for_the_same_remote_press() {
        let mut state = Directions::for_capture(false, true, true, false);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        state.update_at(&keys(&["right"]), start);
        state.update_at(&[], at(150));
        state.update_at(&keys(&["right"]), at(250));
        state.update_at(&[], at(260));
        assert_eq!(state.motion_at(at(619)), Some(Motion::StrafeRight));
        assert_eq!(state.next_motion_deadline(at(619)), Some(at(620)));
        assert_eq!(state.motion_at(at(620)), None);
    }

    #[test]
    fn menu_click_switches_lateral_and_hold_opens_actions() {
        let mut state = classroom_keys();
        state.classroom.as_mut().unwrap().menu_changes_lateral = true;
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        state.update_at(&["menu".into()], at(0));
        state.update_at(&[], at(100));
        assert_eq!(state.lateral_mode(), Some(true));
        assert_eq!(state.menu_index(), None);
        for (key, motion, ms) in [
            ("left", Motion::StrafeLeft, 120),
            ("right", Motion::StrafeRight, 240),
        ] {
            state.update_at(&[key.into()], at(ms));
            assert_eq!(state.motion_at(at(ms)), Some(motion));
            state.update_at(&[], at(ms + 50));
            assert_eq!(state.motion_at(at(ms + 50)), None);
        }
        state.update_at(&["menu".into()], at(300));
        state.update_at(&[], at(400));
        assert_eq!(state.lateral_mode(), Some(false));
        state.update_at(&["menu".into()], at(500));
        state.update_at(&[], at(1150));
        assert_eq!(state.menu_index(), Some(0));
        assert_eq!(state.lateral_mode(), Some(false));
    }

    #[test]
    fn switched_lateral_mode_uses_fresh_single_keys_until_release() {
        let mut state = classroom_keys();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        state.update_at(&["left".into()], at(0));
        assert!(state.set_lateral(true));
        assert_eq!(
            state.motion_at(at(300)),
            None,
            "the old held key stays blocked"
        );
        state.update_at(&[], at(310));

        for (key, motion, ms) in [
            ("left", Motion::StrafeLeft, 320),
            ("right", Motion::StrafeRight, 420),
        ] {
            state.update_at(&[key.into()], at(ms));
            assert_eq!(state.motion_at(at(ms)), Some(motion));
            assert_eq!(state.strafe_pulse(at(ms)), None);
            state.update_at(&[], at(ms + 40));
            assert_eq!(state.motion_at(at(ms + 40)), None);
        }

        state.update_at(&["menu".into()], at(500));
        state.update_at(&[], at(510));
        state.update_at(&["left".into()], at(520));
        assert_eq!(
            state.motion_at(at(520)),
            None,
            "the action menu owns the key"
        );
        state.update_at(&[], at(530));
        state.update_at(&["menu".into()], at(540));
        state.update_at(&[], at(550));
        assert!(state.set_lateral(false));
        state.update_at(&["right".into()], at(560));
        assert_eq!(state.motion_at(at(560)), None);
        assert_eq!(
            state.motion_at(at(560) + TURN_HOLD),
            Some(Motion::TurnRight)
        );
    }

    #[test]
    fn classroom_tap_and_hold_turn_and_an_unrelated_press_cancels_a_tap() {
        for (key, turn) in [("left", Motion::TurnLeft), ("right", Motion::TurnRight)] {
            let mut state = classroom_keys();
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);
            state.update_at(&keys(&[key]), start);
            state.update_at(&[], at(150));
            assert_eq!(state.motion_at(at(279)), None);
            assert_eq!(state.motion_at(at(280)), Some(turn));
            assert_eq!(state.motion_at(at(529)), Some(turn));
            assert_eq!(state.motion_at(at(530)), None);

            state.update_at(&keys(&[key]), at(600));
            assert_eq!(state.motion_at(at(799)), None);
            assert_eq!(state.motion_at(at(800)), Some(turn));
            state.update_at(&[], at(850));
            assert_eq!(state.motion_at(at(850)), None);
            state.update_at(&keys(&[key]), at(900));
            state.update_at(&[], at(950));
            state.update_at(&keys(&["up"]), at(1000));
            assert_eq!(state.motion_at(at(1000)), Some(Motion::Forward));
            state.update_at(&[], at(1020));
            assert_eq!(state.motion_at(at(1180)), None);
        }
    }

    #[test]
    fn classroom_menu_navigates_once_per_press_and_chords_cancel_motion() {
        let mut state = classroom_keys();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        state.update_at(&keys(&["down"]), start);
        assert_eq!(state.motion_at(start), Some(Motion::Backward));
        state.update_at(&keys(&["down", "left"]), at(10));
        assert_eq!(state.motion_at(at(10)), None);
        state.update_at(&keys(&["left"]), at(20));
        assert_eq!(state.motion_at(at(200)), None);
        state.update_at(&[], at(210));

        for (i, (key, index)) in [
            ("menu", Some(0)),
            ("up", Some(0)),
            ("right", Some(0)),
            ("down", Some(1)),
            ("down", Some(2)),
            ("down", Some(3)),
            ("down", Some(3)),
            ("down", Some(3)),
            ("left", Some(3)),
            ("ok", None),
            ("menu", Some(0)),
            ("menu", None),
        ]
        .into_iter()
        .enumerate()
        {
            let ms = 300 + i as u64 * 100;
            assert!(state.update_at(&keys(&[key]), at(ms)));
            assert!(!state.update_at(&keys(&[key]), at(ms + 10)));
            assert_eq!(state.menu_index(), index);
            assert_eq!(state.motion_at(at(ms + 30)), None);
            state.update_at(&[], at(ms + 40));
        }
    }

    #[test]
    fn classroom_chord_menu_and_source_revocation_cancel_active_pulses() {
        for interrupt in [
            keys(&["up", "right"]),
            keys(&["menu"]),
            keys(&["ok"]),
            keys(&["back"]),
            keys(&[]),
        ] {
            let mut state = classroom_keys();
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);
            state.update_at(&keys(&["left"]), start);
            state.update_at(&[], at(40));
            state.update_at(&keys(&["left"]), at(100));
            state.update_at(&[], at(130));
            assert_eq!(state.motion_at(at(999)), Some(Motion::StrafeLeft));
            if interrupt.is_empty() {
                state.revoked = true;
            } else {
                state.update_at(&interrupt, at(1000));
            }
            assert_eq!(state.motion_at(at(1000)), None);
        }
    }
}
