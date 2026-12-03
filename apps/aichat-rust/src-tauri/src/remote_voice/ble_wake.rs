//! OS-level link state for the target remote. Windows connects a paired HID remote
//! on its own when the user presses a key; that transition must end a reconnect
//! backoff at once instead of waiting for the next timed attempt.
use std::future::pending;
use tokio::sync::watch;

#[cfg(target_os = "windows")]
pub(super) fn address(id: &btleplug::platform::PeripheralId) -> u64 {
    let bytes: [u8; 6] = btleplug::api::BDAddr::from(id.clone()).into_inner();
    u64::from_be_bytes([
        0, 0, bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5],
    ])
}

#[cfg(target_os = "windows")]
mod platform {
    use std::future::pending;
    use tokio::sync::watch;
    use windows::core::IInspectable;
    use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothLEDevice};
    use windows::Foundation::TypedEventHandler;

    fn is_connected(device: &BluetoothLEDevice) -> bool {
        device.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected)
    }

    pub(in crate::remote_voice::ble) struct ConnectionWatch {
        // The device keeps the handler alive; only the token is needed to detach it.
        device: BluetoothLEDevice,
        token: i64,
        connected: watch::Receiver<bool>,
        closed: bool,
    }

    impl ConnectionWatch {
        /// `None` when the address is unknown or the system cannot open the device;
        /// callers then fall back to the timed backoff alone.
        pub(in crate::remote_voice::ble) async fn new(
            id: Option<&btleplug::platform::PeripheralId>,
        ) -> Option<Self> {
            Self::from_address(super::address(id?)).await
        }

        pub(in crate::remote_voice::ble) async fn from_address(address: u64) -> Option<Self> {
            let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)
                .ok()?
                .await
                .ok()?;
            let (sender, connected) = watch::channel(is_connected(&device));
            let handler =
                TypedEventHandler::<BluetoothLEDevice, IInspectable>::new(move |device, _| {
                    if let Some(device) = device.as_ref() {
                        sender.send_replace(is_connected(device));
                    }
                    Ok(())
                });
            let token = device.ConnectionStatusChanged(&handler).ok()?;
            Some(Self {
                device,
                token,
                connected,
                closed: false,
            })
        }

        pub(in crate::remote_voice::ble) fn connected(&self) -> bool {
            *self.connected.borrow()
        }

        pub(in crate::remote_voice::ble) fn receiver(&self) -> watch::Receiver<bool> {
            self.connected.clone()
        }

        /// Resolves once the OS reports the remote connected. A disconnect keeps waiting.
        pub(in crate::remote_voice::ble) async fn wait_connected(&self) {
            let mut connected = self.connected.clone();
            while connected.changed().await.is_ok() {
                if *connected.borrow_and_update() {
                    return;
                }
            }
            // The sender is gone; nothing will ever be reported again.
            pending().await
        }
    }

    impl ConnectionWatch {
        pub(in crate::remote_voice::ble) fn close(&mut self) {
            if self.closed {
                return;
            }
            self.closed = true;
            let _ = self.device.RemoveConnectionStatusChanged(self.token);
            // Release this independent device reference as well as the GATT session.
            let _ = self.device.Close();
        }
    }

    impl Drop for ConnectionWatch {
        fn drop(&mut self) {
            self.close();
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn requested_identity_maps_to_the_windows_bluetooth_address() {
            let id = btleplug::platform::PeripheralId::from(
                "E8:55:40:EE:4D:D9"
                    .parse::<btleplug::api::BDAddr>()
                    .unwrap(),
            );
            assert_eq!(super::super::address(&id), 0xE8_55_40_EE_4D_D9);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use std::future::pending;

    pub(in crate::remote_voice::ble) struct ConnectionWatch;

    impl ConnectionWatch {
        pub(in crate::remote_voice::ble) async fn new(_id: Option<&btleplug::platform::PeripheralId>) -> Option<Self> {
            None
        }
        pub(in crate::remote_voice::ble) async fn wait_connected(&self) {
            pending().await
        }
    }
}

pub(super) use platform::ConnectionWatch;

pub(super) async fn wait_connected(watch: &Option<ConnectionWatch>) {
    match watch {
        Some(watch) => watch.wait_connected().await,
        None => pending().await,
    }
}

/// Resolves on every OS link transition of the remote; never without a watch.
pub(super) async fn link_changed(link: &mut Option<watch::Receiver<bool>>) {
    match link {
        Some(link) => {
            let _ = link.changed().await;
        }
        None => pending().await,
    }
}
