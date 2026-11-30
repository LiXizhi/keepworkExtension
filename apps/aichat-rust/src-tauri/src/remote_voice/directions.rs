//! RC003 movement controls have their own bounded queue. A capture can claim
//! the Menu button for Bumi while dictation keeps receiving its other keys.
use super::{platform, shared_listener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;
use tokio::sync::{broadcast, watch};

#[derive(Clone)]
pub(crate) struct BumiLink {
    pub(crate) id: String,
    pub(crate) device_name: String,
    pub(crate) window: watch::Receiver<()>,
    pub(crate) disconnected: watch::Receiver<()>,
    pub(crate) lost: Arc<AtomicBool>,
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
    BUMI_CONNECTIONS.lock().unwrap().bluetooth = Some(link);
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

pub(crate) fn bumi_robot_is_connected() -> bool {
    active_bumi_connection().is_some()
}

#[derive(Clone, Default)]
pub(crate) struct Directions {
    pub(crate) keys: Vec<String>,
    pub(crate) revision: u64,
    pub(crate) strafe: bool,
    menu_switch: bool,
    simulation: bool,
    conflicted: bool,
    revoked: bool,
}

impl Directions {
    fn update(&mut self, keys: &[String]) -> bool {
        let directions: Vec<_> = keys
            .iter()
            .filter(|k| {
                matches!(k.as_str(), "up" | "down" | "left" | "right")
                    || (self.menu_switch && k.as_str() == "menu")
                    || (self.simulation && matches!(k.as_str(), "ok" | "menu"))
            })
            .cloned()
            .collect();
        if directions == self.keys {
            return false;
        }
        self.conflicted = directions.len() > 1 || (self.conflicted && !directions.is_empty());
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
            && !matches!(direction, "menu" | "ok")
    }
}

struct Feed {
    state: Mutex<Directions>,
    sender: broadcast::Sender<(Instant, Directions)>,
    link: Option<BumiLink>,
}

static ACTIVE: Mutex<Weak<Feed>> = Mutex::new(Weak::new());

/// Returns whether this report belongs to a capture that owns the Menu key.
pub(super) fn record(keys: &[String]) -> bool {
    if let Some(feed) = ACTIVE.lock().unwrap().upgrade() {
        let mut state = feed.state.lock().unwrap();
        if state.update(keys) {
            let _ = feed.sender.send((Instant::now(), state.clone()));
        }
        if (state.menu_switch || state.simulation)
            && !state.revoked
            && feed.link.as_ref().is_none_or(BumiLink::is_live)
        {
            return true;
        }
    }
    // Windows Menu is also the desktop Clear key. Reserve it from make to
    // break while the robot or the simulator owns the controls.
    #[cfg(windows)]
    return bumi_robot_is_connected();
    #[cfg(not(windows))]
    false
}

pub(in super::super) fn source_changed() {
    if let Some(feed) = ACTIVE.lock().unwrap().upgrade() {
        let mut state = feed.state.lock().unwrap();
        state.revoked = true;
        let _ = feed.sender.send((Instant::now(), state.clone()));
    }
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
    pub(crate) fn open(
        menu_switch: bool,
        simulation: bool,
        link: Option<BumiLink>,
    ) -> Result<(Self, Edges), String> {
        let listener = shared_listener().map_err(|error| format!("无法读取遥控方向键。{error}"))?;
        let (sender, edges) = broadcast::channel(32);
        let feed = Arc::new(Feed {
            state: Mutex::new(Directions {
                menu_switch,
                simulation,
                ..Directions::default()
            }),
            sender,
            link,
        });
        // Install before sampling. Any change during startup makes the caller
        // release and retry instead of replaying a key held at registration.
        *ACTIVE.lock().unwrap() = Arc::downgrade(&feed);
        let status = platform::status(&listener);
        if !status.ready || status.device.is_empty() {
            return Err(
                "未找到可用的唯一 RC003 蓝牙遥控器。请检查配对和输入监控权限，然后重试。".into(),
            );
        }
        if !platform::directions_released(&listener, menu_switch || simulation, simulation)
            || !edges.is_empty()
        {
            let buttons = if simulation {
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
        ))
    }

    pub(crate) fn state(&self) -> Result<Directions, String> {
        let status = platform::status(&self.listener);
        let state = self.feed.state.lock().unwrap().clone();
        if state.revoked || !status.ready || status.device != self.device {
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
        assert!(matches!(connections.active(), Some(BumiConnection::Simulator)));
        assert!(connections.live_bluetooth().is_none());

        connections.bluetooth = Some(BumiLink {
            id: "real-robot".into(),
            device_name: "Bumi test robot".into(),
            window: owner.clone(),
            disconnected,
            lost: Arc::new(AtomicBool::new(false)),
        });
        connections.close_simulator(&simulator_owner, Some(1));
        connections.close_simulator(&owner, Some(2));
        assert!(matches!(connections.active(), Some(BumiConnection::Simulator)));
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
        assert!(matches!(connections.active(), Some(BumiConnection::Simulator)));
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
}
