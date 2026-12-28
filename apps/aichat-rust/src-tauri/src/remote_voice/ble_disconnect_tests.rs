use super::*;
use std::cell::{Cell, RefCell};
use std::future::pending;

thread_local! {
    static RESPONSE: Cell<Response> = const { Cell::new(Response::Stop) };
    static EVENTS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy)]
enum Response {
    Stop,
    Fail,
    Wait,
}

fn record(event: &'static str) {
    EVENTS.with(|events| events.borrow_mut().push(event));
}

struct TestResources {
    handlers: Mutex<Vec<(Uuid, i64)>>,
    link: bool,
    gatt_session: bool,
    closed: bool,
}

impl TestResources {
    fn new() -> Self {
        Self {
            handlers: Mutex::new(vec![(CONTROL, 1), (AUDIO, 2)]),
            link: true,
            gatt_session: true,
            closed: false,
        }
    }

    async fn disconnect(&mut self) {
        disconnect_resources(self).await;
    }

    fn close(&mut self) {
        close_resources(self);
    }
}

impl DisconnectResources for TestResources {
    fn is_closed(&self) -> bool {
        self.closed
    }

    fn detach_notifications(&self) -> Vec<Uuid> {
        let mut handlers = self.handlers.lock().unwrap();
        handlers
            .drain(..)
            .map(|(id, _)| {
                record(match id {
                    CONTROL => "detach-control",
                    AUDIO => "detach-audio",
                    _ => "detach-other",
                });
                id
            })
            .collect()
    }

    fn can_stop_notifications(&self) -> bool {
        self.link
    }

    async fn stop_notifications(&self, id: Uuid) -> Result<(), Failure> {
        record(match id {
            CONTROL => "stop-control",
            AUDIO => "stop-audio",
            _ => "stop-other",
        });
        match RESPONSE.with(Cell::get) {
            Response::Stop => Ok(()),
            Response::Fail => Err(Failure::temporary("通知写入失败")),
            Response::Wait => pending().await,
        }
    }

    fn close_watch(&mut self) {
        if self.link {
            self.link = false;
            record("close-watch");
        }
    }

    fn close_characteristic(&mut self, id: Uuid) {
        record(match id {
            TX => "close-tx",
            CONTROL => "close-control",
            AUDIO => "close-audio",
            _ => "close-other",
        });
    }

    fn release_connection(&mut self) {
        assert!(!self.closed);
        self.closed = true;
        self.gatt_session = false;
        record("maintain-false");
        record("close-gatt-session");
        record("close-service");
        record("close-device");
    }
}

impl Drop for TestResources {
    fn drop(&mut self) {
        self.close();
    }
}

fn reset(response: Response) {
    RESPONSE.with(|current| current.set(response));
    EVENTS.with(|events| events.borrow_mut().clear());
}

fn events() -> Vec<&'static str> {
    EVENTS.with(|events| events.borrow().clone())
}

fn assert_closed(resources: &TestResources) {
    assert!(resources.handlers.lock().unwrap().is_empty());
    assert!(resources.closed);
    assert!(!resources.link);
    assert!(!resources.gatt_session);
}

#[tokio::test]
async fn normal_stop_disables_notifications_then_releases_every_reference_once() {
    reset(Response::Stop);
    let mut resources = TestResources::new();
    resources.disconnect().await;
    assert_closed(&resources);
    assert_eq!(
        events(),
        [
            "detach-control",
            "detach-audio",
            "stop-control",
            "stop-audio",
            "close-watch",
            "close-tx",
            "close-control",
            "close-audio",
            "maintain-false",
            "close-gatt-session",
            "close-service",
            "close-device",
        ]
    );
    resources.disconnect().await;
    resources.close();
    drop(resources);
    assert_eq!(events().len(), 12);
}

#[tokio::test]
async fn failed_notification_writes_still_release_every_reference() {
    reset(Response::Fail);
    let mut resources = TestResources::new();
    resources.disconnect().await;
    assert_closed(&resources);
    assert_eq!(
        events()
            .iter()
            .filter(|event| event.starts_with("stop-"))
            .count(),
        2
    );
    assert!(events()
        .windows(2)
        .any(|events| events == ["close-gatt-session", "close-service"]));
    assert_eq!(
        events()
            .iter()
            .filter(|event| event.starts_with("close-"))
            .count(),
        7
    );
}

#[tokio::test(start_paused = true)]
async fn first_timeout_skips_the_second_shutdown_write() {
    reset(Response::Wait);
    let mut resources = TestResources::new();
    {
        let disconnect = resources.disconnect();
        tokio::pin!(disconnect);
        assert!(
            tokio::time::timeout(Duration::from_millis(999), &mut disconnect)
                .await
                .is_err()
        );
        assert!(!events().iter().any(|event| event.starts_with("close-")));
        assert_eq!(events(), ["detach-control", "detach-audio", "stop-control"]);
        disconnect.as_mut().await;
    }
    assert_closed(&resources);
    assert_eq!(
        events()
            .iter()
            .filter(|event| event.starts_with("stop-"))
            .count(),
        1
    );
    assert_eq!(
        events()
            .iter()
            .filter(|event| event.starts_with("close-"))
            .count(),
        7
    );
}

#[test]
fn dropping_resources_before_disconnect_still_releases_every_reference_once() {
    reset(Response::Stop);
    let mut resources = TestResources::new();
    resources.close();
    drop(resources);
    assert_eq!(
        events(),
        [
            "detach-control",
            "detach-audio",
            "close-watch",
            "close-tx",
            "close-control",
            "close-audio",
            "maintain-false",
            "close-gatt-session",
            "close-service",
            "close-device",
        ]
    );
}

#[test]
fn subscription_descriptor_prefers_notify_over_indicate() {
    assert_eq!(
        subscription_descriptor(true, true),
        Some(Descriptor::Notify)
    );
    assert_eq!(
        subscription_descriptor(true, false),
        Some(Descriptor::Notify)
    );
    assert_eq!(
        subscription_descriptor(false, true),
        Some(Descriptor::Indicate)
    );
    assert_eq!(subscription_descriptor(false, false), None);
}

#[tokio::test]
async fn disconnected_remote_never_receives_shutdown_writes() {
    reset(Response::Wait);
    let mut resources = TestResources::new();
    resources.link = false;
    resources.disconnect().await;
    assert_closed(&resources);
    assert!(!events().iter().any(|event| event.starts_with("stop-")));
}

#[tokio::test]
async fn only_registered_channels_are_disabled() {
    reset(Response::Stop);
    let mut resources = TestResources::new();
    resources.handlers.lock().unwrap().remove(0);
    resources.disconnect().await;
    assert_closed(&resources);
    assert_eq!(
        &events()[..3],
        ["detach-audio", "stop-audio", "close-watch"]
    );
}

#[tokio::test(start_paused = true)]
async fn cancelled_disconnect_then_close_never_detaches_twice() {
    reset(Response::Wait);
    let mut resources = TestResources::new();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), resources.disconnect())
            .await
            .is_err()
    );
    resources.close();
    assert_closed(&resources);
    drop(resources);
    assert_eq!(
        events().iter().filter(|s| s.starts_with("detach-")).count(),
        2
    );
    assert_eq!(events().iter().filter(|s| **s == "close-device").count(), 1);
}

#[tokio::test]
async fn native_completion_keeps_owners_alive_after_timeout() {
    // This actual WinRT operation ignores Cancel(), just like a late driver completion.
    let (finish, wait) = std::sync::mpsc::channel();
    let operation = IAsyncOperation::spawn(move || {
        let _ = wait.recv_timeout(Duration::from_secs(5));
        Ok(GattCommunicationStatus::Success)
    });
    let owner = Arc::new(());
    let weak = Arc::downgrade(&owner);
    let write = await_gatt(operation, owner);
    assert!(tokio::time::timeout(Duration::from_millis(20), write)
        .await
        .is_err());
    assert!(weak.upgrade().is_some());
    finish.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while weak.upgrade().is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("owner must be released after completion");
}

#[tokio::test]
async fn synchronous_completion_releases_owner_before_return() {
    let owner = Arc::new(());
    let weak = Arc::downgrade(&owner);
    let operation = IAsyncOperation::ready(Ok(GattCommunicationStatus::Success));
    assert!(matches!(
        await_gatt(operation, owner).await,
        Ok(GattCommunicationStatus::Success)
    ));
    assert!(weak.upgrade().is_none());
}
