use super::command_pose::DriveEstimate;
use super::protocol::{reading, Reading, NOTIFY, SERVICE};
use super::simulator::TwinSnapshot;
use crate::remote_voice::buttons::directions::BumiLink;
use btleplug::api::ValueNotification;
use futures_util::{Stream, StreamExt};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::watch;

#[derive(Clone, Copy, Default)]
pub(super) struct Readings {
    battery: Option<u8>,
    status: Option<i8>,
    // A brief action or protection report can arrive between status queries.
    // A later walking report must not turn that into a second action write.
    last_non_ready: Option<(Instant, i8)>,
}

impl Readings {
    pub(super) fn set_battery(&mut self, value: u8) {
        self.battery = Some(value);
    }

    pub(super) fn set_status(&mut self, value: i8) {
        self.status = Some(value);
        if !matches!(value, 1..=3) {
            self.last_non_ready = Some((Instant::now(), value));
        }
    }

    pub(super) fn non_ready_since(self, sent: Instant) -> Option<i8> {
        self.last_non_ready.filter(|(at, _)| *at >= sent).map(|(_, code)| code)
    }

    #[cfg(test)]
    pub(super) fn battery(self) -> Option<u8> {
        self.battery
    }

    pub(super) fn status(self) -> Option<i8> {
        self.status
    }
}

pub(super) struct Source {
    pub(super) link: BumiLink,
    pub(super) readings: watch::Receiver<Readings>,
    pub(super) drive: Arc<Mutex<DriveEstimate>>,
}

pub(super) fn snapshot(source: Option<&Source>) -> Result<TwinSnapshot, String> {
    let Some(source) = source.filter(|s| s.link.is_live()) else {
        return Ok(TwinSnapshot::default());
    };
    let telemetry_error = source
        .readings
        .has_changed()
        .is_err()
        .then_some("机器人状态通知暂不可用。");
    let readings = if telemetry_error.is_some() {
        Readings::default()
    } else {
        *source.readings.borrow()
    };
    Ok(TwinSnapshot {
        connected: true,
        remote_phase: None,
        device_name: Some(source.link.device_name.clone()),
        battery: readings.battery,
        status: readings.status,
        command_pose: Some(source.drive.lock().unwrap().sample(Instant::now())),
        telemetry_error,
    })
}

/// Each connection gets its own receiver on the peripheral's notification
/// broadcast, independent of command queries and the optional diagnostic log.
pub(super) async fn observe(
    mut notifications: impl Stream<Item = ValueNotification> + Unpin,
    updates: watch::Sender<Readings>,
) {
    while let Some(notification) = notifications.next().await {
        if notification.service_uuid == SERVICE && notification.uuid == NOTIFY {
            if let Some(reading) = reading(&notification.value) {
                updates.send_modify(|state| match reading {
                    Reading::Battery(value) => state.battery = Some(value),
                    Reading::Status(value) => state.set_status(value),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::protocol::WRITE;
    use super::*;
    use futures_util::stream;
    use serde_json::{json, to_value};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn source(
        name: &str,
        window: &watch::Sender<()>,
        disconnect: &watch::Sender<()>,
    ) -> (Source, watch::Sender<Readings>) {
        let (updates, readings) = watch::channel(Readings::default());
        let link = BumiLink {
            id: uuid::Uuid::new_v4().to_string(),
            device_name: name.into(),
            window: window.subscribe(),
            disconnected: disconnect.subscribe(),
            lost: Arc::new(AtomicBool::new(false)),
            teach_actions: watch::channel(Arc::from([])).1,
        };
        (
            Source {
                link,
                readings,
                drive: Default::default(),
            },
            updates,
        )
    }

    #[tokio::test]
    async fn ble_gesture_between_queries_survives_a_gait_update_only_for_this_attempt() {
        let (updates, readings) = watch::channel(Readings::default());
        let before = Instant::now();
        observe(stream::iter([8, 2].map(|code| ValueNotification {
            uuid: NOTIFY, service_uuid: SERVICE, value: vec![0x55, 0xaa, 6, 0x51, code, 6],
        })), updates).await;
        let state = *readings.borrow();
        assert_eq!(state.status(), Some(2));
        assert_eq!(state.non_ready_since(before), Some(8));
        assert_eq!(state.non_ready_since(Instant::now() + std::time::Duration::from_millis(1)), None);
    }

    #[tokio::test]
    async fn ble_fixture_emits_classroom_ipc_snapshots() {
        #[derive(serde::Deserialize)]
        struct Example {
            frame: Vec<u8>,
            expected: serde_json::Value,
        }
        let examples: Vec<Example> = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/bumi-twin-notifications.json"
        ))
        .unwrap();
        let (window, _) = watch::channel(());
        let (disconnect, _) = watch::channel(());
        let (source, updates) = source("NTXB-A", &window, &disconnect);
        for example in examples {
            let notification = ValueNotification {
                uuid: NOTIFY,
                service_uuid: SERVICE,
                value: example.frame,
            };
            observe(stream::iter([notification]), updates.clone()).await;
            let mut actual = to_value(snapshot(Some(&source)).unwrap()).unwrap();
            // The WebGL test replays the actual additive fields too.
            println!("BUMI_TWIN_IPC {actual}");
            let pose = actual
                .as_object_mut()
                .unwrap()
                .remove("commandPose")
                .unwrap();
            assert_eq!(pose["moving"], false);
            assert_eq!(actual, example.expected);
        }
    }

    #[tokio::test]
    async fn physical_notifications_update_only_the_live_classroom_snapshot() {
        let (window, _) = watch::channel(());
        let (disconnect, _) = watch::channel(());
        let (first, updates) = source("Bumi A", &window, &disconnect);
        let wire = |source: &Source| {
            let mut value = to_value(snapshot(Some(source)).unwrap()).unwrap();
            value.as_object_mut().unwrap().remove("commandPose");
            value
        };
        let empty =
            json!({"connected": false, "deviceName": null, "battery": null, "status": null});
        assert_eq!(to_value(snapshot(None).unwrap()).unwrap(), empty);
        assert_eq!(
            wire(&first),
            json!({"connected": true, "deviceName": "Bumi A", "battery": null, "status": null})
        );

        let frame = |uuid, value: &[u8]| ValueNotification {
            uuid,
            service_uuid: SERVICE,
            value: value.to_vec(),
        };
        observe(
            stream::iter([
                frame(NOTIFY, &[0x55, 0xaa, 6, 0x26, 0, 6]),
                frame(NOTIFY, &[0x55, 0xaa, 6, 0x51, 26, 6]),
                frame(WRITE, &[0x55, 0xaa, 6, 0x51, 3, 6]),
                ValueNotification {
                    service_uuid: uuid::Uuid::nil(),
                    ..frame(NOTIFY, &[0x55, 0xaa, 6, 0x51, 3, 6])
                },
                frame(NOTIFY, &[0x55, 0xaa, 6, 0x51, 1, 7]),
                frame(NOTIFY, &[0x55, 0xaa, 6, 0x26, 101, 6]),
            ]),
            updates.clone(),
        )
        .await;
        assert_eq!(
            wire(&first),
            json!({"connected": true, "deviceName": "Bumi A", "battery": 0, "status": 26})
        );
        first.link.lost.store(true, Ordering::Release);
        assert_eq!(wire(&first), empty);

        let (second, next_updates) = source("Bumi B", &window, &disconnect);
        observe(
            stream::iter([frame(NOTIFY, &[0x55, 0xaa, 6, 0x26, 99, 6])]),
            updates,
        )
        .await;
        assert_eq!(
            wire(&second),
            json!({"connected": true, "deviceName": "Bumi B", "battery": null, "status": null})
        );
        drop(next_updates);
        assert!(snapshot(Some(&second)).unwrap().telemetry_error.is_some());
        disconnect.send(()).unwrap();
        assert_eq!(wire(&second), empty);

        let (third, _updates) = source("Bumi C", &window, &disconnect);
        drop(window);
        assert_eq!(wire(&third), empty);
    }
}
