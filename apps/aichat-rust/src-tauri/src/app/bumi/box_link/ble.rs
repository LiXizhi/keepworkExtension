use super::super::bluetooth::{
    error::{ble_error, during},
    powered_adapter, Adapters,
};
use btleplug::{
    api::{
        Central, CentralEvent, CentralState, CharPropFlags, Peripheral as _, ScanFilter, WriteType,
    },
    platform::{Adapter, Peripheral},
};
use futures_util::StreamExt;
use serde::Serialize;
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};
use uuid::Uuid;

const SERVICE: Uuid = Uuid::from_u128(0x0000ffff_0000_1000_8000_00805f9b34fb);
const WRITE: Uuid = Uuid::from_u128(0x0000ff01_0000_1000_8000_00805f9b34fb);
const NOTIFY: Uuid = Uuid::from_u128(0x0000ff02_0000_1000_8000_00805f9b34fb);
const SET_STA_MODE: u8 = 0x08;
const STA_SSID: u8 = 0x09;
const STA_PASSWORD: u8 = 0x0d;
const CONNECT_AP: u8 = 0x0c;
const WIFI_REPORT: u8 = 0x3d;
const ERROR_REPORT: u8 = 0x49;
const FRAGMENT: u8 = 0x10;
const DEVICE_TO_CLIENT: u8 = 0x04;
const MAX_REPORT: usize = 4096;
const WIFI_CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(12);
const WIFI_ATTEMPTS: u8 = 15;
const NO_CONFIRMATION: &str =
    "蓝牙已断开，尚未收到盒子联网确认。请扫描局域网确认结果，或重新进入配网模式。";

#[derive(Clone, Serialize)]
pub(in crate::app) struct Device {
    id: String,
    name: String,
}

#[derive(Default)]
pub(in crate::app::bumi) struct Provisioner {
    // Keep a separate central so box scans never clear the robot's peripherals.
    adapters: Option<Adapters>,
    discovery: Option<Discovery>,
}

struct Discovery {
    adapter: Adapter,
    devices: Vec<(Device, Peripheral)>,
}

impl Provisioner {
    pub(super) async fn scan(
        &mut self,
        cancelled: &mut watch::Receiver<()>,
    ) -> Result<Vec<Device>, String> {
        self.discovery = None;
        let adapter = powered_adapter(&mut self.adapters, cancelled).await?;
        during(cancelled, 3, async {
            adapter.clear_peripherals().await.map_err(ble_error)
        })
        .await?;

        // On Windows the scan response contains the name and may not include
        // the service UUID carried in the primary advertisement.
        let scanning = during(cancelled, 12, async {
            adapter
                .start_scan(ScanFilter::default())
                .await
                .map_err(ble_error)?;
            sleep(Duration::from_secs(8)).await;
            Ok(())
        })
        .await;
        let stopped = timeout(Duration::from_secs(3), adapter.stop_scan()).await;
        scanning?;
        stopped
            .map_err(|_| "停止盒子蓝牙扫描超时。")?
            .map_err(ble_error)?;

        let devices = during(cancelled, 5, async {
            if adapter.adapter_state().await.map_err(ble_error)? == CentralState::PoweredOff {
                return Err("系统蓝牙已关闭。".into());
            }
            let mut devices = Vec::new();
            for peripheral in adapter.peripherals().await.map_err(ble_error)? {
                let Ok(Some(properties)) = peripheral.properties().await else {
                    continue;
                };
                let name = [properties.advertisement_name, properties.local_name]
                    .into_iter()
                    .flatten()
                    .find(|name| is_box_name(name));
                if let Some(name) = name {
                    let device = Device {
                        id: peripheral.id().to_string(),
                        name,
                    };
                    devices.push((device, peripheral));
                }
            }
            devices.sort_by(|(a, _), (b, _)| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
            devices.truncate(super::MAX_DEVICES);
            Ok(devices)
        })
        .await?;
        let reply = devices.iter().map(|(device, _)| device.clone()).collect();
        self.discovery = Some(Discovery { adapter, devices });
        Ok(reply)
    }

    pub(super) async fn provision(
        &mut self,
        device_id: &str,
        ssid: &str,
        password: &str,
        send_only: bool,
        cancelled: &mut watch::Receiver<()>,
        log: &(impl Fn(&str) + Sync),
    ) -> Result<(), String> {
        validate_credentials(ssid, password)?;
        let rescan = "请重新扫描并选择要配网的盒子。";
        let discovery = self.discovery.as_ref().ok_or(rescan)?;
        let (_, peripheral) = discovery
            .devices
            .iter()
            .find(|(device, _)| device.id == device_id)
            .ok_or(rescan)?;
        let result = provision(
            &discovery.adapter,
            peripheral,
            ssid,
            password,
            send_only,
            cancelled,
            log,
        )
        .await;
        // The firmware releases Bluetooth after the client disconnects.
        let _ = timeout(Duration::from_secs(3), peripheral.disconnect()).await;
        if result.is_ok() && !send_only {
            self.discovery = None;
        }
        result
    }
}

fn is_box_name(name: &str) -> bool {
    name.strip_prefix("BUMI_")
        .is_some_and(|mac| mac.len() == 12 && mac.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn validate_credentials(ssid: &str, password: &str) -> Result<(), String> {
    if ssid.is_empty() || ssid.len() > 32 || ssid.contains('\0') {
        return Err("Wi-Fi 名称须为 1–32 个 UTF-8 字节，且不能包含 NUL 字符。".into());
    }
    if password.len() > 64 || password.contains('\0') {
        return Err("Wi-Fi 密码最多 64 个 UTF-8 字节，且不能包含 NUL 字符。".into());
    }
    Ok(())
}

async fn provision(
    adapter: &Adapter,
    peripheral: &Peripheral,
    ssid: &str,
    password: &str,
    send_only: bool,
    cancelled: &mut watch::Receiver<()>,
    log: &(impl Fn(&str) + Sync),
) -> Result<(), String> {
    let (mut events, mut notifications, write, mut sequence) = during(cancelled, 15, async {
        log("正在建立蓝牙连接…");
        let events = adapter.events().await.map_err(ble_error)?;
        peripheral.connect().await.map_err(ble_error)?;
        log("蓝牙已连接，正在发现 BluFi 服务…");
        peripheral.discover_services().await.map_err(ble_error)?;
        let services = peripheral.services();
        let service = services
            .iter()
            .find(|service| service.uuid == SERVICE)
            .ok_or("该盒子未提供 BluFi 服务，请确认已进入蓝牙配网模式。")?;
        let write = service
            .characteristics
            .iter()
            .find(|c| c.uuid == WRITE && c.properties.contains(CharPropFlags::WRITE))
            .ok_or("该盒子的 BluFi 写入特征不可用。")?;
        let notify = service
            .characteristics
            .iter()
            .find(|c| c.uuid == NOTIFY && c.properties.contains(CharPropFlags::NOTIFY))
            .ok_or("该盒子的 BluFi 通知特征不可用。")?;
        let notifications = peripheral.notifications().await.map_err(ble_error)?;
        log("已找到 BluFi 服务，正在订阅盒子通知…");
        peripheral.subscribe(notify).await.map_err(ble_error)?;

        log("通知订阅成功，正在发送 Wi-Fi 设置…");
        let mut sequence = 0;
        for (kind, bytes) in [
            (SET_STA_MODE, &[1][..]),
            (STA_SSID, ssid.as_bytes()),
            (STA_PASSWORD, password.as_bytes()),
        ] {
            for frame in encode_frames(kind, bytes, &mut sequence) {
                peripheral
                    .write(write, &frame, WriteType::WithResponse)
                    .await
                    .map_err(|_| "无法向盒子发送配网设置，请确认盒子仍在蓝牙范围内。")?;
            }
        }
        Ok((events, notifications, write.clone(), sequence))
    })
    .await?;

    let id = peripheral.id();
    for attempt in 1..=WIFI_ATTEMPTS {
        let connect = async {
            if !send_only {
                log(&format!(
                    "正在连接 Wi-Fi（第 {attempt}/{WIFI_ATTEMPTS} 次尝试）…"
                ));
            }
            // Keep the BluFi session and packet sequence. The box already has the settings.
            let frame = [CONNECT_AP, 0, sequence, 0];
            sequence = sequence.wrapping_add(1);
            timeout(
                Duration::from_secs(3),
                peripheral.write(&write, &frame, WriteType::WithResponse),
            )
            .await
            .map_err(|_| "发送 Wi-Fi 连接命令超时。")?
            .map_err(|_| "无法向盒子发送 Wi-Fi 连接命令，请确认蓝牙仍已连接。")?;
            if send_only {
                log("已发送 Wi-Fi 连接命令，接下来通过局域网验证盒子连接。");
                return Ok(None);
            }
            log(&format!(
                "已发送 Wi-Fi 连接命令，等待盒子确认联网（最多 {} 秒）…",
                WIFI_CONFIRMATION_TIMEOUT.as_secs()
            ));

            let mut decoder = ReportDecoder::default();
            let report = async {
                loop {
                    tokio::select! {
                        biased;
                        notification = notifications.next() => {
                            let notification = notification.ok_or(NO_CONFIRMATION)?;
                            if notification.service_uuid == SERVICE && notification.uuid == NOTIFY {
                                match decoder.receive(&notification.value, log)? {
                                    WifiReport::Pending => {}
                                    WifiReport::Connected => return Ok(None),
                                    WifiReport::Failed(reason) => return Ok(Some(reason)),
                                }
                            }
                        }
                        event = events.next() => match event {
                            Some(CentralEvent::DeviceDisconnected(lost)) if lost == id => {
                                return Err(NO_CONFIRMATION.into());
                            }
                            None => return Err(NO_CONFIRMATION.into()),
                            _ => {}
                        }
                    }
                }
            };
            wait_for_confirmation(report).await
        };
        let result = tokio::select! {
            biased;
            _ = cancelled.changed() => return Err(super::CANCELLED.into()),
            result = connect => result,
        };
        match result? {
            None => return Ok(()),
            Some(reason) if attempt == WIFI_ATTEMPTS => {
                return Err(format!("已尝试 {WIFI_ATTEMPTS} 次。{reason}"));
            }
            Some(reason) => log(&format!("第 {attempt} 次尝试失败。{reason}")),
        }
    }
    unreachable!("the last Wi-Fi attempt always returns")
}

async fn wait_for_confirmation(
    report: impl std::future::Future<Output = Result<Option<String>, String>>,
) -> Result<Option<String>, String> {
    timeout(WIFI_CONFIRMATION_TIMEOUT, report)
        .await
        .unwrap_or_else(|_| {
            Ok(Some(
                "等待盒子联网确认超时。请扫描局域网确认结果，或检查 Wi-Fi 设置后重试。".into(),
            ))
        })
}

fn encode_frames(kind: u8, mut bytes: &[u8], sequence: &mut u8) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    while bytes.len() > 16 {
        let mut frame = vec![kind, FRAGMENT, *sequence, 16];
        *sequence = sequence.wrapping_add(1);
        frame.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        frame.extend_from_slice(&bytes[..14]);
        frames.push(frame);
        bytes = &bytes[14..];
    }
    let mut frame = vec![kind, 0, *sequence, bytes.len() as u8];
    *sequence = sequence.wrapping_add(1);
    frame.extend_from_slice(bytes);
    frames.push(frame);
    frames
}

#[derive(Default)]
struct ReportDecoder {
    fragments: Option<Fragments>,
}

#[derive(Debug, PartialEq, Eq)]
enum WifiReport {
    Pending,
    Connected,
    Failed(String),
}

struct Fragments {
    kind: u8,
    next_sequence: u8,
    remaining: usize,
    bytes: Vec<u8>,
}

impl ReportDecoder {
    fn receive(&mut self, frame: &[u8], log: &impl Fn(&str)) -> Result<WifiReport, String> {
        let malformed = "盒子返回了无效的 BluFi 数据。";
        let [kind @ (WIFI_REPORT | ERROR_REPORT), flags, sequence, len, bytes @ ..] = frame else {
            return Ok(WifiReport::Pending);
        };
        if bytes.len() != usize::from(*len) || flags & !(FRAGMENT | DEVICE_TO_CLIENT) != 0 {
            return Err(malformed.into());
        }
        let fragments = self.fragments.take();
        let remaining = if let Some(parts) = &fragments {
            if parts.kind != *kind || parts.next_sequence != *sequence {
                return Err(malformed.into());
            }
            Some(parts.remaining)
        } else {
            None
        };
        if flags & FRAGMENT != 0 {
            let [lo, hi, chunk @ ..] = bytes else {
                return Err(malformed.into());
            };
            let total = usize::from(u16::from_le_bytes([*lo, *hi]));
            if chunk.is_empty()
                || total <= chunk.len()
                || total > MAX_REPORT
                || remaining.is_some_and(|remaining| remaining != total)
            {
                return Err(malformed.into());
            }
            let mut collected = fragments.map_or_else(Vec::new, |parts| parts.bytes);
            collected.extend_from_slice(chunk);
            self.fragments = Some(Fragments {
                kind: *kind,
                next_sequence: sequence.wrapping_add(1),
                remaining: total - chunk.len(),
                bytes: collected,
            });
            return Ok(WifiReport::Pending);
        }
        let assembled;
        let payload = if let Some(mut parts) = fragments {
            if parts.remaining != bytes.len() {
                return Err(malformed.into());
            }
            parts.bytes.extend_from_slice(bytes);
            assembled = parts.bytes;
            &assembled
        } else {
            bytes
        };
        match (*kind, payload) {
            (WIFI_REPORT, [_, 0, _, ..]) => Ok(WifiReport::Connected),
            (WIFI_REPORT, [_, 2, _, ..]) => {
                log("盒子正在连接 Wi-Fi（状态 2）。");
                Ok(WifiReport::Pending)
            }
            (WIFI_REPORT, [_, 3, _, ..]) => {
                log("盒子已关联 Wi-Fi，正在等待 IP 地址（状态 3）。");
                Ok(WifiReport::Pending)
            }
            (WIFI_REPORT, [_, 1, _, extra @ ..]) => Ok(WifiReport::Failed(wifi_failure(extra))),
            (WIFI_REPORT, [_, state, _, ..]) => {
                Err(format!("盒子返回未知的 Wi-Fi 状态（{state}）。"))
            }
            (ERROR_REPORT, [code, ..]) => Err(format!("盒子返回 BluFi 错误（0x{code:02X}）。")),
            _ => Err(malformed.into()),
        }
    }
}

fn wifi_failure(mut extra: &[u8]) -> String {
    // BluFi report extensions use a data subtype, length, then value.
    while let [kind, len, rest @ ..] = extra {
        let Some((value, remaining)) = rest.split_at_checked(usize::from(*len)) else {
            break;
        };
        if let (0x15, [reason]) = (*kind, value) {
            let hint = match reason {
                201 => "未找到目标热点。请检查 Wi-Fi 名称、频段和信号。",
                202 => "认证失败。请检查 Wi-Fi 密码和路由器的安全模式。",
                15 | 204 => "Wi-Fi 握手超时。请检查密码、信号和路由器的安全模式。",
                _ => "请检查路由器和盒子的 Wi-Fi 设置。",
            };
            return format!("盒子未能连接 Wi-Fi（状态 1，原因码 {reason}）。{hint}");
        }
        extra = remaining;
    }
    "盒子未能连接 Wi-Fi（状态 1，未提供原因码）。请检查 Wi-Fi 名称、频段和密码。".into()
}

#[cfg(test)]
mod tests;
