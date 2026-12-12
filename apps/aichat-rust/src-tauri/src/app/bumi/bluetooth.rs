use super::protocol::{self, Reading, NOTIFY, SERVICE, WRITE};
use super::wifi;
use super::wifi_history::{self, SavedWifiCredential, SavedWifiRobot};
use super::wifi_protocol::WifiRobotDevice;
use super::{
    twin, Command, Control, Device, LocomotionMode, Request, Snapshot, TeachAction, TransportKind,
};
use crate::remote_voice::buttons::directions::{set_bumi_link, BumiLink, Motion};
use btleplug::api::{
    Central, CentralEvent, CentralState, CharPropFlags, Characteristic, Manager as _,
    Peripheral as _, ScanFilter, ValueNotification, WriteType,
};
use btleplug::platform::{Adapter, Manager, Peripheral, PeripheralId};
use futures_util::{future::Shared, FutureExt, Stream, StreamExt};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager as _};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

#[cfg(windows)]
#[path = "bluetooth_windows.rs"]
mod windows_discovery;
pub(super) mod error;
mod locomotion;
mod provision;
mod query;
use error::{ble_error, during, map_error, permission_denied};
use locomotion::{
    check_teach_recording, confirm_gait, ensure_ready_for_posture, needs_voice_status,
    prepare_locomotion_mode, retry_gait_status,
};
use provision::provision_wifi_over_ble;
use query::{query_reading, query_teach_list, TIMED_OUT};

pub(super) type Adapters =
    Shared<futures_util::future::BoxFuture<'static, Result<Vec<Adapter>, String>>>;

const CLOSED: &str = "Bumi 控制窗口已关闭。";
const DISCONNECTED: &str = "请先连接 Bumi 机器人。";
const PERMISSION: &str = "蓝牙权限未开启。请在系统设置中允许 Keepwork 使用蓝牙，然后重试。";
const SCAN_WINDOW_SECONDS: u64 = 20;

#[derive(Default)]
pub(super) struct Bluetooth {
    adapters: Option<Adapters>,
    owner: Option<watch::Receiver<()>>,
    devices: Vec<(Device, Peripheral, Adapter)>,
    wifi_info: Option<wifi::CurrentWifiInfo>,
    wifi_devices: Vec<WifiRobotDevice>,
    wifi_credentials: Vec<SavedWifiCredential>,
    wifi_credentials_loaded: bool,
    wifi_reconnect: Option<SavedWifiRobot>,
    wifi_reconnect_loaded: bool,
    wifi_monitor: Arc<AtomicBool>,
    connection: Option<Connection>,
    listener: Option<Listener>,
}

struct Listener {
    _stop: watch::Sender<()>,
    active: Arc<AtomicBool>,
}

pub(super) enum RemoteWrite {
    Sent,
    Blocked(&'static str),
}

enum LinkTransport {
    Ble {
        peripheral: Peripheral,
        tx: Characteristic,
        write_type: WriteType,
    },
    Wifi {
        tcp: wifi::TcpLink,
    },
}

struct Connection {
    device: Device,
    id: String,
    attempt_id: Option<String>,
    link_lost: Arc<AtomicBool>,
    cancel_link_monitor: watch::Sender<()>,
    transport: LinkTransport,
    last_motion_write: Option<Instant>,
    drive_estimate: Arc<std::sync::Mutex<super::command_pose::DriveEstimate>>,
    battery: Option<u8>,
    status: Option<i8>,
    moving: bool,
    motion_owner: Option<u64>,
    locomotion_mode: Option<LocomotionMode>,
    gait_confirmed: bool,
    voice_posture_owner: Option<watch::Receiver<bool>>,
    teach_recording: bool,
    teach_actions: watch::Sender<Arc<[TeachAction]>>,
    teach_saved_at: Option<Instant>,
    audio_files: Vec<String>,
}

impl Connection {
    fn transport_kind(&self) -> TransportKind {
        match &self.transport {
            LinkTransport::Ble { .. } => TransportKind::Ble,
            LinkTransport::Wifi { .. } => TransportKind::Wifi,
        }
    }

    fn wifi_ip(&self) -> Option<String> {
        match &self.transport {
            LinkTransport::Ble { .. } => None,
            LinkTransport::Wifi { tcp } => Some(tcp.ip.to_string()),
        }
    }
}

mod wifi_auto;
pub(super) use wifi_auto::start_wifi_discovery;
#[cfg(test)]
pub(super) use wifi_auto::wifi_reconnect_matches;

impl Bluetooth {
    pub(super) async fn speech_gesture(
        &mut self,
        control: &Control,
        audio: &watch::Receiver<()>,
    ) {
        let Some(mut owner) = self.owner.clone() else {
            return;
        };
        let Some(connection) = self.connection.as_mut() else {
            return;
        };
        let idle = || {
            !audio.has_changed().unwrap_or(true)
                && super::remote_input::current_capture(control).is_none()
                && !super::classroom::active(control)
        };
        if connection.moving
            || connection.teach_recording
            || connection.locomotion_mode.is_some()
            || !idle()
        {
            return;
        }
        let mut pending = audio.clone();
        tokio::select! {
            biased;
            _ = pending.changed() => return,
            result = connection.send(Command::Status, &mut owner, None, None) => {
                if result.is_err() { return; }
            }
        }
        if connection.status != Some(1) || !idle() {
            return;
        }
        let command = if uuid::Uuid::new_v4().as_bytes()[0] & 1 == 0 {
            Command::Wave
        } else {
            Command::Cheer
        };
        // The write is a one-shot firmware action. Never retry an uncertain write.
        tokio::select! {
            biased;
            _ = pending.changed() => {}
            _ = connection.send(command, &mut owner, None, None) => {}
        }
    }

    pub(super) async fn request(
        &mut self,
        app: &AppHandle,
        request: Request,
        owner: watch::Receiver<()>,
        mut lifetime: watch::Receiver<()>,
        voice_session: Option<watch::Receiver<bool>>,
        verify_remote: impl Fn() -> Result<(), String>,
    ) -> Result<Snapshot, String> {
        if owner.has_changed().is_err() || lifetime.has_changed().is_err() {
            return Err(CLOSED.into());
        }
        if !self.owned_by(&owner) {
            self.reset().await;
            self.owner = Some(owner.clone());
        }
        if let Some(connection) = &self.connection {
            // A stop must not wait for a separate peripheral status query. The
            // GATT write reports its own failure if the link was just lost.
            let stopping = matches!(
                &request,
                Request::Disconnect | Request::CancelConnection { .. }
            ) || matches!(&request, Request::Send { command, .. } if command.motion_active() == Some(false));
            let lost = connection.link_lost.load(Ordering::Acquire)
                || (!stopping
                    && match &connection.transport {
                        LinkTransport::Ble { peripheral, .. } => {
                            !during(&mut lifetime, 2, peripheral.is_connected().map(map_error))
                                .await?
                        }
                        LinkTransport::Wifi { tcp } => !tcp.is_live(),
                    });
            if lost || connection.link_lost.load(Ordering::Acquire) {
                report_link_loss(
                    app,
                    &connection.device.id,
                    &connection.id,
                    &connection.link_lost,
                );
                self.stop_listening();
                self.connection = None;
            }
        }

        match request {
            Request::AckPetRoute { .. } | Request::PetRouteStatus { .. } | Request::BeginClassroom { .. }
            | Request::ClassroomStep { .. }
            | Request::ClassroomStop { .. }
            | Request::EndClassroom { .. } => return Err("课堂任务需要独立的控制会话。".into()),
            Request::Guide { .. } => return Err("导航步进需先验证当前遥控会话。".into()),
            Request::InterpretWalk(_) => return Err("行走指令由独立的识别通道解析。".into()),
            Request::LocateVision(_) => return Err("视觉定位请求已由独立通道处理。".into()),
            Request::Status => {
                self.wifi_info = Some(wifi::current_wifi_info());
                self.ensure_wifi_credentials_loaded(app);
                self.ensure_wifi_reconnect_loaded(app);
                let discovery = {
                    let control = app.state::<Arc<Control>>();
                    let discovery = control.wifi_discovery.lock().unwrap().clone();
                    discovery
                };
                if let Some(discovery) = discovery {
                    let _ = app.emit_to(
                        super::LABEL,
                        "bumi:wifi-discovery",
                        discovery.current(),
                    );
                }
            }
            Request::WifiInfo => {
                self.wifi_info = Some(wifi::current_wifi_info());
                self.ensure_wifi_credentials_loaded(app);
            }
            Request::OpenHotspotSettings => wifi::open_hotspot_settings()?,
            Request::DeleteWifiCredential { ssid } => {
                let path = wifi_history::store_path(app);
                self.wifi_credentials = wifi_history::delete(&path, &ssid)?;
                self.wifi_credentials_loaded = true;
            }
            Request::WifiScan { timeout_secs, .. }
                if !self
                    .connection
                    .as_ref()
                    .is_some_and(|c| matches!(c.transport, LinkTransport::Wifi { .. })) =>
            {
                let seconds = u64::from(timeout_secs.unwrap_or(6).clamp(2, 20));
                let discovery = app
                    .state::<Arc<Control>>()
                    .wifi_discovery
                    .lock()
                    .unwrap()
                    .clone();
                self.wifi_devices = if let Some(discovery) = discovery {
                    match discovery
                        .scan(Duration::from_secs(seconds), None, &mut lifetime)
                        .await
                    {
                        Ok(devices) => devices,
                        Err(error) if error == "已取消局域网扫描。" => return Err(error),
                        Err(_) => {
                            wifi::scan_udp_robots(Duration::from_secs(seconds), None, &mut lifetime)
                                .await?
                        }
                    }
                } else {
                    wifi::scan_udp_robots(Duration::from_secs(seconds), None, &mut lifetime)
                        .await?
                };
            }
            Request::WifiConnect {
                ip,
                name,
                attempt_id,
            } if !self
                .connection
                .as_ref()
                .is_some_and(|c| matches!(c.transport, LinkTransport::Wifi { .. })) =>
            {
                let ipv4 = wifi::parse_robot_ipv4(&ip)?;
                let discovered_name = self
                    .wifi_devices
                    .iter()
                    .find(|d| d.perception_ip == ipv4.to_string())
                    .map(|d| d.name.clone());
                let device_name = name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| discovered_name.clone())
                    .unwrap_or_else(|| format!("Bumi ({ipv4})"));
                self.connect_wifi_tcp(
                    app,
                    ipv4,
                    device_name,
                    discovered_name,
                    attempt_id,
                    owner,
                    &mut lifetime,
                )
                .await?;
            }
            Request::WifiProvision {
                device_id,
                ssid,
                password,
                ble_psk,
                use_encryption,
                attempt_id,
            } if !self
                .connection
                .as_ref()
                .is_some_and(|c| matches!(c.transport, LinkTransport::Wifi { .. })) =>
            {
                let ssid_trimmed = ssid.trim();
                if ssid_trimmed.is_empty() {
                    return Err("Wi-Fi 名称（SSID）不能为空。".into());
                }
                let use_v2 = use_encryption.unwrap_or(true);
                let history_path = wifi_history::store_path(app);
                if let Ok(updated) =
                    wifi_history::record(&history_path, ssid_trimmed, &password, use_v2)
                {
                    self.wifi_credentials = updated;
                    self.wifi_credentials_loaded = true;
                }
                let active_ble = match self.connection.take() {
                    Some(conn) => match conn.transport {
                        LinkTransport::Ble { peripheral, .. } => {
                            self.stop_listening();
                            let _ = conn.cancel_link_monitor.send(());
                            Some((conn.device, peripheral))
                        }
                        LinkTransport::Wifi { .. } => {
                            self.connection = Some(conn);
                            return Err("当前已通过 Wi-Fi 连接机器人，请先断开后再配网。".into());
                        }
                    },
                    None => None,
                };
                let (device, peripheral) = match active_ble {
                    Some(pair)
                        if device_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .is_none_or(|id| id == pair.0.id) =>
                    {
                        pair
                    }
                    Some((_, old_peripheral)) => {
                        disconnect(&old_peripheral).await;
                        self.resolve_ble_target_for_provisioning(
                            device_id.as_deref(),
                            &mut lifetime,
                        )
                        .await?
                    }
                    None => {
                        self.resolve_ble_target_for_provisioning(
                            device_id.as_deref(),
                            &mut lifetime,
                        )
                        .await?
                    }
                };
                let effective_psk = match ble_psk.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    Some(explicit) => Some(explicit.to_owned()),
                    None if use_encryption.unwrap_or(true) => Some(device.name.clone()),
                    None => None,
                };
                let discovery = {
                    let control = app.state::<Arc<Control>>();
                    let discovery = control.wifi_discovery.lock().unwrap().clone();
                    discovery
                };
                let (ipv4, resolved_name) = provision_wifi_over_ble(
                    &device,
                    &peripheral,
                    ssid_trimmed,
                    &password,
                    effective_psk.as_deref(),
                    discovery,
                    &mut lifetime,
                )
                .await?;
                let final_name = resolved_name.unwrap_or_else(|| device.name.clone());
                self.wifi_devices = vec![WifiRobotDevice {
                    name: final_name.clone(),
                    host: ipv4.to_string(),
                    perception_ip: ipv4.to_string(),
                    motion_ip: None,
                }];
                self.connect_wifi_tcp(
                    app,
                    ipv4,
                    final_name.clone(),
                    Some(final_name),
                    attempt_id,
                    owner,
                    &mut lifetime,
                )
                .await?;
            }
            Request::WifiScan { .. }
            | Request::WifiConnect { .. }
            | Request::WifiProvision { .. } => {
                return Err("当前已通过 Wi-Fi 连接机器人，请先断开后再切换。".into())
            }
            Request::Scan { .. } if self.connection.is_none() => {
                self.devices.clear();
                self.devices = scan(self.adapter(&mut lifetime).await?, &mut lifetime).await?;
            }
            Request::Connect { id, attempt_id } if self.connection.is_none() => {
                let (device, peripheral, adapter) = self
                    .devices
                    .iter()
                    .find(|(device, _, _)| device.id == id)
                    .cloned()
                    .ok_or("请从最近一次扫描结果中选择机器人。")?;
                let (mut connection, readings) =
                    connect(app, device, peripheral, adapter, attempt_id, &mut lifetime).await?;
                // A robot that is not ready for walk can still be controlled
                // once the operator has checked its posture.
                let _ = connection.select_default_walk(&mut lifetime).await;
                if !connection.link_lost.load(Ordering::Acquire)
                    && owner.has_changed().is_ok()
                    && lifetime.has_changed().is_ok()
                {
                    // Some firmware does not return a teach list. The usual controls remain available.
                    let _ = connection
                        .send(Command::TeachList, &mut lifetime, None, None)
                        .await;
                    // The toolbar and RC003 can take over as soon as we publish
                    // the link. After that an automatic query could stop motion.
                    // Only prefetch on a responsive link, with a short deadline.
                    #[cfg(windows)]
                    if connection.status.is_some() && !connection.link_lost.load(Ordering::Acquire) {
                        let _ = timeout(
                            Duration::from_secs(1),
                            connection.send(Command::Battery, &mut lifetime, None, None),
                        )
                        .await;
                    }
                }
                if owner.has_changed().is_err() || lifetime.has_changed().is_err() {
                    self.connection = Some(connection);
                    self.disconnect().await;
                    return Err(CLOSED.into());
                }
                if connection.link_lost.load(Ordering::Acquire) {
                    return Err("Bumi 蓝牙连接已中断，请重新连接。".into());
                }
                let link = BumiLink {
                    id: connection.id.clone(),
                    device_name: connection.device.name.clone(),
                    window: owner,
                    disconnected: connection.cancel_link_monitor.subscribe(),
                    lost: Arc::clone(&connection.link_lost),
                    teach_actions: connection.teach_actions.subscribe(),
                };
                set_bumi_link(link.clone());
                *app.state::<Arc<Control>>().twin.lock().unwrap() = Some(twin::Source {
                    link,
                    readings,
                    drive: Arc::clone(&connection.drive_estimate),
                });
                self.connection = Some(connection);
                crate::app::pet_host::set_pet_appearance(app, "bumi");
                self.disable_wifi_reconnect(app);
            }
            Request::Scan { .. } | Request::Connect { .. } => {
                return Err("请先断开当前机器人。".into())
            }
            Request::CancelConnection { attempt_id } => {
                // Setup may already have completed while its IPC reply was in flight.
                if self.connection.as_ref().and_then(|c| c.attempt_id.as_ref()) == Some(&attempt_id)
                {
                    self.disconnect().await;
                }
            }
            Request::Disconnect => {
                self.disable_wifi_reconnect(app);
                self.disconnect().await;
            }
            Request::Listen { enabled } => self.set_listening(app, enabled, &mut lifetime).await?,
            Request::Send {
                command,
                connection_id,
                remote_capture_id,
                ..
            } => {
                let monitor = self
                    .listener
                    .as_ref()
                    .filter(|listener| listener.active.load(Ordering::Relaxed))
                    .map(|_| app);
                let connection = self.connection.as_mut().ok_or(DISCONNECTED)?;
                if let Some(expected) = connection_id {
                    if expected != connection.id {
                        return Err("原机器人连接已改变。".into());
                    }
                    if let Command::PlayTeach { id } = &command {
                        if connection.moving
                            || !connection
                                .teach_actions
                                .borrow()
                                .iter()
                                .any(|action| action.id == *id)
                        {
                            return Err("请等机器人停稳，并确认该动作仍在动作库中。".into());
                        }
                    }
                }
                // Applies to the professional console, chat and classroom
                // steps as well as remote input. Reads and zero remain usable.
                #[cfg(windows)]
                if !crate::remote_voice::teacher_keys::stop_ready()
                    && (command.motion_active() == Some(true)
                        || matches!(command, Command::Dance | Command::Wave | Command::Handshake
                            | Command::Cheer | Command::StandUp | Command::StandToFall
                            | Command::Walk | Command::Run | Command::PlayTeach { .. } | Command::StartTeach))
                {
                    return Err("停止指令尚未确认，请先确认机器人已停稳。".into());
                }
                if let Some(session) = voice_session {
                    connection
                        .send_voice_action(command, &mut lifetime, monitor, session, verify_remote)
                        .await?;
                } else {
                    if command.motion_active().is_none()
                        && !command.is_audio()
                        && !matches!(
                            command,
                            Command::Status | Command::Battery | Command::TeachList
                        )
                    {
                        connection.voice_posture_owner = None;
                    }
                    if command.motion_active() == Some(true) {
                        if remote_capture_id.is_some() && !connection.gait_confirmed {
                            return Err("请查询并确认机器人已进入所选步态。".into());
                        }
                    }
                    verify_remote()?;
                    connection
                        .send(command, &mut lifetime, monitor, remote_capture_id)
                        .await?;
                }
            }
        }

        Ok(self.snapshot())
    }

    fn ensure_wifi_credentials_loaded(&mut self, app: &AppHandle) {
        if !self.wifi_credentials_loaded {
            let path = wifi_history::store_path(app);
            self.wifi_credentials = wifi_history::load(&path);
            self.wifi_credentials_loaded = true;
        }
    }
    pub(super) fn snapshot(&self) -> Snapshot {
        let locomotion_mode = self.connection.as_ref().and_then(|c| c.locomotion_mode);
        Snapshot {
            available: true,
            guided_motion_version: Some(1),
            remote_motion_version: Some(2),
            remote_auto_route: Some(true),
            remote_menu_switch: Some(true),
            remote_classroom_keys_version: Some(1),
            remote_native_strafe: Some(true),
            remote_native_motion_version: Some(1),
            remote_lateral_mode_version: Some(1),
            remote_manual_speed_version: Some(1),
            remote_manual_speed_axes: Some(Command::REMOTE_MANUAL_AXES),
            remote_background_version: Some(1),
            remote_voice_command_version: Some(1),
            remote_classroom_voice_step_version: Some(1),
            remote_classroom_voice_status_version: Some(1),
            remote_classroom_voice_route_version: Some(2),
            remote_voice_gestures: Some(true),
            remote_voice_continue: Some(true),
            remote_voice_step_directions: Some(true),
            vision_version: Some(2),
            scene_vision_version: Some(1),
            scene_confidence_version: Some(1),
            scene_walk_path_version: Some(1),
            walk_path_reference_version: Some(1),
            automatic_walk_clearance_version: Some(1),
            walk_floor_scale_version: Some(1),
            scene_inspection_version: Some(1),
            search_view_version: Some(1),
            walk_continue_version: Some(1),
            single_frame_route_version: Some(1),
            single_frame_estimated_step_version: Some(1),
            single_frame_directions_version: Some(1),
            single_frame_pulse_directions_version: Some(1),
            single_frame_forward_count_version: Some(1),
            scene_spoken_choice: Some(true),
            classroom_pulse_version: Some(1),
            teach_version: Some(1),
            wifi_control_version: Some(1),
            wifi_history_version: Some(1),
            wifi_auto_discovery_version: Some(1),
            robot_camera_version: Some(1),
            robot_audio_version: Some(1),
            audio_files: Some(
                self.connection
                    .as_ref()
                    .map(|connection| connection.audio_files.clone())
                    .unwrap_or_default(),
            ),
            transport: self.connection.as_ref().map(Connection::transport_kind),
            wifi_ip: self.connection.as_ref().and_then(Connection::wifi_ip),
            wifi_auto_reconnect_name: self.wifi_reconnect.as_ref().map(|target| {
                target.name.clone().unwrap_or_else(|| target.ip.clone())
            }),
            wifi_info: self.wifi_info.clone(),
            wifi_devices: self.wifi_devices.clone(),
            wifi_credentials: self.wifi_credentials.clone(),
            walk_intent_version: Some(1),
            walk_intent: None,
            vision_pose: None,
            connection_id: self.connection.as_ref().map(|c| c.id.clone()),
            devices: self
                .devices
                .iter()
                .map(|(device, _, _)| device.clone())
                .collect(),
            connected: self
                .connection
                .as_ref()
                .map(|connection| connection.device.clone()),
            battery: self
                .connection
                .as_ref()
                .and_then(|connection| connection.battery),
            status: self
                .connection
                .as_ref()
                .and_then(|connection| connection.status),
            moving: self
                .connection
                .as_ref()
                .is_some_and(|connection| connection.moving),
            walk_mode: locomotion_mode == Some(LocomotionMode::Walk),
            locomotion_mode,
            gait_confirmed: self.connection.as_ref().map(|c| c.gait_confirmed),
            teach_recording: self
                .connection
                .as_ref()
                .is_some_and(|connection| connection.teach_recording),
            teach_actions: Some(
                self.connection
                    .as_ref()
                    .map(|connection| connection.teach_actions.borrow().to_vec())
                    .unwrap_or_default(),
            ),
            listening: self
                .listener
                .as_ref()
                .is_some_and(|listener| listener.active.load(Ordering::Relaxed))
                || self.wifi_monitor.load(Ordering::Relaxed),
        }
    }

    async fn set_listening(
        &mut self,
        app: &AppHandle,
        enabled: bool,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<(), String> {
        if !enabled {
            self.stop_listening();
            return Ok(());
        }
        let connection = self.connection.as_ref().ok_or(DISCONNECTED)?;
        match &connection.transport {
            LinkTransport::Wifi { .. } => {
                self.wifi_monitor.store(true, Ordering::Relaxed);
                return Ok(());
            }
            LinkTransport::Ble { peripheral, .. } => {
                if self
                    .listener
                    .as_ref()
                    .is_some_and(|listener| listener.active.load(Ordering::Relaxed))
                {
                    return Ok(());
                }
                let peripheral = peripheral.clone();
                let notifications =
                    during(lifetime, 2, peripheral.notifications().map(map_error)).await?;
                self.stop_listening();
                let active = Arc::new(AtomicBool::new(true));
                let (stop, mut cancelled) = watch::channel(());
                let task_active = Arc::clone(&active);
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let mut notifications = notifications;
                    loop {
                        let value = tokio::select! {
                            biased;
                            _ = cancelled.changed() => break,
                            value = notifications.next() => value,
                        };
                        let Some(value) = value else { break };
                        if value.uuid != NOTIFY {
                            continue;
                        }
                        let description = protocol::describe(&value.value);
                        emit_frame(&app, "rx", &value.value, description);
                    }
                    // Explicit stops already return a snapshot. A cancelled task must
                    // not overwrite the next listener's active state.
                    if task_active.swap(false, Ordering::Relaxed) {
                        let _ = app.emit_to(
                            super::LABEL,
                            "bumi:listener",
                            serde_json::json!({ "active": false }),
                        );
                    }
                });
                self.listener = Some(Listener {
                    _stop: stop,
                    active,
                });
                Ok(())
            }
        }
    }

    fn stop_listening(&mut self) {
        self.wifi_monitor.store(false, Ordering::Relaxed);
        if let Some(connection) = &mut self.connection {
            connection.last_motion_write = None;
        }
        if let Some(listener) = self.listener.take() {
            listener.active.store(false, Ordering::Relaxed);
        }
    }

    async fn resolve_ble_target_for_provisioning(
        &mut self,
        device_id: Option<&str>,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<(Device, Peripheral), String> {
        if let Some(id) = device_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((device, peripheral, _)) =
                self.devices.iter().find(|(d, _, _)| d.id == id).cloned()
            {
                return Ok((device, peripheral));
            }
        }
        self.devices.clear();
        self.devices = scan(self.adapter(lifetime).await?, lifetime).await?;
        if let Some(id) = device_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((device, peripheral, _)) =
                self.devices.iter().find(|(d, _, _)| d.id == id).cloned()
            {
                return Ok((device, peripheral));
            }
            return Err("未在本次扫描中找到所选蓝牙机器人，请重试。".into());
        }
        match self.devices.as_slice() {
            [] => Err("未发现 Bumi 蓝牙设备。请确认机器人已开机且未连接手机 App。".into()),
            [(device, peripheral, _)] => Ok((device.clone(), peripheral.clone())),
            many => Err(format!(
                "发现 {} 台 Bumi 蓝牙设备，请先在上方设备列表中选择一台后再配网。",
                many.len()
            )),
        }
    }

    async fn connect_wifi_tcp(
        &mut self,
        app: &AppHandle,
        ip: std::net::Ipv4Addr,
        device_name: String,
        reconnect_name: Option<String>,
        attempt_id: Option<String>,
        owner: watch::Receiver<()>,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<(), String> {
        let id = uuid::Uuid::new_v4().to_string();
        let device_id = format!("wifi:{ip}");
        let device = Device {
            id: device_id.clone(),
            name: device_name,
            rssi: None,
        };
        let (cancel_link_monitor, _cancelled) = watch::channel(());
        let (updates, readings) = watch::channel(twin::Readings::default());
        let disc_app = app.clone();
        let disc_device_id = device_id.clone();
        let disc_conn_id = id.clone();
        let disc_flag = Arc::new(AtomicBool::new(false));
        let tcp = wifi::TcpLink::connect(
            ip,
            lifetime,
            updates,
            Some(app.clone()),
            Arc::clone(&self.wifi_monitor),
            move || report_link_loss(&disc_app, &disc_device_id, &disc_conn_id, &disc_flag),
        )
        .await?;
        let link_lost = Arc::clone(&tcp.link_lost);
        let mut connection = Connection {
            device,
            id,
            attempt_id,
            link_lost,
            cancel_link_monitor,
            transport: LinkTransport::Wifi { tcp },
            last_motion_write: None,
            drive_estimate: Default::default(),
            battery: None,
            status: None,
            moving: false,
            motion_owner: None,
            locomotion_mode: None,
            gait_confirmed: false,
            voice_posture_owner: None,
            teach_recording: false,
            teach_actions: watch::Sender::new(Arc::from([])),
            teach_saved_at: None,
            audio_files: Vec::new(),
        };
        let _ = connection.select_default_walk(lifetime).await;
        if !connection.link_lost.load(Ordering::Acquire)
            && owner.has_changed().is_ok()
            && lifetime.has_changed().is_ok()
        {
            let _ = connection
                .send(Command::TeachList, lifetime, None, None)
                .await;
        }
        if owner.has_changed().is_err() || lifetime.has_changed().is_err() {
            self.connection = Some(connection);
            self.disconnect().await;
            return Err(CLOSED.into());
        }
        if connection.link_lost.load(Ordering::Acquire) {
            return Err("Bumi Wi-Fi 连接已中断，请重新连接。".into());
        }
        let target_name = connection.device.name.clone();
        self.disconnect_bluetooth_after_wifi(&target_name).await;
        let link = BumiLink {
            id: connection.id.clone(),
            device_name: connection.device.name.clone(),
            window: owner,
            disconnected: connection.cancel_link_monitor.subscribe(),
            lost: Arc::clone(&connection.link_lost),
            teach_actions: connection.teach_actions.subscribe(),
        };
        set_bumi_link(link.clone());
        *app.state::<Arc<Control>>().twin.lock().unwrap() = Some(twin::Source {
            link,
            readings,
            drive: Arc::clone(&connection.drive_estimate),
        });
        self.connection = Some(connection);
        self.remember_wifi_reconnect(app, reconnect_name, ip);
        wifi::on_wifi_connected(app);
        Ok(())
    }

    /// Release every PC-to-Bumi Bluetooth link once Wi-Fi TCP 8888 is established:
    /// closes any active BLE session, disconnects cached/known NTX peripherals
    /// via btleplug, and on Windows explicitly closes WinRT GATT/device handles.
    async fn disconnect_bluetooth_after_wifi(&mut self, target_name: &str) {
        self.stop_listening();
        if let Some(previous) = self.connection.take() {
            let _ = previous.cancel_link_monitor.send(());
            match &previous.transport {
                LinkTransport::Ble { peripheral, .. } => disconnect(peripheral).await,
                LinkTransport::Wifi { tcp } => tcp.close().await,
            }
        }
        let cached = std::mem::take(&mut self.devices);
        for (_, peripheral, _) in cached {
            if matches!(
                timeout(Duration::from_secs(1), peripheral.is_connected()).await,
                Ok(Ok(true))
            ) {
                disconnect(&peripheral).await;
            }
        }
        #[cfg(windows)]
        let winrt_ids = windows_discovery::disconnect_connected_robots(
            Some(target_name.to_owned()),
            SERVICE,
            NOTIFY,
        )
        .await;
        #[cfg(not(windows))]
        let _ = target_name;
        if let Some(pending_adapters) = self.adapters.clone() {
            if let Ok(Ok(adapters)) =
                timeout(Duration::from_secs(2), pending_adapters).await
            {
                for adapter in adapters {
                    #[cfg(windows)]
                    for id in &winrt_ids {
                        if adapter.add_peripheral(id).await.is_ok() {
                            if let Ok(peripheral) = adapter.peripheral(id).await {
                                disconnect(&peripheral).await;
                            }
                        }
                    }
                    if let Ok(peripherals) = adapter.peripherals().await {
                        for peripheral in peripherals {
                            let is_bumi = peripheral
                                .properties()
                                .await
                                .ok()
                                .flatten()
                                .is_some_and(|p| {
                                    p.local_name
                                        .as_deref()
                                        .is_some_and(supported_name)
                                        || p.advertisement_name
                                            .as_deref()
                                            .is_some_and(supported_name)
                                });
                            if is_bumi
                                && matches!(
                                    timeout(Duration::from_secs(1), peripheral.is_connected())
                                        .await,
                                    Ok(Ok(true))
                                )
                            {
                                disconnect(&peripheral).await;
                            }
                        }
                    }
                }
            }
        }
    }

    async fn adapter(&mut self, lifetime: &mut watch::Receiver<()>) -> Result<Adapter, String> {
        powered_adapter(&mut self.adapters, lifetime).await
    }

    pub(super) fn owned_by(&self, lifetime: &watch::Receiver<()>) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| owner.same_channel(lifetime))
    }

    pub(super) async fn close(&mut self, lifetime: &watch::Receiver<()>) {
        if self.owned_by(lifetime) {
            self.reset().await;
            self.owner = None;
        }
    }

    pub(super) async fn stop_remote_if_moving(
        &mut self,
        lifetime: &watch::Receiver<()>,
        capture_id: u64,
    ) -> Result<(), String> {
        self.stop_remote_with_monitor(lifetime, capture_id, None)
            .await
            .map(|_| ())
    }

    pub(super) async fn write_remote_motion(
        &mut self,
        app: &AppHandle,
        lifetime: &watch::Receiver<()>,
        link: &BumiLink,
        capture_id: u64,
        motion: Motion,
        axis: i8,
        refreshing: bool,
    ) -> Result<RemoteWrite, String> {
        super::super::membership::require(app)?;
        if !self.owned_by(lifetime) || !link.is_live() {
            return Ok(RemoteWrite::Blocked("机器人连接已变化"));
        }
        let Some(connection) = self
            .connection
            .as_mut()
            .filter(|connection| connection.id == link.id)
        else {
            return Ok(RemoteWrite::Blocked("机器人连接已变化"));
        };
        if !connection.gait_confirmed {
            return Ok(RemoteWrite::Blocked("行走步态尚未确认"));
        }
        if connection.teach_recording {
            return Ok(RemoteWrite::Blocked("正在录制示教动作"));
        }
        if (refreshing && connection.motion_owner != Some(capture_id))
            || (!refreshing && connection.moving)
        {
            return Ok(RemoteWrite::Blocked("当前运动控制权已变化"));
        }
        let monitor = (self
            .listener
            .as_ref()
            .is_some_and(|listener| listener.active.load(Ordering::Relaxed))
            || self.wifi_monitor.load(Ordering::Relaxed))
        .then_some(app);
        connection
            .send(
                remote_motion_command(motion, axis),
                &mut lifetime.clone(),
                monitor,
                Some(capture_id),
            )
            .await?;
        Ok(RemoteWrite::Sent)
    }

    pub(super) async fn stop_remote_with_monitor(
        &mut self,
        lifetime: &watch::Receiver<()>,
        capture_id: u64,
        app: Option<&AppHandle>,
    ) -> Result<bool, String> {
        self.stop_with_monitor(lifetime, app, |c| c.motion_owner == Some(capture_id))
            .await
    }

    #[cfg(windows)]
    pub(super) fn teacher_gait_ready(&self) -> bool {
        self.connection.as_ref().is_some_and(|c|
            c.gait_confirmed && !c.teach_recording && !c.link_lost.load(Ordering::Acquire))
    }

    #[cfg(windows)]
    pub(super) async fn teacher_action(
        &mut self,
        app: &AppHandle,
        link: &BumiLink,
        command: Command,
        verify: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        if !self.owned_by(&link.window) {
            return Err(CLOSED.into());
        }
        let connection = self.connection.as_mut().filter(|c| c.id == link.id).ok_or(DISCONNECTED)?;
        if connection.moving || connection.teach_recording {
            return Err("请确认机器人已停稳并退出示教录制。".into());
        }
        if let Command::PlayTeach { id } = &command {
            if !connection.teach_actions.borrow().iter().any(|a| a.id == *id) {
                return Err("自定义动作已改变，请重新选择。".into());
            }
        }
        // A status query cannot hold the link while another stop is pending.
        let mut lifetime = link.window.clone();
        let monitor = (self.listener.as_ref().is_some_and(|l| l.active.load(Ordering::Relaxed))
            || self.wifi_monitor.load(Ordering::Relaxed)).then_some(app);
        {
            let read = connection.read_gait_status(&mut lifetime, monitor, false, &verify);
            tokio::pin!(read);
            loop {
                tokio::select! {
                    result = &mut read => { result?; break; }
                    _ = sleep(Duration::from_millis(20)) => verify()?,
                }
            }
        }
        ensure_ready_for_posture(connection.status)?;
        verify()?;
        connection.voice_posture_owner = None;
        connection.send(command, &mut lifetime, monitor, None).await
    }

    pub(super) async fn stop_for_menu(
        &mut self,
        lifetime: &watch::Receiver<()>,
        link: &BumiLink,
        app: &AppHandle,
    ) -> Result<bool, String> {
        self.stop_with_monitor(lifetime, Some(app), |c| c.id == link.id)
            .await
    }

    async fn stop_with_monitor(
        &mut self,
        lifetime: &watch::Receiver<()>,
        app: Option<&AppHandle>,
        matches_connection: impl FnOnce(&Connection) -> bool,
    ) -> Result<bool, String> {
        if self.owned_by(lifetime) {
            let monitor = (self
                .listener
                .as_ref()
                .is_some_and(|listener| listener.active.load(Ordering::Relaxed))
                || self.wifi_monitor.load(Ordering::Relaxed))
            .then_some(app)
            .flatten();
            if let Some(connection) = self.connection.as_mut().filter(|c| matches_connection(c)) {
                if connection.link_lost.load(Ordering::Acquire) {
                    return Err("机器人蓝牙已断开，停止状态未知。".into());
                }
                connection
                    .send(Command::STOP, &mut lifetime.clone(), monitor, None)
                    .await?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn reset(&mut self) {
        self.stop_listening();
        self.devices.clear();
        self.disconnect().await;
    }

    async fn disconnect(&mut self) {
        self.stop_listening();
        if let Some(mut connection) = self.connection.take() {
            let _ = connection.cancel_link_monitor.send(());
            if connection.link_lost.load(Ordering::Acquire) {
                return;
            }
            if connection.teach_recording {
                let (_sender, mut lifetime) = watch::channel(());
                if let Err(error) = connection
                    .send(Command::StopTeach, &mut lifetime, None, None)
                    .await
                {
                    eprintln!("Bumi: failed to stop teach recording before disconnect: {error}");
                }
            }
            if connection.moving {
                let (_sender, mut lifetime) = watch::channel(());
                if let Err(error) = connection
                    .send(Command::STOP, &mut lifetime, None, None)
                    .await
                {
                    eprintln!("Bumi: failed to stop movement before disconnect: {error}");
                }
            }
            match &connection.transport {
                LinkTransport::Ble { peripheral, .. } => disconnect(peripheral).await,
                LinkTransport::Wifi { tcp } => tcp.close().await,
            }
        }
    }
}

pub(super) fn remote_motion_command(motion: Motion, axis: i8) -> Command {
    let (vx, vyaw, vy) = match motion {
        Motion::Forward => (axis, 0, 0),
        Motion::Backward => (-axis, 0, 0),
        Motion::TurnLeft => (0, axis, 0),
        Motion::TurnRight => (0, -axis, 0),
        Motion::StrafeLeft => (0, 0, axis),
        Motion::StrafeRight => (0, 0, -axis),
    };
    Command::Move { vx, vyaw, vy }
}

fn emit_frame(app: &AppHandle, direction: &str, bytes: &[u8], description: protocol::Description) {
    let size = bytes.len();
    let captured = &bytes[..size.min(1024)];
    let message = serde_json::json!({
        "receivedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "direction": direction,
        "size": size,
        "truncated": size > captured.len(),
        "hex": hex(captured),
        "opcode": description.opcode,
        "summary": description.summary,
        "text": description.text,
    });
    let _ = app.emit_to(super::LABEL, "bumi:message", message);
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(
        String::with_capacity(bytes.len() * 3),
        |mut output, byte| {
            let _ = write!(output, "{byte:02X} ");
            output
        },
    )
}

fn supported_name(name: &str) -> bool {
    name.trim()
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("NTX"))
}

pub(super) async fn powered_adapter(
    adapters: &mut Option<Adapters>,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Adapter, String> {
    // Keep the pending macOS central initialization across timeouts. It owns
    // a CoreBluetooth thread and may be waiting for system Bluetooth consent.
    let pending = adapters.get_or_insert_with(|| {
        async {
            let manager = Manager::new().await.map_err(ble_error)?;
            manager.adapters().await.map_err(ble_error)
        }
        .boxed()
        .shared()
    });
    let result = during(lifetime, 60, async {
        let adapters = pending.clone().await?;
        loop {
            if permission_denied() {
                return Err(PERMISSION.into());
            }
            let mut initializing = false;
            for adapter in &adapters {
                match adapter.adapter_state().await.map_err(ble_error)? {
                    CentralState::PoweredOn => return Ok(adapter.clone()),
                    CentralState::Unknown => initializing = true,
                    CentralState::PoweredOff => {}
                }
            }
            if !initializing {
                return Err("没有可用的蓝牙适配器。请开启系统蓝牙，然后重试。".into());
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await;
    // A completed error is cached by Shared too. Drop it so the next
    // request can initialize again, while retaining unfinished work.
    if pending
        .peek()
        .is_some_and(|list| list.as_ref().map_or(true, Vec::is_empty))
    {
        *adapters = None;
    }
    result
}

fn remember_scan_name(name: &mut Option<String>, advertised: Option<&str>, local: Option<&str>) {
    if let Some(candidate) = [advertised, local]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|candidate| supported_name(candidate))
        .max_by_key(|candidate| candidate.len())
    {
        // Retain earlier matching names if a later packet omits or shortens the name.
        if name.as_ref().is_none_or(|current| candidate.len() > current.len()) {
            *name = Some(candidate.to_owned());
        }
    }
}

async fn scan(
    adapter: Adapter,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Vec<(Device, Peripheral, Adapter)>, String> {
    let mut devices = scan_once(&adapter, lifetime).await?;
    // The first window can miss all advertisements while a previous system
    // connection is dropping. Retry discovery only, before choosing a robot.
    if devices.is_empty() {
        devices = scan_once(&adapter, lifetime).await?;
    }
    #[cfg(windows)]
    if devices.is_empty() {
        match during(lifetime, 3, windows_discovery::classic_robot_connected()).await {
            Ok(true) => return Err(windows_discovery::CLASSIC_ONLY.into()),
            Err(error) if error == CLOSED || error == PERMISSION => return Err(error),
            _ => {}
        }
    }
    Ok(devices)
}

async fn merge_adapter_peripherals(
    seen: &mut BTreeMap<PeripheralId, Option<String>>,
    adapter: &Adapter,
) {
    // btleplug's AdapterManager uses a 16-slot broadcast channel whose event stream
    // silently drops lagged events in busy BLE environments, while its peripheral map
    // still retains every discovered device and its latest advertised/local name.
    if let Ok(peripherals) = adapter.peripherals().await {
        for peripheral in peripherals {
            let id = peripheral.id();
            let entry = seen.entry(id).or_default();
            if let Ok(Some(properties)) = peripheral.properties().await {
                remember_scan_name(
                    entry,
                    properties.advertisement_name.as_deref(),
                    properties.local_name.as_deref(),
                );
            }
        }
    }
}

async fn scan_once(
    adapter: &Adapter,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Vec<(Device, Peripheral, Adapter)>, String> {
    // Clear stale peripheral records from prior scans so adapter.peripherals()
    // reflects only devices observed during this scan window.
    let _ = timeout(Duration::from_secs(2), adapter.clear_peripherals()).await;
    let mut events = during(lifetime, 3, adapter.events().map(map_error)).await?;
    let discovered = during(lifetime, SCAN_WINDOW_SECONDS + 10, async {
        adapter
            .start_scan(ScanFilter::default())
            .await
            .map_err(ble_error)?;
        let deadline = sleep(Duration::from_secs(SCAN_WINDOW_SECONDS));
        tokio::pin!(deadline);
        let mut sweep = tokio::time::interval(Duration::from_secs(2));
        sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        sweep.tick().await;
        let mut seen = BTreeMap::<PeripheralId, Option<String>>::new();
        loop {
            let event = tokio::select! {
                biased;
                _ = &mut deadline => break,
                _ = sweep.tick() => {
                    merge_adapter_peripherals(&mut seen, adapter).await;
                    continue;
                }
                event = events.next() => event
            };
            match event {
                Some(CentralEvent::DeviceDiscovered(id) | CentralEvent::DeviceUpdated(id)) => {
                    let name = seen.entry(id.clone()).or_default();
                    if let Ok(peripheral) = adapter.peripheral(&id).await {
                        if let Ok(Some(properties)) = peripheral.properties().await {
                            remember_scan_name(
                                name,
                                properties.advertisement_name.as_deref(),
                                properties.local_name.as_deref(),
                            );
                        }
                    }
                }
                Some(
                    CentralEvent::RssiUpdate { id, .. }
                    | CentralEvent::ServicesAdvertisement { id, .. },
                ) => {
                    seen.entry(id).or_default();
                }
                Some(CentralEvent::StateUpdate(CentralState::PoweredOff)) => {
                    return Err("系统蓝牙已关闭。".into())
                }
                Some(_) => {}
                None => return Err("蓝牙扫描已中断，请重试。".into()),
            }
        }
        Ok(seen)
    })
    .await;
    let stopped = timeout(Duration::from_secs(2), adapter.stop_scan()).await;
    let mut seen = discovered?;
    stopped
        .map_err(|_| "停止蓝牙扫描超时。")?
        .map_err(ble_error)?;

    // Merge all peripherals retained by btleplug's adapter map in case any
    // sparse NTX advertisement was dropped by the 16-slot broadcast buffer.
    let _ = during(lifetime, 3, async {
        merge_adapter_peripherals(&mut seen, adapter).await;
        Ok(())
    })
    .await;

    // A robot connected to this computer can stop advertising. Merge live
    // BLE records by ID before offering a choice.
    let lookup_error = match during(lifetime, 8, recover_connected(&mut seen, adapter)).await {
        Ok(()) => None,
        Err(error) if error == CLOSED || error == PERMISSION => return Err(error),
        Err(error) => Some(error),
    };

    during(lifetime, 5, async {
        let mut devices = Vec::new();
        for (id, mut name) in seen {
            let Ok(peripheral) = adapter.peripheral(&id).await else {
                continue;
            };
            let properties = peripheral.properties().await.ok().flatten();
            if let Some(properties) = &properties {
                remember_scan_name(
                    &mut name,
                    properties.advertisement_name.as_deref(),
                    properties.local_name.as_deref(),
                );
            }
            if let Some(name) = name {
                devices.push((
                    Device {
                        id: id.to_string(),
                        name: name.trim().chars().take(64).collect(),
                        rssi: properties.and_then(|properties| properties.rssi),
                    },
                    peripheral,
                    adapter.clone(),
                ));
            }
        }
        if devices.is_empty() {
            if let Some(error) = lookup_error {
                return Err(error);
            }
        }
        devices.sort_by(|(left, _, _), (right, _, _)| {
            right
                .rssi
                .cmp(&left.rssi)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(devices)
    })
    .await
}

#[cfg(windows)]
async fn recover_connected(
    seen: &mut BTreeMap<PeripheralId, Option<String>>,
    adapter: &Adapter,
) -> Result<(), String> {
    // WinRT can know the name and live link before its GATT service cache
    // is populated. Connect still verifies the control service and both characteristics.
    for (id, name) in windows_discovery::connected_robots().await? {
        adapter.add_peripheral(&id).await.map_err(ble_error)?;
        remember_scan_name(seen.entry(id).or_default(), Some(&name), None);
    }
    Ok(())
}

#[cfg(not(windows))]
async fn recover_connected(
    seen: &mut BTreeMap<PeripheralId, Option<String>>,
    adapter: &Adapter,
) -> Result<(), String> {
    let lookup = adapter
        .retrieve_peripherals(btleplug::api::RetrievePeripheralsOptions {
            identifiers: None,
            services: Some(vec![SERVICE]),
        })
        .await;
    match lookup {
        Ok(devices) => {
            for peripheral in devices {
                seen.entry(peripheral.id()).or_default();
            }
            Ok(())
        }
        Err(btleplug::Error::NotSupported(_)) => Ok(()),
        Err(error) => Err(ble_error(error)),
    }
}

type Notifications = std::pin::Pin<Box<dyn Stream<Item = ValueNotification> + Send>>;

fn is_retryable_connect_error(error: &btleplug::Error) -> bool {
    matches!(
        error,
        btleplug::Error::NotConnected
            | btleplug::Error::DeviceNotFound
            | btleplug::Error::TimedOut(_)
    )
}

async fn connect_peripheral_with_retry(
    peripheral: &Peripheral,
) -> Result<(), String> {
    const MAX_CONNECT_ATTEMPTS: usize = 3;
    for attempt in 1..=MAX_CONNECT_ATTEMPTS {
        match peripheral.connect().await {
            Ok(()) => return Ok(()),
            Err(error) if attempt < MAX_CONNECT_ATTEMPTS && is_retryable_connect_error(&error) => {
                // Bumi advertises sparsely (~10–20s bursts); WinRT's first uncached
                // GATT open can return Unreachable before the next burst arrives.
                let _ = timeout(Duration::from_secs(1), peripheral.disconnect()).await;
                sleep(Duration::from_millis(500)).await;
            }
            Err(error) => return Err(ble_error(error)),
        }
    }
    unreachable!()
}

async fn open_gatt(
    peripheral: &Peripheral,
    lifetime: &mut watch::Receiver<()>,
) -> Result<(Characteristic, WriteType, Option<Notifications>), String> {
    during(lifetime, 35, async {
        connect_peripheral_with_retry(peripheral).await?;
        #[cfg(windows)]
        windows_discovery::enable_duplicate_cccds(peripheral.address().into()).await?;
        peripheral.discover_services().await.map_err(ble_error)?;
        let characteristics = peripheral.characteristics();
        let incompatible = "这个设备未提供 Bumi 控制所需的蓝牙服务。";
        let tx = characteristics
            .iter()
            .find(|characteristic| {
                characteristic.service_uuid == SERVICE && characteristic.uuid == WRITE
            })
            .cloned()
            .ok_or(incompatible)?;
        let rx = characteristics
            .iter()
            .find(|characteristic| {
                characteristic.service_uuid == SERVICE
                    && characteristic.uuid == NOTIFY
                    && characteristic.properties.contains(CharPropFlags::NOTIFY)
            })
            .ok_or(incompatible)?;
        let write_type = if tx.properties.contains(CharPropFlags::WRITE) {
            WriteType::WithResponse
        } else if tx
            .properties
            .contains(CharPropFlags::WRITE_WITHOUT_RESPONSE)
        {
            WriteType::WithoutResponse
        } else {
            return Err(incompatible.into());
        };
        // Install the local receiver before subscribing to the characteristic:
        // some devices notify as soon as GATT subscription succeeds.
        let notifications = peripheral.notifications().await.ok();
        peripheral.subscribe(rx).await.map_err(ble_error)?;
        Ok((tx, write_type, notifications))
    })
    .await
}

async fn connect(
    app: &AppHandle,
    device: Device,
    peripheral: Peripheral,
    adapter: Adapter,
    attempt_id: Option<String>,
    lifetime: &mut watch::Receiver<()>,
) -> Result<(Connection, watch::Receiver<twin::Readings>), String> {
    let events = during(lifetime, 2, adapter.events().map(map_error)).await?;
    let setup = open_gatt(&peripheral, lifetime).await;
    match setup {
        Ok((tx, write_type, notifications)) => {
            let id = uuid::Uuid::new_v4().to_string();
            let link_lost = Arc::new(AtomicBool::new(false));
            let (cancel_link_monitor, cancelled) = watch::channel(());
            let app = app.clone();
            let peripheral_id = peripheral.id();
            let device_id = device.id.clone();
            let connection_id = id.clone();
            let lost = link_lost.clone();
            let (updates, readings) = watch::channel(twin::Readings::default());
            tauri::async_runtime::spawn(async move {
                let monitor = wait_for_link_loss(events, cancelled, peripheral_id);
                tokio::pin!(monitor);
                let disconnected = if let Some(notifications) = notifications {
                    tokio::select! {
                        lost = &mut monitor => lost,
                        () = twin::observe(notifications, updates) => monitor.await,
                    }
                } else {
                    drop(updates);
                    monitor.await
                };
                if disconnected {
                    report_link_loss(&app, &device_id, &connection_id, &lost);
                }
            });
            Ok((
                Connection {
                    device,
                    id,
                    attempt_id,
                    link_lost,
                    cancel_link_monitor,
                    transport: LinkTransport::Ble {
                        peripheral,
                        tx,
                        write_type,
                    },
                    last_motion_write: None,
                    drive_estimate: Default::default(),
                    battery: None,
                    status: None,
                    moving: false,
                    motion_owner: None,
                    locomotion_mode: None,
                    gait_confirmed: false,
                    voice_posture_owner: None,
                    teach_recording: false,
                    teach_actions: watch::Sender::new(Arc::from([])),
                    teach_saved_at: None,
                    audio_files: Vec::new(),
                },
                readings,
            ))
        }
        Err(error) => {
            disconnect(&peripheral).await;
            Err(error)
        }
    }
}

async fn wait_for_link_loss(
    mut events: impl Stream<Item = CentralEvent> + Unpin,
    mut cancelled: watch::Receiver<()>,
    device_id: PeripheralId,
) -> bool {
    loop {
        let event = tokio::select! {
            biased;
            _ = cancelled.changed() => return false,
            event = events.next() => event,
        };
        match event {
            Some(CentralEvent::DeviceDisconnected(id)) if id == device_id => return true,
            Some(CentralEvent::StateUpdate(CentralState::PoweredOff)) | None => return true,
            _ => {}
        }
    }
}

fn report_link_loss(app: &AppHandle, id: &str, connection_id: &str, lost: &AtomicBool) {
    if !lost.swap(true, Ordering::AcqRel) {
        if let Some(control) = app.try_state::<Arc<Control>>() {
            control.robot_camera.lock().unwrap().stop(Some(connection_id));
        }
        let _ = app.emit_to(
            super::LABEL,
            "bumi:disconnected",
            serde_json::json!({ "id": id, "connectionId": connection_id }),
        );
    }
}

impl Connection {
    async fn read_gait_status(
        &mut self,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
        after_mode_write: bool,
        verify_turn: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        let lost = Arc::clone(&self.link_lost);
        let verify = || {
            if lost.load(Ordering::Acquire) {
                return Err("机器人蓝牙连接已断开。".into());
            }
            verify_turn()
        };
        verify()?;
        let mut read = self.send(Command::Status, lifetime, monitor, None).await;
        if retry_gait_status(&read, self.status, after_mode_write) {
            verify()?;
            // Only repeat the read. A mode write can reach the robot before its
            // transition is visible; a fresh Ready reply is not gait confirmation.
            during(lifetime, 1, async {
                sleep(Duration::from_millis(200)).await;
                Ok(())
            })
            .await?;
            verify()?;
            read = self.send(Command::Status, lifetime, monitor, None).await;
        }
        read?;
        verify()
    }

    async fn select_default_walk(
        &mut self,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<(), String> {
        self.read_auto_walk_status(lifetime, false).await?;
        ensure_ready_for_posture(self.status)?;
        if self.status == Some(2) {
            // This is a fresh reply on the current connection. Keep its
            // confirmed gait instead of writing the same mode and losing it
            // if the robot misses the immediate follow-up query.
            self.locomotion_mode = Some(LocomotionMode::Walk);
            self.gait_confirmed = true;
            return Ok(());
        }
        self.send(Command::Walk, lifetime, None, None).await?;
        let status = self.read_auto_walk_status(lifetime, true).await;
        confirm_gait(&mut self.locomotion_mode, &mut self.gait_confirmed, status)
    }

    async fn read_auto_walk_status(
        &mut self,
        lifetime: &mut watch::Receiver<()>,
        after_mode_write: bool,
    ) -> Result<(), String> {
        self.read_gait_status(lifetime, None, after_mode_write, || Ok(()))
            .await?;
        let pending: &[i8] = if after_mode_write { &[1, 3] } else { &[0] };
        timeout(Duration::from_secs(2), async {
            // Read-only polling lets firmware finish starting up or switching
            // from the previous gait without replaying a mode write.
            for _ in 0..3 {
                if !self.status.is_some_and(|status| pending.contains(&status)) {
                    break;
                }
                during(lifetime, 1, async {
                    sleep(Duration::from_millis(350)).await;
                    Ok(())
                })
                .await?;
                self.read_gait_status(lifetime, None, false, || Ok(()))
                    .await?;
            }
            Ok(())
        })
        .await
        .map_err(|_| TIMED_OUT.to_owned())?
    }

    async fn send_voice_action(
        &mut self,
        command: Command,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
        session: watch::Receiver<bool>,
        verify_turn: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        let gait = matches!(command, Command::Walk | Command::Run);
        if needs_voice_status(
            self.moving,
            self.gait_confirmed,
            gait,
            self.voice_posture_owner.as_ref(),
            &session,
        )? {
            self.read_gait_status(lifetime, monitor, false, &verify_turn)
                .await?;
            ensure_ready_for_posture(self.status)?;
        }
        // A new recording, a held key or a focus change during the status query
        // invalidates the old command even when the robot itself is ready.
        verify_turn()?;
        // A timed-out write could have reached the robot. A new turn from this
        // exact capture may check its current status without replaying the write.
        self.voice_posture_owner = Some(session);
        self.send(command, lifetime, monitor, None).await?;
        if gait {
            let status = self
                .read_gait_status(lifetime, monitor, true, &verify_turn)
                .await;
            confirm_gait(&mut self.locomotion_mode, &mut self.gait_confirmed, status)?;
        }
        Ok(())
    }

    async fn send(
        &mut self,
        command: Command,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
        remote_capture_id: Option<u64>,
    ) -> Result<(), String> {
        check_teach_recording(self.teach_recording, &command)?;
        let motion_active = command.motion_active();
        if self.moving && motion_active.is_none() {
            self.write_command(&Command::STOP, lifetime, monitor)
                .await?;
            self.moving = false;
            self.motion_owner = None;
        }
        let selected = prepare_locomotion_mode(&mut self.locomotion_mode, &command)?;
        // Keep the last reported status visible in the UI. A new gait write
        // (even the same gait) or an inconclusive status query needs fresh
        // confirmation before the remote may move again.
        if self.locomotion_mode.is_none() || matches!(command, Command::Status) {
            self.gait_confirmed = false;
        }
        // Bumi persists the recording asynchronously. Give it the documented
        // two seconds before requesting the library, including on older UIs.
        if matches!(command, Command::TeachList) {
            if let Some(saved_at) = self.teach_saved_at {
                let wait = Duration::from_secs(2).saturating_sub(saved_at.elapsed());
                if !wait.is_zero() {
                    during(lifetime, 3, async {
                        sleep(wait).await;
                        Ok(())
                    })
                    .await?;
                }
            }
        }
        let is_query = matches!(
            command,
            Command::Battery | Command::Status | Command::TeachList
        ) || (matches!(command, Command::AudioList)
            && matches!(self.transport, LinkTransport::Wifi { .. }));
        let mut ble_notifications = None;
        let mut wifi_rx = None;
        if is_query {
            match &self.transport {
                LinkTransport::Ble { peripheral, .. } => {
                    ble_notifications =
                        Some(during(lifetime, 2, peripheral.notifications().map(map_error)).await?);
                }
                LinkTransport::Wifi { tcp } => {
                    wifi_rx = Some(tcp.subscribe());
                }
            }
        }
        // A cancelled write may already have reached the robot. Keep disconnect's
        // stop armed until a zero-speed write actually completes.
        if motion_active == Some(true) {
            self.moving = true;
            self.motion_owner = remote_capture_id;
        }
        self.write_command(&command, lifetime, monitor).await?;
        self.locomotion_mode = selected;
        match &command {
            Command::StartTeach => self.teach_recording = true,
            Command::StopTeach => self.teach_recording = false,
            Command::SaveTeach { .. } => {
                self.teach_recording = false;
                self.teach_saved_at = Some(Instant::now());
            }
            Command::DeleteTeach { id } => {
                self.teach_actions.send_if_modified(|actions| {
                    let retained: Arc<[TeachAction]> = actions
                        .iter()
                        .filter(|item| item.id != *id)
                        .cloned()
                        .collect();
                    let changed = retained.len() != actions.len();
                    if changed {
                        *actions = retained;
                    }
                    changed
                });
            }
            Command::DeleteAudio { filename } => {
                let target = filename.trim();
                self.audio_files.retain(|item| item != target);
            }
            _ => {}
        }
        if motion_active == Some(false) {
            self.moving = false;
            self.motion_owner = None;
        }

        if let Some(notifications) = &mut ble_notifications {
            if matches!(command, Command::TeachList) {
                let actions = query_teach_list(notifications, lifetime).await?;
                self.teach_actions.send_replace(actions.into());
            } else {
                match query_reading(notifications, &command, lifetime).await? {
                    Reading::Battery(percent) => self.battery = Some(percent),
                    Reading::Status(status) => {
                        self.status = Some(status);
                        self.gait_confirmed = matches!(
                            (self.locomotion_mode, status),
                            (Some(LocomotionMode::Walk), 2) | (Some(LocomotionMode::Run), 3)
                        );
                    }
                }
            }
        } else if let Some(rx) = wifi_rx {
            if matches!(command, Command::TeachList) {
                let actions = wifi::TcpLink::query_teach_list(rx, lifetime).await?;
                self.teach_actions.send_replace(actions.into());
            } else if matches!(command, Command::AudioList) {
                let files = wifi::TcpLink::query_audio_list(rx, lifetime).await?;
                self.audio_files = files;
            } else {
                match wifi::TcpLink::query_reading(rx, &command, lifetime).await? {
                    Reading::Battery(percent) => self.battery = Some(percent),
                    Reading::Status(status) => {
                        self.status = Some(status);
                        self.gait_confirmed = matches!(
                            (self.locomotion_mode, status),
                            (Some(LocomotionMode::Walk), 2) | (Some(LocomotionMode::Run), 3)
                        );
                    }
                }
            }
        }
        Ok(())
    }

    async fn write_command(
        &mut self,
        command: &Command,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
    ) -> Result<(), String> {
        match &self.transport {
            LinkTransport::Ble {
                peripheral,
                tx,
                write_type,
            } => {
                let ble_frame = protocol::frame(command.clone())?;
                let peripheral = peripheral.clone();
                let tx = tx.clone();
                let write_type = *write_type;
                self.write_ble_frame(&peripheral, &tx, write_type, &ble_frame, lifetime, monitor)
                    .await
            }
            LinkTransport::Wifi { tcp } => {
                let result = tcp.send_command(command, lifetime, monitor).await;
                if let Err(error) = result {
                    if matches!(command, Command::Move { .. }) {
                        *self.drive_estimate.lock().unwrap() = Default::default();
                    }
                    return Err(error);
                }
                if matches!(command, Command::Move { .. }) {
                    if let Ok(ble_frame) = protocol::frame(command.clone()) {
                        self.drive_estimate
                            .lock()
                            .unwrap()
                            .written(&ble_frame, Instant::now());
                    }
                }
                Ok(())
            }
        }
    }

    async fn write_ble_frame(
        &mut self,
        peripheral: &Peripheral,
        tx: &Characteristic,
        write_type: WriteType,
        frame: &[u8],
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
    ) -> Result<(), String> {
        for chunk in frame.chunks(20) {
            if self.link_lost.load(Ordering::Acquire) {
                return Err("Bumi 蓝牙连接已中断，请重新连接。".into());
            }
            let result = during(
                lifetime,
                3,
                peripheral.write(tx, chunk, write_type).map(map_error),
            )
            .await;
            if let Err(error) = result {
                if matches!(frame, [_, _, _, 0x13, _, _, _, _]) {
                    // A failed or cancelled write can have reached the robot.
                    // Invalidate the baseline instead of integrating through it.
                    *self.drive_estimate.lock().unwrap() = Default::default();
                }
                return Err(error);
            }
            if frame.len() > 20 && matches!(write_type, WriteType::WithoutResponse) {
                sleep(Duration::from_millis(15)).await;
            }
        }
        if self.link_lost.load(Ordering::Acquire) {
            return Err("Bumi 蓝牙连接已中断，指令执行结果未知。".into());
        }
        self.drive_estimate
            .lock()
            .unwrap()
            .written(frame, Instant::now());
        if let Some(app) = monitor {
            let mut description = protocol::describe_write(frame);
            if let [_, _, _, 0x13, vx, yaw, vy, _] = frame {
                let now = Instant::now();
                if let Some(previous) = self.last_motion_write {
                    description.summary.push_str(&format!(
                        " · 间隔 {} ms",
                        now.duration_since(previous).as_millis()
                    ));
                }
                self.last_motion_write = (*vx != 0 || *yaw != 0 || *vy != 0).then_some(now);
            }
            emit_frame(app, "tx", frame, description);
        }
        Ok(())
    }
}

async fn disconnect(peripheral: &Peripheral) {
    if !matches!(
        timeout(Duration::from_secs(3), peripheral.disconnect()).await,
        Ok(Ok(()))
    ) {
        eprintln!("Bumi: Bluetooth disconnect did not complete");
    }
}

#[cfg(test)]
#[path = "bluetooth/tests.rs"]
mod tests;
