use super::error::{during, map_error};
#[cfg(windows)]
use super::windows_discovery;
use super::{disconnect, open_gatt};
use super::super::protocol::NOTIFY;
#[cfg(windows)]
use super::super::protocol::SERVICE;
use super::super::wifi;
use super::super::wifi_discovery::Discovery;
use super::super::wifi_protocol::{
    self, RobotIpAssembler, WifiConfigState, UDP_DISCOVERY_PORT,
};
use super::super::Device;
use btleplug::api::{Characteristic, Peripheral as _, WriteType};
use btleplug::platform::Peripheral;
use futures_util::{FutureExt, StreamExt};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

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
pub(super) async fn provision_wifi_over_ble(
    device: &Device,
    peripheral: &Peripheral,
    ssid: &str,
    password: &str,
    ble_psk: Option<&str>,
    discovery: Option<Discovery>,
    lifetime: &mut watch::Receiver<()>,
) -> Result<(std::net::Ipv4Addr, Option<String>), String> {
    let wifi_frame = wifi_protocol::build_ble_wifi_connect_frame(ssid, password, ble_psk)?;
    let (tx, write_type, mut ble_notifications) = open_gatt(peripheral, lifetime).await?;

    // On Windows, explicitly enable Notify CCCD through WinRT in parallel so
    // BLE NET_RESULT / ROBOT_IP_RESULT replies arrive even when btleplug chose Indicate.
    // Wait briefly for CCCD activation before sending WIFI_CONNECT so early replies aren't missed.
    #[cfg(windows)]
    let (mut winrt_rx, mut winrt_handle) =
        windows_discovery::spawn_notify_listener(peripheral.address().into(), SERVICE, NOTIFY);
    #[cfg(windows)]
    {
        let _ = winrt_handle.wait_ready().await;
    }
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
    let udp_wait = async move {
        if let Some(discovery) = discovery {
            match discovery
                .wait_for_robot(
                    Some(&expected_name),
                    Duration::from_secs(30),
                    &mut udp_life,
                )
                .await
            {
                Ok(found) => Ok(found),
                Err(_) => {
                    wifi::wait_for_udp_robot(
                        UDP_DISCOVERY_PORT,
                        Some(&expected_name),
                        Duration::from_secs(30),
                        &mut udp_life,
                    )
                    .await
                }
            }
        } else {
            wifi::wait_for_udp_robot(
                UDP_DISCOVERY_PORT,
                Some(&expected_name),
                Duration::from_secs(30),
                &mut udp_life,
            )
            .await
        }
    };
    tokio::pin!(udp_wait);
    let mut udp_active = true;
    let mut winrt_open = true;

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
            udp_res = &mut udp_wait, if udp_active => {
                udp_active = false;
                if let Ok(Some(found)) = udp_res {
                    if let Ok(ip) = found.perception_ip.parse::<std::net::Ipv4Addr>() {
                        resolved = Some((ip, Some(found.name)));
                        break;
                    }
                }
            }
            msg = winrt_rx.recv(), if winrt_open => {
                match msg {
                    Some(bytes) => {
                        if let Some(ip) = handle_ble_bytes(&bytes, &mut ip_assembler, &mut last_net_state) {
                            resolved = Some((ip, None));
                            break;
                        }
                    }
                    None => {
                        winrt_open = false;
                    }
                }
            }
            ble_msg = async {
                match ble_notifications.as_mut() {
                    Some(stream) => stream.next().await,
                    None => std::future::pending().await,
                }
            }, if ble_notifications.is_some() => {
                match ble_msg {
                    Some(value) => {
                        if value.uuid == NOTIFY {
                            if let Some(ip) = handle_ble_bytes(&value.value, &mut ip_assembler, &mut last_net_state) {
                                resolved = Some((ip, None));
                                break;
                            }
                        }
                    }
                    None => {
                        ble_notifications = None;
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
