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

struct TestChannel<'a> {
    id: Uuid,
    handlers: &'a Mutex<Vec<(Uuid, i64)>>,
}

impl NotificationChannel for TestChannel<'_> {
    async fn stop_notifications(&mut self) -> Result<(), Failure> {
        record(match self.id {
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

    fn detach(&mut self) {
        detach_handler(self.id, self.handlers);
    }
}

fn detach_handler(id: Uuid, handlers: &Mutex<Vec<(Uuid, i64)>>) {
    record(match id {
        TX => "detach-tx",
        CONTROL => "detach-control",
        AUDIO => "detach-audio",
        _ => "detach-other",
    });
    if let Ok(mut handlers) = handlers.lock() {
        handlers.retain(|(handler, _)| *handler != id);
    }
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
    type Channel<'a> = TestChannel<'a>;

    fn channel(&self, id: Uuid) -> Option<Self::Channel<'_>> {
        [TX, CONTROL, AUDIO].contains(&id).then(|| TestChannel {
            id,
            handlers: &self.handlers,
        })
    }

    fn is_closed(&self) -> bool {
        self.closed
    }

    fn mark_closed(&mut self) {
        self.closed = true;
    }

    fn detach(&self, id: Uuid) {
        detach_handler(id, &self.handlers);
    }

    fn close_watch(&mut self) {
        if self.link {
            self.link = false;
            record("close-watch");
        }
    }

    fn close_gatt_session(&mut self) {
        if self.gatt_session {
            self.gatt_session = false;
            record("maintain-false");
            record("close-gatt-session");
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

    fn close_service_and_device(&self) {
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
            "stop-control",
            "detach-control",
            "stop-audio",
            "detach-audio",
            "detach-tx",
            "detach-control",
            "detach-audio",
            "close-watch",
            "maintain-false",
            "close-gatt-session",
            "close-tx",
            "close-control",
            "close-audio",
            "close-service",
            "close-device",
        ]
    );
    resources.disconnect().await;
    resources.close();
    drop(resources);
    assert_eq!(events().len(), 15);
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
        .any(|events| events == ["close-gatt-session", "close-tx"]));
    assert_eq!(
        events()
            .iter()
            .filter(|event| event.starts_with("close-"))
            .count(),
        7
    );
}

#[tokio::test(start_paused = true)]
async fn stuck_notification_writes_time_out_before_references_are_released() {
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
        assert_eq!(events(), ["stop-control"]);
        disconnect.as_mut().await;
    }
    assert_closed(&resources);
    assert_eq!(
        events()
            .iter()
            .filter(|event| event.starts_with("stop-"))
            .count(),
        2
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
            "detach-tx",
            "detach-control",
            "detach-audio",
            "close-watch",
            "maintain-false",
            "close-gatt-session",
            "close-tx",
            "close-control",
            "close-audio",
            "close-service",
            "close-device",
        ]
    );
}

#[test]
fn subscription_descriptor_prefers_notify_over_indicate() {
    assert_eq!(subscription_descriptor(true, true), Some(Descriptor::Notify));
    assert_eq!(subscription_descriptor(true, false), Some(Descriptor::Notify));
    assert_eq!(subscription_descriptor(false, true), Some(Descriptor::Indicate));
    assert_eq!(subscription_descriptor(false, false), None);
}
