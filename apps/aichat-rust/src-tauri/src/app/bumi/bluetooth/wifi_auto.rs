use super::super::wifi_discovery::{Discovery, WifiDiscoveryState};
use super::super::wifi_history::{self, SavedWifiRobot};
use super::super::wifi_protocol::WifiRobotDevice;
use super::super::{Control, Request, Snapshot};
use super::{wifi, Bluetooth, LinkTransport, CLOSED};
use std::sync::{atomic::Ordering, Arc};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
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
    Discovery::start(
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
                device,
            );
        },
    )
}

pub(in crate::app::bumi) fn wifi_reconnect_matches(target: &SavedWifiRobot, device: &WifiRobotDevice) -> bool {
    target.name.as_deref().map_or_else(
        || target.ip == device.perception_ip,
        |name| name.eq_ignore_ascii_case(device.name.trim()),
    )
}

fn schedule_wifi_reconnect(app: AppHandle, control: Arc<Control>, device: WifiRobotDevice) {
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
    let Some(target) = bluetooth.auto_reconnect_target(&app, &device) else {
        return;
    };
    drop(bluetooth);
    if control.wifi_reconnect_pending.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let attempt_id = format!("wifi-auto-{}", uuid::Uuid::new_v4());
        *control.wifi_auto_attempt.lock().unwrap() = Some(attempt_id.clone());
        let target_name = target.name.clone().unwrap_or_else(|| device.name.clone());
        let _ = app.emit_to(
            super::super::LABEL,
            "bumi:wifi-auto-connect",
            serde_json::json!({ "active": true, "name": target_name }),
        );
        let result: Result<Option<Snapshot>, String> = async {
            let owner = control
                .window
                .lock()
                .unwrap()
                .as_ref()
                .ok_or(CLOSED)?
                .subscribe();
            let mut bluetooth = control.bluetooth.lock().await;
            if bluetooth.auto_reconnect_target(&app, &device).is_none() {
                return Ok(None);
            }
            let operation_lifetime = control.attempts.lock().unwrap().start(&attempt_id)?;
            bluetooth
                .request(
                    &app,
                    Request::WifiConnect {
                        ip: device.perception_ip.clone(),
                        name: Some(device.name.clone()),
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
        control
            .wifi_reconnect_pending
            .store(false, Ordering::Release);
        let retry_delay = if matches!(result, Ok(Some(_))) { 2 } else { 10 };
        *control.wifi_reconnect_after.lock().unwrap() =
            Some(Instant::now() + Duration::from_secs(retry_delay));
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

impl Bluetooth {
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

    pub(super) fn auto_reconnect_target(
        &mut self,
        app: &AppHandle,
        device: &WifiRobotDevice,
    ) -> Option<SavedWifiRobot> {
        self.ensure_wifi_reconnect_loaded(app);
        if self
            .connection
            .as_ref()
            .is_some_and(|connection| !connection.link_lost.load(Ordering::Acquire))
        {
            return None;
        }
        let target = self.wifi_reconnect.clone()?;
        wifi_reconnect_matches(&target, device).then_some(target)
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
