use super::protocol::{self, Reading, TeachListAssembler, NOTIFY, SERVICE, WRITE};
use super::wifi;
use super::wifi_protocol::{
    self, RobotIpAssembler, WifiConfigState, WifiRobotDevice, UDP_DISCOVERY_PORT,
};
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
use std::future::Future;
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

type Adapters = Shared<futures_util::future::BoxFuture<'static, Result<Vec<Adapter>, String>>>;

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

impl Bluetooth {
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
            Request::BeginClassroom { .. }
            | Request::ClassroomStep { .. }
            | Request::ClassroomStop { .. }
            | Request::EndClassroom { .. } => return Err("课堂任务需要独立的控制会话。".into()),
            Request::Guide { .. } => return Err("导航步进需先验证当前遥控会话。".into()),
            Request::InterpretWalk(_) => return Err("行走指令由独立的识别通道解析。".into()),
            Request::LocateVision(_) => return Err("视觉定位请求已由独立通道处理。".into()),
            Request::Status => {
                if self.wifi_info.is_none() {
                    self.wifi_info = Some(wifi::current_wifi_info());
                }
            }
            Request::WifiInfo => {
                self.wifi_info = Some(wifi::current_wifi_info());
            }
            Request::WifiScan { timeout_secs, .. }
                if !self
                    .connection
                    .as_ref()
                    .is_some_and(|c| matches!(c.transport, LinkTransport::Wifi { .. })) =>
            {
                let seconds = u64::from(timeout_secs.unwrap_or(6).clamp(2, 20));
                self.wifi_devices =
                    wifi::scan_udp_robots(Duration::from_secs(seconds), None, &mut lifetime)
                        .await?;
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
                let device_name = name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| {
                        self.wifi_devices
                            .iter()
                            .find(|d| d.perception_ip == ipv4.to_string())
                            .map(|d| d.name.clone())
                    })
                    .unwrap_or_else(|| format!("Bumi ({ipv4})"));
                self.connect_wifi_tcp(app, ipv4, device_name, attempt_id, owner, &mut lifetime)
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
                let (ipv4, resolved_name) = provision_wifi_over_ble(
                    &device,
                    &peripheral,
                    ssid_trimmed,
                    &password,
                    effective_psk.as_deref(),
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
                self.connect_wifi_tcp(app, ipv4, final_name, attempt_id, owner, &mut lifetime)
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
            Request::Disconnect => self.disconnect().await,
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
                if let Some(session) = voice_session {
                    connection
                        .send_voice_action(command, &mut lifetime, monitor, session, verify_remote)
                        .await?;
                } else {
                    if command.motion_active().is_none()
                        && !matches!(
                            command,
                            Command::Status
                                | Command::Battery
                                | Command::TeachList
                                | Command::Volume { .. }
                                | Command::Speak { .. }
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
            remote_background_version: Some(1),
            remote_voice_command_version: Some(1),
            remote_voice_gestures: Some(true),
            remote_voice_continue: Some(true),
            remote_voice_step_directions: Some(true),
            vision_version: Some(2),
            scene_vision_version: Some(1),
            scene_confidence_version: Some(1),
            scene_walk_path_version: Some(1),
            automatic_walk_clearance_version: Some(1),
            walk_floor_scale_version: Some(1),
            scene_inspection_version: Some(1),
            search_view_version: Some(1),
            walk_continue_version: Some(1),
            single_frame_route_version: Some(1),
            single_frame_estimated_step_version: Some(1),
            single_frame_directions_version: Some(1),
            single_frame_pulse_directions_version: Some(1),
            scene_spoken_choice: Some(true),
            classroom_pulse_version: Some(1),
            teach_version: Some(1),
            wifi_control_version: Some(1),
            transport: self.connection.as_ref().map(Connection::transport_kind),
            wifi_ip: self.connection.as_ref().and_then(Connection::wifi_ip),
            wifi_info: self.wifi_info.clone(),
            wifi_devices: self.wifi_devices.clone(),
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
        // Keep the pending macOS central initialization across timeouts. It owns
        // a CoreBluetooth thread and may be waiting for system Bluetooth consent.
        let pending = self.adapters.get_or_insert_with(|| {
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
            self.adapters = None;
        }
        result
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
                remote_motion_command(motion),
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

pub(super) fn remote_motion_command(motion: Motion) -> Command {
    let axis = Command::REMOTE_AXIS_MAX;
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

async fn scan_once(
    adapter: &Adapter,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Vec<(Device, Peripheral, Adapter)>, String> {
    let mut events = during(lifetime, 3, adapter.events().map(map_error)).await?;
    let discovered = during(lifetime, SCAN_WINDOW_SECONDS + 10, async {
        adapter
            .start_scan(ScanFilter::default())
            .await
            .map_err(ble_error)?;
        let deadline = sleep(Duration::from_secs(SCAN_WINDOW_SECONDS));
        tokio::pin!(deadline);
        let mut seen = BTreeMap::<PeripheralId, Option<String>>::new();
        loop {
            let event = tokio::select! {
                biased;
                _ = &mut deadline => break,
                event = events.next() => event
            };
            match event {
                Some(
                    CentralEvent::DeviceDiscovered(id)
                    | CentralEvent::DeviceUpdated(id)
                    | CentralEvent::RssiUpdate { id, .. }
                    | CentralEvent::ServicesAdvertisement { id, .. },
                ) => {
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

async fn open_gatt(
    peripheral: &Peripheral,
    lifetime: &mut watch::Receiver<()>,
) -> Result<(Characteristic, WriteType, Option<Notifications>), String> {
    during(lifetime, 18, async {
        peripheral.connect().await.map_err(ble_error)?;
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
        let _ = app.emit_to(
            super::LABEL,
            "bumi:disconnected",
            serde_json::json!({ "id": id, "connectionId": connection_id }),
        );
    }
}

fn check_teach_recording(recording: bool, command: &Command) -> Result<(), &'static str> {
    if !recording {
        return Ok(());
    }
    if matches!(
        command,
        Command::StopTeach | Command::SaveTeach { .. } | Command::Battery | Command::Status
    ) || command.motion_active() == Some(false)
    {
        return Ok(());
    }
    Err("正在示教录制中，请先停止录制。")
}

// A mode-changing write may reach the robot even if it times out. Drop the old
// selection before writing and commit the returned mode only on success.
fn prepare_locomotion_mode(
    current: &mut Option<LocomotionMode>,
    command: &Command,
) -> Result<Option<LocomotionMode>, &'static str> {
    let selected = match command {
        Command::Walk => Some(LocomotionMode::Walk),
        Command::Run => Some(LocomotionMode::Run),
        Command::Dance
        | Command::Wave
        | Command::Handshake
        | Command::Cheer
        | Command::StandUp
        | Command::StandToFall
        | Command::StartTeach
        | Command::StopTeach
        | Command::SaveTeach { .. }
        | Command::PlayTeach { .. } => None,
        _ if current.is_none() && command.motion_active() == Some(true) => {
            return Err("请先进入行走模式或全身行走模式，再控制移动。");
        }
        _ => return Ok(*current),
    };
    *current = None;
    Ok(selected)
}

fn needs_voice_status(
    moving: bool,
    confirmed: bool,
    selecting_gait: bool,
    previous: Option<&watch::Receiver<bool>>,
    session: &watch::Receiver<bool>,
) -> Result<bool, &'static str> {
    if moving {
        return Err("请等机器人停止移动后再说指令。");
    }
    if confirmed {
        return Ok(false);
    }
    if selecting_gait || previous.is_some_and(|capture| capture.same_channel(session)) {
        return Ok(true);
    }
    Err("请先确认 Bumi 已进入所选步态，再开启遥控。")
}

fn ensure_ready_for_posture(status: Option<i8>) -> Result<(), String> {
    match status {
        Some(1..=3) => Ok(()),
        Some(code) => Err(format!(
            "机器人当前状态码为 {code}。请等机器人站稳并进入准备或行走状态后重试。"
        )),
        None => Err("未能确认机器人当前状态，请稍后再说指令。".into()),
    }
}

fn confirm_gait(
    mode: &mut Option<LocomotionMode>,
    confirmed: &mut bool,
    status_result: Result<(), String>,
) -> Result<(), String> {
    let result = status_result.and_then(|_| {
        if *confirmed {
            Ok(())
        } else {
            Err("机器人还未确认所选步态。请等机器人站稳后重新选择步态。".into())
        }
    });
    if result.is_err() {
        *mode = None;
        *confirmed = false;
    }
    result
}

fn retry_gait_status(
    read: &Result<(), String>,
    status: Option<i8>,
    after_mode_write: bool,
) -> bool {
    match read {
        Ok(()) => after_mode_write && status == Some(1),
        Err(reason) => reason != CLOSED && reason != PERMISSION,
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
        self.read_gait_status(lifetime, None, false, || Ok(()))
            .await?;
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
        let status = self.read_gait_status(lifetime, None, true, || Ok(())).await;
        confirm_gait(&mut self.locomotion_mode, &mut self.gait_confirmed, status)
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
        );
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
        let ble_frame = protocol::frame(command.clone())?;
        match &self.transport {
            LinkTransport::Ble {
                peripheral,
                tx,
                write_type,
            } => {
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
                self.drive_estimate
                    .lock()
                    .unwrap()
                    .written(&ble_frame, Instant::now());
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

async fn write_raw_ble_frame(
    peripheral: &Peripheral,
    tx: &Characteristic,
    write_type: WriteType,
    frame: &[u8],
    lifetime: &mut watch::Receiver<()>,
) -> Result<(), String> {
    for chunk in frame.chunks(20) {
        during(
            lifetime,
            3,
            peripheral.write(tx, chunk, write_type).map(map_error),
        )
        .await?;
        if frame.len() > 20 && matches!(write_type, WriteType::WithoutResponse) {
            sleep(Duration::from_millis(15)).await;
        }
    }
    Ok(())
}

/// BLE Wi-Fi provisioning (`WIFI_CONNECT` 0x1D) followed by concurrent
/// BLE `NET_RESULT`/`ROBOT_IP_RESULT` and passive UDP 9090 discovery.
async fn provision_wifi_over_ble(
    device: &Device,
    peripheral: &Peripheral,
    ssid: &str,
    password: &str,
    ble_psk: Option<&str>,
    lifetime: &mut watch::Receiver<()>,
) -> Result<(std::net::Ipv4Addr, Option<String>), String> {
    let wifi_frame = wifi_protocol::build_ble_wifi_connect_frame(ssid, password, ble_psk)?;
    let (tx, write_type, mut ble_notifications) = open_gatt(peripheral, lifetime).await?;

    // On Windows, explicitly enable Notify CCCD through WinRT in parallel so
    // BLE NET_RESULT / ROBOT_IP_RESULT replies arrive even when btleplug chose Indicate.
    #[cfg(windows)]
    let (mut winrt_rx, winrt_handle) =
        windows_discovery::spawn_notify_listener(peripheral.address().into(), SERVICE, NOTIFY);
    #[cfg(not(windows))]
    let (_winrt_tx, mut winrt_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();

    let write_res =
        write_raw_ble_frame(peripheral, &tx, write_type, &wifi_frame, lifetime).await;
    if let Err(error) = write_res {
        #[cfg(windows)]
        winrt_handle.stop().await;
        disconnect(peripheral).await;
        return Err(format!("通过蓝牙下发 Wi-Fi 凭据失败：{error}"));
    }

    let mut udp_life = lifetime.clone();
    let expected_name = device.name.clone();
    let udp_wait = wifi::wait_for_udp_robot(
        UDP_DISCOVERY_PORT,
        Some(&expected_name),
        Duration::from_secs(30),
        &mut udp_life,
    );
    tokio::pin!(udp_wait);

    let poll_frame = wifi_protocol::build_ble_get_net_result_frame();
    let mut poll_timer = tokio::time::interval(Duration::from_secs(4));
    poll_timer.tick().await; // skip immediate tick; let robot process WIFI_CONNECT first

    let overall_deadline = sleep(Duration::from_secs(30));
    tokio::pin!(overall_deadline);

    let mut ip_assembler = RobotIpAssembler::default();
    let mut last_net_state: Option<WifiConfigState> = None;
    let mut resolved: Option<(std::net::Ipv4Addr, Option<String>)> = None;
    let mut cancelled = false;

    loop {
        let handle_ble_bytes = |bytes: &[u8],
                                ip_asm: &mut RobotIpAssembler,
                                last_state: &mut Option<WifiConfigState>|
         -> Option<std::net::Ipv4Addr> {
            if let Some(state) = wifi_protocol::parse_ble_net_result(bytes) {
                *last_state = Some(state);
            }
            if let Some(Ok(ip)) = ip_asm.push(bytes, Instant::now()) {
                return Some(ip);
            }
            None
        };

        tokio::select! {
            biased;
            _ = lifetime.changed() => {
                cancelled = true;
                break;
            }
            udp_res = &mut udp_wait => {
                if let Ok(Some(found)) = udp_res {
                    if let Ok(ip) = found.perception_ip.parse::<std::net::Ipv4Addr>() {
                        resolved = Some((ip, Some(found.name)));
                        break;
                    }
                }
            }
            Some(bytes) = winrt_rx.recv() => {
                if let Some(ip) = handle_ble_bytes(&bytes, &mut ip_assembler, &mut last_net_state) {
                    resolved = Some((ip, None));
                    break;
                }
            }
            ble_msg = async {
                match ble_notifications.as_mut() {
                    Some(stream) => stream.next().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(value) = ble_msg {
                    if value.uuid == NOTIFY {
                        if let Some(ip) = handle_ble_bytes(&value.value, &mut ip_assembler, &mut last_net_state) {
                            resolved = Some((ip, None));
                            break;
                        }
                    }
                }
            }
            _ = poll_timer.tick() => {
                let _ = timeout(
                    Duration::from_secs(2),
                    peripheral.write(&tx, &poll_frame, write_type),
                )
                .await;
            }
            _ = &mut overall_deadline => break,
        }
    }

    #[cfg(windows)]
    winrt_handle.stop().await;
    disconnect(peripheral).await;

    if cancelled {
        return Err("已取消配网连接。".into());
    }
    if let Some(result) = resolved {
        return Ok(result);
    }
    let state_hint = match last_net_state {
        Some(state) => format!("（机器人最后上报状态：{}）", state.label()),
        None => String::new(),
    };
    Err(format!(
        "已通过蓝牙向 {} 下发 Wi-Fi 凭据{state_hint}，但 30 秒内未获取到机器人局域网 IP。请确认密码正确、电脑与机器人处于同一 2.4GHz 路由器下，并允许 UDP 9090 入站，随后可点「扫描局域网」直接连接。",
        device.name
    ))
}

async fn disconnect(peripheral: &Peripheral) {
    if !matches!(
        timeout(Duration::from_secs(3), peripheral.disconnect()).await,
        Ok(Ok(()))
    ) {
        eprintln!("Bumi: Bluetooth disconnect did not complete");
    }
}

const TIMED_OUT: &str = "蓝牙操作超时，请检查机器人和系统蓝牙状态。";

async fn query_reading(
    mut notifications: impl Stream<Item = ValueNotification> + Unpin,
    command: &Command,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Reading, String> {
    let mut received_notification = false;
    let mut invalid_battery = None;
    let result = during(lifetime, 4, async {
        while let Some(value) = notifications.next().await {
            if value.uuid != NOTIFY {
                continue;
            }
            received_notification = true;
            if let Some(reading) = protocol::reading(&value.value).filter(|r| r.matches(command)) {
                return Ok(reading);
            }
            if matches!(command, Command::Battery)
                && matches!(value.value.as_slice(), [0x55, 0xaa, _, 0x26, ..])
            {
                invalid_battery = Some(protocol::describe(&value.value).summary);
            }
        }
        Err("Bumi 蓝牙连接已中断。".into())
    })
    .await;
    match result {
        Err(error) if error == TIMED_OUT => {
            let query = if matches!(command, Command::Battery) {
                "电量"
            } else {
                "状态"
            };
            Err(if let Some(reason) = invalid_battery {
                format!("电量查询未取得有效读数：{reason}。")
            } else if received_notification {
                format!("已收到蓝牙通知，但 4 秒内未识别到有效的{query}回包。可开启监听后再查，查看收到的原始帧。")
            } else {
                format!("已发送{query}查询，4 秒内未收到 Bumi 的蓝牙通知。")
            })
        }
        other => other,
    }
}

async fn query_teach_list(
    mut notifications: impl Stream<Item = ValueNotification> + Unpin,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Vec<TeachAction>, String> {
    let mut received_notification = false;
    let mut received_teach_fragment = false;
    let mut assembler = TeachListAssembler::default();
    let result = during(lifetime, 6, async {
        while let Some(value) = notifications.next().await {
            if value.uuid != NOTIFY {
                continue;
            }
            received_notification = true;
            if matches!(value.value.as_slice(), [0x55, 0xaa, _, 0x23, ..]) {
                received_teach_fragment = true;
            }
            if let Some(list) = assembler.push(&value.value, Instant::now()) {
                return list;
            }
        }
        Err("Bumi 蓝牙连接已中断。".into())
    })
    .await;
    match result {
        Err(error) if error == TIMED_OUT => Err(if received_teach_fragment {
            "已收到部分示教动作列表分片，但未在 6 秒内收齐。请重试或开启蓝牙消息监听排查。".into()
        } else if received_notification {
            "已收到蓝牙通知，但 6 秒内未收到示教动作列表回包（0x23）。可开启监听查看原始帧。".into()
        } else {
            "已发送动作库查询，6 秒内未收到 Bumi 的蓝牙通知。".into()
        }),
        other => other,
    }
}

async fn during<T>(
    lifetime: &mut watch::Receiver<()>,
    seconds: u64,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::select! {
        biased;
        _ = lifetime.changed() => Err(CLOSED.into()),
        result = timeout(Duration::from_secs(seconds), work) => result.map_err(|_| TIMED_OUT.to_owned())?,
    }
}

fn map_error<T>(result: btleplug::Result<T>) -> Result<T, String> {
    result.map_err(ble_error)
}

fn ble_error(error: btleplug::Error) -> String {
    if matches!(error, btleplug::Error::PermissionDenied) || permission_denied() {
        PERMISSION.into()
    } else {
        format!("蓝牙操作失败（{error}）")
    }
}

fn permission_denied() -> bool {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn keepwork_voice_bluetooth_denied() -> bool;
        }
        // The desktop already links this CoreBluetooth authorization check.
        unsafe { keepwork_voice_bluetooth_denied() }
    }
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(test)]
mod tests {
    use super::{prepare_locomotion_mode, supported_name, Command, LocomotionMode};

    #[test]
    fn only_the_session_that_sent_the_posture_can_use_a_fresh_ready_status() {
        use super::{ensure_ready_for_posture, needs_voice_status};
        let (_first, first) = tokio::sync::watch::channel(false);
        let (_new, new) = tokio::sync::watch::channel(false);
        assert_eq!(
            needs_voice_status(false, true, false, None, &first),
            Ok(false)
        );
        assert_eq!(
            needs_voice_status(false, false, false, Some(&first), &first),
            Ok(true)
        );
        assert!(needs_voice_status(true, true, false, Some(&first), &first).is_err());
        assert!(needs_voice_status(false, false, false, None, &first).is_err());
        assert!(needs_voice_status(false, false, false, Some(&first), &new).is_err());
        for code in [1, 2, 3] {
            assert!(ensure_ready_for_posture(Some(code)).is_ok());
        }
        for status in [None, Some(0), Some(26), Some(30), Some(99)] {
            assert!(ensure_ready_for_posture(status).is_err());
        }
    }

    #[test]
    fn first_spoken_gait_requires_fresh_ready_status_and_no_motion() {
        use super::needs_voice_status;
        let (_tx, session) = tokio::sync::watch::channel(false);
        assert_eq!(
            needs_voice_status(false, false, true, None, &session),
            Ok(true)
        );
        assert!(needs_voice_status(true, false, true, None, &session).is_err());
    }

    #[test]
    fn gait_status_rechecks_transitions_and_failed_reads_without_confirming_cached_status() {
        use super::{confirm_gait, retry_gait_status, CLOSED, PERMISSION, TIMED_OUT};

        // A timeout can leave an old Walk status visible in the snapshot.
        assert!(retry_gait_status(&Err(TIMED_OUT.into()), Some(2), false));
        assert!(!retry_gait_status(&Ok(()), Some(1), false));
        assert!(retry_gait_status(&Ok(()), Some(1), true));
        for code in [0, 2, 3, 26, 30, -1] {
            assert!(!retry_gait_status(&Ok(()), Some(code), true));
        }
        assert!(!retry_gait_status(&Ok(()), None, true));
        for error in [CLOSED, PERMISSION] {
            assert!(!retry_gait_status(&Err(error.into()), Some(1), true));
        }
        let mut mode = Some(LocomotionMode::Walk);
        let mut confirmed = false;
        assert!(confirm_gait(&mut mode, &mut confirmed, Err(TIMED_OUT.into())).is_err());
        assert_eq!(mode, None);
        assert!(!confirmed);
    }

    #[test]
    fn unconfirmed_spoken_gait_allows_another_utterance_but_never_a_step() {
        use super::{confirm_gait, needs_voice_status};
        let (_tx, session) = tokio::sync::watch::channel(false);
        for (matched, status) in [
            (false, Ok(())),
            (false, Err("读取超时".to_owned())),
            (true, Err("会话已失效".to_owned())),
        ] {
            let mut mode = Some(LocomotionMode::Run);
            let mut confirmed = matched;
            assert!(confirm_gait(&mut mode, &mut confirmed, status).is_err());
            assert!(!confirmed);
            assert_eq!(mode, None);
            assert!(prepare_locomotion_mode(
                &mut mode,
                &Command::Move {
                    vx: 40,
                    vy: 0,
                    vyaw: 0
                }
            )
            .is_err());
            assert_eq!(
                needs_voice_status(false, confirmed, false, Some(&session), &session),
                Ok(true)
            );
        }
        let mut mode = Some(LocomotionMode::Walk);
        let mut confirmed = true;
        assert!(confirm_gait(&mut mode, &mut confirmed, Ok(())).is_ok());
        assert_eq!(mode, Some(LocomotionMode::Walk));
        assert!(confirmed);
    }

    #[tokio::test(start_paused = true)]
    async fn battery_query_distinguishes_silence_other_notifications_and_invalid_readings() {
        use super::{query_reading, Reading, ValueNotification, NOTIFY, SERVICE};
        use futures_util::{stream, StreamExt};

        let status = vec![0x55, 0xaa, 6, 0x51, 2, 6];
        let invalid = vec![0x55, 0xaa, 6, 0x26, 255, 6];
        let extended = vec![0x55, 0xaa, 7, 0x26, 83, 42, 7];
        let (_owner, mut lifetime) = tokio::sync::watch::channel(());
        for (frames, expected) in [
            (vec![], Err("未收到 Bumi 的蓝牙通知")),
            (vec![status.clone()], Err("已收到蓝牙通知")),
            (vec![invalid.clone(), status.clone()], Err("255 超出")),
            (vec![status, invalid, extended], Ok(Reading::Battery(83))),
        ] {
            let notifications = stream::iter(frames.into_iter().map(|value| ValueNotification {
                uuid: NOTIFY,
                service_uuid: SERVICE,
                value,
            }))
            .chain(stream::pending());
            let result = query_reading(notifications, &Command::Battery, &mut lifetime).await;
            match expected {
                Ok(reading) => assert_eq!(result, Ok(reading)),
                Err(message) => assert!(result.unwrap_err().contains(message)),
            }
        }
    }

    #[tokio::test]
    async fn cancel_interrupts_a_pending_bluetooth_operation() {
        use super::super::ConnectionAttempts;
        use futures_util::FutureExt;

        let mut attempts = ConnectionAttempts::default();
        let mut lifetime = attempts.start("scanning").unwrap();
        let work = super::during(
            &mut lifetime,
            20,
            std::future::pending::<Result<(), String>>(),
        );
        tokio::pin!(work);
        assert!(work.as_mut().now_or_never().is_none());
        attempts.cancel("scanning");
        assert!(work.await.is_err());
    }

    #[tokio::test]
    async fn disconnect_latches_for_the_selected_robot_even_if_it_reconnects() {
        use super::{wait_for_link_loss, CentralEvent, PeripheralId};
        use futures_util::{stream, FutureExt, StreamExt};
        #[cfg(target_os = "macos")]
        fn id(value: u8) -> PeripheralId {
            uuid::Uuid::from_bytes([value; 16]).into()
        }
        #[cfg(windows)]
        fn id(value: u8) -> PeripheralId {
            btleplug::api::BDAddr::from([value; 6]).into()
        }
        let selected = id(1);
        let (cancel, rx) = tokio::sync::watch::channel(());
        let other =
            stream::iter([CentralEvent::DeviceDisconnected(id(2))]).chain(stream::pending());
        assert!(wait_for_link_loss(other, rx.clone(), selected.clone())
            .now_or_never()
            .is_none());
        let reconnected = [
            CentralEvent::DeviceDisconnected(selected.clone()),
            CentralEvent::DeviceConnected(selected.clone()),
        ];
        let same_robot = stream::iter(reconnected).chain(stream::pending());
        assert_eq!(
            wait_for_link_loss(same_robot, rx.clone(), selected.clone()).now_or_never(),
            Some(true)
        );
        assert!(wait_for_link_loss(stream::empty(), rx.clone(), selected.clone()).await);
        drop(cancel);
        assert!(!wait_for_link_loss(stream::empty(), rx, selected).await);
    }

    #[test]
    fn movement_requires_a_successfully_written_gait_and_stop_is_always_available() {
        let mut mode = None;
        let forward = Command::Move {
            vx: 40,
            vyaw: 0,
            vy: 0,
        };
        let left = Command::Move {
            vx: 0,
            vyaw: 0,
            vy: 40,
        };
        let right = Command::Move {
            vx: 0,
            vyaw: 0,
            vy: -40,
        };
        let stop = Command::STOP;
        assert!(prepare_locomotion_mode(&mut mode, &forward).is_err());
        assert!(prepare_locomotion_mode(&mut mode, &left).is_err());
        assert!(prepare_locomotion_mode(&mut mode, &right).is_err());
        assert_eq!(prepare_locomotion_mode(&mut mode, &stop), Ok(None));

        for (command, gait) in [
            (Command::Walk, LocomotionMode::Walk),
            (Command::Run, LocomotionMode::Run),
            (Command::Walk, LocomotionMode::Walk),
        ] {
            let selected = prepare_locomotion_mode(&mut mode, &command).unwrap();
            assert_eq!(mode, None);
            assert!(prepare_locomotion_mode(&mut mode, &forward).is_err());
            mode = selected;
            assert_eq!(mode, Some(gait));
            for command in [&forward, &left, &right, &stop, &Command::Status] {
                assert_eq!(prepare_locomotion_mode(&mut mode, command), Ok(Some(gait)));
                assert_eq!(mode, Some(gait));
            }
        }
        for action in [
            Command::Dance,
            Command::Wave,
            Command::Handshake,
            Command::Cheer,
            Command::StandUp,
            Command::StandToFall,
            Command::StartTeach,
            Command::StopTeach,
            Command::SaveTeach {
                name: "挥臂".into(),
            },
            Command::PlayTeach { id: 1 },
        ] {
            mode = Some(LocomotionMode::Run);
            assert_eq!(prepare_locomotion_mode(&mut mode, &action), Ok(None));
            assert_eq!(mode, None);
            assert!(prepare_locomotion_mode(&mut mode, &forward).is_err());
        }
        mode = Some(LocomotionMode::Walk);
        assert_eq!(
            prepare_locomotion_mode(&mut mode, &Command::TeachList),
            Ok(Some(LocomotionMode::Walk))
        );
        assert_eq!(
            prepare_locomotion_mode(&mut mode, &Command::DeleteTeach { id: 1 }),
            Ok(Some(LocomotionMode::Walk))
        );
    }

    #[test]
    fn teach_recording_blocks_motion_and_actions_until_stopped() {
        use super::check_teach_recording;

        assert!(check_teach_recording(true, &Command::StopTeach).is_ok());
        assert!(check_teach_recording(
            true,
            &Command::SaveTeach {
                name: "摆臂".into(),
            }
        )
        .is_ok());
        assert!(check_teach_recording(true, &Command::STOP).is_ok());
        assert!(check_teach_recording(true, &Command::Battery).is_ok());
        for blocked in [
            Command::Walk,
            Command::Run,
            Command::Wave,
            Command::StartTeach,
            Command::TeachList,
            Command::PlayTeach { id: 1 },
            Command::DeleteTeach { id: 1 },
            Command::Move {
                vx: 40,
                vyaw: 0,
                vy: 0,
            },
        ] {
            assert!(check_teach_recording(true, &blocked).is_err());
            assert!(check_teach_recording(false, &blocked).is_ok());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn teach_list_query_reassembles_fragments_and_reports_timeouts() {
        use super::{query_teach_list, TeachAction, ValueNotification, NOTIFY, SERVICE};
        use futures_util::{stream, StreamExt};

        fn frame(index: u8, total: u8, chunk: &[u8]) -> ValueNotification {
            let len = (chunk.len() + 7) as u8;
            let mut value = vec![0x55, 0xaa, len, 0x23, index, total];
            value.extend_from_slice(chunk);
            value.push(len);
            ValueNotification {
                uuid: NOTIFY,
                service_uuid: SERVICE,
                value,
            }
        }

        let payload = r#"{"cmd":"teach_list","data":{"1":{"teach_id":1,"teach_name":"招手","teach_duration":6}}}"#.as_bytes();
        let split = payload.len() / 2;
        let (_owner, mut lifetime) = tokio::sync::watch::channel(());
        let good = stream::iter([
            ValueNotification {
                uuid: NOTIFY,
                service_uuid: SERVICE,
                value: vec![0x55, 0xaa, 6, 0x51, 1, 6],
            },
            frame(0, 2, &payload[..split]),
            frame(1, 2, &payload[split..]),
        ])
        .chain(stream::pending());
        assert_eq!(
            query_teach_list(good, &mut lifetime).await.unwrap(),
            vec![TeachAction {
                id: 1,
                name: "招手".into(),
                duration: Some(6),
                time: None,
            }]
        );

        let partial = stream::iter([frame(0, 2, &payload[..split])]).chain(stream::pending());
        assert!(query_teach_list(partial, &mut lifetime)
            .await
            .unwrap_err()
            .contains("部分示教动作列表分片"));

        let silent = stream::pending::<ValueNotification>();
        assert!(query_teach_list(silent, &mut lifetime)
            .await
            .unwrap_err()
            .contains("未收到 Bumi 的蓝牙通知"));
    }

    #[tokio::test(start_paused = true)]
    async fn adapter_initialization_can_outlast_eight_seconds_and_recover_from_an_os_error() {
        use super::*;

        let (_owner, mut lifetime) = watch::channel(());
        let mut bluetooth = Bluetooth::default();
        bluetooth.adapters = Some(
            async {
                sleep(Duration::from_secs(12)).await;
                Err("initialization failed".to_owned())
            }
            .boxed()
            .shared(),
        );
        assert_eq!(
            bluetooth.adapter(&mut lifetime).await.unwrap_err(),
            "initialization failed"
        );
        assert!(bluetooth.adapters.is_none());
    }

    #[tokio::test]
    #[ignore = "requires exactly one nearby Bumi robot and system Bluetooth access"]
    async fn live_bumi_first_connection() {
        use super::*;

        let (_owner, mut lifetime) = watch::channel(());
        let mut bluetooth = Bluetooth::default();
        let adapter = bluetooth.adapter(&mut lifetime).await.unwrap();
        let devices = scan(adapter, &mut lifetime).await.unwrap();
        assert_eq!(devices.len(), 1, "expected exactly one Bumi");
        let (device, peripheral, _) = devices.into_iter().next().unwrap();
        // Confirm a working GATT session without selecting a gait or moving the robot.
        let result: Result<Reading, String> = async {
            let (tx, write_type, notifications) = open_gatt(&peripheral, &mut lifetime).await?;
            let notifications = notifications.ok_or("no notification stream")?;
            let frame = protocol::frame(Command::Battery)?;
            during(
                &mut lifetime,
                3,
                peripheral.write(&tx, &frame, write_type).map(map_error),
            )
            .await?;
            query_reading(notifications, &Command::Battery, &mut lifetime).await
        }
        .await;
        disconnect(&peripheral).await;
        let reading = result.unwrap();
        assert!(matches!(reading, Reading::Battery(_)));
        println!(
            "First connection to {} confirmed by {reading:?}",
            device.name
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires a Bumi connected to Windows over classic Bluetooth with BLE unavailable"]
    async fn live_bumi_classic_only_reports_missing_control_link() {
        use super::*;

        let (_owner, mut lifetime) = watch::channel(());
        let mut bluetooth = Bluetooth::default();
        let adapter = bluetooth.adapter(&mut lifetime).await.unwrap();
        match scan(adapter, &mut lifetime).await {
            Err(error) => assert_eq!(error, windows_discovery::CLASSIC_ONLY),
            Ok(devices) => panic!("expected classic-only error, got {} BLE devices", devices.len()),
        }
    }

    /// Diagnose Windows notification delivery without moving the robot: report
    /// the CCCD value btleplug wrote, then compare replies to `Status` (0x22)
    /// with btleplug's subscription and with an explicit Notify CCCD.
    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires exactly one nearby Bumi robot and Windows BLE access; sends Status only"]
    async fn live_bumi_windows_cccd_probe() {
        use super::*;
        use windows_discovery::{ControlLink, Subscription};

        let (_owner, mut lifetime) = watch::channel(());
        let mut bluetooth = Bluetooth::default();
        let adapter = bluetooth.adapter(&mut lifetime).await.unwrap();
        let devices = scan(adapter, &mut lifetime).await.unwrap();
        assert_eq!(devices.len(), 1, "expected exactly one Bumi");
        let (device, peripheral, _) = devices.into_iter().next().unwrap();
        println!("probe: device {} ({})", device.name, device.id);
        let address: u64 = peripheral.address().into();
        // btleplug only scans here. The WinRT link owns the GATT session so the
        // probe controls exactly which CCCD value Bumi sees.
        drop(peripheral);

        async fn window(winrt: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>) -> usize {
            let mut count = 0;
            let deadline = sleep(Duration::from_secs(4));
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    _ = &mut deadline => break,
                    Some(value) = winrt.recv() => {
                        count += 1;
                        println!("probe:   rx {}", hex(&value));
                    }
                }
            }
            count
        }

        let mut link = ControlLink::open(address, SERVICE, NOTIFY).await.unwrap();
        let result: Result<(), String> = async {
            let (notify, indicate) = link.properties()?;
            println!("probe: 061e8f01 properties notify={notify} indicate={indicate}");
            println!("probe: initial CCCD = {:?}", link.read_cccd().await);
            let (sink, mut winrt) = tokio::sync::mpsc::unbounded_channel();
            link.on_value(move |value| {
                let _ = sink.send(value);
            })?;
            let status = protocol::frame(Command::Status)?;
            for subscription in [Subscription::Indicate, Subscription::Notify] {
                if (subscription == Subscription::Indicate && !indicate)
                    || (subscription == Subscription::Notify && !notify)
                {
                    println!("probe: [{subscription:?}] not offered, skipped");
                    continue;
                }
                let written = link.write_cccd(Some(subscription)).await;
                println!(
                    "probe: [{subscription:?}] CCCD write {written:?}, read back {:?}",
                    link.read_cccd().await
                );
                link.write_without_response(WRITE, &status).await?;
                let count = window(&mut winrt).await;
                println!("probe: [{subscription:?}] Status replies = {count}");
            }
            let _ = link.write_cccd(None).await;
            Ok(())
        }
        .await;
        drop(link);
        result.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires a nearby Bumi robot plus BUMI_WIFI_SSID and BUMI_WIFI_PWD env vars"]
    async fn live_bumi_wifi_ble_provision_and_control() {
        use super::*;

        let ssid = std::env::var("BUMI_WIFI_SSID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| wifi::current_wifi_info().ssid)
            .expect("set BUMI_WIFI_SSID or connect Windows to Wi-Fi");
        let password = std::env::var("BUMI_WIFI_PWD").unwrap_or_default();
        let explicit_psk = std::env::var("BUMI_WIFI_PSK").ok();

        let (_owner, mut lifetime) = watch::channel(());
        let mut bluetooth = Bluetooth::default();
        let adapter = bluetooth.adapter(&mut lifetime).await.unwrap();
        let devices = scan(adapter, &mut lifetime).await.unwrap();
        assert!(!devices.is_empty(), "expected at least one Bumi robot");
        let (device, peripheral, _) = devices.into_iter().next().unwrap();
        let psk = explicit_psk.as_deref().or(Some(device.name.as_str()));
        println!("Provisioning {} onto Wi-Fi SSID={ssid:?}", device.name);
        let (ip, udp_name) =
            provision_wifi_over_ble(&device, &peripheral, &ssid, &password, psk, &mut lifetime)
                .await
                .unwrap();
        println!("Resolved Bumi IP={ip}, udp_name={udp_name:?}; connecting TCP 8888...");

        let (readings_tx, _readings_rx) = watch::channel(twin::Readings::default());
        let tcp = wifi::TcpLink::connect(
            ip,
            &mut lifetime,
            readings_tx,
            None,
            Arc::new(AtomicBool::new(false)),
            || {},
        )
        .await
        .unwrap();
        let rx = tcp.subscribe();
        tcp.send_command(&Command::Battery, &mut lifetime, None)
            .await
            .unwrap();
        let battery = wifi::TcpLink::query_reading(rx, &Command::Battery, &mut lifetime)
            .await
            .unwrap();
        let rx = tcp.subscribe();
        tcp.send_command(&Command::Status, &mut lifetime, None)
            .await
            .unwrap();
        let status = wifi::TcpLink::query_reading(rx, &Command::Status, &mut lifetime)
            .await
            .unwrap();
        tcp.close().await;
        println!("Live Wi-Fi TCP 8888 verified: battery={battery:?}, status={status:?}");
    }

    #[test]
    fn matches_the_ntx_prefix_case_insensitively() {
        for name in [
            "NTX",
            "ntxa12",
            "NTXB12CBM2656CB01A0039",
            "  NtXb01  ",
        ] {
            assert!(supported_name(name), "{name}");
        }
        for name in ["Bumi_Pro", "my-NTX-robot", "NT", "小布米", ""] {
            assert!(!supported_name(name), "{name}");
        }
    }

    #[test]
    fn scan_combines_names_by_id_and_retains_either_matching_name() {
        use super::{remember_scan_name, BTreeMap};

        let mut seen = BTreeMap::new();
        remember_scan_name(seen.entry("first").or_default(), Some("NTX"), Some("Robot"));
        assert_eq!(seen["first"].as_deref(), Some("NTX"));
        remember_scan_name(
            seen.entry("first").or_default(),
            Some("Robot"),
            Some("NTXB01"),
        );
        remember_scan_name(seen.entry("first").or_default(), Some("NTX"), None);
        remember_scan_name(seen.entry("first").or_default(), Some("Other"), None);
        assert_eq!(seen["first"].as_deref(), Some("NTXB01"));
        assert_eq!(seen.len(), 1);

        remember_scan_name(
            seen.entry("second").or_default(),
            Some("NTX"),
            Some("NTXB01"),
        );
        assert_eq!(seen["second"].as_deref(), Some("NTXB01"));
        assert_eq!(seen.len(), 2);
    }
}
