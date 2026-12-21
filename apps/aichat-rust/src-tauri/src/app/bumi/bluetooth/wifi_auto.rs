use super::super::wifi_discovery::{Discovery, WifiDiscoveryState};
use super::super::wifi_history::{self, SavedWifiRobot};
use super::super::wifi_protocol::WifiRobotDevice;
use super::super::{Control, Request, Snapshot};
use super::{wifi, Bluetooth, Command, Connection, LinkTransport, LocomotionMode, CLOSED};
use std::sync::{atomic::Ordering, Arc};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

pub(in crate::app::bumi) fn start_wifi_discovery(
    app: &AppHandle,
    control: &Arc<Control>,
    lifetime: watch::Receiver<()>,
) -> Discovery {
    let state_app = app.clone();
    let state_control = Arc::clone(control);
    let reconnect_app = app.clone();
    let reconnect_control = Arc::clone(control);
    let mut closed = lifetime.clone();
    let discovery = Discovery::start(
        lifetime,
        move |state: WifiDiscoveryState| {
            if let Ok(mut bluetooth) = state_control.bluetooth.try_lock() {
                bluetooth.wifi_devices = state.devices.clone();
            }
            let _ = state_app.emit_to(super::super::LABEL, "bumi:wifi-discovery", state);
        },
        move |device| {
            schedule_wifi_reconnect(
                reconnect_app.clone(),
                Arc::clone(&reconnect_control),
                Some(device),
            );
        },
    );
    // A classroom network may suppress UDP. Prefer announcements initially.
    let app = app.clone();
    let control = Arc::clone(control);
    tauri::async_runtime::spawn(async move {
        let mut delay = Duration::from_secs(2);
        loop {
            tokio::select! {
                biased;
                _ = closed.changed() => break,
                _ = tokio::time::sleep(delay) => {}
            }
            schedule_wifi_reconnect(app.clone(), Arc::clone(&control), None);
            delay = Duration::from_secs(15);
        }
    });
    discovery
}

pub(in crate::app::bumi) fn wifi_reconnect_matches(target: &SavedWifiRobot, device: &WifiRobotDevice) -> bool {
    target.name.as_deref().map_or_else(
        || target.ip == device.perception_ip,
        |name| name.eq_ignore_ascii_case(device.name.trim()),
    )
}

#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    ip: String,
    name: Option<String>,
    saved_address: bool,
}

fn choose_target(
    saved: &SavedWifiRobot,
    announced: Option<&WifiRobotDevice>,
    online: &[WifiRobotDevice],
) -> Option<Candidate> {
    let device = match announced {
        Some(d) if wifi_reconnect_matches(saved, d) => Some(d),
        Some(_) => return None,
        None => online.iter().find(|d| wifi_reconnect_matches(saved, d)),
    };
    if let Some(device) = device {
        return Some(Candidate {
            ip: device.perception_ip.clone(),
            name: Some(device.name.clone()),
            saved_address: false,
        });
    }
    let ip = wifi::parse_robot_ipv4(&saved.ip).ok()?;
    if !(ip.is_private() || ip.is_link_local())
        || online.iter().any(|d| d.perception_ip == saved.ip)
    {
        return None;
    }
    Some(Candidate { ip: saved.ip.clone(), name: saved.name.clone(), saved_address: true })
}

fn schedule_wifi_reconnect(app: AppHandle, control: Arc<Control>, device: Option<WifiRobotDevice>) {
    if control.wifi_reconnect_pending.load(Ordering::Acquire)
        || control
            .wifi_reconnect_after
            .lock()
            .unwrap()
            .is_some_and(|after| after > Instant::now())
    {
        return;
    }
    let Ok(mut bluetooth) = control.bluetooth.try_lock() else {
        return;
    };
    let Some(target) = bluetooth.auto_reconnect_target(&app, &control, device.as_ref()) else {
        return;
    };
    drop(bluetooth);
    let Some(owner) = control.window.lock().unwrap().as_ref().map(watch::Sender::subscribe) else {
        return;
    };
    if control.wifi_reconnect_pending.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let attempt_id = format!("wifi-auto-{}", uuid::Uuid::new_v4());
        *control.wifi_auto_attempt.lock().unwrap() = Some(attempt_id.clone());
        let target_name = target.name.clone().unwrap_or_else(|| target.ip.clone());
        let _ = app.emit_to(
            super::super::LABEL,
            "bumi:wifi-auto-connect",
            serde_json::json!({ "active": true, "name": target_name }),
        );
        let result: Result<Option<Snapshot>, String> = async {
            let mut bluetooth = control.bluetooth.lock().await;
            if owner.has_changed().is_err() {
                return Err(CLOSED.into());
            }
            crate::app::membership::require(&app)?;
            if bluetooth.auto_reconnect_target(&app, &control, device.as_ref()).as_ref() != Some(&target) {
                return Ok(None);
            }
            let operation_lifetime = control.attempts.lock().unwrap().start(&attempt_id)?;
            bluetooth
                .request(
                    &app,
                    Request::WifiConnect {
                        ip: target.ip,
                        name: target.name,
                        saved_address: target.saved_address,
                        attempt_id: Some(attempt_id.clone()),
                    },
                    owner,
                    operation_lifetime,
                    None,
                    || Ok(()),
                )
                .await
                .map(Some)
        }
        .await;
        if control.wifi_auto_attempt.lock().unwrap().as_deref() == Some(attempt_id.as_str()) {
            control.wifi_auto_attempt.lock().unwrap().take();
        }
        let retry_delay = if matches!(result, Ok(Some(_))) { 2 } else { 10 };
        *control.wifi_reconnect_after.lock().unwrap() =
            Some(Instant::now() + Duration::from_secs(retry_delay));
        control.wifi_reconnect_pending.store(false, Ordering::Release);
        match result {
            Ok(Some(snapshot)) => {
                let _ = app.emit_to(
                    super::super::LABEL,
                    "bumi:wifi-auto-connect",
                    serde_json::json!({
                        "active": false,
                        "name": target_name,
                        "connected": true,
                        "snapshot": snapshot,
                    }),
                );
            }
            Ok(None) => {
                let _ = app.emit_to(
                    super::super::LABEL,
                    "bumi:wifi-auto-connect",
                    serde_json::json!({ "active": false, "name": target_name }),
                );
            }
            Err(error) => {
                let _ = app.emit_to(
                    super::super::LABEL,
                    "bumi:wifi-auto-connect",
                    serde_json::json!({
                        "active": false,
                        "name": target_name,
                        "error": error,
                    }),
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_lan_uses_only_the_saved_local_robot_and_prefers_fresh_identity() {
        let mut saved = SavedWifiRobot { name: Some("NTX-A".into()), ip: "10.1.2.3".into() };
        let direct = choose_target(&saved, None, &[]).unwrap();
        assert!(direct.saved_address);
        assert_eq!(direct.ip, saved.ip);
        assert_eq!(direct.name, saved.name);
        let other = WifiRobotDevice {
            name: "NTX-B".into(), perception_ip: saved.ip.clone(), host: saved.ip.clone(), motion_ip: None,
        };
        assert!(choose_target(&saved, Some(&other), &[]).is_none());
        assert!(choose_target(&saved, None, std::slice::from_ref(&other)).is_none());
        let moved = WifiRobotDevice {
            name: "ntx-a".into(), perception_ip: "10.1.2.4".into(), ..other.clone()
        };
        let found = choose_target(&saved, None, &[other, moved]).unwrap();
        assert!(!found.saved_address);
        assert_eq!(found.ip, "10.1.2.4");
        for ip in ["127.0.0.1", "203.0.113.8", "0.0.0.0", "bad"] {
            saved.ip = ip.into();
            assert!(choose_target(&saved, None, &[]).is_none());
        }
    }
}

impl Bluetooth {
    pub(super) fn ensure_wifi_credentials_loaded(&mut self, app: &AppHandle) {
        if !self.wifi_credentials_loaded {
            let path = wifi_history::store_path(app);
            self.wifi_credentials = wifi_history::load(&path);
            self.wifi_credentials_loaded = true;
        }
    }

    pub(super) async fn confirm_saved_address(
        &mut self,
        app: &AppHandle,
        connection: &mut Connection,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<(), String> {
        // An IP may have been reassigned. Require a protocol reply before
        // publishing the link. Reject conflicting discovery data before mode selection.
        connection.send(Command::Status, lifetime, None, None).await?;
        let control = app.state::<Arc<Control>>();
        let online = control.wifi_discovery.lock().unwrap().as_ref().ok_or(CLOSED)?.current();
        let saved = self.wifi_reconnect.as_ref().ok_or(CLOSED)?;
        if connection.status.is_none() || online.devices.iter().any(|device| {
            (device.perception_ip == saved.ip) != wifi_reconnect_matches(saved, device)
        }) {
            return Err("上次的 Wi-Fi 地址与机器人状态不符。".into());
        }
        match connection.status {
            Some(1) => {
                let _ = connection.select_default_walk(lifetime).await;
            }
            Some(code @ (2 | 3)) => {
                connection.locomotion_mode = Some(if code == 2 { LocomotionMode::Walk } else { LocomotionMode::Run });
                connection.gait_confirmed = true;
            }
            _ => {}
        }
        Ok(())
    }

    pub(in crate::app::bumi) fn active_wifi_link(&self) -> Option<(std::net::Ipv4Addr, wifi::TcpSender, bool)> {
        let connection = self.connection.as_ref()?;
        match &connection.transport {
            LinkTransport::Wifi { tcp } if tcp.is_live() => Some((
                tcp.ip,
                tcp.sender(),
                self.wifi_monitor.load(Ordering::Acquire),
            )),
            _ => None,
        }
    }

    pub(super) fn ensure_wifi_reconnect_loaded(&mut self, app: &AppHandle) {
        if !self.wifi_reconnect_loaded {
            self.wifi_reconnect = wifi_history::load_last_robot(&wifi_history::store_path(app));
            self.wifi_reconnect_loaded = true;
        }
    }

    fn auto_reconnect_target(
        &mut self,
        app: &AppHandle,
        control: &Control,
        device: Option<&WifiRobotDevice>,
    ) -> Option<Candidate> {
        self.ensure_wifi_reconnect_loaded(app);
        if self
            .connection
            .as_ref()
            .is_some_and(|connection| !connection.link_lost.load(Ordering::Acquire))
        {
            return None;
        }
        let target = self.wifi_reconnect.as_ref()?;
        let online = control.wifi_discovery.lock().unwrap().as_ref()?.current();
        choose_target(target, device, &online.devices)
    }

    pub(super) fn remember_wifi_reconnect(
        &mut self,
        app: &AppHandle,
        name: Option<String>,
        ip: std::net::Ipv4Addr,
    ) {
        let target = SavedWifiRobot {
            name,
            ip: ip.to_string(),
        };
        self.wifi_reconnect = Some(target.clone());
        self.wifi_reconnect_loaded = true;
        let _ = app.emit_to(
            super::super::LABEL,
            "bumi:wifi-auto-connect",
            serde_json::json!({
                "active": false,
                "armed": true,
                "name": target.name.clone().unwrap_or_else(|| target.ip.clone()),
            }),
        );
        if let Err(error) = wifi_history::record_last_robot(
            &wifi_history::store_path(app),
            target.name.as_deref(),
            ip,
        ) {
            eprintln!("Bumi: failed to save Wi-Fi reconnect target: {error}");
        }
    }

    pub(in crate::app::bumi) fn forget_unbound_robot(&mut self, app: &AppHandle, id: &str) {
        self.ensure_wifi_reconnect_loaded(app);
        if self.wifi_reconnect.as_ref().and_then(|r| r.name.as_deref())
            .is_some_and(|name| name.eq_ignore_ascii_case(id)) {
            self.disable_wifi_reconnect(app);
        }
    }

    pub(super) fn disable_wifi_reconnect(&mut self, app: &AppHandle) {
        self.ensure_wifi_reconnect_loaded(app);
        if self.wifi_reconnect.take().is_none() {
            return;
        }
        let _ = app.emit_to(
            super::super::LABEL,
            "bumi:wifi-auto-connect",
            serde_json::json!({ "active": false, "disabled": true }),
        );
        if let Err(error) = wifi_history::clear_last_robot(&wifi_history::store_path(app)) {
            eprintln!("Bumi: failed to clear Wi-Fi reconnect target: {error}");
        }
    }
}
