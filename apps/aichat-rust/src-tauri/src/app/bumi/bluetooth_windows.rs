use super::{supported_name, PERMISSION};
use btleplug::platform::PeripheralId;
use windows::core::{Interface, Ref, GUID, HSTRING};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattCharacteristicProperties,
    GattClientCharacteristicConfigurationDescriptorValue as Cccd, GattCommunicationStatus,
    GattDeviceService, GattValueChangedEventArgs,
};
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice,
};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationCollection};
use windows::Foundation::{IPropertyValue, TypedEventHandler};
use windows::Storage::Streams::{ByteOrder, DataReader, DataWriter};

const ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
const CCCD: GUID = GUID::from_u128(0x00002902_0000_1000_8000_00805f9b34fb);

fn notification_update(flags: u16) -> Option<u16> {
    (flags & 1 == 0).then_some(flags | 1)
}

#[test]
fn duplicate_cccd_enables_only_missing_notify_bits() {
    // NTXB after WinRT subscribes: handle 26 is off, handle 27 is on.
    assert_eq!([0, 1].map(notification_update), [Some(1), None]);
    assert_eq!([1, 0].map(notification_update), [None, Some(1)]);
    assert_eq!([2, 3].map(notification_update), [Some(3), None]);
}

/// Some NTXB devices have two 0x2902 descriptors on the same RX characteristic.
/// btleplug indexes descriptors by UUID, losing the distinct attribute handles.
/// Prime the duplicate descriptors before btleplug takes exclusive service access.
/// Its normal subscription still owns the ValueChanged handler for this connection.
pub(super) async fn enable_duplicate_cccds(address: u64) -> Result<(), String> {
    let link = ControlLink::open(address, super::SERVICE, super::NOTIFY).await?;
    let result = link
        .characteristic
        .GetDescriptorsForUuidAsync(CCCD)
        .map_err(gatt_error)?
        .await
        .map_err(gatt_error)?;
    check_cccd_status(result.Status().map_err(gatt_error)?)?;
    let descriptors = {
        let list = result.Descriptors().map_err(gatt_error)?;
        let count = list.Size().map_err(gatt_error)?;
        if count < 2 || !link.properties()?.0 {
            return Ok(());
        }
        (0..count)
            .map(|i| list.GetAt(i))
            .collect::<windows::core::Result<Vec<_>>>()
            .map_err(gatt_error)?
    };
    link.write_cccd(Some(Subscription::Notify)).await?;
    for descriptor in descriptors {
        let result = descriptor
            .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
            .map_err(gatt_error)?
            .await
            .map_err(gatt_error)?;
        check_cccd_status(result.Status().map_err(gatt_error)?)?;
        let reader =
            DataReader::FromBuffer(&result.Value().map_err(gatt_error)?).map_err(gatt_error)?;
        reader
            .SetByteOrder(ByteOrder::LittleEndian)
            .map_err(gatt_error)?;
        let bits = reader.ReadUInt16().map_err(gatt_error)?;
        #[cfg(test)]
        println!("CCCD {:?} before repair: {bits}", descriptor.AttributeHandle());
        if let Some(update) = notification_update(bits) {
            let writer = DataWriter::new().map_err(gatt_error)?;
            writer
                .SetByteOrder(ByteOrder::LittleEndian)
                .map_err(gatt_error)?;
            writer.WriteUInt16(update).map_err(gatt_error)?;
            let write = descriptor
                .WriteValueAsync(&writer.DetachBuffer().map_err(gatt_error)?)
                .map_err(gatt_error)?;
            let status = write.await.map_err(gatt_error)?;
            check_cccd_status(status)?;
        }
    }
    Ok(())
}

fn check_cccd_status(status: GattCommunicationStatus) -> Result<(), String> {
    if status == GattCommunicationStatus::Success {
        Ok(())
    } else {
        Err(format!("无法启用 Bumi 蓝牙回包通知（{status:?}），请重新连接。"))
    }
}

pub(super) const CLASSIC_ONLY: &str = "Windows 显示 Bumi 的经典蓝牙已连接，但未发现机器人控制所需的低功耗蓝牙（BLE）。请断开其他电脑或手机上的 Bumi 控制连接，再试一次。";

fn lookup_error(error: windows::core::Error) -> String {
    if matches!(error.code().0 as u32, 0x80070005 | 0x80070522) {
        PERMISSION.into()
    } else {
        format!("无法查询 Windows 蓝牙设备（{error}）")
    }
}

pub(super) async fn connected_robots() -> Result<Vec<(PeripheralId, String)>, String> {
    let selector =
        BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected)
            .map_err(lookup_error)?;
    let query = {
        let properties: windows_collections::IIterable<HSTRING> =
            vec![HSTRING::from(ADDRESS)].into();
        DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(&selector, &properties)
            .map_err(lookup_error)?
    };
    let mut robots = Vec::new();
    for device in records(query.await.map_err(lookup_error)?)? {
        let Some(name) = robot_name(&device) else {
            continue;
        };
        let address = device
            .Properties()
            .and_then(|properties| properties.Lookup(&HSTRING::from(ADDRESS)))
            .and_then(|value| value.cast::<IPropertyValue>())
            .and_then(|value| value.GetString());
        if let Ok(address) = address {
            if let Ok(address) = address.to_string().parse::<btleplug::api::BDAddr>() {
                robots.push((PeripheralId::from(address), name));
            }
        }
    }
    Ok(robots)
}

pub(super) async fn classic_robot_connected() -> Result<bool, String> {
    let selector =
        BluetoothDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected)
            .map_err(lookup_error)?;
    let devices = DeviceInformation::FindAllAsyncAqsFilter(&selector)
        .map_err(lookup_error)?
        .await
        .map_err(lookup_error)?;
    Ok(records(devices)?.any(|device| robot_name(&device).is_some()))
}

fn records(
    devices: DeviceInformationCollection,
) -> Result<impl Iterator<Item = DeviceInformation>, String> {
    let count = devices.Size().map_err(lookup_error)?;
    Ok((0..count).filter_map(move |index| devices.GetAt(index).ok()))
}

/// Which CCCD value to request. CoreBluetooth enables notifications when a
/// characteristic offers both; btleplug's WinRT backend prefers indications.
/// Bumi only replies to the notification bit, so Windows must match macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Subscription {
    Notify,
    Indicate,
}

pub(super) fn subscription_for(notify: bool, indicate: bool) -> Option<Subscription> {
    if notify {
        Some(Subscription::Notify)
    } else if indicate {
        Some(Subscription::Indicate)
    } else {
        None
    }
}

fn gatt_error(error: windows::core::Error) -> String {
    format!("Windows 蓝牙 GATT 操作失败（{error}）")
}

fn guid(uuid: uuid::Uuid) -> GUID {
    GUID::from_u128(uuid.as_u128())
}

/// The Bumi notify characteristic opened through WinRT. It shares the
/// system GATT connection that btleplug already opened for the same address.
pub(super) struct ControlLink {
    _device: BluetoothLEDevice,
    _service: GattDeviceService,
    characteristic: GattCharacteristic,
    token: Option<i64>,
}

impl ControlLink {
    pub(super) async fn open(
        address: u64,
        service: uuid::Uuid,
        notify: uuid::Uuid,
    ) -> Result<Self, String> {
        let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)
            .map_err(gatt_error)?
            .await
            .map_err(gatt_error)?;
        let mut last = String::from("未找到 Bumi 控制通知特征。");
        for mode in [BluetoothCacheMode::Uncached, BluetoothCacheMode::Cached] {
            let services = match device
                .GetGattServicesForUuidWithCacheModeAsync(guid(service), mode)
                .map_err(gatt_error)?
                .await
            {
                Ok(services) => services,
                Err(error) => {
                    last = gatt_error(error);
                    continue;
                }
            };
            if services.Status().map_err(gatt_error)? != GattCommunicationStatus::Success {
                last = format!("Windows 无法读取 Bumi 控制服务（{:?}）", services.Status());
                continue;
            }
            let found_services = {
                let list = services.Services().map_err(gatt_error)?;
                (0..list.Size().map_err(gatt_error)?)
                    .filter_map(|i| list.GetAt(i).ok())
                    .collect::<Vec<_>>()
            };
            if found_services.is_empty() {
                last = format!("Windows 未返回 Bumi 控制服务（{mode:?}）");
            }
            for found in found_services {
                let result = match found
                    .GetCharacteristicsForUuidWithCacheModeAsync(guid(notify), mode)
                {
                    Ok(operation) => operation.await,
                    Err(error) => Err(error),
                };
                let result = match result {
                    Ok(result) => result,
                    Err(error) => {
                        last = format!("{mode:?} 特征查询失败：{}", gatt_error(error));
                        continue;
                    }
                };
                let status = result.Status().map_err(gatt_error)?;
                if status != GattCommunicationStatus::Success {
                    last = format!("{mode:?} 特征查询状态 {status:?}");
                    continue;
                }
                let characteristics = result.Characteristics().map_err(gatt_error)?;
                if characteristics.Size().unwrap_or(0) == 0 {
                    last = format!("{mode:?} 服务中没有通知特征");
                }
                if let Ok(characteristic) = characteristics.GetAt(0) {
                    return Ok(Self {
                        _device: device,
                        _service: found,
                        characteristic,
                        token: None,
                    });
                }
            }
        }
        Err(last)
    }

    /// Write to another characteristic in the same control service. Probe-only:
    /// the product writes through btleplug.
    #[cfg(test)]
    pub(super) async fn write_without_response(
        &self,
        uuid: uuid::Uuid,
        data: &[u8],
    ) -> Result<(), String> {
        use windows::Devices::Bluetooth::GenericAttributeProfile::GattWriteOption;
        let result = self
            ._service
            .GetCharacteristicsForUuidWithCacheModeAsync(guid(uuid), BluetoothCacheMode::Cached)
            .map_err(gatt_error)?
            .await
            .map_err(gatt_error)?;
        let characteristic = result
            .Characteristics()
            .map_err(gatt_error)?
            .GetAt(0)
            .map_err(gatt_error)?;
        let writer = DataWriter::new().map_err(gatt_error)?;
        writer.WriteBytes(data).map_err(gatt_error)?;
        let status = characteristic
            .WriteValueWithOptionAsync(
                &writer.DetachBuffer().map_err(gatt_error)?,
                GattWriteOption::WriteWithoutResponse,
            )
            .map_err(gatt_error)?
            .await
            .map_err(gatt_error)?;
        if status == GattCommunicationStatus::Success {
            Ok(())
        } else {
            Err(format!("写入失败（{status:?}）"))
        }
    }

    /// `(notify, indicate)` property bits reported by Windows.
    pub(super) fn properties(&self) -> Result<(bool, bool), String> {
        let properties = self
            .characteristic
            .CharacteristicProperties()
            .map_err(gatt_error)?;
        Ok((
            properties.contains(GattCharacteristicProperties::Notify),
            properties.contains(GattCharacteristicProperties::Indicate),
        ))
    }

    pub(super) async fn read_cccd(&self) -> Result<String, String> {
        let result = self
            .characteristic
            .ReadClientCharacteristicConfigurationDescriptorAsync()
            .map_err(gatt_error)?
            .await
            .map_err(gatt_error)?;
        let status = result.Status().map_err(gatt_error)?;
        if status != GattCommunicationStatus::Success {
            return Err(format!("CCCD 读取失败（{status:?}）"));
        }
        let value = result
            .ClientCharacteristicConfigurationDescriptor()
            .map_err(gatt_error)?;
        Ok(format!("{value:?} (0x{:04x})", value.0))
    }

    pub(super) async fn write_cccd(&self, subscription: Option<Subscription>) -> Result<(), String> {
        let value = match subscription {
            Some(Subscription::Notify) => Cccd::Notify,
            Some(Subscription::Indicate) => Cccd::Indicate,
            None => Cccd::None,
        };
        let status = self
            .characteristic
            .WriteClientCharacteristicConfigurationDescriptorAsync(value)
            .map_err(gatt_error)?
            .await
            .map_err(gatt_error)?;
        if status == GattCommunicationStatus::Success {
            Ok(())
        } else {
            Err(format!("Windows 未能开启 Bumi 蓝牙通知（{status:?}）"))
        }
    }

    /// Forward every value change on this characteristic. Replaces any
    /// handler this link installed earlier.
    pub(super) fn on_value(&mut self, sink: impl Fn(Vec<u8>) + Send + 'static) -> Result<(), String> {
        self.remove_handler();
        let handler = TypedEventHandler::new(
            move |_: Ref<GattCharacteristic>, args: Ref<GattValueChangedEventArgs>| {
                if let Ok(args) = args.ok() {
                    let buffer = args.CharacteristicValue()?;
                    let reader = DataReader::FromBuffer(&buffer)?;
                    let mut value = vec![0u8; reader.UnconsumedBufferLength()? as usize];
                    reader.ReadBytes(&mut value)?;
                    sink(value);
                }
                Ok(())
            },
        );
        self.token = Some(self.characteristic.ValueChanged(&handler).map_err(gatt_error)?);
        Ok(())
    }

    fn remove_handler(&mut self) {
        if let Some(token) = self.token.take() {
            let _ = self.characteristic.RemoveValueChanged(token);
        }
    }

    /// Explicitly close WinRT GATT service and BluetoothLEDevice handles so
    /// Windows releases the underlying BLE ACL link instead of keeping it open.
    pub(super) fn close(&mut self) {
        self.remove_handler();
        let _ = self._service.Close();
        let _ = self._device.Close();
    }
}

impl Drop for ControlLink {
    fn drop(&mut self) {
        self.close();
    }
}

fn robot_name(device: &DeviceInformation) -> Option<String> {
    let name = device.Name().ok()?.to_string();
    supported_name(&name).then_some(name)
}

pub(super) struct WinrtNotifyHandle {
    ready_rx: Option<tokio::sync::oneshot::Receiver<bool>>,
    stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
    done_rx: tokio::sync::oneshot::Receiver<()>,
}

impl WinrtNotifyHandle {
    /// Wait briefly for the WinRT listener thread to open the GATT notify
    /// characteristic and write `Cccd::Notify` before sending provisioning frames.
    pub(super) async fn wait_ready(&mut self) -> bool {
        let Some(ready_rx) = self.ready_rx.take() else {
            return false;
        };
        tokio::time::timeout(std::time::Duration::from_secs(2), ready_rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false)
    }

    /// Signal the WinRT listener thread to clear CCCD and `Close()` its
    /// `GattDeviceService` / `BluetoothLEDevice` handles, then wait briefly
    /// for release to finish before btleplug disconnects.
    pub(super) async fn stop(mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.done_rx).await;
    }
}

/// Open a WinRT Notify subscription on a dedicated thread so the `!Send`
/// WinRT COM objects stay confined to one thread while forwarding packets
/// over a `Send` channel. Call `handle.wait_ready().await` before writing
/// commands and `handle.stop().await` to release WinRT handles.
pub(super) fn spawn_notify_listener(
    address: u64,
    service: uuid::Uuid,
    notify: uuid::Uuid,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    WinrtNotifyHandle,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<bool>();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = ready_tx.send(false);
            let _ = done_tx.send(());
            return;
        };
        rt.block_on(async move {
            let mut ready_tx = Some(ready_tx);
            if let Ok(mut link) = ControlLink::open(address, service, notify).await {
                if link
                    .on_value(move |value| {
                        let _ = tx.send(value);
                    })
                    .is_ok()
                {
                    let subscribed = link.write_cccd(Some(Subscription::Notify)).await.is_ok();
                    if let Some(tx) = ready_tx.take() {
                        let _ = tx.send(subscribed);
                    }
                    let _ = stop_rx.await;
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(800),
                        link.write_cccd(None),
                    )
                    .await;
                }
                link.close();
            }
            if let Some(tx) = ready_tx.take() {
                let _ = tx.send(false);
            }
            let _ = done_tx.send(());
        });
    });
    (
        rx,
        WinrtNotifyHandle {
            ready_rx: Some(ready_rx),
            stop_tx: Some(stop_tx),
            done_rx,
        },
    )
}

/// Find any Windows-connected Bumi BLE devices (matching `target_name` or any
/// `NTX*` robot), clear Notify CCCD if reachable, explicitly `Close()` WinRT
/// GATT/device handles, and return their `PeripheralId`s so btleplug can also
/// drop its cached handles.
pub(super) async fn disconnect_connected_robots(
    target_name: Option<String>,
    service: uuid::Uuid,
    notify: uuid::Uuid,
) -> Vec<PeripheralId> {
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<Vec<PeripheralId>>();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = done_tx.send(Vec::new());
            return;
        };
        let ids = rt.block_on(async move {
            let Ok(robots) = connected_robots().await else {
                return Vec::new();
            };
            let target = target_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut matched = Vec::new();
            for (id, name) in robots {
                let matches_target = target.is_none_or(|t| {
                    name.eq_ignore_ascii_case(t)
                        || name.to_ascii_lowercase().contains(&t.to_ascii_lowercase())
                        || t.to_ascii_lowercase().contains(&name.to_ascii_lowercase())
                });
                if !matches_target {
                    continue;
                }
                if let Ok(addr) = id.to_string().parse::<btleplug::api::BDAddr>() {
                    let raw_addr: u64 = addr.into();
                    if let Ok(mut link) = ControlLink::open(raw_addr, service, notify).await {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_millis(600),
                            link.write_cccd(None),
                        )
                        .await;
                        link.close();
                    } else if let Ok(op) = BluetoothLEDevice::FromBluetoothAddressAsync(raw_addr) {
                        if let Ok(device) = op.await {
                            let _ = device.Close();
                        }
                    }
                }
                matched.push(id);
            }
            matched
        });
        let _ = done_tx.send(ids);
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), done_rx)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}
