use super::{operation, Failure};
use tokio::sync::watch;
use crate::remote_voice::VoiceDevice;
use btleplug::api::Peripheral as _;
use btleplug::platform::{Peripheral, PeripheralId};
#[cfg(target_os = "macos")]
use uuid::Uuid;

// On Windows btleplug emits these two events from the advertisement watcher.
// Its peripheral list also contains explicitly added and previously seen devices.
#[cfg(target_os = "windows")]
pub(super) fn advertised_device(event: btleplug::api::CentralEvent) -> Option<PeripheralId> {
    use btleplug::api::CentralEvent::{DeviceDiscovered, DeviceUpdated};
    match event {
        DeviceDiscovered(id) | DeviceUpdated(id) => Some(id),
        _ => None,
    }
}

pub(super) fn requested_id(device: &str) -> Result<PeripheralId, Failure> {
    #[cfg(target_os = "macos")]
    {
        Uuid::parse_str(device)
            .map(Into::into)
            .map_err(|_| Failure::permanent("macOS 蓝牙设备 ID 必须是系统 CoreBluetooth UUID。"))
    }
    #[cfg(target_os = "windows")]
    {
        device
            .parse::<btleplug::api::BDAddr>()
            .map(Into::into)
            .map_err(|_| {
                Failure::permanent("Windows 蓝牙设备 ID 必须是 XX:XX:XX:XX:XX:XX 格式的地址。")
            })
    }
}

pub(super) fn remote_name(name: &str) -> bool {
    crate::remote_voice::paired::known_remote_name(name)
}

pub(super) fn unique(mut peripherals: Vec<Peripheral>) -> Vec<Peripheral> {
    let mut seen = std::collections::HashSet::new();
    peripherals.retain(|p| seen.insert(p.id()));
    peripherals
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(super) fn merge_discovered_devices(
    paired: Vec<VoiceDevice>,
    scanned: Vec<VoiceDevice>,
) -> Vec<VoiceDevice> {
    let mut merged = paired;
    for mut device in scanned {
        if let Some(existing) = merged
            .iter_mut()
            .find(|item| item.id.eq_ignore_ascii_case(&device.id))
        {
            existing.connected |= device.connected;
            if (existing.name.is_empty() || existing.name == "小米遥控器")
                && !device.name.is_empty()
                && device.name != "小米遥控器"
            {
                existing.name = device.name;
            }
        } else {
            device.paired.get_or_insert(false);
            merged.push(device);
        }
    }
    merged.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.unwrap_or(false).cmp(&a.paired.unwrap_or(false)))
            .then(a.name.cmp(&b.name))
            .then(a.id.cmp(&b.id))
    });
    merged
}

pub(super) async fn describe(
    peripherals: Vec<Peripheral>,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<VoiceDevice>, Failure> {
    let mut devices = Vec::new();
    for peripheral in unique(peripherals).into_iter().take(256) {
        let name = operation(cancel, peripheral.properties(), 3)
            .await?
            .and_then(|properties| properties.local_name)
            .unwrap_or_else(|| "小米遥控器".into());
        devices.push(VoiceDevice {
            id: peripheral.id().to_string(),
            name: name.chars().take(120).collect(),
            connected: operation(cancel, peripheral.is_connected(), 3).await?,
            paired: None,
        });
    }
    devices.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok(devices)
}

#[cfg(target_os = "macos")]
pub(super) async fn choose(
    peripherals: Vec<Peripheral>,
    cancel: &watch::Receiver<bool>,
) -> Result<Option<Peripheral>, Failure> {
    let mut peripherals = unique(peripherals);
    if peripherals.len() > 1 {
        return Err(Failure {
            message: "发现多个遥控器，请选择要使用的设备。".into(),
            retry: false,
            devices: Some(describe(peripherals, cancel).await?),
            incomplete_atvv: false,
            gatt_access_denied: false,
            unreachable: false,
            state: None,
        });
    }
    Ok(peripherals.pop())
}
