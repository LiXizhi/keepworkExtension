use super::wifi::{bind_udp_listener, matches_robot_name};
use super::wifi_protocol::{parse_udp_announcement, WifiRobotDevice, UDP_DISCOVERY_PORT};
use serde::Serialize;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use tokio::time::{sleep, Instant};

const DEVICE_TTL: Duration = Duration::from_secs(15);
const RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WifiDiscoveryState {
    pub(super) listening: bool,
    pub(super) devices: Vec<WifiRobotDevice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<String>,
}

#[derive(Clone)]
pub(super) struct Discovery {
    _stop: watch::Sender<()>,
    state: Arc<Mutex<WifiDiscoveryState>>,
    updates: broadcast::Sender<WifiDiscoveryState>,
}

impl Discovery {
    pub(super) fn start(
        lifetime: watch::Receiver<()>,
        on_state: impl Fn(WifiDiscoveryState) + Send + Sync + 'static,
        on_announcement: impl Fn(WifiRobotDevice) + Send + Sync + 'static,
    ) -> Self {
        Self::start_on_port(UDP_DISCOVERY_PORT, lifetime, on_state, on_announcement)
    }

    fn start_on_port(
        port: u16,
        lifetime: watch::Receiver<()>,
        on_state: impl Fn(WifiDiscoveryState) + Send + Sync + 'static,
        on_announcement: impl Fn(WifiRobotDevice) + Send + Sync + 'static,
    ) -> Self {
        let (stop, stopped) = watch::channel(());
        let (updates, _) = broadcast::channel(32);
        let state = Arc::new(Mutex::new(WifiDiscoveryState::default()));
        let task_state = Arc::clone(&state);
        let task_updates = updates.clone();
        tauri::async_runtime::spawn(async move {
            let publish = |next: WifiDiscoveryState| {
                *task_state.lock().unwrap() = next.clone();
                let _ = task_updates.send(next.clone());
                on_state(next);
            };
            let mut stopped = stopped;
            loop {
                if run_on_port(port, lifetime.clone(), &publish, &on_announcement).await {
                    break;
                }
                tokio::select! {
                    biased;
                    _ = stopped.changed() => break,
                    _ = sleep(RETRY_DELAY) => {}
                }
            }
        });
        Self {
            _stop: stop,
            state,
            updates,
        }
    }

    pub(super) fn current(&self) -> WifiDiscoveryState {
        self.state.lock().unwrap().clone()
    }

    pub(super) async fn scan(
        &self,
        duration: Duration,
        expected_name: Option<&str>,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<Vec<WifiRobotDevice>, String> {
        let mut updates = self.updates.subscribe();
        let deadline = sleep(duration);
        tokio::pin!(deadline);
        loop {
            if let Some(error) = self.current().error {
                return Err(error);
            }
            tokio::select! {
                biased;
                _ = lifetime.changed() => return Err("已取消局域网扫描。".into()),
                _ = &mut deadline => {
                    let state = self.current();
                    return Ok(matching_devices(&state, expected_name));
                }
                received = updates.recv() => {
                    match received {
                        Ok(state) => {
                            if let Some(error) = state.error {
                                return Err(error);
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => {
                            return Err("Wi-Fi 自动发现已停止。".into());
                        }
                    }
                }
            }
        }
    }

    pub(super) async fn wait_for_robot(
        &self,
        expected_name: Option<&str>,
        wait: Duration,
        lifetime: &mut watch::Receiver<()>,
    ) -> Result<Option<WifiRobotDevice>, String> {
        let mut updates = self.updates.subscribe();
        let deadline = sleep(wait);
        tokio::pin!(deadline);
        loop {
            let state = self.current();
            if let Some(error) = state.error {
                return Err(error);
            }
            if let Some(device) = matching_devices(&state, expected_name).into_iter().next() {
                return Ok(Some(device));
            }
            tokio::select! {
                biased;
                _ = lifetime.changed() => return Err("已取消连接。".into()),
                _ = &mut deadline => return Ok(None),
                received = updates.recv() => {
                    match received {
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => {
                            return Err("Wi-Fi 自动发现已停止。".into());
                        }
                    }
                }
            }
        }
    }
}

fn matching_devices(
    state: &WifiDiscoveryState,
    expected_name: Option<&str>,
) -> Vec<WifiRobotDevice> {
    state
        .devices
        .iter()
        .filter(|device| matches_robot_name(&device.name, expected_name))
        .cloned()
        .collect()
}

#[derive(Default)]
struct DeviceRegistry {
    entries: BTreeMap<String, (WifiRobotDevice, Instant)>,
}

impl DeviceRegistry {
    fn observe(&mut self, device: WifiRobotDevice, now: Instant) -> bool {
        let key = device.perception_ip.clone();
        let changed = self
            .entries
            .get(&key)
            .is_none_or(|(current, _)| current != &device);
        self.entries.insert(key, (device, now));
        changed
    }

    fn prune(&mut self, now: Instant) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|_, (_, last_seen)| now.duration_since(*last_seen) < DEVICE_TTL);
        self.entries.len() != before
    }

    fn devices(&self) -> Vec<WifiRobotDevice> {
        self.entries
            .values()
            .map(|(device, _)| device.clone())
            .collect()
    }
}

async fn run_on_port(
    port: u16,
    mut lifetime: watch::Receiver<()>,
    publish: &impl Fn(WifiDiscoveryState),
    on_announcement: &impl Fn(WifiRobotDevice),
) -> bool {
    let socket = match bind_udp_listener(port) {
        Ok(socket) => socket,
        Err(error) => {
            publish(WifiDiscoveryState {
                listening: false,
                devices: Vec::new(),
                error: Some(error),
            });
            return false;
        }
    };
    publish(WifiDiscoveryState {
        listening: true,
        devices: Vec::new(),
        error: None,
    });
    let mut registry = DeviceRegistry::default();
    let mut buf = vec![0u8; 65535];
    let mut prune = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            biased;
            _ = lifetime.changed() => return true,
            _ = prune.tick() => {
                if registry.prune(Instant::now()) {
                    publish(WifiDiscoveryState {
                        listening: true,
                        devices: registry.devices(),
                        error: None,
                    });
                }
            }
            received = socket.recv_from(&mut buf) => {
                let (len, source) = match received {
                    Ok(received) => received,
                    Err(error) => {
                        publish(WifiDiscoveryState {
                            listening: false,
                            devices: Vec::new(),
                            error: Some(format!("监听局域网 UDP {port} 失败（{error}），将在 5 秒后重试。")),
                        });
                        return false;
                    }
                };
                let source_ip = match source.ip() {
                    IpAddr::V4(ip) => Some(ip),
                    IpAddr::V6(_) => None,
                };
                let Some(device) = parse_udp_announcement(&buf[..len], source_ip)
                    .filter(|device| matches_robot_name(&device.name, None))
                else {
                    continue;
                };
                if registry.observe(device.clone(), Instant::now()) {
                    publish(WifiDiscoveryState {
                        listening: true,
                        devices: registry.devices(),
                        error: None,
                    });
                }
                on_announcement(device);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddrV4};
    use tokio::net::UdpSocket;

    fn device(name: &str, ip: &str) -> WifiRobotDevice {
        WifiRobotDevice {
            name: name.into(),
            host: ip.into(),
            perception_ip: ip.into(),
            motion_ip: None,
        }
    }

    #[test]
    fn registry_deduplicates_refreshes_and_expires_devices() {
        let mut registry = DeviceRegistry::default();
        let start = Instant::now();
        assert!(registry.observe(device("NTX-One", "192.168.1.50"), start));
        assert!(!registry.observe(
            device("NTX-One", "192.168.1.50"),
            start + Duration::from_secs(1)
        ));
        assert!(!registry.prune(start + Duration::from_secs(2)));
        assert_eq!(registry.devices().len(), 1);
        assert!(registry.observe(
            device("NTX-Renamed", "192.168.1.50"),
            start + Duration::from_secs(3)
        ));
        assert!(
            registry.prune(start + Duration::from_secs(3) + DEVICE_TTL + Duration::from_secs(1))
        );
        assert!(registry.devices().is_empty());
    }

    #[tokio::test]
    async fn discovery_service_receives_waiters_and_deduplicates_online_updates() {
        let probe = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (_stop, lifetime) = watch::channel(());
        let (states, mut state_rx) = tokio::sync::mpsc::unbounded_channel();
        let (announcements, mut announcement_rx) = tokio::sync::mpsc::unbounded_channel();
        let discovery = Discovery::start_on_port(
            port,
            lifetime,
            move |state| {
                let _ = states.send(state);
            },
            move |device| {
                let _ = announcements.send(device);
            },
        );
        loop {
            let state = tokio::time::timeout(Duration::from_secs(2), state_rx.recv())
                .await
                .unwrap()
                .unwrap();
            if state.listening {
                break;
            }
        }

        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let payload = r#"{"name":"NTX-Auto","host":"192.168.1.50","perception_ip":"192.168.1.50"}"#;
        for _ in 0..2 {
            sender.send_to(payload.as_bytes(), target).await.unwrap();
        }
        let (_cancel, mut operation) = watch::channel(());
        let found = discovery
            .wait_for_robot(Some("NTX-Auto"), Duration::from_secs(1), &mut operation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.perception_ip, "192.168.1.50");
        assert_eq!(announcement_rx.recv().await.unwrap().name, "NTX-Auto");
        assert_eq!(announcement_rx.recv().await.unwrap().name, "NTX-Auto");
        assert!(discovery.current().listening);
        assert_eq!(discovery.current().devices, vec![found]);
    }
}
