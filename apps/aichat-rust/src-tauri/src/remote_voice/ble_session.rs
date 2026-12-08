//! Windows ATVV session built on the system GATT cache. A paired remote may bring
//! its link up only briefly for each key press, so discovery must work while the
//! link is down and the session must survive link loss instead of being rebuilt.
use super::wake::ConnectionWatch;
use super::{Failure, AUDIO, CONTROL, SERVICE, TX};
use btleplug::api::{CharPropFlags, Characteristic, Service, ValueNotification};
use futures_util::Stream;
use std::collections::BTreeSet;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};
use uuid::Uuid;
use windows::core::GUID;
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothLEDevice,
    GenericAttributeProfile::{
        GattCharacteristic, GattCharacteristicProperties,
        GattClientCharacteristicConfigurationDescriptorValue as Descriptor,
        GattCommunicationStatus, GattDeviceService, GattSession, GattValueChangedEventArgs,
        GattWriteOption,
    },
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

/// Windows refuses to enumerate HID characteristics for applications.
const HID: Uuid = Uuid::from_u128(0x0000_1812_0000_1000_8000_00805f9b34fb);

fn plain(error: windows::core::Error) -> Failure {
    // WinRT reports a device that vanished mid-operation as ERROR_CANCELLED.
    if error.code().0 as u32 == 0x8007_0005 {
        access_denied("蓝牙会话")
    } else if error.code().0 as u32 == 0x8007_04C7 {
        Failure::unreachable("遥控器连接已中断，按键唤醒后将重试。")
    } else {
        Failure::temporary(&error.to_string())
    }
}
fn access_denied(what: &str) -> Failure {
    let mut failure = Failure::permanent(&format!(
        "Windows 拒绝访问遥控器{what}。如果遥控器已连接，请在 Windows 蓝牙设置中断开后重新连接，再试一次。"
    ));
    failure.gatt_access_denied = true;
    failure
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
        Err(access_denied(what))
    } else if status == GattCommunicationStatus::Unreachable {
        Err(Failure::unreachable(&format!(
            "遥控器{what}暂不可用（{}），按键唤醒遥控器后将重试。",
            status_name(status)
        )))
    } else {
        Err(Failure::temporary(&format!(
            "遥控器{what}暂不可用（{}），按键唤醒遥控器后将重试。",
            status_name(status)
        )))
    }
}
fn bytes(buffer: &IBuffer) -> Vec<u8> {
    let Ok(reader) = DataReader::FromBuffer(buffer) else {
        return Vec::new();
    };
    let Ok(len) = reader.UnconsumedBufferLength() else {
        return Vec::new();
    };
    let mut data = vec![0u8; len as usize];
    reader
        .ReadBytes(&mut data)
        .map(|_| data)
        .unwrap_or_default()
}
fn properties(props: GattCharacteristicProperties) -> CharPropFlags {
    use GattCharacteristicProperties as P;
    let mut flags = CharPropFlags::default();
    for (bit, flag) in [
        (P::Broadcast, CharPropFlags::BROADCAST),
        (P::Read, CharPropFlags::READ),
        (P::Write, CharPropFlags::WRITE),
        (
            P::WriteWithoutResponse,
            CharPropFlags::WRITE_WITHOUT_RESPONSE,
        ),
        (P::Notify, CharPropFlags::NOTIFY),
        (P::Indicate, CharPropFlags::INDICATE),
        (
            P::AuthenticatedSignedWrites,
            CharPropFlags::AUTHENTICATED_SIGNED_WRITES,
        ),
    ] {
        if props & bit != P::None {
            flags |= flag;
        }
    }
    flags
}

async fn services(
    device: &BluetoothLEDevice,
    mode: BluetoothCacheMode,
) -> Result<Vec<GattDeviceService>, Failure> {
    let result = device
        .GetGattServicesWithCacheModeAsync(mode)
        .map_err(plain)?
        .await
        .map_err(plain)?;
    communication(result.Status().map_err(plain)?, "蓝牙服务")?;
    result
        .Services()
        .map(|list| list.into_iter().collect())
        .map_err(plain)
}
async fn characteristics(
    service: &GattDeviceService,
    mode: BluetoothCacheMode,
) -> Result<Vec<GattCharacteristic>, Failure> {
    let result = service
        .GetCharacteristicsWithCacheModeAsync(mode)
        .map_err(plain)?
        .await
        .map_err(plain)?;
    communication(result.Status().map_err(plain)?, "语音服务")?;
    result
        .Characteristics()
        .map(|list| list.into_iter().collect())
        .map_err(plain)
}
fn with_uuid<'a>(list: &'a [GattCharacteristic], id: Uuid) -> Option<&'a GattCharacteristic> {
    list.iter()
        .find(|item| item.Uuid().map(|guid| uuid(guid) == id).unwrap_or(false))
}
fn atvv(services: &[GattDeviceService]) -> Option<GattDeviceService> {
    services
        .iter()
        .find(|service| {
            service
                .Uuid()
                .map(|guid| uuid(guid) == SERVICE)
                .unwrap_or(false)
        })
        .cloned()
}
fn metadata(list: &[GattCharacteristic], service: Uuid) -> BTreeSet<Characteristic> {
    list.iter()
        .map(|item| Characteristic {
            uuid: item.Uuid().map(uuid).unwrap_or_default(),
            service_uuid: service,
            properties: item
                .CharacteristicProperties()
                .map(properties)
                .unwrap_or_default(),
            descriptors: BTreeSet::new(),
        })
        .collect()
}

pub(in crate::remote_voice::ble) struct Opened {
    /// `None` when the cache holds no complete ATVV service; the caller reports that.
    pub session: Option<Session>,
    pub services: BTreeSet<Service>,
    pub chars: BTreeSet<Characteristic>,
    /// A live service inventory and, if present, a live ATVV characteristic list.
    pub discovery_confirmed: bool,
    pub open: Duration,
    pub discovery: Duration,
    pub refresh: Option<Duration>,
    pub note: Option<String>,
}

/// Opens the remote through the system GATT cache, so it works while the remote
/// sleeps. Windows only refreshes a paired device's database on an uncached read;
/// that read needs the link, so it runs only when the cache lacks ATVV.
pub(in crate::remote_voice::ble) async fn open(
    address: u64,
    refresh_gatt: bool,
) -> Result<Opened, Failure> {
    let started = Instant::now();
    let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)
        .map_err(plain)?
        .await
        .map_err(plain)?;
    let result = discover(device.clone(), address, started, refresh_gatt).await;
    if result.as_ref().map_or(true, |opened| opened.session.is_none()) {
        let _ = device.Close();
    }
    result
}

async fn discover(
    device: BluetoothLEDevice,
    address: u64,
    started: Instant,
    refresh_gatt: bool,
) -> Result<Opened, Failure> {
    let link = ConnectionWatch::from_address(address)
        .await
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
    let mut discovery_confirmed = false;
    if refresh_gatt
        || simulate
        || channels.as_ref().map_or(true, |list| {
            [TX, CONTROL, AUDIO]
                .iter()
                .any(|id| with_uuid(list, *id).is_none())
        })
    {
        let started = Instant::now();
        let fresh_services = match tokio::time::timeout(
            Duration::from_secs(5),
            services(&device, BluetoothCacheMode::Uncached),
        )
        .await
        {
            Ok(Ok(fresh)) if !fresh.is_empty() => {
                cached = fresh;
                true
            }
            Ok(Ok(_)) => {
                note = Some("实时读取未返回蓝牙服务，遥控器可能处于休眠。".into());
                false
            }
            Ok(Err(error)) if !error.retry => return Err(error),
            Ok(Err(error)) => {
                note = Some(format!("刷新服务缓存未完成：{}", error.message));
                false
            }
            Err(_) => {
                note = Some("刷新服务缓存超时，遥控器可能处于休眠。".into());
                false
            }
        };
        if !fresh_services {
            match services(&device, BluetoothCacheMode::Cached).await {
                Ok(services) if !services.is_empty() => cached = services,
                Err(error) if !error.retry => return Err(error),
                _ => {}
            }
        }
        channels = match atvv(&cached) {
            Some(service) => {
                let live = tokio::time::timeout(
                    Duration::from_secs(5),
                    characteristics(&service, BluetoothCacheMode::Uncached),
                )
                .await
                .unwrap_or_else(|_| {
                    Err(Failure::temporary("读取语音特征超时，遥控器可能处于休眠。"))
                });
                match live {
                    Ok(list) => {
                        discovery_confirmed = fresh_services;
                        Some(list)
                    }
                    Err(error) if !error.retry => return Err(error),
                    Err(error) => {
                        let note = note.get_or_insert_with(String::new);
                        if !note.is_empty() {
                            note.push('\n');
                        }
                        note.push_str(&format!("实时读取语音特征未完成：{}", error.message));
                        characteristics(&service, BluetoothCacheMode::Cached).await.ok()
                    }
                }
            }
            None => {
                discovery_confirmed = fresh_services;
                None
            }
        };
        refresh = Some(started.elapsed());
    }
    let discovery = discovering.elapsed();
    let service = atvv(&cached);
    let mut chars = BTreeSet::new();
    if let Some(list) = &channels {
        chars.extend(metadata(list, SERVICE));
    }
    // Optional diagnostic metadata must not hold up an otherwise usable session.
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        for other in &cached {
            let Ok(id) = other.Uuid().map(uuid) else {
                continue;
            };
            if id == SERVICE || id == HID {
                continue;
            }
            if let Ok(list) = characteristics(other, BluetoothCacheMode::Cached).await {
                chars.extend(metadata(&list, id));
            }
        }
    })
    .await;
    let services = cached
        .iter()
        .filter_map(|item| item.Uuid().ok().map(uuid))
        .map(|uuid| Service {
            uuid,
            primary: true,
            characteristics: BTreeSet::new(),
        })
        .collect();
    let session = match (service, channels) {
        (Some(service), Some(list)) => match (
            with_uuid(&list, TX).cloned(),
            with_uuid(&list, CONTROL).cloned(),
            with_uuid(&list, AUDIO).cloned(),
        ) {
            (Some(tx), Some(control), Some(audio)) => {
                let (notifications, _) = broadcast::channel(1024);
                let gatt_session = service.Session().ok();
                Some(Session {
                    device,
                    service,
                    gatt_session,
                    tx: Some(tx),
                    control: Some(control),
                    audio: Some(audio),
                    handlers: Mutex::new(Vec::new()),
                    notifications,
                    link: Some(link),
                    closed: false,
                })
            }
            _ => None,
        },
        _ => None,
    };
    Ok(Opened {
        session,
        services,
        chars,
        discovery_confirmed,
        open,
        discovery,
        refresh,
        note,
    })
}

trait NotificationChannel {
    async fn stop_notifications(&mut self) -> Result<(), Failure>;
    fn detach(&mut self);
}

trait DisconnectResources {
    type Channel<'a>: NotificationChannel
    where
        Self: 'a;
    fn channel(&self, id: Uuid) -> Option<Self::Channel<'_>>;
    fn is_closed(&self) -> bool;
    fn mark_closed(&mut self);
    fn detach(&self, id: Uuid);
    fn close_watch(&mut self);
    fn close_gatt_session(&mut self);
    fn close_characteristic(&mut self, id: Uuid);
    fn close_service_and_device(&self);
}

#[derive(Clone, Copy)]
struct NativeChannel<'a> {
    target: &'a GattCharacteristic,
    handlers: &'a Mutex<Vec<(Uuid, i64)>>,
}
impl NotificationChannel for NativeChannel<'_> {
    async fn stop_notifications(&mut self) -> Result<(), Failure> {
        if self
            .target
            .CharacteristicProperties()
            .map(properties)
            .is_ok_and(|props| props.intersects(CharPropFlags::NOTIFY | CharPropFlags::INDICATE))
        {
            let status = self
                .target
                .WriteClientCharacteristicConfigurationDescriptorAsync(Descriptor::None)
                .map_err(plain)?
                .await
                .map_err(plain)?;
            communication(status, "停止语音通知")?;
        }
        Ok(())
    }
    fn detach(&mut self) {
        let Ok(mut handlers) = self.handlers.lock() else {
            return;
        };
        if let Some(index) = handlers
            .iter()
            .position(|(uuid, _)| *uuid == id(self.target))
        {
            let (_, token) = handlers.remove(index);
            let _ = self.target.RemoveValueChanged(token);
        }
    }
}
fn id(target: &GattCharacteristic) -> Uuid {
    target.Uuid().map(uuid).unwrap_or_default()
}

pub(in crate::remote_voice::ble) struct Session {
    device: BluetoothLEDevice,
    service: GattDeviceService,
    gatt_session: Option<GattSession>,
    tx: Option<GattCharacteristic>,
    control: Option<GattCharacteristic>,
    audio: Option<GattCharacteristic>,
    handlers: Mutex<Vec<(Uuid, i64)>>,
    notifications: broadcast::Sender<ValueNotification>,
    link: Option<ConnectionWatch>,
    closed: bool,
}

impl Session {
    pub(in crate::remote_voice::ble) fn link_connected(&self) -> bool {
        self.link.as_ref().is_some_and(ConnectionWatch::connected)
    }
    pub(in crate::remote_voice::ble) fn receiver(&self) -> tokio::sync::watch::Receiver<bool> {
        self.link
            .as_ref()
            .map(ConnectionWatch::receiver)
            .unwrap_or_else(|| {
                let (_, receiver) = watch::channel(false);
                receiver
            })
    }
    /// Resolves once the OS reports the remote connected. A disconnect keeps waiting.
    pub(in crate::remote_voice::ble) async fn wait_connected(&self) {
        super::wake::wait_connected(&self.link).await
    }
    fn channel(&self, id: Uuid) -> Option<NativeChannel<'_>> {
        let target = self.characteristic_ref(id)?;
        Some(NativeChannel {
            target,
            handlers: &self.handlers,
        })
    }
    fn characteristic(&self, id: Uuid) -> Option<GattCharacteristic> {
        self.characteristic_ref(id).cloned()
    }
    fn characteristic_ref(&self, id: Uuid) -> Option<&GattCharacteristic> {
        self.characteristic_slot(id).as_ref()
    }
    fn characteristic_slot(&self, id: Uuid) -> &Option<GattCharacteristic> {
        match id {
            TX => &self.tx,
            CONTROL => &self.control,
            AUDIO => &self.audio,
            _ => unreachable!("unknown ATVV characteristic"),
        }
    }
    fn take_characteristic(&mut self, id: Uuid) {
        self.characteristic_slot_mut(id).take();
    }
    fn characteristic_slot_mut(&mut self, id: Uuid) -> &mut Option<GattCharacteristic> {
        match id {
            TX => &mut self.tx,
            CONTROL => &mut self.control,
            AUDIO => &mut self.audio,
            _ => unreachable!("unknown ATVV characteristic"),
        }
    }
    fn detach(&self, id: Uuid) {
        if let Some(mut channel) = self.channel(id) {
            channel.detach();
        }
    }
    pub(in crate::remote_voice::ble) fn notifications(
        &self,
    ) -> Pin<Box<dyn Stream<Item = ValueNotification> + Send>> {
        let receiver = self.notifications.subscribe();
        Box::pin(futures_util::stream::unfold(
            receiver,
            |mut receiver| async move { receiver.recv().await.ok().map(|value| (value, receiver)) },
        ))
    }
    /// Enables notifications. The value handler is registered once per characteristic;
    /// the descriptor is rewritten on every call because the remote drops its link
    /// between key presses and Windows re-applies descriptors only for bonded devices.
    pub(in crate::remote_voice::ble) async fn subscribe(&self, id: Uuid) -> Result<(), Failure> {
        let target = self
            .characteristic(id)
            .ok_or_else(|| Failure::permanent("遥控器不提供所需的语音通道。"))?;
        let properties = target.CharacteristicProperties().map_err(plain)?;
        let config = subscription_descriptor(
            properties & GattCharacteristicProperties::Notify != GattCharacteristicProperties::None,
            properties & GattCharacteristicProperties::Indicate
                != GattCharacteristicProperties::None,
        )
        .ok_or_else(|| Failure::permanent("遥控器语音通道不支持通知。"))?;
        {
            let mut handlers = self
                .handlers
                .lock()
                .map_err(|_| Failure::permanent("语音通道状态不可用。"))?;
            if !handlers.iter().any(|(uuid, _)| *uuid == id) {
                let sender = self.notifications.clone();
                let handler =
                    TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(
                        move |_, args| {
                            if let Some(args) = args.as_ref() {
                                if let Ok(value) = args.CharacteristicValue() {
                                    let _ = sender.send(ValueNotification {
                                        uuid: id,
                                        service_uuid: SERVICE,
                                        value: bytes(&value),
                                    });
                                }
                            }
                            Ok(())
                        },
                    );
                handlers.push((id, target.ValueChanged(&handler).map_err(plain)?));
            }
        }
        let status = target
            .WriteClientCharacteristicConfigurationDescriptorAsync(config)
            .map_err(plain)?
            .await
            .map_err(plain)?;
        communication(status, "语音通知通道")
    }
    pub(in crate::remote_voice::ble) async fn disconnect(&mut self) {
        disconnect_resources(self).await;
    }
    pub(in crate::remote_voice::ble) fn close(&mut self) {
        close_resources(self);
    }
    pub(in crate::remote_voice::ble) async fn write(
        &self,
        id: Uuid,
        data: &[u8],
    ) -> Result<(), Failure> {
        let target = self
            .characteristic(id)
            .ok_or_else(|| Failure::permanent("遥控器不提供所需的语音通道。"))?;
        // The buffer is not Send; release it before suspending on the write.
        let operation = {
            let writer = DataWriter::new().map_err(plain)?;
            writer.WriteBytes(data).map_err(plain)?;
            let buffer = writer.DetachBuffer().map_err(plain)?;
            target
                .WriteValueWithOptionAsync(&buffer, GattWriteOption::WriteWithResponse)
                .map_err(plain)?
        };
        let status = operation.await.map_err(plain)?;
        communication(status, "语音控制通道")
    }
}

impl DisconnectResources for Session {
    type Channel<'a> = NativeChannel<'a>;
    fn channel(&self, id: Uuid) -> Option<Self::Channel<'_>> {
        Session::channel(self, id)
    }
    fn is_closed(&self) -> bool {
        self.closed
    }
    fn mark_closed(&mut self) {
        self.closed = true;
    }
    fn detach(&self, id: Uuid) {
        Session::detach(self, id);
    }
    fn close_watch(&mut self) {
        if let Some(link) = &mut self.link {
            link.close();
        }
        self.link.take();
    }
    fn close_gatt_session(&mut self) {
        if let Some(gatt_session) = self.gatt_session.take() {
            let _ = gatt_session.SetMaintainConnection(false);
            let _ = gatt_session.Close();
        }
    }
    fn close_characteristic(&mut self, id: Uuid) {
        self.take_characteristic(id);
    }
    fn close_service_and_device(&self) {
        let _ = self.service.Close();
        let _ = self.device.Close();
    }
}

async fn disconnect_resources<R: DisconnectResources>(resources: &mut R) {
    if resources.is_closed() {
        return;
    }
    for id in [CONTROL, AUDIO] {
        let notifications = resources.channel(id).map(|mut channel| async move {
            let result = channel.stop_notifications().await;
            channel.detach();
            result
        });
        let Some(notifications) = notifications else {
            continue;
        };
        match tokio::time::timeout(Duration::from_secs(1), notifications).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("[remote-voice] stop notifications: {}", error.message),
            Err(_) => eprintln!("[remote-voice] stop notifications timed out"),
        }
    }
    close_resources(resources);
}

fn close_resources<R: DisconnectResources>(resources: &mut R) {
    if resources.is_closed() {
        return;
    }
    resources.mark_closed();
    for id in [TX, CONTROL, AUDIO] {
        resources.detach(id);
    }
    resources.close_watch();
    resources.close_gatt_session();
    // A timed-out CCCD write may still own a cloned characteristic.
    for id in [TX, CONTROL, AUDIO] {
        resources.close_characteristic(id);
    }
    resources.close_service_and_device();
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

fn subscription_descriptor(notify: bool, indicate: bool) -> Option<Descriptor> {
    // Prefer Notify over Indicate (matching macOS CoreBluetooth and ATVV spec).
    if notify {
        Some(Descriptor::Notify)
    } else if indicate {
        Some(Descriptor::Indicate)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "ble_disconnect_tests.rs"]
mod disconnect_tests;
