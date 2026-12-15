//! Bumi built-in camera stream over LAN Wi-Fi.
//!
//! Protocol verified against NOETIX Run 3.2.2 (`com.noetix.robotics`, `libapp.so`):
//! 1. Send `{"cmd":"start_image"}` over the existing TCP 8888 control link
//!    (`WifiCommand.imageStart` / `CommandNoetix2Util.startImage`).
//! 2. Bind local UDP port 8080 (`RawDatagramSocket.bind(anyIPv4, 8080)`).
//! 3. Send raw UTF-8 JSON `{"cmd":"start_stream"}` to `<perception_ip>:8080`
//!    (`VisionCmeraHelper._sendImageControlCommand`).
//! 4. Send raw UTF-8 JSON `{"cmd":"heartbeat"}` every 1 second to `<perception_ip>:8080`
//!    (`VisionCmeraHelper._startHeartbeat`).
//! 5. Receive complete image frames (JPEG/PNG/WebP) directly as UDP datagram payloads
//!    (`VisionCmeraHelper._handleReceivedData` -> `Image.memory`).
//! 6. On stop, send UDP `{"cmd":"stop_stream"}` and TCP 8888 `{"cmd":"stop_image"}`.

use super::wifi_protocol::{
    detect_image_mime, tcp_image_start_json, tcp_image_stop_json, udp_camera_command_bytes,
    UDP_CAMERA_HEARTBEAT_INTERVAL, UDP_CAMERA_PORT, UDP_CAMERA_RETRY_INTERVAL,
};
use super::{local_page, trusted_page, Control};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, WebviewWindow};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::time::{interval, timeout, Instant, MissedTickBehavior};

const UDP_MAX_DATAGRAM: usize = 65_535;
const UDP_RECV_BUFFER_BYTES: usize = 256 * 1024;
const NO_FRAME_NOTICE_SECS: u64 = 8;

#[derive(Default)]
pub(super) struct RobotCamera {
    active: Option<ActiveSession>,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Viewer {
    Control,
    Pet,
    Calibration,
    #[cfg(windows)]
    Classroom,
}

struct Subscription {
    id: Option<String>,
    // Return false to unsubscribe after delivering the current frame.
    deliver: Box<dyn Fn(&RobotCameraMessage) -> bool + Send + Sync>,
}

impl Subscription {
    fn stream(id: Option<String>, frames: Channel<RobotCameraMessage>) -> Self {
        Self {
            id,
            deliver: Box::new(move |message| frames.send(message.clone()).is_ok()),
        }
    }

    #[cfg(windows)]
    fn snapshot(tx: tokio::sync::mpsc::Sender<String>) -> Self {
        Self {
            id: None,
            deliver: Box::new(move |message| {
                if let (Some(image), Some(mime)) = (&message.image, message.mime) {
                    let _ = tx.try_send(format!("data:{mime};base64,{image}"));
                    return false;
                }
                message.ended.is_none() && !tx.is_closed()
            }),
        }
    }
}

struct ActiveSession {
    connection: String,
    viewers: HashMap<Viewer, Subscription>,
    stop: watch::Sender<bool>,
    finished: watch::Receiver<()>,
}

impl RobotCamera {
    pub(super) fn control_connected(&self, connection: &str) -> bool {
        self.active.as_ref().is_some_and(|active| {
            active.connection == connection
                && !*active.stop.borrow()
                && active.viewers.contains_key(&Viewer::Control)
        })
    }

    fn stop_viewer(&mut self, viewer: Viewer, id: Option<&str>) {
        let Some(active) = &mut self.active else {
            return;
        };
        if active
            .viewers
            .get(&viewer)
            .is_some_and(|sub| id.is_none() || sub.id.as_deref() == id)
        {
            active.viewers.remove(&viewer);
            if active.viewers.is_empty() {
                active.stop.send_replace(true);
            }
        }
    }

    pub(super) fn stop_calibration(&mut self) {
        self.stop_viewer(Viewer::Calibration, None);
    }

    pub(super) fn stop_control(&mut self) {
        self.stop_viewer(Viewer::Control, None);
    }

    pub(super) fn stop(&mut self, connection: Option<&str>) -> Option<watch::Receiver<()>> {
        self.active
            .as_ref()
            .filter(|active| connection.is_none_or(|id| active.connection == id))
            .map(|active| {
                active.stop.send_replace(true);
                active.finished.clone()
            })
    }

    fn publish(&mut self, message: RobotCameraMessage) -> Result<(), ()> {
        let active = self.active.as_mut().ok_or(())?;
        if *active.stop.borrow() {
            return Err(());
        }
        active.viewers.retain(|_, sub| (sub.deliver)(&message));
        if active.viewers.is_empty() {
            active.stop.send_replace(true);
            return Err(());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct RobotCameraMessage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) mime: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ended: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct RobotCameraOptions {
    stream_id: Option<String>,
}

fn bind_udp_addr(addr: SocketAddrV4) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    let _ = socket.set_reuse_address(true);
    let _ = socket.set_recv_buffer_size(UDP_RECV_BUFFER_BYTES);
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::V4(addr).into())?;
    let std_socket: std::net::UdpSocket = socket.into();
    UdpSocket::from_std(std_socket)
}

pub(super) fn bind_camera_udp(preferred_port: u16) -> Result<(UdpSocket, u16), String> {
    let preferred = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, preferred_port);
    match bind_udp_addr(preferred) {
        Ok(sock) => {
            let port = sock
                .local_addr()
                .map(|a| a.port())
                .unwrap_or(preferred_port);
            Ok((sock, port))
        }
        Err(_) if preferred_port != 0 => {
            let fallback = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0);
            let sock = bind_udp_addr(fallback)
                .map_err(|err| format!("无法绑定本地 UDP 端口接收机器人图传（{err}）。"))?;
            let port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
            Ok((sock, port))
        }
        Err(err) => Err(format!("无法绑定本地 UDP 端口接收机器人图传（{err}）。")),
    }
}

async fn send_udp_cmd(socket: &UdpSocket, target: SocketAddr, cmd: &str) {
    let payload = udp_camera_command_bytes(cmd);
    let _ = timeout(Duration::from_millis(300), socket.send_to(&payload, target)).await;
}

async fn stream_udp_frames<F>(
    socket: UdpSocket,
    robot_ip: Ipv4Addr,
    remote_port: u16,
    bound_port: u16,
    heartbeat_period: Duration,
    retry_period: Duration,
    no_frame_notice_after: Duration,
    mut stop: watch::Receiver<bool>,
    disconnected: impl std::future::Future<Output = ()>,
    mut emit: F,
) where
    F: FnMut(RobotCameraMessage) -> Result<(), ()>,
{
    tokio::pin!(disconnected);
    let target = SocketAddr::V4(SocketAddrV4::new(robot_ip, remote_port));
    if *stop.borrow() {
        return;
    }
    send_udp_cmd(&socket, target, "start_stream").await;

    if bound_port != remote_port {
        let _ = emit(RobotCameraMessage {
            image: None,
            mime: None,
            status: Some(format!(
                "已发送图传指令（本机 UDP {remote_port} 被占用，暂用端口 {bound_port} 等待 {robot_ip} 画面）…"
            )),
            ended: None,
        });
    } else {
        let _ = emit(RobotCameraMessage {
            image: None,
            mime: None,
            status: Some(format!(
                "已向 {robot_ip}:{remote_port} 发送图传指令，正在等待机器人画面…"
            )),
            ended: None,
        });
    }

    let started = Instant::now();
    let mut last_frame = None;
    let mut retries_sent = 0u8;
    let mut last_retry = started;
    let mut warned_no_frame = false;

    let mut hb = interval(heartbeat_period);
    hb.set_missed_tick_behavior(MissedTickBehavior::Skip);
    hb.tick().await; // consume immediate first tick

    let mut buf = vec![0u8; UDP_MAX_DATAGRAM];
    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            _ = &mut disconnected => break,
            _ = hb.tick() => {
                send_udp_cmd(&socket, target, "heartbeat").await;
                if last_frame.is_none() && retries_sent < 2 && last_retry.elapsed() >= retry_period {
                    send_udp_cmd(&socket, target, "start_stream").await;
                    retries_sent += 1;
                    last_retry = Instant::now();
                }
                if !warned_no_frame && last_frame.unwrap_or(started).elapsed() >= no_frame_notice_after {
                    warned_no_frame = true;
                    let hint = if bound_port != remote_port {
                        format!(
                            "暂未收到 {robot_ip}:{remote_port} 的图像数据（本机 UDP {remote_port} 端口被其他程序占用，当前监听端口 {bound_port}）。请关闭占用 UDP {remote_port} 的程序后重试。"
                        )
                    } else {
                        format!(
                            "暂未收到 {robot_ip}:{remote_port} 的图像数据。请确认机器人图传服务已开启、电脑与机器人在同一局域网，且防火墙允许 UDP {remote_port}。"
                        )
                    };
                    if emit(RobotCameraMessage {
                        image: None,
                        mime: None,
                        status: Some(hint),
                        ended: None,
                    }).is_err() {
                        break;
                    }
                }
            }
            recv = socket.recv_from(&mut buf) => {
                match recv {
                    Ok((len, src)) => {
                        if len == 0 || src.ip() != IpAddr::V4(robot_ip) {
                            continue;
                        }
                        let Some(mime) = detect_image_mime(&buf[..len]) else {
                            continue;
                        };
                        last_frame = Some(Instant::now());
                        warned_no_frame = false;
                        let image = STANDARD.encode(&buf[..len]);
                        if emit(RobotCameraMessage {
                            image: Some(image),
                            mime: Some(mime),
                            status: None,
                            ended: None,
                        })
                        .is_err()
                        {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = emit(RobotCameraMessage {
                            image: None,
                            mime: None,
                            status: None,
                            ended: Some("机器人内置摄像头 UDP 接收中断。".into()),
                        });
                        break;
                    }
                }
            }
        }
    }

    send_udp_cmd(&socket, target, "stop_stream").await;
}

pub(in crate::app) fn stop_pet(app: &AppHandle) {
    if let Some(control) = app.try_state::<Arc<Control>>() {
        control
            .robot_camera
            .lock()
            .unwrap()
            .stop_viewer(Viewer::Pet, None);
    }
}

#[tauri::command]
pub(in crate::app) async fn bumi_robot_camera(
    window: WebviewWindow,
    control: tauri::State<'_, Arc<Control>>,
    enabled: bool,
    frames: Channel<RobotCameraMessage>,
    options: Option<RobotCameraOptions>,
) -> Result<&'static str, String> {
    let url = window.url().map_err(|error| error.to_string())?;
    let viewer = if trusted_page(window.label(), &url) {
        Viewer::Control
    } else if super::simulator::trusted_page(window.label(), &url) {
        Viewer::Calibration
    } else if window.label() == "pet" && url.path() == "/pet.html" && local_page(&url) {
        Viewer::Pet
    } else {
        return Err("当前窗口无法使用 Bumi 内置摄像头。".into());
    };

    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (control, enabled, frames, options, viewer);
        return Err("Bumi 机器人内置摄像头需要 macOS 或 Windows 桌面版。".into());
    }

    #[cfg(any(target_os = "macos", windows))]
    {
        let id = options.and_then(|o| o.stream_id);
        if id.as_ref().is_some_and(|id| id.is_empty() || id.len() > 64) {
            return Err("摄像头流标识无效。".into());
        }
        if !enabled {
            control
                .robot_camera
                .lock()
                .unwrap()
                .stop_viewer(viewer, id.as_deref());
            return Ok("stopped");
        }
        subscribe(
            window.app_handle(),
            control.inner(),
            viewer,
            Subscription::stream(id, frames),
            Some(&window),
            None,
        )
        .await
    }
}

// Use the same UDP session as the control window and pet. The caller serializes
// classroom snapshots. Cancellation must also release a camera with no viewers.
#[cfg(windows)]
pub(super) async fn snapshot(
    app: &AppHandle,
    control: &Arc<Control>,
    connection: &str,
) -> Result<String, String> {
    struct Guard<'a>(&'a Control);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.0
                .robot_camera
                .lock()
                .unwrap()
                .stop_viewer(Viewer::Classroom, None);
        }
    }
    let _guard = Guard(control);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    subscribe(
        app,
        control,
        Viewer::Classroom,
        Subscription::snapshot(tx),
        None,
        Some(connection),
    )
    .await?;
    rx.recv()
        .await
        .ok_or_else(|| "机器人摄像头未返回画面。".to_owned())
}

#[cfg(any(target_os = "macos", windows))]
async fn subscribe(
    app: &AppHandle,
    control: &Arc<Control>,
    viewer: Viewer,
    subscription: Subscription,
    window: Option<&WebviewWindow>,
    connection: Option<&str>,
) -> Result<&'static str, String> {
    use crate::remote_voice::buttons::directions::live_bumi_link;

    loop {
        if app
            .state::<Arc<super::AppCore>>()
            .quitting
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err("Keepwork 正在退出。".into());
        }
        if viewer == Viewer::Pet
            && !window.is_some_and(|w| super::super::pet_host::pet_is_active(w).unwrap_or(false))
        {
            return Ok("hidden");
        }
        if viewer == Viewer::Pet && live_bumi_link().is_none() {
            return Ok("not-connected");
        }
        super::super::membership::require(app)?;
        let mut finished = {
            let bluetooth = control.bluetooth.lock().await;
            let link = live_bumi_link();
            let Some((ip, tcp, monitor_enabled)) = bluetooth.active_wifi_link() else {
                return if viewer == Viewer::Pet {
                    Ok(if link.is_some() {
                        "wifi-required"
                    } else {
                        "not-connected"
                    })
                } else {
                    Err("请先通过 Wi-Fi 连接 Bumi 机器人，再开启内置摄像头。".into())
                };
            };
            let Some(link) = link else {
                return Err("Bumi 连接已断开。".into());
            };
            if connection.is_some_and(|expected| expected != link.id || !link.is_live()) {
                return Err("机器人连接已更换。".into());
            }
            let mut camera = control.robot_camera.lock().unwrap();
            if let Some(active) = &mut camera.active {
                if active.connection == link.id && !*active.stop.borrow() {
                    active.viewers.insert(viewer, subscription);
                    return Ok("udp-image");
                }
                active.stop.send_replace(true);
                active.finished.clone()
            } else {
                let (socket, bound_port) = bind_camera_udp(UDP_CAMERA_PORT)?;
                let mut disconnected = link.disconnected;
                let (done, finished) = watch::channel(());
                let (stop, cancelled) = watch::channel(false);
                camera.active = Some(ActiveSession {
                    connection: link.id,
                    viewers: HashMap::from([(viewer, subscription)]),
                    stop,
                    finished,
                });
                let control = Arc::clone(control);
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let monitor = monitor_enabled.then_some(&app);
                    let reason = match tcp.send_json(&tcp_image_start_json(), monitor).await {
                        Ok(()) => {
                            stream_udp_frames(
                                socket,
                                ip,
                                UDP_CAMERA_PORT,
                                bound_port,
                                UDP_CAMERA_HEARTBEAT_INTERVAL,
                                UDP_CAMERA_RETRY_INTERVAL,
                                Duration::from_secs(NO_FRAME_NOTICE_SECS),
                                cancelled,
                                async {
                                    let _ = disconnected.changed().await;
                                },
                                |message| control.robot_camera.lock().unwrap().publish(message),
                            )
                            .await;
                            let _ = tcp.send_json(&tcp_image_stop_json(), monitor).await;
                            "Bumi 内置摄像头图传已结束。".to_owned()
                        }
                        Err(reason) => reason,
                    };
                    let active = control.robot_camera.lock().unwrap().active.take();
                    if let Some(active) = active {
                        for sub in active.viewers.into_values() {
                            (sub.deliver)(&RobotCameraMessage {
                                image: None,
                                mime: None,
                                status: None,
                                ended: Some(reason.clone()),
                            });
                        }
                    }
                    drop(done);
                });
                return Ok("udp-image");
            }
        };
        // Finish the old UDP and TCP stop commands before rebinding the camera port.
        let _ = finished.changed().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::time::sleep;

    #[test]
    fn calibration_pet_and_console_share_frames_and_release_independently() {
        let (stop, cancelled) = watch::channel(false);
        let (_done, finished) = watch::channel(());
        let pet_frames = Arc::new(Mutex::new(0));
        let calibration_frames = Arc::new(Mutex::new(0));
        let console_frames = Arc::new(Mutex::new(0));
        let subscription = |id: &str, received: Arc<Mutex<usize>>| {
            Subscription::stream(
                Some(id.into()),
                Channel::new(move |_| {
                    *received.lock().unwrap() += 1;
                    Ok(())
                }),
            )
        };
        let mut camera = RobotCamera {
            active: Some(ActiveSession {
                connection: "robot".into(),
                viewers: HashMap::from([
                    (
                        Viewer::Calibration,
                        subscription("manual", Arc::clone(&calibration_frames)),
                    ),
                    (Viewer::Pet, subscription("pet", Arc::clone(&pet_frames))),
                    (
                        Viewer::Control,
                        subscription("console", Arc::clone(&console_frames)),
                    ),
                ]),
                stop,
                finished,
            }),
        };
        let frame = RobotCameraMessage {
            image: Some("frame".into()),
            mime: Some("image/jpeg"),
            status: None,
            ended: None,
        };
        camera.stop_viewer(Viewer::Calibration, Some("previous-dialog"));
        camera.stop_viewer(Viewer::Control, Some("previous-console"));
        assert!(camera.publish(frame.clone()).is_ok());
        camera.stop_calibration();
        assert_eq!(*calibration_frames.lock().unwrap(), 1);
        assert!(camera.control_connected("robot"));
        assert!(!camera.control_connected("old-robot"));
        #[cfg(windows)]
        let mut snapshot = {
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            camera
                .active
                .as_mut()
                .unwrap()
                .viewers
                .insert(Viewer::Classroom, Subscription::snapshot(tx));
            rx
        };
        camera.stop_control();
        assert!(!camera.control_connected("robot"));
        assert!(!*cancelled.borrow());
        assert!(camera.publish(frame.clone()).is_ok());
        #[cfg(windows)]
        {
            assert_eq!(snapshot.try_recv().unwrap(), "data:image/jpeg;base64,frame");
            assert!(snapshot.is_closed());
        }
        assert_eq!(*calibration_frames.lock().unwrap(), 1);
        assert_eq!(*pet_frames.lock().unwrap(), 2);
        assert_eq!(*console_frames.lock().unwrap(), 1);
        camera.stop_viewer(Viewer::Pet, Some("pet"));
        assert!(*cancelled.borrow());
        assert!(camera.publish(frame).is_err());
    }

    #[test]
    fn udp_commands_and_image_mime_detection_match_protocol() {
        assert_eq!(
            String::from_utf8(udp_camera_command_bytes("start_stream")).unwrap(),
            r#"{"cmd":"start_stream"}"#
        );
        assert_eq!(
            String::from_utf8(udp_camera_command_bytes("stop_stream")).unwrap(),
            r#"{"cmd":"stop_stream"}"#
        );
        assert_eq!(
            String::from_utf8(udp_camera_command_bytes("heartbeat")).unwrap(),
            r#"{"cmd":"heartbeat"}"#
        );
        assert_eq!(
            tcp_image_start_json(),
            serde_json::json!({ "cmd": "start_image" })
        );
        assert_eq!(
            tcp_image_stop_json(),
            serde_json::json!({ "cmd": "stop_image" })
        );

        assert_eq!(
            detect_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some("image/jpeg")
        );
        assert_eq!(
            detect_image_mime(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(
            detect_image_mime(b"RIFF\x12\x00\x00\x00WEBPdata"),
            Some("image/webp")
        );
        assert_eq!(detect_image_mime(b"{\"status\":\"ok\"}"), None);
        assert_eq!(detect_image_mime(&[]), None);
    }

    #[tokio::test]
    async fn udp_camera_stream_sends_start_heartbeat_stop_and_delivers_valid_frames() {
        let robot = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let robot_port = robot.local_addr().unwrap().port();
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client_port = client.local_addr().unwrap().port();

        let (stop_tx, stop_rx) = watch::channel(false);
        let received_cmds: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let received_msgs: Arc<Mutex<Vec<RobotCameraMessage>>> = Arc::new(Mutex::new(Vec::new()));

        let cmds_clone = Arc::clone(&received_cmds);
        let mock_robot = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            let fake_jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
            for _ in 0..8 {
                let Ok(Ok((len, src))) =
                    timeout(Duration::from_secs(2), robot.recv_from(&mut buf)).await
                else {
                    break;
                };
                let text = String::from_utf8_lossy(&buf[..len]).into_owned();
                cmds_clone.lock().unwrap().push(text.clone());
                if text.contains("start_stream") {
                    // Send a non-image JSON packet first (must be ignored), then a valid JPEG frame.
                    let _ = robot.send_to(br#"{"status":"streaming"}"#, src).await;
                    let _ = robot.send_to(&fake_jpeg, src).await;
                } else if text.contains("stop_stream") {
                    break;
                }
            }
        });

        let msgs_clone = Arc::clone(&received_msgs);
        let runner = tokio::spawn(async move {
            stream_udp_frames(
                client,
                Ipv4Addr::LOCALHOST,
                robot_port,
                client_port,
                Duration::from_millis(60),
                Duration::from_millis(120),
                Duration::from_secs(5),
                stop_rx,
                std::future::pending(),
                move |msg| {
                    msgs_clone.lock().unwrap().push(msg);
                    Ok(())
                },
            )
            .await;
        });

        sleep(Duration::from_millis(180)).await;
        stop_tx.send_replace(true);
        runner.await.unwrap();
        mock_robot.await.unwrap();

        let cmds = received_cmds.lock().unwrap();
        assert!(
            cmds.iter().any(|c| c == r#"{"cmd":"start_stream"}"#),
            "missing start_stream in {cmds:?}"
        );
        assert!(
            cmds.iter().any(|c| c == r#"{"cmd":"heartbeat"}"#),
            "missing heartbeat in {cmds:?}"
        );
        assert!(
            cmds.iter().any(|c| c == r#"{"cmd":"stop_stream"}"#),
            "missing stop_stream in {cmds:?}"
        );

        let msgs = received_msgs.lock().unwrap();
        let frames: Vec<_> = msgs.iter().filter(|m| m.image.is_some()).collect();
        assert_eq!(
            frames.len(),
            1,
            "expected exactly 1 valid JPEG frame, got {msgs:?}"
        );
        assert_eq!(frames[0].mime, Some("image/jpeg"));
        let decoded = STANDARD.decode(frames[0].image.as_ref().unwrap()).unwrap();
        assert_eq!(&decoded[..4], &[0xFF, 0xD8, 0xFF, 0xE0]);
    }
}
