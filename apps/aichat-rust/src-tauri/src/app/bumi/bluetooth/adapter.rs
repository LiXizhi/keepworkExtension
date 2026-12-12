use super::{ble_error, during, error::permission_denied, Adapters, PERMISSION};
use btleplug::api::{Central, CentralState, Manager as _};
use btleplug::platform::{Adapter, Manager};
use futures_util::FutureExt;
use std::time::Duration;
use tokio::{sync::watch, time::sleep};

pub(in crate::app::bumi) async fn powered_adapter(
    adapters: &mut Option<Adapters>,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Adapter, String> {
    // Keep the pending macOS central initialization across timeouts. It owns
    // a CoreBluetooth thread and may be waiting for system Bluetooth consent.
    let pending = adapters.get_or_insert_with(|| {
        async {
            let manager = Manager::new().await.map_err(ble_error)?;
            manager.adapters().await.map_err(ble_error)
        }
        .boxed()
        .shared()
    });
    let result = during(lifetime, 60, async {
        let adapters = pending.clone().await?;
        loop {
            if permission_denied() {
                return Err(PERMISSION.into());
            }
            let mut initializing = false;
            for adapter in &adapters {
                match adapter.adapter_state().await.map_err(ble_error)? {
                    CentralState::PoweredOn => return Ok(adapter.clone()),
                    CentralState::Unknown => initializing = true,
                    CentralState::PoweredOff => {}
                }
            }
            if !initializing {
                return Err("没有可用的蓝牙适配器。请开启系统蓝牙，然后重试。".into());
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await;
    // A completed error is cached by Shared too. Drop it so the next
    // request can initialize again, while retaining unfinished work.
    if pending
        .peek()
        .is_some_and(|list| list.as_ref().map_or(true, Vec::is_empty))
    {
        *adapters = None;
    }
    result
}
