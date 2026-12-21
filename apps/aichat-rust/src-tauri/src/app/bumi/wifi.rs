//! Bumi Wi-Fi runtime: Windows current Wi-Fi info, UDP 9090 passive LAN discovery,
//! and TCP 8888 control client with 15s no-data watchdog, 5s heartbeat, and 3x2s retry.

use super::firmware;
use super::protocol::{Description, Reading};
use super::twin;
use super::wifi_protocol::{
    command_to_tcp_json, describe_tcp_rx, describe_tcp_tx, encode_tcp_json,
    parse_tcp_json, parse_udp_announcement, read_tcp_frame, tcp_hello_json, tcp_keepalive_json,
    TcpEvent, WifiRobotDevice, TCP_CONNECT_RETRIES, TCP_CONTROL_PORT, TCP_HEARTBEAT_INTERVAL,
    TCP_MSG_TYPE_TXT, TCP_RECEIVE_TIMEOUT, TCP_RETRY_INTERVAL, UDP_DISCOVERY_PORT,
};
use super::{Command, TeachAction};
use serde::Serialize;
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;
use tokio::net::{tcp::OwnedWriteHalf, TcpStream, UdpSocket};
use tokio::sync::{broadcast, watch, Mutex};
use tokio::time::{sleep, timeout, Instant};

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct CurrentWifiInfo {
    pub(super) available: bool,
    pub(super) connected: bool,
    pub(super) is_hotspot: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ssid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) bssid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) band: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) note: Option<String>,
}

#[cfg(windows)]
pub(super) fn current_wifi_info() -> CurrentWifiInfo {
    preferred_wifi_info(shared_hotspot_info, connected_wifi_info)
}

#[cfg(windows)]
fn preferred_wifi_info(
    hotspot: impl FnOnce() -> Option<CurrentWifiInfo>,
    connected: impl FnOnce() -> CurrentWifiInfo,
) -> CurrentWifiInfo {
    hotspot().unwrap_or_else(connected)
}

#[cfg(windows)]
pub(super) fn open_hotspot_settings() -> Result<(), String> {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    let uri: Vec<u16> = "ms-settings:network-mobilehotspot\0".encode_utf16().collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            uri.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result > 32 {
        Ok(())
    } else {
        Err(format!("无法打开 Windows 移动热点设置（错误 {result}）。"))
    }
}

#[cfg(target_os = "macos")]
pub(super) fn open_hotspot_settings() -> Result<(), String> {
    Err("此功能仅支持 Windows 移动热点。".into())
}

#[cfg(windows)]
fn shared_hotspot_info() -> Option<CurrentWifiInfo> {
    use windows::Networking::{
        Connectivity::{ConnectionProfile, NetworkInformation},
        NetworkOperators::{
            NetworkOperatorTetheringManager, TetheringOperationalState, TetheringWiFiBand,
        },
    };

    let read_hotspot = |profile: ConnectionProfile| {
        let manager = NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()?;
        if manager.TetheringOperationalState().ok()? != TetheringOperationalState::On {
            return None;
        }
        manager.GetCurrentAccessPointConfiguration().ok()
    };
    let configuration = NetworkInformation::GetInternetConnectionProfile()
        .ok()
        .and_then(read_hotspot)
        .or_else(|| {
            NetworkInformation::GetConnectionProfiles()
                .ok()?
                .into_iter()
                .find_map(read_hotspot)
        })?;
    let ssid = configuration.Ssid().ok()?.to_string();
    let ssid = ssid.trim();
    if ssid.is_empty() {
        return None;
    }
    let band = configuration.Band().ok().and_then(|band| {
        if band == TetheringWiFiBand::TwoPointFourGigahertz {
            Some("2.4GHz".to_owned())
        } else if band == TetheringWiFiBand::FiveGigahertz {
            Some("5GHz".to_owned())
        } else if band == TetheringWiFiBand::SixGigahertz {
            Some("6GHz".to_owned())
        } else {
            None
        }
    });
    Some(CurrentWifiInfo {
        available: true,
        connected: true,
        is_hotspot: true,
        ssid: Some(ssid.to_owned()),
        bssid: None,
        band,
        note: None,
    })
}

#[cfg(windows)]
fn connected_wifi_info() -> CurrentWifiInfo {
    use std::{ptr, slice};
    use windows_sys::Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE},
        NetworkManagement::WiFi::{
            wlan_interface_state_connected, wlan_intf_opcode_channel_number,
            wlan_intf_opcode_current_connection, WlanCloseHandle, WlanEnumInterfaces,
            WlanFreeMemory, WlanOpenHandle, WlanQueryInterface, WLAN_CONNECTION_ATTRIBUTES,
            WLAN_INTERFACE_INFO_LIST,
        },
    };

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { WlanCloseHandle(self.0, ptr::null()) };
        }
    }

    let (mut handle, mut negotiated) = (ptr::null_mut::<core::ffi::c_void>(), 0);
    let open = unsafe { WlanOpenHandle(2, ptr::null(), &mut negotiated, &mut handle) };
    if open != ERROR_SUCCESS {
        return CurrentWifiInfo {
            available: false,
            connected: false,
            is_hotspot: false,
            ssid: None,
            bssid: None,
            band: None,
            note: Some("未检测到可用的 Windows Wi-Fi 服务，请手动输入 Wi-Fi 名称。".into()),
        };
    }
    let handle = Handle(handle);
    let mut list: *mut WLAN_INTERFACE_INFO_LIST = ptr::null_mut();
    let status = unsafe { WlanEnumInterfaces(handle.0, ptr::null(), &mut list) };
    if status != ERROR_SUCCESS || list.is_null() {
        let note = if status == ERROR_ACCESS_DENIED {
            "系统未授予位置/Wi-Fi 读取权限，请手动输入当前 Wi-Fi 名称。"
        } else {
            "未检测到 Wi-Fi 网卡；如电脑通过有线连接同一路由器，可直接手动输入机器人要连的 Wi-Fi 名称。"
        };
        return CurrentWifiInfo {
            available: false,
            connected: false,
            is_hotspot: false,
            ssid: None,
            bssid: None,
            band: None,
            note: Some(note.into()),
        };
    }
    let interfaces = unsafe {
        slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), (*list).dwNumberOfItems as usize)
    };
    let mut result = CurrentWifiInfo {
        available: !interfaces.is_empty(),
        connected: false,
        is_hotspot: false,
        ssid: None,
        bssid: None,
        band: None,
        note: if interfaces.is_empty() {
            Some("未检测到无线网卡，可手动输入同一路由器的 Wi-Fi 名称。".into())
        } else {
            Some("电脑当前未连接 Wi-Fi，可开启 Wi-Fi 或手动输入同一路由器的 Wi-Fi 名称。".into())
        },
    };
    for iface in interfaces {
        if iface.isState != wlan_interface_state_connected {
            continue;
        }
        let mut data_size = 0u32;
        let mut raw_data: *mut core::ffi::c_void = ptr::null_mut();
        let mut opcode_type = 0i32;
        let query = unsafe {
            WlanQueryInterface(
                handle.0,
                &iface.InterfaceGuid,
                wlan_intf_opcode_current_connection,
                ptr::null(),
                &mut data_size,
                &mut raw_data,
                &mut opcode_type,
            )
        };
        if query == ERROR_SUCCESS && !raw_data.is_null() {
            let attrs = unsafe { &*(raw_data as *const WLAN_CONNECTION_ATTRIBUTES) };
            let assoc = &attrs.wlanAssociationAttributes;
            let ssid_len = (assoc.dot11Ssid.uSSIDLength as usize).min(assoc.dot11Ssid.ucSSID.len());
            let ssid = String::from_utf8_lossy(&assoc.dot11Ssid.ucSSID[..ssid_len])
                .trim()
                .to_owned();
            let bssid = assoc
                .dot11Bssid
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(":");
            unsafe { WlanFreeMemory(raw_data) };
            if !ssid.is_empty() && !ssid.eq_ignore_ascii_case("<unknown ssid>") {
                let mut ch_size = 0u32;
                let mut ch_raw: *mut core::ffi::c_void = ptr::null_mut();
                let mut ch_opcode_type = 0i32;
                let band = if unsafe {
                    WlanQueryInterface(
                        handle.0,
                        &iface.InterfaceGuid,
                        wlan_intf_opcode_channel_number,
                        ptr::null(),
                        &mut ch_size,
                        &mut ch_raw,
                        &mut ch_opcode_type,
                    )
                } == ERROR_SUCCESS
                    && !ch_raw.is_null()
                    && ch_size as usize >= std::mem::size_of::<u32>()
                {
                    let channel = unsafe { *(ch_raw as *const u32) };
                    unsafe { WlanFreeMemory(ch_raw) };
                    match channel {
                        1..=14 => Some("2.4GHz".to_owned()),
                        15..=u32::MAX => Some("5GHz".to_owned()),
                        0 => None,
                    }
                } else {
                    if !ch_raw.is_null() {
                        unsafe { WlanFreeMemory(ch_raw) };
                    }
                    None
                };
                result = CurrentWifiInfo {
                    available: true,
                    connected: true,
                    is_hotspot: false,
                    ssid: Some(ssid),
                    bssid: Some(bssid),
                    band,
                    note: None,
                };
                break;
            }
        }
    }
    unsafe { WlanFreeMemory(list.cast()) };
    result
}

#[cfg(not(windows))]
pub(super) fn current_wifi_info() -> CurrentWifiInfo {
    CurrentWifiInfo {
        available: true,
        connected: false,
        is_hotspot: false,
        ssid: None,
        bssid: None,
        band: None,
        note: Some("请输入电脑和机器人共用的 2.4GHz Wi-Fi 名称和密码。".into()),
    }
}

pub(super) fn bind_udp_listener(port: u16) -> Result<UdpSocket, String> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|e| format!("创建 UDP 监听套接字失败（{e}）"))?;
    socket
        .set_reuse_address(true)
        .map_err(|e| format!("设置 UDP 端口复用失败（{e}）"))?;
    socket
        .set_nonblocking(true)
        .map_err(|e| format!("设置 UDP 非阻塞模式失败（{e}）"))?;
    let addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
    socket
        .bind(&addr.into())
        .map_err(|e| format!("监听局域网 UDP {port} 端口失败（{e}）。请检查防火墙或占用程序。"))?;
    let std_socket: std::net::UdpSocket = socket.into();
    UdpSocket::from_std(std_socket).map_err(|e| format!("初始化异步 UDP 监听失败（{e}）"))
}

pub(super) fn matches_robot_name(name: &str, expected: Option<&str>) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(target) = expected.map(str::trim).filter(|s| !s.is_empty()) {
        return trimmed.eq_ignore_ascii_case(target)
            || trimmed
                .to_ascii_lowercase()
                .contains(&target.to_ascii_lowercase());
    }
    trimmed
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("NTX"))
}

/// Passive UDP 9090 scan (`WifiLanScanner`): listens for robot JSON broadcasts
/// and deduplicates by `perception_ip`. Never broadcasts.
pub(super) async fn scan_udp_robots(
    duration: Duration,
    expected_name: Option<&str>,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Vec<WifiRobotDevice>, String> {
    scan_udp_robots_on_port(UDP_DISCOVERY_PORT, duration, expected_name, lifetime).await
}

pub(super) async fn scan_udp_robots_on_port(
    port: u16,
    duration: Duration,
    expected_name: Option<&str>,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Vec<WifiRobotDevice>, String> {
    let socket = bind_udp_listener(port)?;
    let mut found = BTreeMap::<String, WifiRobotDevice>::new();
    let mut buf = vec![0u8; 65535];
    let deadline = sleep(duration);
    tokio::pin!(deadline);
    loop {
        let received = tokio::select! {
            biased;
            _ = lifetime.changed() => return Err("已取消局域网扫描。".into()),
            _ = &mut deadline => break,
            recv = socket.recv_from(&mut buf) => recv,
        };
        if let Ok((len, src)) = received {
            let src_ip = match src.ip() {
                IpAddr::V4(ip) => Some(ip),
                IpAddr::V6(_) => None,
            };
            if let Some(device) = parse_udp_announcement(&buf[..len], src_ip) {
                if matches_robot_name(&device.name, expected_name) {
                    found.entry(device.perception_ip.clone()).or_insert(device);
                }
            }
        }
    }
    Ok(found.into_values().collect())
}

/// Passively wait on UDP 9090 until the first matching robot broadcasts its IP.
pub(super) async fn wait_for_udp_robot(
    port: u16,
    expected_name: Option<&str>,
    wait: Duration,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Option<WifiRobotDevice>, String> {
    let socket = bind_udp_listener(port)?;
    let mut buf = vec![0u8; 65535];
    let deadline = sleep(wait);
    tokio::pin!(deadline);
    loop {
        let received = tokio::select! {
            biased;
            _ = lifetime.changed() => return Err("已取消连接。".into()),
            _ = &mut deadline => return Ok(None),
            recv = socket.recv_from(&mut buf) => recv,
        };
        if let Ok((len, src)) = received {
            let src_ip = match src.ip() {
                IpAddr::V4(ip) => Some(ip),
                IpAddr::V6(_) => None,
            };
            if let Some(device) = parse_udp_announcement(&buf[..len], src_ip) {
                if matches_robot_name(&device.name, expected_name) {
                    return Ok(Some(device));
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct IncomingTcpMessage {
    pub(super) msg_type: u32,
    pub(super) payload: Vec<u8>,
}

#[derive(Clone)]
pub(super) struct TcpSender {
    firmware: watch::Receiver<firmware::State>,
    writer: Arc<Mutex<OwnedWriteHalf>>,
    link_lost: Arc<AtomicBool>,
}

impl TcpSender {
    pub(super) async fn send_json(
        &self,
        json: &serde_json::Value,
        monitor: Option<&AppHandle>,
    ) -> Result<(), String> {
        if self.link_lost.load(Ordering::Acquire) {
            return Err("Bumi Wi-Fi 连接已断开，请重新连接。".into());
        }
        let (packet, text) = encode_tcp_json(json)?;
        let mut guard = timeout(Duration::from_secs(3), self.writer.lock())
            .await.map_err(|_| "Wi-Fi 正忙，请稍后再试。")?;
        if self.firmware.borrow().busy() && json["cmd"] != "stop_image" {
            return Err(firmware::BUSY.into());
        }
        let write_result = timeout(Duration::from_secs(3), guard.write_all(&packet)).await;
        match write_result {
            Ok(Ok(())) => {
                if let Some(app) = monitor {
                    emit_wifi_frame(app, "tx", &packet, describe_tcp_tx(&text));
                }
                Ok(())
            }
            Ok(Err(err)) => {
                self.link_lost.store(true, Ordering::Release);
                Err(format!("发送 Wi-Fi 指令失败（{err}）"))
            }
            Err(_) => Err("发送 Wi-Fi 指令超时，请检查网络连接。".into()),
        }
    }
}

pub(super) struct TcpLink {
    pub(super) firmware: watch::Sender<firmware::State>,
    pub(super) ip: Ipv4Addr,
    writer: Arc<Mutex<OwnedWriteHalf>>,
    rx_tx: broadcast::Sender<IncomingTcpMessage>,
    stop: watch::Sender<()>,
    pub(super) link_lost: Arc<AtomicBool>,
}

impl TcpLink {
    pub(super) async fn connect(
        ip: Ipv4Addr,
        lifetime: &mut watch::Receiver<()>,
        readings_tx: watch::Sender<twin::Readings>,
        monitor_app: Option<AppHandle>,
        monitor_active: Arc<AtomicBool>,
        on_disconnect: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        Self::connect_with_options(
            ip,
            TCP_CONTROL_PORT,
            TCP_RECEIVE_TIMEOUT,
            TCP_HEARTBEAT_INTERVAL,
            TCP_CONNECT_RETRIES,
            TCP_RETRY_INTERVAL,
            lifetime,
            readings_tx,
            monitor_app,
            monitor_active,
            on_disconnect,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn connect_with_options(
        ip: Ipv4Addr,
        port: u16,
        receive_timeout: Duration,
        heartbeat_interval: Duration,
        max_retries: usize,
        retry_interval: Duration,
        lifetime: &mut watch::Receiver<()>,
        readings_tx: watch::Sender<twin::Readings>,
        monitor_app: Option<AppHandle>,
        monitor_active: Arc<AtomicBool>,
        on_disconnect: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        let addr = SocketAddr::V4(SocketAddrV4::new(ip, port));
        let mut last_error = String::new();
        let mut stream = None;
        let attempts = max_retries.max(1);
        for attempt in 0..attempts {
            let connected = tokio::select! {
                biased;
                _ = lifetime.changed() => return Err("已取消连接。".into()),
                res = timeout(Duration::from_secs(5), TcpStream::connect(addr)) => res,
            };
            match connected {
                Ok(Ok(s)) => {
                    let _ = s.set_nodelay(true);
                    stream = Some(s);
                    break;
                }
                Ok(Err(err)) => {
                    last_error = format!("连接机器人 TCP {ip}:{port} 失败（{err}）");
                }
                Err(_) => {
                    last_error = format!("连接机器人 TCP {ip}:{port} 超时。");
                }
            }
            if attempt + 1 < attempts {
                tokio::select! {
                    biased;
                    _ = lifetime.changed() => return Err("已取消连接。".into()),
                    _ = sleep(retry_interval) => {}
                }
            }
        }
        let stream = stream.ok_or_else(|| {
            if last_error.is_empty() {
                format!("无法连接机器人 TCP {ip}:{port}。")
            } else {
                last_error
            }
        })?;

        let (mut reader, writer) = stream.into_split();
        let writer = Arc::new(Mutex::new(writer));
        let (rx_tx, _) = broadcast::channel::<IncomingTcpMessage>(128);
        let (stop, mut stop_reader) = watch::channel(());
        let mut stop_heartbeat = stop.subscribe();
        let link_lost = Arc::new(AtomicBool::new(false));

        // Send initial TCP handshake `hello` (best-effort; robot may not require it).
        if let Ok((hello_pkt, hello_text)) = encode_tcp_json(&tcp_hello_json()) {
            let mut guard = writer.lock().await;
            let _ = timeout(Duration::from_secs(2), guard.write_all(&hello_pkt)).await;
            if monitor_active.load(Ordering::Relaxed) {
                if let Some(app) = monitor_app.as_ref() {
                    emit_wifi_frame(app, "tx", &hello_pkt, describe_tcp_tx(&hello_text));
                }
            }
        }

        // Background TCP reader + 15s no-data watchdog (`WifiService.RECEIVE_DATA_TIMEOUT`).
        let reader_rx_tx = rx_tx.clone();
        let reader_lost = Arc::clone(&link_lost);
        let reader_monitor_active = Arc::clone(&monitor_active);
        let reader_monitor_app = monitor_app.clone();
        let firmware = watch::Sender::new(firmware::State::default());
        let reader_firmware = firmware.clone();
        tokio::spawn(async move {
            let mut last_rx = Instant::now();
            loop {
                let remaining = receive_timeout.saturating_sub(last_rx.elapsed());
                if remaining.is_zero() {
                    break;
                }
                // The installer can go quiet longer than the normal 15 s watchdog.
                // Keep the same in-flight read so a partial frame is never discarded.
                let read = read_tcp_frame(&mut reader);
                tokio::pin!(read);
                let frame = tokio::select! {
                    biased;
                    _ = stop_reader.changed() => return,
                    res = timeout(remaining, &mut read) => res,
                };
                let frame = if frame.is_err() && reader_firmware.borrow().busy() {
                    tokio::select! {
                        biased;
                        _ = stop_reader.changed() => return,
                        res = timeout(Duration::from_secs(120), &mut read) => res,
                    }
                } else {
                    frame
                };
                match frame {
                    Ok(Ok(frame)) => {
                        last_rx = Instant::now();
                        let mut log_frame = reader_monitor_active.load(Ordering::Relaxed);
                        if frame.msg_type == TCP_MSG_TYPE_TXT {
                            if let Ok(text) = std::str::from_utf8(&frame.payload) {
                                match parse_tcp_json(text) {
                                    // A hello reply may contain robot_info.key in both text and hex.
                                    Some(TcpEvent::Firmware(mut info)) => {
                                        log_frame = false;
                                        reader_firmware.send_if_modified(|state| {
                                            if state.busy() { return false; }
                                            info.revision = state.revision + 1;
                                            *state = info;
                                            true
                                        });
                                    }
                                    Some(TcpEvent::OtaReport(phase, progress)) => {
                                        reader_firmware.send_modify(|state| state.report(phase, progress));
                                    }
                                    Some(TcpEvent::Reading(reading)) => {
                                        readings_tx.send_modify(|state| match reading {
                                            Reading::Battery(v) => state.set_battery(v),
                                            Reading::Status(v) => state.set_status(v),
                                        });
                                    }
                                    Some(TcpEvent::AudioList(files)) => {
                                        if let Some(app) = reader_monitor_app.as_ref() {
                                            let _ = app.emit_to(
                                                super::LABEL,
                                                "bumi:audio",
                                                serde_json::json!({
                                                    "kind": "audio_list",
                                                    "files": files,
                                                }),
                                            );
                                        }
                                    }
                                    Some(TcpEvent::AudioUploadResult(payload)) => {
                                        if let Some(app) = reader_monitor_app.as_ref() {
                                            let _ = app.emit_to(
                                                super::LABEL,
                                                "bumi:audio",
                                                serde_json::json!({
                                                    "kind": "audio_upload_result",
                                                    "payload": payload,
                                                }),
                                            );
                                        }
                                    }
                                    Some(TcpEvent::XmlyReturn(payload)) => {
                                        if let Some(app) = reader_monitor_app.as_ref() {
                                            let _ = app.emit_to(
                                                super::LABEL,
                                                "bumi:audio",
                                                serde_json::json!({
                                                    "kind": "xmly_return",
                                                    "payload": payload,
                                                }),
                                            );
                                        }
                                    }
                                    Some(TcpEvent::AsrText(asr_text)) => {
                                        if let Some(app) = reader_monitor_app.as_ref() {
                                            let _ = app.emit_to(
                                                super::LABEL,
                                                "bumi:audio",
                                                serde_json::json!({
                                                    "kind": "asr_text",
                                                    "text": asr_text,
                                                }),
                                            );
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        if log_frame {
                            if let Some(app) = reader_monitor_app.as_ref() {
                                let desc = describe_tcp_rx(frame.msg_type, &frame.payload);
                                emit_wifi_frame(app, "rx", &frame.payload, desc);
                            }
                        }
                        let _ = reader_rx_tx.send(IncomingTcpMessage {
                            msg_type: frame.msg_type,
                            payload: frame.payload,
                        });
                    }
                    Ok(Err(_)) | Err(_) => break,
                }
            }
            if !reader_lost.swap(true, Ordering::AcqRel) {
                on_disconnect();
            }
        });

        // Background keepalive sender: live Bumi firmware ignores `heartbeat`
        // (no reply), which would trip the 15s receive watchdog. Sending a
        // read-only `get_status` every 5s elicits `{"cmd":"status",...}` and
        // keeps both the TCP session and twin telemetry alive.
        let hb_writer = Arc::clone(&writer);
        let hb_lost = Arc::clone(&link_lost);
        tokio::spawn(async move {
            let Ok((hb_pkt, _)) = encode_tcp_json(&tcp_keepalive_json()) else {
                return;
            };
            loop {
                tokio::select! {
                    biased;
                    _ = stop_heartbeat.changed() => return,
                    _ = sleep(heartbeat_interval) => {}
                }
                if hb_lost.load(Ordering::Acquire) {
                    return;
                }
                let mut guard = hb_writer.lock().await;
                if timeout(Duration::from_secs(2), guard.write_all(&hb_pkt))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        });

        Ok(Self {
            ip,
            firmware,
            writer,
            rx_tx,
            stop,
            link_lost,
        })
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<IncomingTcpMessage> {
        self.rx_tx.subscribe()
    }

    pub(super) fn is_live(&self) -> bool {
        !self.link_lost.load(Ordering::Acquire)
    }

    pub(super) fn sender(&self) -> TcpSender {
        TcpSender {
            firmware: self.firmware.subscribe(),
            writer: Arc::clone(&self.writer),
            link_lost: Arc::clone(&self.link_lost),
        }
    }

    pub(super) async fn send_command(
        &self,
        command: &Command,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
    ) -> Result<(), String> {
        if self.link_lost.load(Ordering::Acquire) {
            return Err("Bumi Wi-Fi 连接已断开，请重新连接。".into());
        }
        if self.firmware.borrow().busy() && !matches!(command,
            Command::Status | Command::Battery | Command::Move { vx: 0, vy: 0, vyaw: 0 }
            | Command::StopTeach | Command::StopSpeak | Command::StopAudio | Command::XmlyStop
        ) {
            return Err(firmware::BUSY.into());
        }
        let json = command_to_tcp_json(command)?;
        let (packet, text) = encode_tcp_json(&json)?;
        let write_result = tokio::select! {
            biased;
            _ = lifetime.changed() => return Err("Bumi 控制窗口已关闭。".into()),
            res = timeout(Duration::from_secs(3), async {
                let mut guard = self.writer.lock().await;
                guard.write_all(&packet).await
            }) => res,
        };
        match write_result {
            Ok(Ok(())) => {
                if let Some(app) = monitor {
                    emit_wifi_frame(app, "tx", &packet, describe_tcp_tx(&text));
                }
                Ok(())
            }
            Ok(Err(err)) => {
                self.link_lost.store(true, Ordering::Release);
                Err(format!("发送 Wi-Fi 指令失败（{err}）"))
            }
            Err(_) => Err("发送 Wi-Fi 指令超时，请检查网络连接。".into()),
        }
    }

    pub(super) async fn check_firmware(
        &self,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
    ) -> Result<(), String> {
        if self.firmware.borrow().busy() {
            return Err(firmware::BUSY.into());
        }
        let mut rx = self.subscribe();
        self.sender().send_json(&tcp_hello_json(), monitor).await?;
        tokio::select! {
            biased;
            _ = lifetime.changed() => Err("已取消检查固件。".into()),
            _ = sleep(Duration::from_secs(5)) => Err("未收到固件信息，请检查网络连接。".into()),
            result = async {
                loop {
                    match rx.recv().await {
                        Ok(msg) if msg.msg_type == TCP_MSG_TYPE_TXT => {
                            if matches!(std::str::from_utf8(&msg.payload).ok().and_then(parse_tcp_json),
                                Some(TcpEvent::Firmware(_))) { return Ok(()); }
                        }
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => return Err("Bumi Wi-Fi 连接已断开。".to_owned()),
                    }
                }
            } => result,
        }
    }

    pub(super) async fn start_firmware(
        &self,
        current: &str,
        target: &str,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
    ) -> Result<(), String> {
        let (packet, text) = encode_tcp_json(&serde_json::json!({"cmd":"ota_update"}))?;
        let mut writer = timeout(Duration::from_secs(3), self.writer.lock())
            .await.map_err(|_| "Wi-Fi 正忙，请稍后再试。")?;
        if !self.is_live() || !matches!(lifetime.has_changed(), Ok(false)) {
            return Err("原 Bumi 连接已失效。".into());
        }
        // Latch before the first byte. Even a timed-out write may have reached Bumi.
        let mut accepted = Ok(());
        self.firmware.send_if_modified(|state| {
            accepted = state.begin(current, target);
            accepted.is_ok()
        });
        accepted?;
        if !matches!(timeout(Duration::from_secs(3), writer.write_all(&packet)).await, Ok(Ok(()))) {
            return Err("无法确认更新请求是否送达。请保持供电，不要重复更新。".into());
        }
        if let Some(app) = monitor {
            emit_wifi_frame(app, "tx", &packet, describe_tcp_tx(&text));
        }
        Ok(())
    }

    pub(super) async fn query_robot_voice(
        &self,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&AppHandle>,
    ) -> Result<Option<bool>, String> {
        let mut rx = self.subscribe();
        self.send_command(&Command::GetRobotVoice, lifetime, monitor).await?;
        tokio::select! {
            biased;
            _ = lifetime.changed() => return Err("Bumi 控制窗口已关闭。".into()),
            result = timeout(Duration::from_secs(5), async {
                loop {
                    match rx.recv().await {
                        Ok(msg) if msg.msg_type == TCP_MSG_TYPE_TXT => {
                            let event = std::str::from_utf8(&msg.payload).ok().and_then(parse_tcp_json);
                            if let Some(TcpEvent::RobotVoice(enabled)) = event {
                                return Ok(Some(enabled));
                            }
                        }
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            return Err("Bumi Wi-Fi 连接已断开。".to_owned());
                        }
                    }
                }
            }) => match result {
                Ok(reply) => reply,
                Err(_) if !self.is_live() => Err("Bumi Wi-Fi 连接已断开。".into()),
                Err(_) => Ok(None),
            },
        }
    }

    pub(super) async fn query_reading(
        mut rx: broadcast::Receiver<IncomingTcpMessage>,
        command: &Command,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<Reading, String> {
        let mut saw_message = false;
        let result = tokio::select! {
            biased;
            _ = lifetime.changed() => return Err("Bumi 控制窗口已关闭。".into()),
            res = timeout(Duration::from_secs(5), async {
                loop {
                    match rx.recv().await {
                        Ok(msg) => {
                            saw_message = true;
                            if msg.msg_type != TCP_MSG_TYPE_TXT {
                                continue;
                            }
                            if let Ok(text) = std::str::from_utf8(&msg.payload) {
                                if let Some(TcpEvent::Reading(reading)) = parse_tcp_json(text) {
                                    if reading.matches(command) {
                                        return Ok(reading);
                                    }
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            return Err("Bumi Wi-Fi 连接已断开。".to_owned());
                        }
                    }
                }
            }) => res,
        };
        match result {
            Ok(inner) => inner,
            Err(_) => {
                let query = if matches!(command, Command::Battery) {
                    "电量"
                } else {
                    "状态"
                };
                Err(if saw_message {
                    format!("已收到机器人 Wi-Fi 消息，但 5 秒内未收到{query}回包。")
                } else {
                    format!("已发送 Wi-Fi {query}查询，5 秒内未收到机器人回复。")
                })
            }
        }
    }

    pub(super) async fn query_teach_list(
        mut rx: broadcast::Receiver<IncomingTcpMessage>,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<Vec<TeachAction>, String> {
        let result = tokio::select! {
            biased;
            _ = lifetime.changed() => return Err("Bumi 控制窗口已关闭。".into()),
            res = timeout(Duration::from_secs(6), async {
                loop {
                    match rx.recv().await {
                        Ok(msg) => {
                            if msg.msg_type != TCP_MSG_TYPE_TXT {
                                continue;
                            }
                            if let Ok(text) = std::str::from_utf8(&msg.payload) {
                                if let Some(TcpEvent::TeachList(actions)) = parse_tcp_json(text) {
                                    return Ok(actions);
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            return Err("Bumi Wi-Fi 连接已断开。".to_owned());
                        }
                    }
                }
            }) => res,
        };
        match result {
            Ok(inner) => inner,
            Err(_) => Err("已发送 Wi-Fi 动作库查询，6 秒内未收到机器人回复。".into()),
        }
    }

    pub(super) async fn query_audio_list(
        mut rx: broadcast::Receiver<IncomingTcpMessage>,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<Vec<String>, String> {
        let result = tokio::select! {
            biased;
            _ = lifetime.changed() => return Err("Bumi 控制窗口已关闭。".into()),
            res = timeout(Duration::from_secs(6), async {
                loop {
                    match rx.recv().await {
                        Ok(msg) => {
                            if msg.msg_type != TCP_MSG_TYPE_TXT {
                                continue;
                            }
                            if let Ok(text) = std::str::from_utf8(&msg.payload) {
                                if let Some(TcpEvent::AudioList(files)) = parse_tcp_json(text) {
                                    return Ok(files);
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            return Err("Bumi Wi-Fi 连接已断开。".to_owned());
                        }
                    }
                }
            }) => res,
        };
        match result {
            Ok(inner) => inner,
            Err(_) => Err("已发送 Wi-Fi 音频列表查询（show_audio_list），6 秒内未收到机器人回复。".into()),
        }
    }

    pub(super) async fn close(&self) {
        let _ = self.stop.send(());
        let mut guard = self.writer.lock().await;
        let _ = timeout(Duration::from_secs(1), guard.shutdown()).await;
    }
}

fn emit_wifi_frame(app: &AppHandle, direction: &str, bytes: &[u8], description: Description) {
    let size = bytes.len();
    let captured = &bytes[..size.min(1024)];
    let hex = captured.iter().fold(
        String::with_capacity(captured.len() * 3),
        |mut out, b| {
            use std::fmt::Write;
            let _ = write!(out, "{b:02X} ");
            out
        },
    );
    let message = serde_json::json!({
        "receivedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "direction": direction,
        "size": size,
        "truncated": size > captured.len(),
        "hex": hex,
        "opcode": description.opcode,
        "summary": description.summary,
        "text": description.text,
    });
    let _ = app.emit_to(super::LABEL, "bumi:message", message);
}

/// Validate a user-entered IPv4 address for direct TCP 8888 control.
pub(super) fn parse_robot_ipv4(input: &str) -> Result<Ipv4Addr, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("请输入机器人的 IPv4 地址。".into());
    }
    let ip: Ipv4Addr = trimmed
        .parse()
        .map_err(|_| format!("IP 地址格式无效：{trimmed}"))?;
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
        return Err(format!("不支持的机器人 IP 地址：{trimmed}"));
    }
    Ok(ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::net::TcpListener;

    #[cfg(windows)]
    fn connected_info() -> CurrentWifiInfo {
        CurrentWifiInfo {
            available: true,
            connected: true,
            is_hotspot: false,
            ssid: Some("ROUTER_WIFI".into()),
            bssid: Some("00:11:22:33:44:55".into()),
            band: Some("2.4GHz".into()),
            note: None,
        }
    }

    #[cfg(windows)]
    #[test]
    fn active_hotspot_precedes_connected_wifi_for_default_ssid() {
        let selected = preferred_wifi_info(
            || {
                Some(CurrentWifiInfo {
                    is_hotspot: true,
                    ssid: Some("PC_HOTSPOT".into()),
                    bssid: None,
                    ..connected_info()
                })
            },
            || panic!("connected Wi-Fi must not replace an active hotspot"),
        );
        assert!(selected.is_hotspot);
        assert_eq!(selected.ssid.as_deref(), Some("PC_HOTSPOT"));
        assert_eq!(serde_json::to_value(&selected).unwrap()["isHotspot"], true);

        let fallback = preferred_wifi_info(|| None, connected_info);
        assert!(!fallback.is_hotspot);
        assert_eq!(fallback.ssid.as_deref(), Some("ROUTER_WIFI"));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "reads the host Windows Wi-Fi and mobile hotspot state"]
    fn live_windows_wifi_selection() {
        let info = current_wifi_info();
        println!("Windows Wi-Fi selection: {info:?}");
        if info.connected {
            assert!(info.ssid.as_deref().is_some_and(|ssid| !ssid.is_empty()));
        }
    }

    #[tokio::test]
    async fn passive_udp_discovery_collects_and_deduplicates_ntx_robots() {
        // Bind an ephemeral port for deterministic offline testing.
        let probe = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let (_tx, mut lifetime) = watch::channel(());
        let sender = tokio::spawn(async move {
            sleep(Duration::from_millis(40)).await;
            let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
            for payload in [
                r#"{"name":"OTHER-DEVICE","perception_ip":"192.168.1.99"}"#,
                r#"{"name":"NTXB12CBM2656CB01A0039","host":"192.168.1.50","perception_ip":"192.168.1.50"}"#,
                r#"{"name":"NTXB12CBM2656CB01A0039","host":"192.168.1.50","perception_ip":"192.168.1.50"}"#,
            ] {
                let _ = sock.send_to(payload.as_bytes(), target).await;
            }
        });

        let devices = scan_udp_robots_on_port(port, Duration::from_millis(250), None, &mut lifetime)
            .await
            .unwrap();
        sender.await.unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "NTXB12CBM2656CB01A0039");
        assert_eq!(devices[0].perception_ip, "192.168.1.50");
    }

    #[tokio::test]
    async fn tcp_8888_client_exchanges_commands_updates_twin_and_triggers_watchdog() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_commands = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_server = Arc::clone(&seen_commands);
        let motion_frames = Arc::new(Mutex::new(Vec::new()));
        let server_motion = Arc::clone(&motion_frames);

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            loop {
                let Ok(frame) = read_tcp_frame(&mut stream).await else {
                    break;
                };
                assert_eq!(frame.msg_type, TCP_MSG_TYPE_TXT);
                let text = String::from_utf8(frame.payload).unwrap();
                let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
                let cmd = parsed["cmd"].as_str().unwrap_or("").to_owned();
                if cmd == "move" {
                    server_motion.lock().await.push(parsed["data"].clone());
                }
                seen_server.lock().await.push(cmd.clone());
                let reply = match cmd.as_str() {
                    "get_battery" => Some(json!({"cmd": "battery", "data": {"battery_percent": 91}})),
                    "get_status" => Some(json!({"cmd": "status", "data": {"status": 2}})),
                    "get_teach_list" => Some(json!({
                        "cmd": "teach_list",
                        "data": {"1": {"teach_id": 1, "teach_name": "招手", "teach_duration": 5}}
                    })),
                    "hello" => Some(json!({"cmd": "hello", "data": {"connect_resp": {"status": 0}}})),
                    "walk" | "move" | "tts" | "set_volume" => None,
                    _ => None,
                };
                if let Some(reply) = reply {
                    let (pkt, _) = encode_tcp_json(&reply).unwrap();
                    if stream.write_all(&pkt).await.is_err() {
                        break;
                    }
                }
            }
        });

        let (_tx, mut lifetime) = watch::channel(());
        let (readings_tx, readings_rx) = watch::channel(twin::Readings::default());
        let disconnected = Arc::new(AtomicBool::new(false));
        let disc_flag = Arc::clone(&disconnected);
        let link = TcpLink::connect_with_options(
            Ipv4Addr::LOCALHOST,
            port,
            Duration::from_millis(600),
            Duration::from_secs(30),
            2,
            Duration::from_millis(50),
            &mut lifetime,
            readings_tx,
            None,
            Arc::new(AtomicBool::new(false)),
            move || disc_flag.store(true, Ordering::Release),
        )
        .await
        .unwrap();

        let rx = link.subscribe();
        link.send_command(&Command::Battery, &mut lifetime, None)
            .await
            .unwrap();
        assert_eq!(
            TcpLink::query_reading(rx, &Command::Battery, &mut lifetime)
                .await
                .unwrap(),
            Reading::Battery(91)
        );

        let rx = link.subscribe();
        link.send_command(&Command::Status, &mut lifetime, None)
            .await
            .unwrap();
        assert_eq!(
            TcpLink::query_reading(rx, &Command::Status, &mut lifetime)
                .await
                .unwrap(),
            Reading::Status(2)
        );

        let rx = link.subscribe();
        link.send_command(&Command::TeachList, &mut lifetime, None)
            .await
            .unwrap();
        let teach = TcpLink::query_teach_list(rx, &mut lifetime).await.unwrap();
        assert_eq!(teach.len(), 1);
        assert_eq!(teach[0].name, "招手");

        link.send_command(&Command::Walk, &mut lifetime, None)
            .await
            .unwrap();
        link.send_command(
            &Command::Move {
                vx: 64,
                vyaw: 0,
                vy: 0,
            },
            &mut lifetime,
            None,
        )
        .await
        .unwrap();
        link.send_command(&Command::STOP, &mut lifetime, None).await.unwrap();
        link.send_command(
            &Command::Speak {
                text: "你好".into(),
            },
            &mut lifetime,
            None,
        )
        .await
        .unwrap();
        link.send_command(&Command::Volume { percent: 80 }, &mut lifetime, None)
            .await
            .unwrap();

        assert_eq!(readings_rx.borrow().battery(), Some(91));
        assert_eq!(readings_rx.borrow().status(), Some(2));

        // Wait past the 600ms watchdog without server traffic and verify auto-disconnect.
        sleep(Duration::from_millis(750)).await;
        assert!(!link.is_live());
        assert!(disconnected.load(Ordering::Acquire));

        link.close().await;
        server.abort();
        let cmds = seen_commands.lock().await;
        assert_eq!(*motion_frames.lock().await, [
            json!({"vx": 0.504, "vy": 0.0, "vyaw": 0.0}),
            json!({"vx": 0.0, "vy": 0.0, "vyaw": 0.0}),
        ]);
        for expected in ["hello", "get_battery", "get_status", "get_teach_list", "walk", "move", "tts", "set_volume"] {
            assert!(cmds.iter().any(|c| c == expected), "missing {expected} in {cmds:?}");
        }
    }

    #[tokio::test]
    async fn tcp_8888_keepalive_survives_past_receive_timeout_via_get_status() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            loop {
                let Ok(frame) = read_tcp_frame(&mut stream).await else {
                    break;
                };
                let parsed: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
                if parsed["cmd"].as_str() == Some("get_status") {
                    let (pkt, _) =
                        encode_tcp_json(&json!({"cmd": "status", "data": {"status": 2}})).unwrap();
                    if stream.write_all(&pkt).await.is_err() {
                        break;
                    }
                }
            }
        });

        let (_tx, mut lifetime) = watch::channel(());
        let (readings_tx, readings_rx) = watch::channel(twin::Readings::default());
        let disconnected = Arc::new(AtomicBool::new(false));
        let disc_flag = Arc::clone(&disconnected);
        // 300ms receive timeout with 100ms keepalive: must stay alive for >700ms.
        let link = TcpLink::connect_with_options(
            Ipv4Addr::LOCALHOST,
            port,
            Duration::from_millis(300),
            Duration::from_millis(100),
            1,
            Duration::from_millis(50),
            &mut lifetime,
            readings_tx,
            None,
            Arc::new(AtomicBool::new(false)),
            move || disc_flag.store(true, Ordering::Release),
        )
        .await
        .unwrap();

        sleep(Duration::from_millis(750)).await;
        assert!(link.is_live());
        assert!(!disconnected.load(Ordering::Acquire));
        assert_eq!(readings_rx.borrow().status(), Some(2));
        link.close().await;
        server.abort();
    }

    #[tokio::test]
    async fn tcp_8888_client_handles_robot_audio_commands_and_responses() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let seen_server = Arc::clone(&seen);

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut voice_enabled = true;
            loop {
                let Ok(frame) = read_tcp_frame(&mut stream).await else {
                    break;
                };
                assert_eq!(frame.msg_type, TCP_MSG_TYPE_TXT);
                let parsed: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
                let cmd = parsed["cmd"].as_str().unwrap_or("").to_owned();
                seen_server.lock().await.push(parsed.clone());
                let reply = match cmd.as_str() {
                    "set_bumi_voice_enabled" => {
                        voice_enabled = parsed["data"]["internal_capture_audio_data_to_agent_enable"]
                            .as_bool().unwrap();
                        None
                    }
                    "get_bumi_voice_enabled" => Some(json!({
                        "cmd": "get_bumi_voice_enabled",
                        "data": { "internal_capture_audio_data_to_agent_enable": voice_enabled },
                    })),
                    "show_audio_list" => {
                        Some(json!({"cmd": "audio_list", "data": ["intro.wav", "story.mp3"]}))
                    }
                    "xmly_play" => Some(json!({
                        "cmd": "xmly_return",
                        "data": {"status": "playing", "trackId": "42"}
                    })),
                    _ => None,
                };
                if let Some(reply) = reply {
                    let (pkt, _) = encode_tcp_json(&reply).unwrap();
                    if stream.write_all(&pkt).await.is_err() {
                        break;
                    }
                }
            }
        });

        let (_tx, mut lifetime) = watch::channel(());
        let (readings_tx, _readings_rx) = watch::channel(twin::Readings::default());
        let link = TcpLink::connect_with_options(
            Ipv4Addr::LOCALHOST,
            port,
            Duration::from_secs(5),
            Duration::from_secs(30),
            1,
            Duration::from_millis(50),
            &mut lifetime,
            readings_tx,
            None,
            Arc::new(AtomicBool::new(false)),
            || {},
        )
        .await
        .unwrap();

        link.send_command(&Command::Speak { text: "你好布米".into() }, &mut lifetime, None)
            .await
            .unwrap();
        link.send_command(&Command::StopSpeak, &mut lifetime, None)
            .await
            .unwrap();
        link.send_command(&Command::Volume { percent: 65 }, &mut lifetime, None)
            .await
            .unwrap();

        assert_eq!(link.query_robot_voice(&mut lifetime, None).await.unwrap(), Some(true));
        for enabled in [false, true] {
            link.send_command(&Command::SetRobotVoice { enabled }, &mut lifetime, None).await.unwrap();
            assert_eq!(link.query_robot_voice(&mut lifetime, None).await.unwrap(), Some(enabled));
        }

        let rx = link.subscribe();
        link.send_command(&Command::AudioList, &mut lifetime, None)
            .await
            .unwrap();
        let files = TcpLink::query_audio_list(rx, &mut lifetime).await.unwrap();
        assert_eq!(files, vec!["intro.wav".to_owned(), "story.mp3".to_owned()]);

        link.send_command(
            &Command::PlayAudio {
                filename: "intro.wav".into(),
            },
            &mut lifetime,
            None,
        )
        .await
        .unwrap();
        link.send_command(&Command::StopAudio, &mut lifetime, None)
            .await
            .unwrap();
        link.send_command(
            &Command::DeleteAudio {
                filename: "story.mp3".into(),
            },
            &mut lifetime,
            None,
        )
        .await
        .unwrap();

        let mut xmly_rx = link.subscribe();
        link.send_command(
            &Command::XmlyPlay {
                track_id: "42".into(),
                album_id: "7".into(),
                sort: Some("asc".into()),
                current_time: 0,
                track_title: "测试故事".into(),
                duration: 120,
            },
            &mut lifetime,
            None,
        )
        .await
        .unwrap();
        let msg = timeout(Duration::from_secs(2), xmly_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            parse_tcp_json(std::str::from_utf8(&msg.payload).unwrap()),
            Some(TcpEvent::XmlyReturn(v)) if v["data"]["trackId"] == "42"
        ));

        for cmd in [
            Command::XmlyPause,
            Command::XmlyStop,
            Command::XmlyNext,
            Command::XmlyPrev,
        ] {
            link.send_command(&cmd, &mut lifetime, None).await.unwrap();
        }

        link.close().await;
        let _ = timeout(Duration::from_secs(2), server).await;

        let recorded = seen.lock().await;
        let names: Vec<&str> = recorded
            .iter()
            .filter_map(|v| v["cmd"].as_str())
            .collect();
        for expected in [
            "tts",
            "tts_stop",
            "set_volume",
            "show_audio_list",
            "play_audio",
            "stop_play",
            "delete_audio",
            "xmly_play",
            "xmly_pause",
            "xmly_stop",
            "xmly_next",
            "xmly_prev",
        ] {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
    }

    #[test]
    fn validates_robot_ipv4_addresses() {
        assert_eq!(parse_robot_ipv4(" 192.168.1.42 ").unwrap(), Ipv4Addr::new(192, 168, 1, 42));
        for bad in ["", "not-an-ip", "0.0.0.0", "255.255.255.255", "224.0.0.1"] {
            assert!(parse_robot_ipv4(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    #[ignore = "requires a Bumi robot broadcasting on UDP 9090 in the local LAN"]
    async fn live_bumi_wifi_discover_udp_9090() {
        let (_tx, mut lifetime) = watch::channel(());
        let devices = scan_udp_robots(Duration::from_secs(10), None, &mut lifetime)
            .await
            .unwrap();
        println!("UDP 9090 discovered {} Bumi robot(s): {devices:?}", devices.len());
    }
}
