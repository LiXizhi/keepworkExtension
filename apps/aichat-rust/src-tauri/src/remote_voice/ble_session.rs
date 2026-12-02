//! Windows ATVV session built on the system GATT cache. A paired remote may bring
//! its link up only briefly for each key press, so discovery must work while the
//! link is down and the session must survive link loss instead of being rebuilt.
use super::{Failure, AUDIO, CONTROL, SERVICE, TX, wake::ConnectionWatch};
use btleplug::api::{CharPropFlags, Characteristic, Service, ValueNotification};
use futures_util::Stream;
use std::collections::BTreeSet;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use uuid::Uuid;
use windows::core::GUID;
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothLEDevice,
    GenericAttributeProfile::{
        GattCharacteristic, GattCharacteristicProperties,
        GattClientCharacteristicConfigurationDescriptorValue as Descriptor, GattCommunicationStatus,
        GattDeviceService, GattValueChangedEventArgs, GattWriteOption,
    },
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

/// Windows refuses to enumerate HID characteristics for applications.
const HID: Uuid = Uuid::from_u128(0x0000_1812_0000_1000_8000_00805f9b34fb);

fn plain(error: windows::core::Error) -> Failure {
    // WinRT reports a device that vanished mid-operation as ERROR_CANCELLED.
    if error.code().0 as u32 == 0x8007_04C7 {
        Failure::temporary("遥控器连接已中断，按键唤醒后将重试。")
    } else {
        Failure::temporary(&error.to_string())
    }
}
fn uuid(guid: GUID) -> Uuid {
    Uuid::from_u128(guid.to_u128())
}
fn status_name(status: GattCommunicationStatus) -> &'static str {
    match status {
        GattCommunicationStatus::Success => "成功",
        GattCommunicationStatus::Unreachable => "链路不可达",
        GattCommunicationStatus::AccessDenied => "访问被拒绝",
        GattCommunicationStatus::ProtocolError => "协议错误",
        _ => "未知状态",
    }
}
/// `Unreachable` is reported separately so callers can recognise a link that
/// drops before any exchange completes.
fn communication(status: GattCommunicationStatus, what: &str) -> Result<(), Failure> {
    if status == GattCommunicationStatus::Success {
        Ok(())
    } else if status == GattCommunicationStatus::AccessDenied {
        Err(Failure::permanent(&format!("系统拒绝访问遥控器{what}，请检查蓝牙权限。")))
    } else {
        Err(Failure::temporary(&format!("遥控器{what}暂不可用（{}），按键唤醒遥控器后将重试。", status_name(status))))
    }
}
fn bytes(buffer: &IBuffer) -> Vec<u8> {
    let Ok(reader) = DataReader::FromBuffer(buffer) else { return Vec::new(); };
    let Ok(len) = reader.UnconsumedBufferLength() else { return Vec::new(); };
    let mut data = vec![0u8; len as usize];
    reader.ReadBytes(&mut data).map(|_| data).unwrap_or_default()
}
fn properties(props: GattCharacteristicProperties) -> CharPropFlags {
    use GattCharacteristicProperties as P;
    let mut flags = CharPropFlags::default();
    for (bit, flag) in [
        (P::Broadcast, CharPropFlags::BROADCAST), (P::Read, CharPropFlags::READ), (P::Write, CharPropFlags::WRITE),
        (P::WriteWithoutResponse, CharPropFlags::WRITE_WITHOUT_RESPONSE), (P::Notify, CharPropFlags::NOTIFY),
        (P::Indicate, CharPropFlags::INDICATE), (P::AuthenticatedSignedWrites, CharPropFlags::AUTHENTICATED_SIGNED_WRITES),
    ] {
        if props & bit != P::None { flags |= flag; }
    }
    flags
}

async fn services(device: &BluetoothLEDevice, mode: BluetoothCacheMode) -> Result<Vec<GattDeviceService>, Failure> {
    let result = device.GetGattServicesWithCacheModeAsync(mode).map_err(plain)?.await.map_err(plain)?;
    communication(result.Status().map_err(plain)?, "蓝牙服务")?;
    result.Services().map(|list| list.into_iter().collect()).map_err(plain)
}
async fn characteristics(service: &GattDeviceService, mode: BluetoothCacheMode) -> Result<Vec<GattCharacteristic>, Failure> {
    let result = service.GetCharacteristicsWithCacheModeAsync(mode).map_err(plain)?.await.map_err(plain)?;
    communication(result.Status().map_err(plain)?, "语音服务")?;
    result.Characteristics().map(|list| list.into_iter().collect()).map_err(plain)
}
fn with_uuid<'a>(list: &'a [GattCharacteristic], id: Uuid) -> Option<&'a GattCharacteristic> {
    list.iter().find(|item| item.Uuid().map(|guid| uuid(guid) == id).unwrap_or(false))
}
fn atvv(services: &[GattDeviceService]) -> Option<GattDeviceService> {
    services.iter().find(|service| service.Uuid().map(|guid| uuid(guid) == SERVICE).unwrap_or(false)).cloned()
}
fn metadata(list: &[GattCharacteristic], service: Uuid) -> BTreeSet<Characteristic> {
    list.iter().map(|item| Characteristic {
        uuid: item.Uuid().map(uuid).unwrap_or_default(),
        service_uuid: service,
        properties: item.CharacteristicProperties().map(properties).unwrap_or_default(),
        descriptors: BTreeSet::new(),
    }).collect()
}

pub(in crate::remote_voice::ble) struct Opened {
    /// `None` when the cache holds no complete ATVV service; the caller reports that.
    pub session: Option<Session>,
    pub services: BTreeSet<Service>,
    pub chars: BTreeSet<Characteristic>,
    pub open: Duration,
    pub discovery: Duration,
    pub refresh: Option<Duration>,
    pub note: Option<String>,
}

/// Opens the remote through the system GATT cache, so it works while the remote
/// sleeps. Windows only refreshes a paired device's database on an uncached read;
/// that read needs the link, so it runs only when the cache lacks ATVV.
pub(in crate::remote_voice::ble) async fn open(address: u64) -> Result<Opened, Failure> {
    let started = Instant::now();
    let device = BluetoothLEDevice::FromBluetoothAddressAsync(address).map_err(plain)?.await.map_err(plain)?;
    let link = ConnectionWatch::new(Some(address)).await
        .ok_or_else(|| Failure::temporary("无法监听遥控器连接状态，请稍后重试。"))?;
    let open = started.elapsed();
    let discovering = Instant::now();
    let mut cached = services(&device, BluetoothCacheMode::Cached).await?;
    let mut channels = match atvv(&cached) {
        Some(service) => characteristics(&service, BluetoothCacheMode::Cached).await.ok(),
        None => None,
    };
    #[cfg(test)]
    let simulate = super::SIMULATE_MISSING_ATVV.swap(false, std::sync::atomic::Ordering::SeqCst);
    #[cfg(not(test))]
    let simulate = false;
    let (mut refresh, mut note) = (None, None);
    if simulate || channels.as_ref().map_or(true, |list| [TX, CONTROL, AUDIO].iter().any(|id| with_uuid(list, *id).is_none())) {
        let started = Instant::now();
        match tokio::time::timeout(Duration::from_secs(5), services(&device, BluetoothCacheMode::Uncached)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => note = Some(format!("刷新服务缓存未完成：{}", error.message)),
            Err(_) => note = Some("刷新服务缓存超时，遥控器可能处于休眠。".into()),
        }
        refresh = Some(started.elapsed());
        cached = services(&device, BluetoothCacheMode::Cached).await?;
        channels = match atvv(&cached) {
            Some(service) => characteristics(&service, BluetoothCacheMode::Cached).await.ok(),
            None => None,
        };
    }
    let discovery = discovering.elapsed();
    let service = atvv(&cached);
    let mut chars = BTreeSet::new();
    if let Some(list) = &channels {
        chars.extend(metadata(list, SERVICE));
    }
    // The remaining services only enrich the copyable diagnostic report.
    for other in cached.iter().filter(|other| other.Uuid().map(|guid| uuid(guid) != SERVICE).unwrap_or(true)) {
        let Ok(id) = other.Uuid() else { continue; };
        let id = uuid(id);
        if id == HID { continue; }
        if let Ok(list) = characteristics(other, BluetoothCacheMode::Cached).await {
            chars.extend(metadata(&list, id));
        }
    }
    let services = cached.iter()
        .filter_map(|item| item.Uuid().ok().map(uuid))
        .map(|uuid| Service { uuid, primary: true, characteristics: BTreeSet::new() })
        .collect();
    let session = match (service, channels) {
        (Some(service), Some(list)) => match (with_uuid(&list, TX).cloned(), with_uuid(&list, CONTROL).cloned(), with_uuid(&list, AUDIO).cloned()) {
            (Some(tx), Some(control), Some(audio)) => {
                let (notifications, _) = broadcast::channel(1024);
                Some(Session { device, service, tx, control, audio, handlers: Mutex::new(Vec::new()), notifications, link })
            }
            _ => None,
        },
        _ => None,
    };
    Ok(Opened { session, services, chars, open, discovery, refresh, note })
}

pub(in crate::remote_voice::ble) struct Session {
    device: BluetoothLEDevice,
    service: GattDeviceService,
    tx: GattCharacteristic,
    control: GattCharacteristic,
    audio: GattCharacteristic,
    handlers: Mutex<Vec<(Uuid, i64)>>,
    notifications: broadcast::Sender<ValueNotification>,
    link: ConnectionWatch,
}

impl Session {
    pub(in crate::remote_voice::ble) fn link_connected(&self) -> bool {
        self.link.connected()
    }
    pub(in crate::remote_voice::ble) fn receiver(&self) -> tokio::sync::watch::Receiver<bool> {
        self.link.receiver()
    }
    /// Resolves once the OS reports the remote connected. A disconnect keeps waiting.
    pub(in crate::remote_voice::ble) async fn wait_connected(&self) {
        self.link.wait_connected().await
    }
    fn characteristic(&self, id: Uuid) -> Option<GattCharacteristic> {
        match id {
            TX => Some(self.tx.clone()),
            CONTROL => Some(self.control.clone()),
            AUDIO => Some(self.audio.clone()),
            _ => None,
        }
    }
    pub(in crate::remote_voice::ble) fn notifications(&self) -> Pin<Box<dyn Stream<Item = ValueNotification> + Send>> {
        let receiver = self.notifications.subscribe();
        Box::pin(futures_util::stream::unfold(receiver, |mut receiver| async move {
            receiver.recv().await.ok().map(|value| (value, receiver))
        }))
    }
    /// Enables notifications. The value handler is registered once per characteristic;
    /// the descriptor is rewritten on every call because the remote drops its link
    /// between key presses and Windows re-applies descriptors only for bonded devices.
    pub(in crate::remote_voice::ble) async fn subscribe(&self, id: Uuid) -> Result<(), Failure> {
        let target = self.characteristic(id).ok_or_else(|| Failure::permanent("遥控器不提供所需的语音通道。"))?;
        let properties = target.CharacteristicProperties().map_err(plain)?;
        let config = if properties & GattCharacteristicProperties::Indicate != GattCharacteristicProperties::None {
            Descriptor::Indicate
        } else if properties & GattCharacteristicProperties::Notify != GattCharacteristicProperties::None {
            Descriptor::Notify
        } else {
            return Err(Failure::permanent("遥控器语音通道不支持通知。"));
        };
        {
            let mut handlers = self.handlers.lock().map_err(|_| Failure::permanent("语音通道状态不可用。"))?;
            if !handlers.iter().any(|(uuid, _)| *uuid == id) {
                let sender = self.notifications.clone();
                let handler = TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(move |_, args| {
                    if let Some(args) = args.as_ref() {
                        if let Ok(value) = args.CharacteristicValue() {
                            let _ = sender.send(ValueNotification { uuid: id, service_uuid: SERVICE, value: bytes(&value) });
                        }
                    }
                    Ok(())
                });
                handlers.push((id, target.ValueChanged(&handler).map_err(plain)?));
            }
        }
        let status = target.WriteClientCharacteristicConfigurationDescriptorAsync(config).map_err(plain)?.await.map_err(plain)?;
        communication(status, "语音通知通道")
    }
    pub(in crate::remote_voice::ble) async fn unsubscribe(&self, id: Uuid) -> Result<(), Failure> {
        let mut handlers = self.handlers.lock().map_err(|_| Failure::permanent("语音通道状态不可用。"))?;
        if let Some(index) = handlers.iter().position(|(uuid, _)| *uuid == id) {
            let (_, token) = handlers.remove(index);
            if let Some(target) = self.characteristic(id) {
                let _ = target.RemoveValueChanged(token);
            }
        }
        Ok(())
    }
    pub(in crate::remote_voice::ble) async fn write(&self, id: Uuid, data: &[u8]) -> Result<(), Failure> {
        let target = self.characteristic(id).ok_or_else(|| Failure::permanent("遥控器不提供所需的语音通道。"))?;
        // The buffer is not Send; release it before suspending on the write.
        let operation = {
            let writer = DataWriter::new().map_err(plain)?;
            writer.WriteBytes(data).map_err(plain)?;
            let buffer = writer.DetachBuffer().map_err(plain)?;
            target.WriteValueWithOptionAsync(&buffer, GattWriteOption::WriteWithResponse).map_err(plain)?
        };
        let status = operation.await.map_err(plain)?;
        communication(status, "语音控制通道")
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(mut handlers) = self.handlers.lock() {
            for (id, token) in handlers.drain(..) {
                if let Some(target) = self.characteristic(id) {
                    let _ = target.RemoveValueChanged(token);
                }
            }
        }
        let _ = self.service.Close();
        let _ = self.device.Close();
    }
}
