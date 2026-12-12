//! Windows GATT reader for the NPL classroom. Mirrors the standalone
//! paracraft-tech/bumi reader, including duplicate CCCD handling. This module
//! never scans or pairs, and the only permitted writes are two fixed queries.
use super::{Query, READ_TIMEOUT};
use std::error::Error;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch, Semaphore};
use windows::core::{Ref, RuntimeType, GUID};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue as Cccd,
    GattCommunicationStatus, GattDeviceService, GattOpenStatus, GattSharingMode,
    GattValueChangedEventArgs, GattWriteOption,
};
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{ByteOrder, DataReader, DataWriter};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows_future::IAsyncOperation;

const SERVICE: GUID = GUID::from_u128(0x061e8f00_8a56_11f0_a62c_00155dff3a7e);
const RX: GUID = GUID::from_u128(0x061e8f01_8a56_11f0_a62c_00155dff3a7e);
const TX: GUID = GUID::from_u128(0x061e8f02_8a56_11f0_a62c_00155dff3a7e);
const CCCD: GUID = GUID::from_u128(0x00002902_0000_1000_8000_00805f9b34fb);
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
// WinRT operations start immediately. Dropping a timed-out request must also cancel its native work.
struct Pending<T: RuntimeType + 'static>(Option<IAsyncOperation<T>>);

impl<T: RuntimeType + 'static> Drop for Pending<T> {
    fn drop(&mut self) {
        if let Some(op) = self.0.take() {
            let _ = op.Cancel();
        }
    }
}

async fn complete<T: RuntimeType + 'static>(op: IAsyncOperation<T>) -> windows::core::Result<T> {
    let mut pending = Pending(Some(op.clone()));
    let result = op.await;
    pending.0 = None;
    result
}

fn check(status: GattCommunicationStatus) -> Result<()> {
    if status != GattCommunicationStatus::Success {
        return Err(format!("GATT operation failed: {status:?}").into());
    }
    Ok(())
}

async fn connected_device(name: &str) -> Result<BluetoothLEDevice> {
    let selector = BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(
        BluetoothConnectionStatus::Connected,
    )?;
    let devices = complete(DeviceInformation::FindAllAsyncAqsFilter(&selector)?).await?;
    let mut id = None;
    for i in 0..devices.Size()? {
        let device = devices.GetAt(i)?;
        if device.Name()? == name {
            if id.is_some() {
                return Err("More than one connected device has this name".into());
            }
            id = Some(device.Id()?);
        }
    }
    let device = complete(BluetoothLEDevice::FromIdAsync(
        &id.ok_or("Named Bumi is not connected")?,
    )?)
    .await?;
    if device.ConnectionStatus()? != BluetoothConnectionStatus::Connected || device.Name()? != name
    {
        return Err("Selected Bumi disconnected".into());
    }
    Ok(device)
}

async fn characteristic(service: &GattDeviceService, uuid: GUID) -> Result<GattCharacteristic> {
    let result = complete(service.GetCharacteristicsForUuidAsync(uuid)?).await?;
    check(result.Status()?)?;
    let chars = result.Characteristics()?;
    if chars.Size()? != 1 {
        return Err("Expected one matching characteristic".into());
    }
    Ok(chars.GetAt(0)?)
}

async fn enable_notifications(rx: &GattCharacteristic) -> Result<()> {
    check(
        complete(rx.WriteClientCharacteristicConfigurationDescriptorAsync(Cccd::Notify)?).await?,
    )?;
    let result = complete(rx.GetDescriptorsForUuidAsync(CCCD)?).await?;
    check(result.Status()?)?;
    // Some NTXB firmwares expose two CCCDs and gate replies on both of them.
    let descriptors = {
        let view = result.Descriptors()?;
        let size = view.Size()?;
        if size < 2 {
            return Ok(());
        }
        (0..size)
            .map(|i| view.GetAt(i))
            .collect::<windows::core::Result<Vec<_>>>()?
    };
    for descriptor in descriptors {
        let read =
            complete(descriptor.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?).await?;
        check(read.Status()?)?;
        let reader = DataReader::FromBuffer(&read.Value()?)?;
        reader.SetByteOrder(ByteOrder::LittleEndian)?;
        let bits = reader.ReadUInt16()?;
        if bits & 1 == 0 {
            let writer = DataWriter::new()?;
            writer.SetByteOrder(ByteOrder::LittleEndian)?;
            writer.WriteUInt16(bits | 1)?;
            let write = descriptor.WriteValueAsync(&writer.DetachBuffer()?)?;
            check(complete(write).await?)?;
        }
    }
    Ok(())
}

struct Subscription(GattCharacteristic, i64);

impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.0.RemoveValueChanged(self.1);
    }
}

async fn read_frame(name: String, query: Query) -> Result<Vec<u8>> {
    let device = connected_device(&name).await?;
    let result = complete(device.GetGattServicesForUuidAsync(SERVICE)?).await?;
    check(result.Status()?)?;
    let service = {
        let services = result.Services()?;
        if services.Size()? != 1 {
            return Err("Expected one Bumi control service".into());
        }
        services.GetAt(0)?
    };
    let opened = complete(service.OpenAsync(GattSharingMode::SharedReadAndWrite)?).await?;
    if opened != GattOpenStatus::Success && opened != GattOpenStatus::AlreadyOpened {
        return Err(format!("Cannot share Bumi service: {opened:?}").into());
    }
    let rx = characteristic(&service, RX).await?;
    let tx = characteristic(&service, TX).await?;
    let (reply, mut receiver) = mpsc::channel(1);
    let token = rx.ValueChanged(&TypedEventHandler::new(
        move |_: Ref<GattCharacteristic>, args: Ref<GattValueChangedEventArgs>| {
            let reader = DataReader::FromBuffer(&args.ok()?.CharacteristicValue()?)?;
            let size = reader.UnconsumedBufferLength()?;
            if (6..=255).contains(&size) {
                let mut frame = vec![0; size as usize];
                reader.ReadBytes(&mut frame)?;
                if query.accepts(&frame) {
                    let _ = reply.try_send(frame);
                }
            }
            Ok(())
        },
    ))?;
    let _subscription = Subscription(rx.clone(), token);
    enable_notifications(&rx).await?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(&query.request())?;
    let write = tx.WriteValueWithOptionAsync(
        &writer.DetachBuffer()?,
        GattWriteOption::WriteWithoutResponse,
    )?;
    check(complete(write).await?)?;
    receiver
        .recv()
        .await
        .ok_or_else(|| "Bumi notification channel closed".into())
}

struct WinRtApartment;

impl WinRtApartment {
    fn initialize() -> windows::core::Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for WinRtApartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

// Keep RoInitialize, WinRT polling, cancellation and RoUninitialize on one
// blocking thread. No extra listener, process or persistent BLE connection.
pub(super) async fn read(
    name: String,
    query: Query,
    mut running: watch::Receiver<bool>,
    slot: Arc<Semaphore>,
) -> std::result::Result<Vec<u8>, axum::http::StatusCode> {
    use axum::http::StatusCode;
    let permit = slot.try_acquire_owned().map_err(|_| StatusCode::CONFLICT)?;
    let (mut tx, rx) = oneshot::channel();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let Ok(_apartment) = WinRtApartment::initialize() else {
            return;
        };
        let result = tokio::runtime::Handle::current().block_on(async {
            tokio::select! {
                biased;
                _ = tx.closed() => Err(StatusCode::SERVICE_UNAVAILABLE),
                _ = running.changed() => Err(StatusCode::SERVICE_UNAVAILABLE),
                reply = tokio::time::timeout(READ_TIMEOUT, read_frame(name,query)) => match reply {
                    Ok(Ok(frame)) if query.accepts(&frame) => Ok(frame),
                    Err(_) => Err(StatusCode::GATEWAY_TIMEOUT),
                    _ => Err(StatusCode::SERVICE_UNAVAILABLE),
                },
            }
        });
        let _ = tx.send(result);
    });
    rx.await.unwrap_or(Err(StatusCode::SERVICE_UNAVAILABLE))
}
