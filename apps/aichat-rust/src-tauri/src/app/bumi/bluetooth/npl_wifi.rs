//! Web/WASM classrooms attach to the desktop's existing Wi-Fi connection.
//! The loopback peer is Rust MCP. No robot address or pairing secret crosses into NPL.
use super::*;
mod remote;
use crate::app::{
    bumi::{chat::private_api, classroom},
    membership,
    state::AppCore,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct SessionState {
    lease: Option<Lease>,
    motion: Option<u64>,
}

struct Lease {
    session: String,
    origin: String,
    sequence: u64,
    updated: Instant,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Operation {
    Vision {
        origin: String,
        session: String,
        prompt: String,
    },
    Remote {
        origin: String,
        session: Option<String>,
    },
    Connect {
        origin: String,
    },
    Ping {
        origin: String,
        session: String,
    },
    Disconnect {
        origin: String,
        session: String,
    },
    Write {
        origin: String,
        session: String,
        sequence: u64,
        hex: String,
    },
}

const EXPIRED: &str = "disconnected";
const BUSY: &str = "busy";

impl Lease {
    fn valid(&self, origin: &str, session: &str) -> bool {
        self.session == session
            && self.origin == origin
            && self.updated.elapsed() < Duration::from_secs(12)
    }
    fn admit(&mut self, sequence: u64) -> Result<(), &'static str> {
        if sequence <= self.sequence {
            return Err("stale");
        }
        self.sequence = sequence;
        Ok(())
    }
}

// The remote also works without a physical robot. Resolve the live link
// only for Wi-Fi operations, then verify its identity under the radio lock.
pub(in crate::app) fn listen(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let token_path = app.state::<Arc<AppCore>>().mcp_home.join("token");
        let slots = Arc::new(Semaphore::new(8));
        loop {
            let key = tokio::fs::read_to_string(&token_path)
                .await
                .unwrap_or_default();
            if key.trim().is_empty() {
                sleep(Duration::from_secs(2)).await;
                continue;
            }
            let key: Arc<str> = format!("bumi-mcp-npl-wifi-bridge:{}", key.trim()).into();
            let Ok(listener) = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 18091)).await
            else {
                sleep(Duration::from_secs(2)).await;
                continue;
            };
            while let Ok((socket, _)) = listener.accept().await {
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                let (app, key) = (app.clone(), key.clone());
                tauri::async_runtime::spawn(async move {
                    let _slot = slot;
                    let _ = serve(socket, &app, &key).await;
                });
            }
        }
    });
}

async fn serve(mut socket: TcpStream, app: &AppHandle, key: &str) -> Option<()> {
    let _ = socket.set_nodelay(true);
    let (op, client, host) = timeout(
        Duration::from_secs(1),
        private_api::read_request::<Operation>(&mut socket, key),
    )
    .await
    .ok()??;
    let result = match op {
        Operation::Vision {
            origin,
            session,
            prompt,
        } => {
            use tokio::io::AsyncReadExt;
            let mut closed = [0u8; 1];
            tokio::select! {
                biased;
                _ = socket.read(&mut closed) => return None,
                result = ask_camera(app, &origin, &session, &prompt) => result,
            }
        }
        Operation::Remote { origin, session } => remote::poll(app, origin, session).await,
        _ => match crate::remote_voice::buttons::directions::live_bumi_link() {
            Some(link) => dispatch(app, &link, op).await,
            None => Err(EXPIRED),
        },
    }
    .unwrap_or_else(|status| json!({"status":status}));
    private_api::write_response(&mut socket, key, client, host, result).await
}

// Check the same live classroom lease before sampling, before sending the
// frame to the model and before returning text. Do not hold the radio over I/O.
async fn ask_camera(
    app: &AppHandle,
    origin: &str,
    session: &str,
    prompt: &str,
) -> Result<Value, &'static str> {
    use crate::app::bumi::{model, robot_camera, vision};
    static SLOT: Semaphore = Semaphore::const_new(1);
    if !wifi_classroom(origin) {
        return Err("denied");
    }
    if prompt.trim().is_empty() || prompt.chars().count() > 2000 {
        return Err("invalid");
    }
    let _slot = SLOT.try_acquire().map_err(|_| BUSY)?;
    let control = app.state::<Arc<Control>>();
    let link = crate::remote_voice::buttons::directions::live_bumi_link().ok_or(EXPIRED)?;
    let check = || async {
        membership::require(app).map_err(|_| "membership")?;
        let radio = control.bluetooth.lock().await;
        if !link.is_live()
            || !radio.owned_by(&link.window)
            || !radio.connection.as_ref().is_some_and(|c| c.id == link.id)
            || radio.active_wifi_link().is_none()
            || !radio
                .npl
                .lease
                .as_ref()
                .is_some_and(|l| l.valid(origin, session))
        {
            return Err(EXPIRED);
        }
        Ok(())
    };
    check().await?;
    let token = timeout(Duration::from_secs(5), model::current_login(app))
        .await
        .map_err(|_| "timeout")?
        .map_err(|_| "membership")?;
    check().await?;
    let image = timeout(
        Duration::from_secs(10),
        robot_camera::snapshot(app, &control, &link.id),
    )
    .await
    .map_err(|_| "camera")?
    .map_err(|_| "camera")?;
    vision::validate_image_data_url(&image).map_err(|_| "camera")?;
    check().await?;
    let (text, _) = vision::request_frame_markers(
        &image,
        None,
        prompt,
        &token,
        model::CHAT_URL,
        Duration::from_secs(24),
        4096,
    )
    .await
    .map_err(|_| "model")?;
    check().await?;
    Ok(json!({"status":"vision","text":text}))
}

// Whitelist the classroom protocol, never tunnel arbitrary bytes. TCP has
// no equivalent for BLE motor power-off (0x07). Do not report one as sent.
fn decode(hex: &str) -> Option<Command> {
    Some(match hex {
        "55aa052205" => Command::Battery,
        "55aa053105" => Command::Status,
        "55aa06120106" => Command::Walk,
        "55aa06120306" => Command::Wave,
        "55aa06120406" => Command::Handshake,
        "55aa06120506" => Command::Cheer,
        "55aa06120806" => Command::StandUp,
        "55aa06120906" => Command::StandToFall,
        _ if hex.len() == 16
            && hex.starts_with("55aa0813")
            && hex.ends_with("0008")
            && hex.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            let axis = |s: &str| {
                u8::from_str_radix(s, 16)
                    .ok()
                    .map(|v| v as i8)
                    .filter(|x| (-64..=64).contains(x))
            };
            Command::Move {
                vx: axis(&hex[8..10])?,
                vyaw: axis(&hex[10..12])?,
                vy: 0,
            }
        }
        _ => return None,
    })
}

impl Bluetooth {
    async fn stop_npl(
        &mut self,
        app: &AppHandle,
        owner: &watch::Receiver<()>,
    ) -> Result<(), String> {
        if let Some(motion) = self.npl.motion {
            self.stop_remote_with_monitor(owner, motion, Some(app))
                .await?;
            self.npl.motion = None;
        }
        Ok(())
    }
}

// Match the MCP classroom policy again before creating a desktop control lease.
fn wifi_classroom(origin: &str) -> bool {
    if matches!(
        origin,
        "http://127.0.0.1:8088" | "http://127.0.0.1:8090" | "https://keepwork.com"
    ) {
        return true;
    }
    origin
        .strip_prefix("https://")
        .and_then(|s| s.strip_suffix(".keepwork.com"))
        .is_some_and(|sub| {
            sub.split('.').all(|label| {
                !label.is_empty()
                    && label.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                    })
            })
        })
}

async fn dispatch(app: &AppHandle, link: &BumiLink, op: Operation) -> Result<Value, &'static str> {
    let control = app.state::<Arc<Control>>();
    let mut radio = control.bluetooth.try_lock().map_err(|_| BUSY)?;
    if !link.is_live()
        || !radio.owned_by(&link.window)
        || !radio.connection.as_ref().is_some_and(|c| {
            c.id == link.id && matches!(&c.transport,LinkTransport::Wifi{tcp} if tcp.is_live())
        })
    {
        return Err(EXPIRED);
    }
    let (origin, session) = match &op {
        Operation::Remote { .. } | Operation::Vision { .. } => unreachable!(),
        Operation::Connect { origin } => {
            if !wifi_classroom(origin) {
                return Err("denied");
            }
            membership::require(app).map_err(|_| "membership")?;
            if radio
                .npl
                .lease
                .as_ref()
                .is_some_and(|l| l.updated.elapsed() < Duration::from_secs(12))
            {
                return Err(BUSY);
            }
            radio.stop_npl(app, &link.window).await.map_err(|_| BUSY)?;
            let session = Uuid::new_v4().to_string();
            radio.npl.lease = Some(Lease {
                session: session.clone(),
                origin: origin.clone(),
                sequence: 0,
                updated: Instant::now(),
            });
            // Older /1 Web clients wait for this field before enabling their controls.
            return Ok(
                json!({"status":"connected","session":session,"allowed":true,"vision":true}),
            );
        }
        Operation::Disconnect { origin, session }
        | Operation::Ping { origin, session }
        | Operation::Write {
            origin, session, ..
        } => (origin, session),
    };
    let lease = radio
        .npl
        .lease
        .as_mut()
        .filter(|l| l.valid(origin, session))
        .ok_or(EXPIRED)?;
    lease.updated = Instant::now();
    let (hex, sequence) = match op {
        Operation::Ping { .. } => return Ok(json!({"status":"connected"})),
        Operation::Disconnect { .. } => {
            radio.npl.lease = None;
            radio
                .stop_npl(app, &link.window)
                .await
                .map_err(|_| "failed")?;
            return Ok(json!({"status":"detached"}));
        }
        Operation::Write { hex, sequence, .. } => (hex, sequence),
        Operation::Connect { .. } | Operation::Remote { .. } | Operation::Vision { .. } => {
            unreachable!()
        }
    };
    lease.admit(sequence)?;
    let command = decode(&hex).ok_or("invalid")?;
    let moving = command.motion_active();
    if moving == Some(false) {
        radio
            .stop_npl(app, &link.window)
            .await
            .map_err(|_| "failed")?;
        return Ok(json!({"status":"written"}));
    }
    membership::require(app).map_err(|_| "membership")?;
    let connection = radio.connection.as_ref().ok_or(EXPIRED)?;
    if classroom::active(&control)
        || connection.teach_recording
        || (connection.moving
            && (moving != Some(true)
                || radio.npl.motion.is_none()
                || connection.motion_owner != radio.npl.motion))
    {
        return Err(BUSY);
    }
    // Never resume a stream after another desktop control stopped or took it over.
    if moving == Some(true) && !connection.moving && radio.npl.motion.is_some() {
        return Err("stale");
    }
    let capture = if moving == Some(true) {
        let id = Uuid::new_v4().as_u128() as u64 | (1 << 63);
        radio.npl.motion = Some(id);
        // Arm before writing: a missing ACK may still mean the robot received it.
        let (app, owner) = (app.clone(), link.window.clone());
        tauri::async_runtime::spawn(async move {
            sleep(Duration::from_millis(450)).await;
            let control = app.state::<Arc<Control>>();
            let mut radio = control.bluetooth.lock().await;
            if radio.npl.motion == Some(id) && radio.owned_by(&owner) {
                let _ = radio.stop_npl(&app, &owner).await;
                radio.npl.lease = None;
            }
        });
        Some(id)
    } else {
        None
    };
    let sound = command.action_sound();
    let result = radio
        .request(
            app,
            Request::Send {
                command: command.clone(),
                connection_id: Some(link.id.clone()),
                remote_capture_id: capture,
                voice_id: None,
            },
            link.window.clone(),
            link.window.clone(),
            None,
            || {
                if link.is_live() {
                    Ok(())
                } else {
                    Err(DISCONNECTED.into())
                }
            },
        )
        .await;
    let result = super::super::box_link::audio::finish_action(app, &control, sound, result)
        .map_err(|_| "failed")?;
    let frame = match command {
        Command::Battery => format!("55aa0626{:02x}06", result.battery.ok_or("failed")?),
        Command::Status => format!("55aa0651{:02x}06", result.status.ok_or("failed")? as u8),
        _ => String::new(),
    };
    Ok(json!({"status":"written","hex":frame}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vision_only_accepts_a_question_for_the_current_classroom() {
        for origin in [
            "http://127.0.0.1:8090",
            "http://127.0.0.1:8088",
            "https://keepwork.com",
            "https://emscripten.keepwork.com",
            "https://a.b.keepwork.com",
        ] {
            assert!(wifi_classroom(origin));
        }
        for origin in [
            "https://notkeepwork.com",
            "https://keepwork.com.invalid",
            "https://a..keepwork.com",
            "http://emscripten.keepwork.com",
            "https://keepwork.com:8443",
            "http://127.0.0.1:8091",
        ] {
            assert!(!wifi_classroom(origin));
        }
        let mut data = json!({"op":"vision", "session":"test", "origin":"https://emscripten.keepwork.com", "prompt":"识别数字"});
        assert!(matches!(
            serde_json::from_value::<Operation>(data.clone()),
            Ok(Operation::Vision { .. })
        ));
        data["image"] = json!("no external images");
        assert!(serde_json::from_value::<Operation>(data).is_err());
    }

    #[test]
    fn only_classroom_commands_and_bounded_axes() {
        assert!(matches!(
            decode("55aa0813c0400008"),
            Some(Command::Move {
                vx: -64,
                vyaw: 64,
                vy: 0
            })
        ));
        assert!(matches!(
            decode("55aa081300000008"),
            Some(Command::Move {
                vx: 0,
                vyaw: 0,
                vy: 0
            })
        ));
        for bad in [
            "55aa081341000008",
            "55aa081300000108",
            "55aa06120706",
            "55aa06120107",
            "55aa0813乂x0008",
        ] {
            assert!(decode(bad).is_none());
        }
        for ok in [
            "55aa052205",
            "55aa053105",
            "55aa06120106",
            "55aa06120306",
            "55aa06120406",
            "55aa06120506",
            "55aa06120806",
            "55aa06120906",
        ] {
            assert!(decode(ok).is_some());
        }
    }
    #[test]
    fn classroom_frames_reach_the_desktop_wifi_encoder() {
        use crate::app::bumi::wifi_protocol::command_to_tcp_json;
        let tcp = |hex| command_to_tcp_json(&decode(hex).unwrap()).unwrap();
        for (frame, cmd) in [
            ("55aa052205", "get_battery"),
            ("55aa053105", "get_status"),
            ("55aa06120106", "walk"),
            ("55aa06120806", "falltostand"),
            ("55aa06120906", "standtofall"),
        ] {
            assert_eq!(tcp(frame), json!({"cmd":cmd}));
        }
        for (frame, gesture) in [
            ("55aa06120306", "wave_hand"),
            ("55aa06120406", "hand_shake"),
            ("55aa06120506", "cheer"),
        ] {
            assert_eq!(
                tcp(frame),
                json!({"cmd":"motion","data":{"motion_id":gesture}})
            );
        }
        for (frame, vx, turn) in [
            ("55aa081340000008", 0.504, 0.0),
            ("55aa0813c0000008", -0.504, 0.0),
            ("55aa081300400008", 0.0, 0.504),
            ("55aa081300c00008", 0.0, -0.504),
            ("55aa081300000008", 0.0, 0.0),
        ] {
            assert_eq!(
                tcp(frame),
                json!({"cmd":"move","data":{"vx":vx,"vy":0.0,"vyaw":turn}})
            );
        }
    }

    #[test]
    fn wifi_classroom_checks_scheme_and_domain_boundaries() {
        assert!(wifi_classroom("http://127.0.0.1:8090"));
        assert!(wifi_classroom("http://127.0.0.1:8088"));
        assert!(wifi_classroom("https://emscripten.keepwork.com"));
        assert!(wifi_classroom("https://keepwork.com"));
        assert!(wifi_classroom("https://webparacraft.keepwork.com"));
        assert!(wifi_classroom("https://a.b.keepwork.com"));
        assert!(!wifi_classroom("https://notkeepwork.com"));
        assert!(!wifi_classroom("https://keepwork.com.example.org"));
        assert!(!wifi_classroom("https://a..keepwork.com"));
        assert!(!wifi_classroom("http://127.0.0.1:8091"));
        assert!(!wifi_classroom("http://emscripten.keepwork.com"));
        assert!(!wifi_classroom("https://emscripten.keepwork.com:8443"));
    }

    #[test]
    fn session_is_origin_bound_and_never_replays() {
        let mut lease = Lease {
            session: "a".into(),
            origin: "local".into(),
            sequence: 0,
            updated: Instant::now(),
        };
        assert!(lease.valid("local", "a"));
        assert!(!lease.valid("other", "a") && !lease.valid("local", "b"));
        assert!(lease.admit(2).is_ok() && lease.admit(2).is_err() && lease.admit(1).is_err());
        lease.updated -= Duration::from_secs(13);
        assert!(!lease.valid("local", "a"));
    }
}
