//! Noetix Bumi BLE Wi-Fi provisioning (v1/v2 HKDF + AES-256-GCM),
//! UDP 9090 passive LAN discovery, and TCP 8888 control framing & JSON codec.
//! Verified against NOETIX Run 3.2.2 (`com.noetix.robotics`).

use super::protocol::{frame_data, parse_teach_list, Description, Reading, ROBOT_VOICE_STATE_KEY};
use super::{Command, TeachAction};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::hkdf::{KeyType, Salt, HKDF_SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};

pub(super) const UDP_DISCOVERY_PORT: u16 = 9090;
pub(super) const TCP_CONTROL_PORT: u16 = 8888;
pub(super) const UDP_CAMERA_PORT: u16 = 8080;
pub(super) const UDP_CAMERA_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
pub(super) const UDP_CAMERA_RETRY_INTERVAL: Duration = Duration::from_secs(2);
pub(super) const TCP_MAGIC: [u8; 8] = [0xBE, 0xBA, 0xFE, 0xCA, 0xEF, 0xBE, 0xAD, 0xDE];
pub(super) const TCP_MSG_TYPE_TXT: u32 = 0;
/// Documented NOETIX Run 3.2.2 binary TCP message types (not processed on receive).
#[allow(dead_code)]
pub(super) const TCP_MSG_TYPE_WAV_BYTE: u32 = 1;
#[allow(dead_code)]
pub(super) const TCP_MSG_TYPE_VOICE: u32 = 5;
const WIFI_TTS_MAX_BYTES: usize = 500;
const AUDIO_FILENAME_MAX_BYTES: usize = 255;
const XMLY_ID_MAX_BYTES: usize = 128;
const XMLY_TITLE_MAX_BYTES: usize = 256;
pub(super) const TCP_MAX_READ_BYTES: usize = 10 * 1024 * 1024;
pub(super) const TCP_RECEIVE_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const TCP_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
pub(super) const TCP_CONNECT_RETRIES: usize = 3;
pub(super) const TCP_RETRY_INTERVAL: Duration = Duration::from_secs(2);

pub(super) const BLE_CMD_WIFI_CONNECT: u8 = 0x1D;
pub(super) const BLE_CMD_GET_NET_RESULT: u8 = 0x1F;
pub(super) const BLE_EVT_NET_RESULT: u8 = 0x24;
pub(super) const BLE_EVT_ROBOT_IP_RESULT: u8 = 0x53;

const HKDF_SALT: &[u8] = b"noetix-bumi-ble-wifi-v2";
const HKDF_INFO: &[u8] = b"aes-256-gcm wifi credentials";
const WIFI_V2_VERSION: u8 = 0x02;
const NONCE_LEN: usize = 12;
const BLE_MAX_FRAME_LEN: usize = 255;
const ROBOT_IP_MAX_BYTES: usize = 64;
const ROBOT_IP_SLICE_TIMEOUT: Duration = Duration::from_secs(3);

struct Aes256KeyLen;
impl KeyType for Aes256KeyLen {
    fn len(&self) -> usize {
        32
    }
}

fn wrap_ble_frame(inner: &[u8]) -> Result<Vec<u8>, String> {
    let total = inner
        .len()
        .checked_add(4)
        .ok_or("BLE 帧长度溢出。")?;
    if total > BLE_MAX_FRAME_LEN {
        return Err(format!(
            "Wi-Fi 凭据过长（BLE 帧 {total} 字节，上限 {BLE_MAX_FRAME_LEN} 字节），请缩短名称或密码。"
        ));
    }
    let len = total as u8;
    let mut frame = Vec::with_capacity(total);
    frame.extend_from_slice(&[0x55, 0xAA, len]);
    frame.extend_from_slice(inner);
    frame.push(len);
    Ok(frame)
}

fn derive_wifi_key(ble_psk: &str) -> Result<[u8; 32], String> {
    if ble_psk.is_empty() {
        return Err("BLE 配网密钥（robot id）不能为空。".into());
    }
    let salt = Salt::new(HKDF_SHA256, HKDF_SALT);
    let prk = salt.extract(ble_psk.as_bytes());
    let info = [HKDF_INFO];
    let okm = prk
        .expand(&info, Aes256KeyLen)
        .map_err(|_| "派生 BLE 配网密钥失败。")?;
    let mut key = [0u8; 32];
    okm.fill(&mut key)
        .map_err(|_| "填充 BLE 配网密钥失败。")?;
    Ok(key)
}

/// Build BLE `WIFI_CONNECT` (0x1D) frame.
/// - `ble_psk` empty/None => plaintext v1: `[0x1D, ssidLen, ssid..., pwd...]`
/// - `ble_psk` non-empty => encrypted v2 (HKDF-SHA256 + AES-256-GCM):
///   `AAD(0x1D, 0x02, ssidLen) || nonce(12) || ciphertext||tag(16)`
pub(super) fn build_ble_wifi_connect_frame(
    ssid: &str,
    password: &str,
    ble_psk: Option<&str>,
) -> Result<Vec<u8>, String> {
    let mut nonce = [0u8; NONCE_LEN];
    if ble_psk.is_some_and(|k| !k.is_empty()) {
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "生成随机 nonce 失败。")?;
    }
    build_ble_wifi_connect_frame_with_nonce(ssid, password, ble_psk, nonce)
}

pub(super) fn build_ble_wifi_connect_frame_with_nonce(
    ssid: &str,
    password: &str,
    ble_psk: Option<&str>,
    nonce_bytes: [u8; NONCE_LEN],
) -> Result<Vec<u8>, String> {
    let ssid_bytes = ssid.as_bytes();
    if ssid_bytes.is_empty() {
        return Err("Wi-Fi 名称（SSID）不能为空。".into());
    }
    if ssid_bytes.len() > u8::MAX as usize {
        return Err("Wi-Fi 名称 UTF-8 长度不能超过 255 字节。".into());
    }
    let pwd_bytes = password.as_bytes();
    let psk = ble_psk.unwrap_or("").trim();

    if psk.is_empty() {
        let mut inner = Vec::with_capacity(2 + ssid_bytes.len() + pwd_bytes.len());
        inner.push(BLE_CMD_WIFI_CONNECT);
        inner.push(ssid_bytes.len() as u8);
        inner.extend_from_slice(ssid_bytes);
        inner.extend_from_slice(pwd_bytes);
        return wrap_ble_frame(&inner);
    }

    let key_bytes = derive_wifi_key(psk)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|_| "初始化 AES-256-GCM 密钥失败。")?;
    let key = LessSafeKey::new(unbound);
    let aad_bytes = [BLE_CMD_WIFI_CONNECT, WIFI_V2_VERSION, ssid_bytes.len() as u8];
    let mut in_out = Vec::with_capacity(ssid_bytes.len() + pwd_bytes.len() + 16);
    in_out.extend_from_slice(ssid_bytes);
    in_out.extend_from_slice(pwd_bytes);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::from(aad_bytes),
        &mut in_out,
    )
    .map_err(|_| "加密 Wi-Fi 凭据失败。")?;

    let mut inner = Vec::with_capacity(aad_bytes.len() + NONCE_LEN + in_out.len());
    inner.extend_from_slice(&aad_bytes);
    inner.extend_from_slice(&nonce_bytes);
    inner.extend_from_slice(&in_out);
    wrap_ble_frame(&inner)
}

pub(super) fn build_ble_get_net_result_frame() -> Vec<u8> {
    vec![0x55, 0xAA, 0x05, BLE_CMD_GET_NET_RESULT, 0x05]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum WifiConfigState {
    Unknown,
    Disconnected,
    Connecting,
    Connected,
    Unavailable,
}

impl WifiConfigState {
    pub(super) fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Disconnected,
            2 => Self::Connecting,
            3 => Self::Connected,
            4 => Self::Unavailable,
            _ => Self::Unknown,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Unknown => "未知状态",
            Self::Disconnected => "未连接 Wi-Fi",
            Self::Connecting => "机器人正在连接 Wi-Fi",
            Self::Connected => "机器人已连上 Wi-Fi",
            Self::Unavailable => "机器人 Wi-Fi 不可用",
        }
    }
}

pub(super) fn parse_ble_net_result(bytes: &[u8]) -> Option<WifiConfigState> {
    match frame_data(bytes)? {
        [BLE_EVT_NET_RESULT, code, ..] => Some(WifiConfigState::from_code(*code)),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct RobotIpAssembler {
    buffer: Vec<u8>,
    in_session: bool,
    last_index: Option<u8>,
    last_slice_at: Option<Instant>,
}

impl RobotIpAssembler {
    fn reset(&mut self) {
        self.buffer.clear();
        self.in_session = false;
        self.last_index = None;
        self.last_slice_at = None;
    }

    pub(super) fn push(&mut self, bytes: &[u8], now: Instant) -> Option<Result<Ipv4Addr, String>> {
        let [BLE_EVT_ROBOT_IP_RESULT, rest @ ..] = frame_data(bytes)? else {
            return None;
        };
        // Handle both fragmented `[index, total, chunk..]` (standard BtFragmentBuffer)
        // and unfragmented ASCII IPv4 payloads gracefully.
        if rest.len() >= 2 {
            let index = rest[0];
            let total = rest[1];
            if total > 0 && index < total {
                let chunk = &rest[2..];
                if index == 0 {
                    self.reset();
                    self.in_session = true;
                } else {
                    let expected = self.last_index.and_then(|last| last.checked_add(1));
                    let timed_out = self
                        .last_slice_at
                        .is_some_and(|at| now.saturating_duration_since(at) > ROBOT_IP_SLICE_TIMEOUT);
                    if !self.in_session || expected != Some(index) || timed_out {
                        self.reset();
                        return None;
                    }
                }
                if self.buffer.len().saturating_add(chunk.len()) > ROBOT_IP_MAX_BYTES {
                    self.reset();
                    return Some(Err("机器人 IP 分片长度超出上限。".into()));
                }
                self.buffer.extend_from_slice(chunk);
                self.last_index = Some(index);
                self.last_slice_at = Some(now);
                if usize::from(index) + 1 < usize::from(total) {
                    return None;
                }
                let payload = std::mem::take(&mut self.buffer);
                self.reset();
                return Some(parse_ipv4_bytes(&payload));
            }
        }
        Some(parse_ipv4_bytes(rest))
    }
}

fn parse_ipv4_bytes(bytes: &[u8]) -> Result<Ipv4Addr, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "机器人 IP 响应不是有效的 UTF-8 文本。")?
        .trim();
    text.parse::<Ipv4Addr>()
        .map_err(|_| format!("机器人返回的 IP 地址格式无效：{text}"))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WifiRobotDevice {
    pub(super) name: String,
    pub(super) host: String,
    pub(super) perception_ip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) motion_ip: Option<String>,
}

#[derive(Deserialize)]
struct RawUdpRobotDevice {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    perception_ip: Option<String>,
    #[serde(default)]
    motion_ip: Option<String>,
}

/// Parse a robot UDP 9090 discovery JSON datagram (`RobotDeviceModel`).
pub(super) fn parse_udp_announcement(
    bytes: &[u8],
    source_ip: Option<Ipv4Addr>,
) -> Option<WifiRobotDevice> {
    let raw = std::str::from_utf8(bytes).ok()?.trim();
    if raw.is_empty() || !raw.starts_with('{') {
        return None;
    }
    let parsed: RawUdpRobotDevice = serde_json::from_str(raw).ok()?;
    let name = parsed.name.unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let ip_str = parsed
        .perception_ip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| parsed.host.as_deref().map(str::trim).filter(|s| !s.is_empty()));
    let ip: Ipv4Addr = match ip_str.and_then(|s| s.parse::<Ipv4Addr>().ok()) {
        Some(ip) if !ip.is_unspecified() => ip,
        _ => source_ip.filter(|ip| !ip.is_unspecified())?,
    };
    let host = parsed
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| ip.to_string());
    let motion_ip = parsed
        .motion_ip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Some(WifiRobotDevice {
        name: name.chars().take(64).collect(),
        host,
        perception_ip: ip.to_string(),
        motion_ip,
    })
}

/// Encode a TCP 8888 packet:
/// `magic(8) | dataLen(4 LE) | msgType(4 LE) | data(UTF-8 JSON) | dataLen(4 LE)`
pub(super) fn encode_tcp_packet(msg_type: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    if payload.len() > TCP_MAX_READ_BYTES {
        return Err("TCP 消息体超出大小上限。".into());
    }
    let data_len = u32::try_from(payload.len()).map_err(|_| "TCP 消息长度溢出。")?;
    let mut packet = Vec::with_capacity(20 + payload.len());
    packet.extend_from_slice(&TCP_MAGIC);
    packet.extend_from_slice(&data_len.to_le_bytes());
    packet.extend_from_slice(&msg_type.to_le_bytes());
    packet.extend_from_slice(payload);
    packet.extend_from_slice(&data_len.to_le_bytes());
    Ok(packet)
}

pub(super) fn encode_tcp_json(value: &Value) -> Result<(Vec<u8>, String), String> {
    let text = serde_json::to_string(value).map_err(|_| "序列化 TCP 指令失败。")?;
    let packet = encode_tcp_packet(TCP_MSG_TYPE_TXT, text.as_bytes())?;
    Ok((packet, text))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TcpFrame {
    pub(super) msg_type: u32,
    pub(super) payload: Vec<u8>,
}

/// Read one TCP 8888 packet according to `MessageReaderProtocol`:
/// 12B header (`magic(8) + dataLen(4 LE)`), body = `dataLen + 8` (`msgType(4 LE) + data + dataLen(4 LE)`).
pub(super) async fn read_tcp_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<TcpFrame, String> {
    let mut header = [0u8; 12];
    reader
        .read_exact(&mut header)
        .await
        .map_err(|error| format!("读取 TCP 帧头失败（{error}）"))?;
    if header[..8] != TCP_MAGIC {
        return Err("TCP 帧头 magic 不匹配。".into());
    }
    let data_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
    if data_len > TCP_MAX_READ_BYTES {
        return Err(format!("TCP 帧负载过大（{data_len} 字节）。"));
    }
    let mut body = vec![0u8; data_len + 8];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|error| format!("读取 TCP 帧体失败（{error}）"))?;
    let msg_type = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    let tail_offset = 4 + data_len;
    let tail_len = u32::from_le_bytes([
        body[tail_offset],
        body[tail_offset + 1],
        body[tail_offset + 2],
        body[tail_offset + 3],
    ]) as usize;
    if tail_len != data_len {
        return Err(format!(
            "TCP 帧尾长度校验失败（头部 {data_len}，尾部 {tail_len}）。"
        ));
    }
    let payload = body[4..tail_offset].to_vec();
    Ok(TcpFrame { msg_type, payload })
}

/// Encode a Bumi `Command` into the official Noetix TCP JSON object (`CommandNoetix2Util`).
pub(super) fn command_to_tcp_json(command: &Command) -> Result<Value, &'static str> {
    Ok(match command {
        Command::Battery => json!({ "cmd": "get_battery" }),
        Command::Status => json!({ "cmd": "get_status" }),
        Command::Walk => json!({ "cmd": "walk" }),
        Command::Run => json!({ "cmd": "run" }),
        Command::Dance => json!({ "cmd": "dance", "data": { "dance_id": 1 } }),
        Command::Wave => json!({ "cmd": "motion", "data": { "motion_id": "wave_hand" } }),
        Command::Handshake => json!({ "cmd": "motion", "data": { "motion_id": "hand_shake" } }),
        Command::Cheer => json!({ "cmd": "motion", "data": { "motion_id": "cheer" } }),
        Command::StandUp => json!({ "cmd": "falltostand" }),
        Command::StandToFall => json!({ "cmd": "standtofall" }),
        Command::StartTeach => json!({ "cmd": "start_teach" }),
        Command::StopTeach => json!({ "cmd": "stop_teach" }),
        Command::SaveTeach { name } => {
            let name = name.trim();
            if name.is_empty() {
                return Err("请输入动作名称。");
            }
            if name.chars().any(|c| c.is_control()) {
                return Err("动作名称不能包含控制字符。");
            }
            if name.len() > 48 {
                return Err("动作名称最多 48 个 UTF-8 字节，请缩短后重试。");
            }
            json!({ "cmd": "save_teach", "data": { "teach_name": name } })
        }
        Command::TeachList => json!({ "cmd": "get_teach_list" }),
        Command::PlayTeach { id } => {
            json!({ "cmd": "play_teach_by_id", "data": { "teach_id": *id } })
        }
        Command::DeleteTeach { id } => {
            json!({ "cmd": "remove_teach_by_id", "data": { "teach_id": *id } })
        }
        Command::Move { vy: i8::MIN, .. } => return Err("侧向速度必须在 −127 到 127 之间。"),
        Command::Move { vx, vyaw, vy } => {
            // Official TCP JSON uses normalized [-1.0, 1.0] axes; TcpConversionToBleUtils maps * 127.
            let scale = |axis: i8| ((f64::from(axis) / 127.0) * 1000.0).round() / 1000.0;
            json!({
                "cmd": "move",
                "data": {
                    "vx": scale(*vx),
                    "vy": scale(*vy),
                    "vyaw": scale(*vyaw),
                }
            })
        }
        Command::Speak { text } => {
            let text = text.trim();
            if text.is_empty() {
                return Err("请输入要让机器人说的内容。");
            }
            if text.len() > WIFI_TTS_MAX_BYTES {
                return Err("Wi-Fi 说话内容最多 500 个 UTF-8 字节，请缩短后重试。");
            }
            json!({ "cmd": "tts", "data": { "text": text } })
        }
        Command::StopSpeak => json!({ "cmd": "tts_stop" }),
        Command::Volume { percent } if *percent <= 100 => {
            // CommandBtUtils.setVolume multiplies TCP data.volume by 100.
            let volume = ((f64::from(*percent) / 100.0) * 100.0).round() / 100.0;
            json!({ "cmd": "set_volume", "data": { "volume": volume } })
        }
        Command::Volume { .. } => return Err("音量必须在 0–100 之间。"),
        Command::GetRobotVoice => json!({ "cmd": "get_bumi_voice_enabled" }),
        Command::SetRobotVoice { enabled } => {
            json!({
                "cmd": "set_bumi_voice_enabled",
                "data": { (ROBOT_VOICE_STATE_KEY): enabled },
            })
        }
        Command::AudioList => json!({ "cmd": "show_audio_list" }),
        Command::PlayAudio { filename } => {
            let name = validate_audio_filename(filename)?;
            json!({ "cmd": "play_audio", "data": { "filename": name } })
        }
        Command::StopAudio => json!({ "cmd": "stop_play" }),
        Command::DeleteAudio { filename } => {
            let name = validate_audio_filename(filename)?;
            json!({ "cmd": "delete_audio", "data": { "filename": name } })
        }
        Command::XmlyPlay {
            track_id,
            album_id,
            sort,
            current_time,
            track_title,
            duration,
        } => {
            let track_id = track_id.trim();
            if track_id.is_empty() {
                return Err("请输入喜马拉雅曲目 ID（trackId）。");
            }
            if track_id.len() > XMLY_ID_MAX_BYTES || track_id.chars().any(char::is_control) {
                return Err("喜马拉雅曲目 ID 格式无效。");
            }
            let album_id = album_id.trim();
            if album_id.len() > XMLY_ID_MAX_BYTES || album_id.chars().any(char::is_control) {
                return Err("喜马拉雅专辑 ID 格式无效。");
            }
            let track_title = track_title.trim();
            if track_title.len() > XMLY_TITLE_MAX_BYTES
                || track_title.chars().any(char::is_control)
            {
                return Err("喜马拉雅曲目标题格式无效或过长。");
            }
            let sort = match sort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None | Some("asc") => "asc",
                Some("desc") => "desc",
                Some(_) => return Err("排序方式仅支持 asc 或 desc。"),
            };
            json!({
                "cmd": "xmly_play",
                "data": {
                    "trackId": track_id,
                    "albumId": album_id,
                    "sort": sort,
                    "currentTime": *current_time,
                    "trackTitle": track_title,
                    "duration": *duration,
                }
            })
        }
        Command::XmlyPause => json!({ "cmd": "xmly_pause", "data": {} }),
        Command::XmlyStop => json!({ "cmd": "xmly_stop", "data": {} }),
        Command::XmlyNext => json!({ "cmd": "xmly_next", "data": {} }),
        Command::XmlyPrev => json!({ "cmd": "xmly_prev", "data": {} }),
    })
}

fn validate_audio_filename(raw: &str) -> Result<&str, &'static str> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("请选择或输入音频文件名。");
    }
    if name.chars().any(char::is_control) {
        return Err("音频文件名不能包含控制字符。");
    }
    if name.len() > AUDIO_FILENAME_MAX_BYTES {
        return Err("音频文件名过长（最多 255 字节）。");
    }
    if name.contains("..") {
        return Err("音频文件名不能包含路径穿越片段（..）。");
    }
    Ok(name)
}

/// Read-only status query used as TCP 8888 keepalive: live Bumi firmware
/// does not reply to `heartbeat`, whereas `get_status` always replies with
/// `{"cmd":"status","data":{"status":...}}` to keep the 15s watchdog alive.
pub(super) fn tcp_keepalive_json() -> Value {
    json!({ "cmd": "get_status" })
}

pub(super) fn tcp_hello_json() -> Value {
    json!({ "cmd": "hello" })
}

/// Official `WifiCommand.imageStart` / `CommandNoetix2Util.startImage` on TCP 8888.
pub(super) fn tcp_image_start_json() -> Value {
    json!({ "cmd": "start_image" })
}

/// Official `WifiCommand.imageStop` / `CommandNoetix2Util.stopImage` on TCP 8888.
pub(super) fn tcp_image_stop_json() -> Value {
    json!({ "cmd": "stop_image" })
}

/// Official `VisionCmeraHelper._buildCommand(cmd)` on UDP 8080:
/// raw UTF-8 `{"cmd":"start_stream"|"stop_stream"|"heartbeat"}` with no framing header.
pub(super) fn udp_camera_command_bytes(cmd: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({ "cmd": cmd })).unwrap_or_default()
}

/// Detect the MIME type of a complete image frame received on UDP 8080
/// (`CameraRenderPage` renders each UDP datagram directly via `Image.memory`).
pub(super) fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("image/png");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

#[derive(Debug, PartialEq)]
pub(super) enum TcpEvent {
    Firmware(super::firmware::State),
    OtaReport(super::firmware::Phase, Option<u8>),
    RobotVoice(bool),
    Reading(Reading),
    TeachList(Vec<TeachAction>),
    AudioList(Vec<String>),
    AudioUploadResult(Value),
    XmlyReturn(Value),
    AsrText(String),
    Other { cmd: String },
}

fn parse_audio_name_array(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::Array(items) => {
            let mut files = Vec::new();
            for item in items {
                let candidate = match item {
                    Value::String(s) => Some(s.as_str()),
                    Value::Object(map) => map
                        .get("filename")
                        .or_else(|| map.get("name"))
                        .and_then(Value::as_str),
                    _ => None,
                };
                if let Some(raw) = candidate {
                    let trimmed = raw.trim();
                    if !trimmed.is_empty() && !trimmed.chars().any(char::is_control) {
                        let name: String = trimmed.chars().take(AUDIO_FILENAME_MAX_BYTES).collect();
                        if !files.contains(&name) {
                            files.push(name);
                        }
                    }
                }
            }
            Some(files)
        }
        Value::String(nested) => {
            let parsed: Value = serde_json::from_str(nested.trim()).ok()?;
            parse_audio_name_array(&parsed)
        }
        Value::Object(map) => map
            .get("audio_list")
            .or_else(|| map.get("audioList"))
            .or_else(|| map.get("files"))
            .or_else(|| map.get("list"))
            .and_then(parse_audio_name_array),
        _ => None,
    }
}

fn json_u8(value: Option<&Value>) -> Option<u8> {
    match value? {
        Value::Number(n) => n
            .as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .or_else(|| n.as_f64().filter(|f| f.is_finite() && (0.0..=255.0).contains(f)).map(|f| f as u8)),
        Value::String(s) => s.trim().parse::<u8>().ok(),
        _ => None,
    }
}

fn json_i8(value: Option<&Value>) -> Option<i8> {
    match value? {
        Value::Number(n) => n
            .as_i64()
            .and_then(|v| i8::try_from(v).ok())
            .or_else(|| n.as_f64().filter(|f| f.is_finite() && (-128.0..=127.0).contains(f)).map(|f| f as i8)),
        Value::String(s) => s.trim().parse::<i8>().ok(),
        _ => None,
    }
}

/// Parse an incoming TCP 8888 TXT JSON message from the robot.
pub(super) fn parse_tcp_json(raw: &str) -> Option<TcpEvent> {
    let value: Value = serde_json::from_str(raw.trim()).ok()?;
    let cmd = value
        .get("cmd")
        .or_else(|| value.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let data = value.get("data");
    match cmd.as_str() {
        "hello" => Some(TcpEvent::Firmware(super::firmware::State::from_hello(&value["data"]))),
        "ota_report" => {
            let (phase, progress) = super::firmware::report(data?)?;
            Some(TcpEvent::OtaReport(phase, progress))
        }
        "battery" | "get_battery" => {
            let percent = json_u8(
                data.and_then(|d| d.get("battery_percent").or_else(|| d.get("battery")))
                    .or_else(|| value.get("battery_percent"))
                    .or(data),
            )?;
            (percent <= 100).then_some(TcpEvent::Reading(Reading::Battery(percent)))
        }
        "status" | "get_status" => {
            let status = json_i8(
                data.and_then(|d| d.get("status").or_else(|| d.get("code")))
                    .or_else(|| value.get("status"))
                    .or(data),
            )?;
            Some(TcpEvent::Reading(Reading::Status(status)))
        }
        "teach_list" | "get_teach_list" => {
            let list = parse_teach_list(raw).ok()?;
            Some(TcpEvent::TeachList(list))
        }
        "audio_list" | "show_audio_list" => {
            let list = value
                .get("audio_list")
                .and_then(parse_audio_name_array)
                .or_else(|| data.and_then(parse_audio_name_array))
                .unwrap_or_default();
            Some(TcpEvent::AudioList(list))
        }
        "get_bumi_voice_enabled" | "bumi_voice_enabled" => {
            super::protocol::robot_voice_status(&value).map(TcpEvent::RobotVoice)
        }
        "audio_upload_result" => Some(TcpEvent::AudioUploadResult(
            data.cloned().unwrap_or_else(|| value.clone()),
        )),
        "xmly_return" => Some(TcpEvent::XmlyReturn(value)),
        "asr_text" => {
            let text = data
                .and_then(|d| {
                    d.as_str()
                        .or_else(|| d.get("asr_text").and_then(Value::as_str))
                        .or_else(|| d.get("text").and_then(Value::as_str))
                })
                .or_else(|| value.get("asr_text").and_then(Value::as_str))
                .unwrap_or("")
                .trim()
                .to_owned();
            Some(TcpEvent::AsrText(text))
        }
        _ => {
            if let Some(list) = value.get("audio_list").and_then(parse_audio_name_array) {
                return Some(TcpEvent::AudioList(list));
            }
            if let Some(upload) = value.get("audio_upload_result") {
                return Some(TcpEvent::AudioUploadResult(upload.clone()));
            }
            if let Some(asr) = value.get("asr_text").and_then(Value::as_str) {
                return Some(TcpEvent::AsrText(asr.trim().to_owned()));
            }
            Some(TcpEvent::Other {
                cmd: if cmd.is_empty() { "json".into() } else { cmd },
            })
        }
    }
}

pub(super) fn describe_tcp_tx(json_text: &str) -> Description {
    let summary = match serde_json::from_str::<Value>(json_text) {
        Ok(value) => match value.get("cmd").and_then(Value::as_str) {
            Some("get_battery") => "Wi-Fi 查询电量".into(),
            Some("get_status") => "Wi-Fi 查询状态".into(),
            Some("get_bumi_voice_enabled") => "Wi-Fi 查询语音交互状态".into(),
            Some("set_bumi_voice_enabled") => match super::protocol::robot_voice_status(&value) {
                Some(true) => "Wi-Fi 请求开启语音交互".into(),
                Some(false) => "Wi-Fi 请求关闭语音交互".into(),
                None => "Wi-Fi 设置语音交互".into(),
            },
            Some("walk") => "Wi-Fi 请求行走模式".into(),
            Some("run") => "Wi-Fi 请求全身行走模式".into(),
            Some("motion") => match value["data"]["motion_id"].as_str() {
                Some("wave_hand") => "Wi-Fi 请求挥手".into(),
                Some("hand_shake") => "Wi-Fi 请求握手".into(),
                Some("cheer") => "Wi-Fi 请求欢呼".into(),
                _ => "Wi-Fi 请求动作".into(),
            },
            Some("dance") => "Wi-Fi 请求跳舞".into(),
            Some("move") => {
                let d = value.get("data");
                let vx = d.and_then(|d| d.get("vx")).and_then(Value::as_f64).unwrap_or(0.0);
                let vy = d.and_then(|d| d.get("vy")).and_then(Value::as_f64).unwrap_or(0.0);
                let vyaw = d.and_then(|d| d.get("vyaw")).and_then(Value::as_f64).unwrap_or(0.0);
                if vx == 0.0 && vy == 0.0 && vyaw == 0.0 {
                    "Wi-Fi 停止（零速度）".into()
                } else {
                    format!("Wi-Fi 移动 vx={vx:.2}，vyaw={vyaw:.2}，vy={vy:.2}")
                }
            }
            Some("heartbeat") => "Wi-Fi 心跳".into(),
            Some("hello") => "Wi-Fi 握手".into(),
            Some("ota_update") => "Wi-Fi 请求更新机器人固件".into(),
            Some("start_image") => "Wi-Fi 开启机器人内置摄像头".into(),
            Some("stop_image") => "Wi-Fi 关闭机器人内置摄像头".into(),
            Some("tts") => "Wi-Fi 文字说话（tts）".into(),
            Some("tts_stop") => "Wi-Fi 停止说话（tts_stop）".into(),
            Some("set_volume") => {
                if let Some(v) = value
                    .get("data")
                    .and_then(|d| d.get("volume"))
                    .and_then(Value::as_f64)
                {
                    format!("Wi-Fi 设置音量：{}%", (v * 100.0).round() as i64)
                } else {
                    "Wi-Fi 设置音量".into()
                }
            }
            Some("show_audio_list") => "Wi-Fi 查询机器人音频列表".into(),
            Some("play_audio") => {
                if let Some(name) = value
                    .get("data")
                    .and_then(|d| d.get("filename"))
                    .and_then(Value::as_str)
                {
                    format!("Wi-Fi 播放机器人音频：{name}")
                } else {
                    "Wi-Fi 播放机器人音频".into()
                }
            }
            Some("stop_play") => "Wi-Fi 停止播放机器人音频".into(),
            Some("delete_audio") => {
                if let Some(name) = value
                    .get("data")
                    .and_then(|d| d.get("filename"))
                    .and_then(Value::as_str)
                {
                    format!("Wi-Fi 删除机器人音频：{name}")
                } else {
                    "Wi-Fi 删除机器人音频".into()
                }
            }
            Some("xmly_play") => "Wi-Fi 喜马拉雅播放".into(),
            Some("xmly_pause") => "Wi-Fi 喜马拉雅暂停".into(),
            Some("xmly_stop") => "Wi-Fi 喜马拉雅停止".into(),
            Some("xmly_next") => "Wi-Fi 喜马拉雅下一首".into(),
            Some("xmly_prev") => "Wi-Fi 喜马拉雅上一首".into(),
            Some("asr") => "Wi-Fi 开启机器人收音识别".into(),
            Some("asr_stop") => "Wi-Fi 停止机器人收音识别".into(),
            Some(cmd) => format!("Wi-Fi 指令（{cmd}）"),
            None => "Wi-Fi JSON 指令".into(),
        },
        Err(_) => "Wi-Fi 指令".into(),
    };
    Description {
        opcode: None,
        summary,
        text: Some(json_text.chars().take(512).collect()),
    }
}

pub(super) fn describe_tcp_rx(msg_type: u32, payload: &[u8]) -> Description {
    if msg_type != TCP_MSG_TYPE_TXT {
        return Description {
            opcode: None,
            summary: format!("Wi-Fi 二进制帧（type={msg_type}）"),
            text: None,
        };
    }
    let text = std::str::from_utf8(payload).ok();
    let summary = match text.and_then(parse_tcp_json) {
        Some(TcpEvent::Firmware(_)) => return Description {
            opcode: None,
            summary: "Wi-Fi 握手回报".into(),
            text: None,
        },
        Some(TcpEvent::OtaReport(_, _)) => "Wi-Fi 固件更新进度".into(),
        Some(TcpEvent::Reading(Reading::Battery(p))) => format!("Wi-Fi 电量：{p}%"),
        Some(TcpEvent::Reading(Reading::Status(s))) => format!("Wi-Fi 运行状态码：{s}"),
        Some(TcpEvent::TeachList(list)) => format!("Wi-Fi 示教动作库（{} 项）", list.len()),
        Some(TcpEvent::AudioList(list)) => format!("Wi-Fi 机器人音频列表（{} 项）", list.len()),
        Some(TcpEvent::AudioUploadResult(_)) => "Wi-Fi 音频上传结果（audio_upload_result）".into(),
        Some(TcpEvent::XmlyReturn(_)) => "Wi-Fi 喜马拉雅回包（xmly_return）".into(),
        Some(TcpEvent::AsrText(asr)) => format!("Wi-Fi 语音识别（asr_text）：{asr}"),
        Some(TcpEvent::RobotVoice(enabled)) => format!("Wi-Fi 语音交互：{}", if enabled { "开启" } else { "关闭" }),
        Some(TcpEvent::Other { cmd }) => format!("Wi-Fi 消息（{cmd}）"),
        None => "Wi-Fi 文本帧".into(),
    };
    Description {
        opcode: None,
        summary,
        text: text.map(|t| t.chars().take(512).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn robot_voice_never_confirms_a_set_echo_or_a_default_setting() {
        for message in [
            r#"{"cmd":"set_bumi_voice_enabled","data":{"internal_capture_audio_data_to_agent_enable":false}}"#,
            r#"{"cmd":"get_bumi_voice_enabled","data":{"open_voice_control_default_enabled":true}}"#,
            r#"{"cmd":"bumi_voice_enabled","data":{"internal_capture_audio_data_to_agent_enable":0}}"#,
        ] {
            assert!(!matches!(parse_tcp_json(message), Some(TcpEvent::RobotVoice(_))));
        }
    }

    #[test]
    fn encodes_v1_plaintext_ble_wifi_frame() {
        let frame = build_ble_wifi_connect_frame("MyWiFi", "pass123", None).unwrap();
        // inner: [0x1D, 6, "MyWiFi", "pass123"] => 15 bytes, total = 19 bytes
        assert_eq!(frame[0], 0x55);
        assert_eq!(frame[1], 0xAA);
        assert_eq!(frame[2], 19);
        assert_eq!(frame[3], 0x1D);
        assert_eq!(frame[4], 6);
        assert_eq!(&frame[5..11], b"MyWiFi");
        assert_eq!(&frame[11..18], b"pass123");
        assert_eq!(frame[18], 19);
        assert!(build_ble_wifi_connect_frame("", "pass", None).is_err());
    }

    #[test]
    fn encodes_and_decrypts_v2_hkdf_aes_256_gcm_ble_wifi_frame() {
        let nonce = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC];
        let psk = "NTXB12CBM2656CB01A0039";
        let ssid = "Office_2.4G";
        let pwd = "Secret!Password#99";
        let frame =
            build_ble_wifi_connect_frame_with_nonce(ssid, pwd, Some(psk), nonce).unwrap();
        let inner = frame_data(&frame).expect("valid BLE frame");
        assert_eq!(&inner[0..3], &[0x1D, 0x02, ssid.len() as u8]);
        assert_eq!(&inner[3..15], &nonce);
        let mut ct_and_tag = inner[15..].to_vec();
        assert_eq!(ct_and_tag.len(), ssid.len() + pwd.len() + 16);

        // Decrypt with independently derived HKDF-SHA256 key and AAD.
        let key_bytes = derive_wifi_key(psk).unwrap();
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key_bytes).unwrap());
        let plaintext = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&inner[0..3]),
                &mut ct_and_tag,
            )
            .expect("GCM decryption must succeed");
        assert_eq!(&plaintext[..ssid.len()], ssid.as_bytes());
        assert_eq!(&plaintext[ssid.len()..], pwd.as_bytes());

        // Tampering with AAD must fail authentication.
        let mut tampered = inner[15..].to_vec();
        assert!(key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&[0x1D, 0x02, (ssid.len() + 1) as u8]),
                &mut tampered,
            )
            .is_err());
    }

    #[test]
    fn parses_ble_net_result_and_fragmented_robot_ip() {
        assert_eq!(build_ble_get_net_result_frame(), [0x55, 0xAA, 5, 0x1F, 5]);
        for (code, expected) in [
            (0, WifiConfigState::Unknown),
            (1, WifiConfigState::Disconnected),
            (2, WifiConfigState::Connecting),
            (3, WifiConfigState::Connected),
            (4, WifiConfigState::Unavailable),
            (99, WifiConfigState::Unknown),
        ] {
            let frame = [0x55, 0xAA, 6, 0x24, code, 6];
            assert_eq!(parse_ble_net_result(&frame), Some(expected));
        }

        let now = Instant::now();
        let mut asm = RobotIpAssembler::default();
        let f0 = wrap_ble_frame(&[0x53, 0, 2, b'1', b'9', b'2', b'.', b'1', b'6', b'8']).unwrap();
        let f1 = wrap_ble_frame(&[0x53, 1, 2, b'.', b'1', b'.', b'4', b'2']).unwrap();
        assert!(asm.push(&f0, now).is_none());
        assert_eq!(
            asm.push(&f1, now).unwrap().unwrap(),
            Ipv4Addr::new(192, 168, 1, 42)
        );

        let bad = wrap_ble_frame(&[0x53, 0, 1, b'n', b'o', b't', b'i', b'p']).unwrap();
        assert!(asm.push(&bad, now).unwrap().is_err());
    }

    #[test]
    fn parses_udp_9090_robot_announcements() {
        let json = br#"{"name":"NTXB12CBM2656CB01A0039","host":"192.168.1.55","perception_ip":"192.168.1.55","motion_ip":"192.168.1.56"}"#;
        let device = parse_udp_announcement(json, None).unwrap();
        assert_eq!(device.name, "NTXB12CBM2656CB01A0039");
        assert_eq!(device.perception_ip, "192.168.1.55");
        assert_eq!(device.motion_ip.as_deref(), Some("192.168.1.56"));

        // Falls back to source IP when perception_ip is missing.
        let fallback =
            parse_udp_announcement(br#"{"name":"NTXB01"}"#, Some(Ipv4Addr::new(10, 0, 0, 8)))
                .unwrap();
        assert_eq!(fallback.perception_ip, "10.0.0.8");
        assert!(parse_udp_announcement(b"not-json", None).is_none());
    }

    #[tokio::test]
    async fn encodes_and_decodes_tcp_8888_packets_and_rejects_corruption() {
        let (packet, text) = encode_tcp_json(&json!({"cmd":"get_battery"})).unwrap();
        assert_eq!(&packet[..8], &TCP_MAGIC);
        let len = text.len() as u32;
        assert_eq!(&packet[8..12], &len.to_le_bytes());
        assert_eq!(&packet[12..16], &0u32.to_le_bytes());
        assert_eq!(&packet[16..16 + text.len()], text.as_bytes());
        assert_eq!(&packet[16 + text.len()..], &len.to_le_bytes());

        let mut cursor = std::io::Cursor::new(packet.clone());
        let decoded = read_tcp_frame(&mut cursor).await.unwrap();
        assert_eq!(decoded.msg_type, TCP_MSG_TYPE_TXT);
        assert_eq!(decoded.payload, text.as_bytes());

        // Bad magic
        let mut bad_magic = packet.clone();
        bad_magic[0] ^= 0xFF;
        assert!(read_tcp_frame(&mut std::io::Cursor::new(bad_magic))
            .await
            .is_err());

        // Tail length mismatch
        let mut bad_tail = packet.clone();
        let last = bad_tail.len() - 1;
        bad_tail[last] ^= 0x01;
        assert!(read_tcp_frame(&mut std::io::Cursor::new(bad_tail))
            .await
            .is_err());
    }

    #[test]
    fn encodes_all_bumi_commands_and_parses_tcp_responses() {
        assert_eq!(command_to_tcp_json(&Command::Battery).unwrap(), json!({"cmd": "get_battery"}));
        assert_eq!(command_to_tcp_json(&Command::Status).unwrap(), json!({"cmd": "get_status"}));
        assert_eq!(command_to_tcp_json(&Command::Walk).unwrap(), json!({"cmd": "walk"}));
        assert_eq!(command_to_tcp_json(&Command::Run).unwrap(), json!({"cmd": "run"}));
        assert_eq!(
            command_to_tcp_json(&Command::Dance).unwrap(),
            json!({"cmd": "dance", "data": {"dance_id": 1}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::Wave).unwrap(),
            json!({"cmd": "motion", "data": {"motion_id": "wave_hand"}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::Handshake).unwrap(),
            json!({"cmd": "motion", "data": {"motion_id": "hand_shake"}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::Cheer).unwrap(),
            json!({"cmd": "motion", "data": {"motion_id": "cheer"}})
        );
        assert_eq!(command_to_tcp_json(&Command::StandUp).unwrap(), json!({"cmd": "falltostand"}));
        assert_eq!(
            command_to_tcp_json(&Command::StandToFall).unwrap(),
            json!({"cmd": "standtofall"})
        );
        assert_eq!(
            command_to_tcp_json(&Command::Move { vx: 127, vyaw: -127, vy: 0 }).unwrap(),
            json!({"cmd": "move", "data": {"vx": 1.0, "vy": 0.0, "vyaw": -1.0}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::Volume { percent: 75 }).unwrap(),
            json!({"cmd": "set_volume", "data": {"volume": 0.75}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::Speak { text: "你好".into() }).unwrap(),
            json!({"cmd": "tts", "data": {"text": "你好"}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::SaveTeach { name: "招手".into() }).unwrap(),
            json!({"cmd": "save_teach", "data": {"teach_name": "招手"}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::PlayTeach { id: 3 }).unwrap(),
            json!({"cmd": "play_teach_by_id", "data": {"teach_id": 3}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::DeleteTeach { id: 5 }).unwrap(),
            json!({"cmd": "remove_teach_by_id", "data": {"teach_id": 5}})
        );

        assert_eq!(
            parse_tcp_json(r#"{"cmd":"battery","data":{"battery_percent":84}}"#),
            Some(TcpEvent::Reading(Reading::Battery(84)))
        );
        assert_eq!(
            parse_tcp_json(r#"{"cmd":"status","data":{"status":2}}"#),
            Some(TcpEvent::Reading(Reading::Status(2)))
        );
        let teach = parse_tcp_json(
            r#"{"cmd":"teach_list","data":{"1":{"teach_id":1,"teach_name":"挥手","teach_duration":4}}}"#,
        );
        assert!(matches!(teach, Some(TcpEvent::TeachList(list)) if list.len() == 1 && list[0].id == 1));
    }

    #[test]
    fn encodes_noetix_322_audio_commands_and_parses_audio_responses() {
        // Section 2: TTS and TTS stop
        assert_eq!(
            command_to_tcp_json(&Command::Speak { text: "大家好".into() }).unwrap(),
            json!({"cmd": "tts", "data": {"text": "大家好"}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::StopSpeak).unwrap(),
            json!({"cmd": "tts_stop"})
        );
        assert!(command_to_tcp_json(&Command::Speak { text: "   ".into() }).is_err());

        // Section 3.2: Volume 0.0..=1.0
        assert_eq!(
            command_to_tcp_json(&Command::Volume { percent: 0 }).unwrap(),
            json!({"cmd": "set_volume", "data": {"volume": 0.0}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::Volume { percent: 100 }).unwrap(),
            json!({"cmd": "set_volume", "data": {"volume": 1.0}})
        );

        // Section 6: Robot local audio files
        assert_eq!(
            command_to_tcp_json(&Command::AudioList).unwrap(),
            json!({"cmd": "show_audio_list"})
        );
        assert_eq!(
            command_to_tcp_json(&Command::PlayAudio {
                filename: "story_01.wav".into()
            })
            .unwrap(),
            json!({"cmd": "play_audio", "data": {"filename": "story_01.wav"}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::StopAudio).unwrap(),
            json!({"cmd": "stop_play"})
        );
        assert_eq!(
            command_to_tcp_json(&Command::DeleteAudio {
                filename: "story_01.wav".into()
            })
            .unwrap(),
            json!({"cmd": "delete_audio", "data": {"filename": "story_01.wav"}})
        );
        for bad_name in ["", "   ", "../secret.wav", "a\nb.wav"] {
            assert!(
                command_to_tcp_json(&Command::PlayAudio {
                    filename: bad_name.into()
                })
                .is_err(),
                "must reject invalid filename {bad_name:?}"
            );
        }

        // Section 5.2: Ximalaya robot playback commands
        assert_eq!(
            command_to_tcp_json(&Command::XmlyPlay {
                track_id: "1001".into(),
                album_id: "2002".into(),
                sort: None,
                current_time: 12,
                track_title: "睡前故事".into(),
                duration: 180,
            })
            .unwrap(),
            json!({
                "cmd": "xmly_play",
                "data": {
                    "trackId": "1001",
                    "albumId": "2002",
                    "sort": "asc",
                    "currentTime": 12,
                    "trackTitle": "睡前故事",
                    "duration": 180
                }
            })
        );
        assert_eq!(
            command_to_tcp_json(&Command::XmlyPause).unwrap(),
            json!({"cmd": "xmly_pause", "data": {}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::XmlyStop).unwrap(),
            json!({"cmd": "xmly_stop", "data": {}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::XmlyNext).unwrap(),
            json!({"cmd": "xmly_next", "data": {}})
        );
        assert_eq!(
            command_to_tcp_json(&Command::XmlyPrev).unwrap(),
            json!({"cmd": "xmly_prev", "data": {}})
        );
        assert!(command_to_tcp_json(&Command::XmlyPlay {
            track_id: "  ".into(),
            album_id: String::new(),
            sort: None,
            current_time: 0,
            track_title: String::new(),
            duration: 0,
        })
        .is_err());

        // Response parsing: audio_list (multiple shapes), audio_upload_result, xmly_return, asr_text
        for sample in [
            r#"{"cmd":"audio_list","data":["hello.wav","story.mp3"]}"#,
            r#"{"cmd":"show_audio_list","data":{"audio_list":["hello.wav","story.mp3"]}}"#,
            r#"{"audio_list":["hello.wav","story.mp3"]}"#,
            r#"{"cmd":"audio_list","data":"[\"hello.wav\",\"story.mp3\"]"}"#,
        ] {
            assert_eq!(
                parse_tcp_json(sample),
                Some(TcpEvent::AudioList(vec![
                    "hello.wav".into(),
                    "story.mp3".into()
                ])),
                "sample: {sample}"
            );
        }
        assert!(matches!(
            parse_tcp_json(r#"{"audio_upload_result":{"ok":true}}"#),
            Some(TcpEvent::AudioUploadResult(_))
        ));
        assert!(matches!(
            parse_tcp_json(r#"{"cmd":"xmly_return","data":{"status":"playing","trackId":"1001"}}"#),
            Some(TcpEvent::XmlyReturn(v)) if v["data"]["status"] == "playing"
        ));
        assert_eq!(
            parse_tcp_json(r#"{"asr_text":"你好布米"}"#),
            Some(TcpEvent::AsrText("你好布米".into()))
        );
    }
}
