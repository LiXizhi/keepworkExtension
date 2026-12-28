//! OS-level link state for the target remote. Windows connects a paired HID remote
//! on its own when the user presses a key; that transition must end a reconnect
//! backoff at once instead of waiting for the next timed attempt.
use crate::remote_voice::{cancelled, RemoteVoice};
use std::future::{pending, Future};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::sleep;

#[cfg(target_os = "windows")]
pub(super) fn address(id: &btleplug::platform::PeripheralId) -> u64 {
    let bytes: [u8; 6] = btleplug::api::BDAddr::from(id.clone()).into_inner();
    u64::from_be_bytes([
        0, 0, bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5],
    ])
}

#[cfg(target_os = "windows")]
mod platform {
    use std::sync::Arc;
    use tokio::sync::watch;
    use windows::core::IInspectable;
    use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothLEDevice};
    use windows::Foundation::TypedEventHandler;

    fn is_connected(device: &BluetoothLEDevice) -> bool {
        device.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected)
    }

    struct WatchedDevice(BluetoothLEDevice);

    impl Drop for WatchedDevice {
        fn drop(&mut self) {
            let _ = self.0.Close();
        }
    }

    pub(in crate::remote_voice::ble) struct ConnectionWatch {
        // The device keeps the handler alive; only the token is needed to detach it.
        device: Option<Arc<WatchedDevice>>,
        token: i64,
        connected: watch::Receiver<bool>,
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
            let handler_sender = sender.clone();
            let device = Arc::new(WatchedDevice(device));
            // Never close the device while a status callback is querying it.
            // A weak reference avoids a device -> handler -> device cycle.
            let owner = Arc::downgrade(&device);
            let handler = TypedEventHandler::<BluetoothLEDevice, IInspectable>::new(move |_, _| {
                if let Some(device) = owner.upgrade() {
                    handler_sender.send_replace(is_connected(&device.0));
                }
                Ok(())
            });
            let token = device.0.ConnectionStatusChanged(&handler).ok()?;
            // Re-read after subscribing so a link-up between initial read and
            // handler registration is never lost.
            sender.send_replace(is_connected(&device.0));
            Some(Self {
                device: Some(device),
                token,
                connected,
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
            super::wait_until_connected(self.connected.clone()).await
        }
    }

    impl ConnectionWatch {
        pub(in crate::remote_voice::ble) fn close(&mut self) {
            if let Some(device) = self.device.take() {
                let _ = device.0.RemoveConnectionStatusChanged(self.token);
            }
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
        pub(in crate::remote_voice::ble) fn close(&mut self) {}
    }
}

pub(super) use platform::ConnectionWatch;

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
async fn wait_until_connected(mut connected: watch::Receiver<bool>) {
    if *connected.borrow_and_update() {
        return;
    }
    while connected.changed().await.is_ok() {
        if *connected.borrow_and_update() {
            return;
        }
    }
    // The sender is gone; nothing will ever be reported again.
    pending().await
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wait_until_connected_returns_immediately_when_already_connected() {
        let (_tx, rx) = watch::channel(true);
        tokio::time::timeout(std::time::Duration::from_secs(1), wait_until_connected(rx))
            .await
            .expect("already-connected watch must not hang");
    }

    #[tokio::test]
    async fn wait_until_connected_waits_for_false_to_true_transition() {
        let (tx, rx) = watch::channel(false);
        let waiter = tokio::spawn(wait_until_connected(rx));
        tx.send_replace(false);
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        tx.send_replace(true);
        tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
            .await
            .expect("transition to true must wake waiter")
            .unwrap();
    }
}


/// Retries Windows post-wake CCCD restoration a bounded number of times while
/// the link stays up, absorbing transient GATT/SMP contention (e.g. when Bumi
/// BLE shares the same adapter).
pub(super) async fn retry_wake_restore<F, Fut, C, CFut>(
    cancel: &watch::Receiver<bool>,
    attempts: usize,
    delay: Duration,
    mut restore: F,
    mut still_connected: C,
) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
    C: FnMut() -> CFut,
    CFut: Future<Output = bool>,
{
    let total = attempts.max(1);
    for attempt in 0..total {
        if *cancel.borrow() {
            return false;
        }
        if restore().await {
            return true;
        }
        if attempt + 1 >= total || *cancel.borrow() || !still_connected().await {
            return false;
        }
        let mut stop = cancel.clone();
        tokio::select! {
            biased;
            _ = cancelled(&mut stop) => return false,
            _ = sleep(delay) => {}
        }
    }
    false
}

/// Counts only genuine short-lived link drops (`Unreachable` / `ERROR_CANCELLED`
/// where the link actually went down within 600 ms). Transient errors while the
/// link is still up (e.g. SMP encryption or HOGP settle) must never count toward
/// unpairing a working remote.
pub(super) fn next_short_links(
    short_links: u32,
    elapsed: Duration,
    unreachable: bool,
    still_connected: bool,
) -> u32 {
    if still_connected {
        short_links
    } else if elapsed >= Duration::from_millis(600) {
        0
    } else if unreachable {
        short_links.saturating_add(1)
    } else {
        short_links
    }
}

pub(super) async fn with_idle_buttons<T>(
    service: &RemoteVoice,
    generation: u64,
    work: impl Future<Output = T>,
) -> T {
    tokio::pin!(work);
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut key_changes = super::super::buttons::activity_changes();
    loop {
        tokio::select! {
            biased;
            output = &mut work => return output,
            _ = key_changes.changed() => service.dispatch_idle_buttons(generation),
            _ = tick.tick() => service.dispatch_idle_buttons(generation),
        }
    }
}


pub(super) const STALE_PAIRING_HINT: u32 = 4;
pub(super) const STALE_PAIRING_REPAIR: u32 = 6;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StalePairing {
    No,
    Hint,
    Repair,
}

pub(super) fn stale_pairing(short_links: u32, repair_done: bool) -> StalePairing {
    if short_links >= STALE_PAIRING_REPAIR && !repair_done {
        StalePairing::Repair
    } else if short_links >= STALE_PAIRING_HINT {
        StalePairing::Hint
    } else {
        StalePairing::No
    }
}
