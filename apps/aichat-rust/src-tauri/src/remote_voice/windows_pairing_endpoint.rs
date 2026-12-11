use super::{canonical_mac, BleAddressKind};
use std::time::Duration;
use tokio::sync::mpsc;
use windows::core::{Interface, HSTRING};
use windows::Devices::Bluetooth::{BluetoothAddressType, BluetoothLEDevice};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DeviceWatcher,
};
use windows::Foundation::{IPropertyValue, TypedEventHandler};

struct EndpointWatch {
    watcher: DeviceWatcher,
    added: i64,
    updated: Option<i64>,
    removed: Option<i64>,
}

impl Drop for EndpointWatch {
    fn drop(&mut self) {
        let _ = self.watcher.Stop();
        let _ = self.watcher.RemoveAdded(self.added);
        if let Some(token) = self.updated {
            let _ = self.watcher.RemoveUpdated(token);
        }
        if let Some(token) = self.removed {
            let _ = self.watcher.RemoveRemoved(token);
        }
    }
}

fn matches_endpoint_address(address: u64, value: &str) -> bool {
    canonical_mac(value)
        .and_then(|mac| u64::from_str_radix(&mac.replace(':', ""), 16).ok())
        == Some(address)
}

enum EndpointUse {
    Reconnect,
    Pair,
}

fn watch_endpoint(
    purpose: EndpointUse,
    address: u64,
    address_kind: Option<BleAddressKind>,
    found: mpsc::Sender<DeviceInformation>,
) -> windows::core::Result<EndpointWatch> {
    let address_selector = match address_kind {
        Some(kind) => {
            BluetoothLEDevice::GetDeviceSelectorFromBluetoothAddressWithBluetoothAddressType(
                address,
                match kind {
                    BleAddressKind::Public => BluetoothAddressType::Public,
                    BleAddressKind::Random => BluetoothAddressType::Random,
                },
            ).or_else(|error| match error.code().0 as u32 {
                // Older Windows 10 releases only implement the address overload.
                0x80004002 | 0x80004001 =>
                    BluetoothLEDevice::GetDeviceSelectorFromBluetoothAddress(address),
                _ => Err(error),
            })?
        }
        None => BluetoothLEDevice::GetDeviceSelectorFromBluetoothAddress(address)?,
    };
    // An existing bond is valid even while the remote is asleep. For a new
    // bond, Windows must first expose a pairable endpoint for this address.
    let other_property = match purpose {
        EndpointUse::Reconnect => "System.Devices.Aep.IsConnected",
        EndpointUse::Pair => "System.Devices.Aep.CanPair",
    };
    let filter = format!("({address_selector}) AND (System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#True OR {other_property}:=System.StructuredQueryType.Boolean#True)");
    let properties: windows_collections::IIterable<HSTRING> = vec![
        HSTRING::from("System.Devices.Aep.IsPaired"),
        HSTRING::from(other_property),
        HSTRING::from("System.Devices.Aep.DeviceAddress"),
    ]
    .into();
    let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &HSTRING::from(filter),
        &properties,
        DeviceInformationKind::AssociationEndpoint,
    )?;
    let added = watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
        move |_, info| {
            if let Some(info) = info.as_ref() {
                // The native address selector also includes an IssueInquiry
                // clause. Verify identity on the endpoint we would pair.
                let observed = info.Properties()
                    .and_then(|p| p.Lookup(&HSTRING::from("System.Devices.Aep.DeviceAddress")))
                    .and_then(|p| p.cast::<IPropertyValue>())
                    .and_then(|p| p.GetString());
                if observed.is_ok_and(|mac| matches_endpoint_address(address, &mac.to_string())) {
                    let _ = found.try_send(info.clone());
                }
            }
            Ok(())
        },
    ))?;
    let mut watch = EndpointWatch {
        watcher,
        added,
        updated: None,
        removed: None,
    };
    // The Bluetooth device enumerator requires all three handlers. A device
    // newly matching the AQS filter arrives via Added, including after a wake.
    let ignore_change =
        TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(|_, _| Ok(()));
    watch.updated = Some(watch.watcher.Updated(&ignore_change)?);
    watch.removed = Some(watch.watcher.Removed(&ignore_change)?);
    watch.watcher.Start()?;
    Ok(watch)
}

// The first matching endpoint is enough for a saved address. Waiting for the
// whole Bluetooth inventory can outlast startup even with an active HID link.
pub(super) async fn saved_endpoint(address: u64) -> windows::core::Result<Option<DeviceInformation>> {
    let (found, mut events) = mpsc::channel(1);
    let _watch = watch_endpoint(EndpointUse::Reconnect, address, None, found)?;
    Ok(tokio::time::timeout(Duration::from_millis(1200), events.recv()).await.ok().flatten())
}

pub(super) async fn pairing_endpoint(
    address: u64,
    address_kind: Option<BleAddressKind>,
) -> Result<DeviceInformation, String> {
    let (found, mut events) = mpsc::channel(1);
    let _watch = watch_endpoint(EndpointUse::Pair, address, address_kind, found).map_err(|e| {
        format!(
            "Windows 遥控器配对设备查询失败（0x{:08X}）。",
            e.code().0 as u32
        )
    })?;
    tokio::time::timeout(Duration::from_secs(15), events.recv())
        .await
        .map_err(|_| "Windows 在 15 秒内未列出该遥控器的已配对或可配对记录。请同时长按「主页 + 菜单」3～5 秒进入配对模式。")?
        .ok_or_else(|| "Windows 已停止查询可配对的遥控器。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use windows::Devices::Enumeration::DeviceWatcherStatus;

    #[test]
    fn pairing_matches_the_selected_address_and_rejects_other_endpoints() {
        let selected = 0xe855_40ee_4dd9;
        for address in ["E8:55:40:EE:4D:D9", "e8-55-40-ee-4d-d9", "E85540EE4DD9"] {
            assert!(matches_endpoint_address(selected, address));
        }
        for address in ["E8:55:40:EE:4D:D8", "MI RC", ""] {
            assert!(!matches_endpoint_address(selected, address));
        }
    }

    #[test]
    #[ignore = "read-only smoke test on a Windows host with Bluetooth"]
    fn windows_pairing_watcher_accepts_the_address_query_and_stops_on_drop() {
        let (found, _events) = mpsc::channel(1);
        let watch = watch_endpoint(EndpointUse::Pair, 0xc211_2233_4455, Some(BleAddressKind::Random), found)
            .expect("create and start the target-specific BLE endpoint watcher");
        let watcher = watch.watcher.clone();
        // The target address is fictitious. Windows may keep the inquiry active
        // until the caller stops it; a completed first enumeration is optional.
        assert!(matches!(watcher.Status().unwrap(),
            DeviceWatcherStatus::Started | DeviceWatcherStatus::EnumerationCompleted));

        drop(watch);
        let deadline = Instant::now() + Duration::from_secs(5);
        while watcher.Status().unwrap() == DeviceWatcherStatus::Stopping && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(watcher.Status().unwrap(), DeviceWatcherStatus::Stopped);
    }

    #[tokio::test]
    #[ignore = "read-only Windows test with an already connected Xiaomi remote identified by KEEPWORK_LIVE_REMOTE"]
    async fn live_saved_endpoint_finds_connected_xiaomi_without_gatt() {
        let requested = std::env::var("KEEPWORK_LIVE_REMOTE").expect("set the connected remote's address");
        let mac = canonical_mac(&requested).expect("expected a Bluetooth MAC address");
        let numeric = u64::from_str_radix(&mac.replace(':', ""), 16).unwrap();
        let started = Instant::now();
        let endpoint = saved_endpoint(numeric).await.expect("read Windows endpoint")
            .expect("the saved-address watcher did not report the connected remote");
        let elapsed = started.elapsed();
        let properties = endpoint.Properties().unwrap();
        let address = properties.Lookup(&HSTRING::from("System.Devices.Aep.DeviceAddress")).unwrap()
            .cast::<IPropertyValue>().unwrap().GetString().unwrap();
        assert!(matches_endpoint_address(numeric, &address.to_string()));
        assert!(super::super::known_remote_name(&endpoint.Name().unwrap().to_string()));
        let connected = properties.Lookup(&HSTRING::from("System.Devices.Aep.IsConnected")).unwrap()
            .cast::<IPropertyValue>().unwrap().GetBoolean().unwrap();
        assert!(connected, "Windows returned a saved endpoint that is currently disconnected");
        eprintln!("Saved connected Xiaomi endpoint was found in {} ms", elapsed.as_millis());
    }
}
