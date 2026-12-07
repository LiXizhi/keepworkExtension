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
use super::{trusted_page, Control};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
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

struct ActiveSession {
    owner: String,
    ip: Ipv4Addr,
    stop: watch::Sender<()>,
}

impl RobotCamera {
    pub(super) fn begin(&mut self, ip: Ipv4Addr, owner: &str) -> watch::Receiver<()> {
        if let Some(previous) = self.active.take() {
            let _ = previous.stop.send(());
        }
        let (stop, rx) = watch::channel(());
        self.active = Some(ActiveSession {
            owner: owner.to_owned(),
            ip,
            stop,
        });
        rx
    }

    pub(super) fn stop(&mut self, owner: Option<&str>) -> Option<Ipv4Addr> {
        let should_stop = match (&self.active, owner) {
            (Some(active), Some(wanted)) => active.owner == wanted,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if !should_stop {
            return None;
        }
        self.active.take().map(|active| {
            let _ = active.stop.send(());
            active.ip
        })
    }

    pub(super) fn owns(&self, receiver: &watch::Receiver<()>) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.stop.subscribe().same_channel(receiver))
    }

    pub(super) fn clear_if_owned(&mut self, receiver: &watch::Receiver<()>) -> Option<Ipv4Addr> {
        if self.owns(receiver) {
            self.active.take().map(|active| active.ip)
        } else {
            None
        }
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
    mut stop: watch::Receiver<()>,
    mut emit: F,
) where
    F: FnMut(RobotCameraMessage) -> Result<(), ()>,
{
    let target = SocketAddr::V4(SocketAddrV4::new(robot_ip, remote_port));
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
    let mut got_frame = false;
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
            _ = hb.tick() => {
                send_udp_cmd(&socket, target, "heartbeat").await;
                if !got_frame {
                    let elapsed = started.elapsed();
                    if retries_sent < 2 && last_retry.elapsed() >= retry_period {
                        send_udp_cmd(&socket, target, "start_stream").await;
                        retries_sent += 1;
                        last_retry = Instant::now();
                    }
                    if !warned_no_frame && elapsed >= no_frame_notice_after {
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
                        })
                        .is_err()
                        {
                            break;
                        }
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
                        got_frame = true;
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
                        if emit(RobotCameraMessage {
                            image: None,
                            mime: None,
                            status: None,
                            ended: Some("机器人内置摄像头 UDP 接收中断。".into()),
                        })
                        .is_err()
                        {}
                        break;
                    }
                }
            }
        }
    }

    send_udp_cmd(&socket, target, "stop_stream").await;
}

#[cfg(any(target_os = "macos", windows))]
pub(super) async fn send_stop_image_best_effort(
    control: &Arc<Control>,
    app: Option<&AppHandle>,
    ip: Ipv4Addr,
) {
    let link = {
        let bt = control.bluetooth.lock().await;
        bt.wifi_link_for(ip)
    };
    if let Some((tcp, monitor)) = link {
        let monitor_app = monitor.then_some(app).flatten();
        let _ = tcp.send_json(&tcp_image_stop_json(), monitor_app).await;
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
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err("只能在 Bumi 控制窗口使用机器人内置摄像头。".into());
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (control, enabled, frames, options);
        return Err("Bumi 机器人内置摄像头需要 macOS 或 Windows 桌面版。".into());
    }

    #[cfg(any(target_os = "macos", windows))]
    {
        if !enabled {
            let owner = options
                .and_then(|o| o.stream_id)
                .filter(|owner| !owner.is_empty() && owner.len() <= 64);
            let stopped_ip = control.robot_camera.lock().unwrap().stop(owner.as_deref());
            if let Some(ip) = stopped_ip {
                send_stop_image_best_effort(control.inner(), Some(window.app_handle()), ip).await;
            }
            return Ok("stopped");
        }

        super::super::membership::require(window.app_handle())?;
        let owner = match options.and_then(|o| o.stream_id) {
            Some(owner) if owner.is_empty() || owner.len() > 64 => {
                return Err("摄像头流标识无效。".into());
            }
            Some(owner) => owner,
            None => "classroom".into(),
        };

        let (ip, tcp, monitor_enabled) = {
            let bt = control.bluetooth.lock().await;
            bt.active_wifi_link().ok_or_else(|| {
                "请先通过 Wi-Fi 连接 Bumi 机器人（TCP 8888），再开启机器人内置摄像头。".to_owned()
            })?
        };

        let monitor_app = monitor_enabled.then(|| window.app_handle());
        tcp.send_json(&tcp_image_start_json(), monitor_app).await?;

        let (socket, bound_port) = match bind_camera_udp(UDP_CAMERA_PORT) {
            Ok(bound) => bound,
            Err(err) => {
                let _ = tcp.send_json(&tcp_image_stop_json(), monitor_app).await;
                return Err(err);
            }
        };

        let stop = control.robot_camera.lock().unwrap().begin(ip, &owner);
        let control_bg = Arc::clone(control.inner());
        let app_bg = window.app_handle().clone();
        tauri::async_runtime::spawn(async move {
            let stop_check = stop.clone();
            stream_udp_frames(
                socket,
                ip,
                UDP_CAMERA_PORT,
                bound_port,
                UDP_CAMERA_HEARTBEAT_INTERVAL,
                UDP_CAMERA_RETRY_INTERVAL,
                Duration::from_secs(NO_FRAME_NOTICE_SECS),
                stop,
                move |msg| frames.send(msg).map_err(|_| ()),
            )
            .await;
            let owned_ip = control_bg.robot_camera.lock().unwrap().clear_if_owned(&stop_check);
            if let Some(ip) = owned_ip {
                send_stop_image_best_effort(&control_bg, Some(&app_bg), ip).await;
            }
        });

        Ok("udp-image")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::time::sleep;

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
        assert_eq!(tcp_image_start_json(), serde_json::json!({ "cmd": "start_image" }));
        assert_eq!(tcp_image_stop_json(), serde_json::json!({ "cmd": "stop_image" }));

        assert_eq!(detect_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(
            detect_image_mime(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(detect_image_mime(b"RIFF\x12\x00\x00\x00WEBPdata"), Some("image/webp"));
        assert_eq!(detect_image_mime(b"{\"status\":\"ok\"}"), None);
        assert_eq!(detect_image_mime(&[]), None);
    }

    #[tokio::test]
    async fn udp_camera_stream_sends_start_heartbeat_stop_and_delivers_valid_frames() {
        let robot = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let robot_port = robot.local_addr().unwrap().port();
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client_port = client.local_addr().unwrap().port();

        let (stop_tx, stop_rx) = watch::channel(());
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
                move |msg| {
                    msgs_clone.lock().unwrap().push(msg);
                    Ok(())
                },
            )
            .await;
        });

        sleep(Duration::from_millis(180)).await;
        let _ = stop_tx.send(());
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
        assert_eq!(frames.len(), 1, "expected exactly 1 valid JPEG frame, got {msgs:?}");
        assert_eq!(frames[0].mime, Some("image/jpeg"));
        let decoded = STANDARD.decode(frames[0].image.as_ref().unwrap()).unwrap();
        assert_eq!(&decoded[..4], &[0xFF, 0xD8, 0xFF, 0xE0]);
    }
}
