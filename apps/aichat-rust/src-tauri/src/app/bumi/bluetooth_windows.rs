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
use windows::Storage::Streams::DataReader;

const ADDRESS: &str = "System.Devices.Aep.DeviceAddress";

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
            let list = services.Services().map_err(gatt_error)?;
            let count = list.Size().map_err(gatt_error)?;
            if count == 0 {
                last = format!("Windows 未返回 Bumi 控制服务（{mode:?}）");
            }
            for index in 0..count {
                let Ok(found) = list.GetAt(index) else { continue };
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
        use windows::Storage::Streams::DataWriter;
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
}

impl Drop for ControlLink {
    fn drop(&mut self) {
        self.remove_handler();
    }
}

fn robot_name(device: &DeviceInformation) -> Option<String> {
    let name = device.Name().ok()?.to_string();
    supported_name(&name).then_some(name)
}
