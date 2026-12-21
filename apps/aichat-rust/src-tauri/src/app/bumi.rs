use super::events::{device_connection_on_load, request_device_connection, DEVICE_CONNECT_EVENT};
use super::main_window::run_on_window_thread;
use super::state::AppCore;
use crate::remote_voice::buttons::TeachAction;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tokio::sync::{oneshot, watch};
use url::Url;

#[cfg(any(target_os = "macos", windows))]
mod bluetooth;
#[cfg(windows)]
pub(super) use bluetooth::start_npl_listener;
#[cfg(any(target_os = "macos", windows))]
mod teacher;
#[cfg(any(target_os = "macos", windows))]
pub(super) use teacher::{teacher_action, teacher_gait, teacher_stop};
pub(super) mod box_link;
pub(super) mod chat;
mod firmware;
pub(super) mod unbind;
#[cfg(any(target_os = "macos", windows))]
mod classroom;
#[cfg(any(target_os = "macos", windows))]
mod command_pose;
#[cfg(any(target_os = "macos", windows))]
mod guided;
#[cfg(any(target_os = "macos", windows))]
pub(super) mod conversation_motion;
mod model;
#[cfg(any(target_os = "macos", windows))]
pub(super) mod pet_route;
#[cfg(any(target_os = "macos", windows, test))]
mod protocol;
#[cfg(any(target_os = "macos", windows))]
pub(super) mod remote_feedback;
pub(super) mod remote_input;
pub(super) mod robot_camera;
pub(super) mod simulator;
pub(super) mod simulator_layout;
pub(super) mod simulator_menu;
#[cfg(any(target_os = "macos", windows))]
mod twin;
mod vision;
pub(super) mod voice_input;
mod walk_intent;
#[cfg(any(target_os = "macos", windows))]
mod wifi;
#[cfg(any(target_os = "macos", windows, test))]
mod wifi_discovery;
#[cfg(any(target_os = "macos", windows, test))]
mod wifi_history;
#[cfg(any(target_os = "macos", windows, test))]
mod wifi_protocol;

const LABEL: &str = "bumi-control";
const CONNECT_EVENT: &str = if cfg!(windows) {
    "aichat:bumi-wifi-connect"
} else {
    DEVICE_CONNECT_EVENT
};
const PAGE: &str = "bumi-control.html";
#[cfg(not(any(target_os = "macos", windows)))]
const UNSUPPORTED: &str = "Bumi 蓝牙控制需要 macOS 或 Windows 桌面版。";

#[derive(Default)]
pub(super) struct Control {
    unbind: unbind::Account,
    window: Mutex<Option<watch::Sender<()>>>,
    simulator: Mutex<Option<simulator::Session>>,
    layout_requests: simulator_layout::Requests,
    box_link: Mutex<box_link::Link>,
    #[cfg(any(target_os = "macos", windows))]
    box_ble: tokio::sync::Mutex<box_link::ble::Provisioner>,
    robot_camera: Mutex<robot_camera::RobotCamera>,
    chat: Mutex<chat::Bridge>,
    voice_input: Mutex<voice_input::Sessions>,
    #[cfg(any(target_os = "macos", windows))]
    bluetooth: tokio::sync::Mutex<bluetooth::Bluetooth>,
    #[cfg(any(target_os = "macos", windows))]
    twin: Mutex<Option<twin::Source>>,
    #[cfg(any(target_os = "macos", windows))]
    attempts: Mutex<ConnectionAttempts>,
    #[cfg(any(target_os = "macos", windows))]
    wifi_discovery: Mutex<Option<wifi_discovery::Discovery>>,
    #[cfg(any(target_os = "macos", windows))]
    wifi_reconnect_pending: std::sync::atomic::AtomicBool,
    #[cfg(any(target_os = "macos", windows))]
    wifi_reconnect_after: Mutex<Option<std::time::Instant>>,
    #[cfg(any(target_os = "macos", windows))]
    wifi_auto_attempt: Mutex<Option<String>>,
    #[cfg(any(target_os = "macos", windows))]
    remote: Mutex<remote_input::Sessions>,
    #[cfg(any(target_os = "macos", windows))]
    guide: Mutex<guided::Lease>,
    #[cfg(any(target_os = "macos", windows))]
    conversation: conversation_motion::Session,
    #[cfg(any(target_os = "macos", windows))]
    classroom: Mutex<classroom::Sessions>,
    #[cfg(any(target_os = "macos", windows))]
    pet_routes: Mutex<pet_route::Grants>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ClassroomAction {
    Forward,
    Backward,
    Left,
    Right,
    Handshake,
    Wave,
    Greet,
    AskDoorOrLectern,
    AskWhich,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase")]
pub(super) enum Request {
    ConversationMotion { level: u8 },
    Status,
    Guide {
        #[serde(rename = "captureId")]
        capture_id: u64,
        #[serde(rename = "pressId")]
        press_id: u64,
        direction: Option<GuidedDirection>,
        #[serde(rename = "voiceId", default)]
        voice_id: Option<u64>,
    },
    Scan {
        #[serde(rename = "attemptId", default)]
        attempt_id: Option<String>,
    },
    Connect {
        id: String,
        #[serde(rename = "attemptId", default)]
        attempt_id: Option<String>,
    },
    WifiInfo,
    OpenHotspotSettings,
    WifiScan {
        #[serde(rename = "timeoutSecs", default)]
        timeout_secs: Option<u8>,
        #[serde(rename = "attemptId", default)]
        attempt_id: Option<String>,
    },
    WifiConnect {
        ip: String,
        #[serde(skip)]
        saved_address: bool,
        #[serde(default)]
        name: Option<String>,
        #[serde(rename = "attemptId", default)]
        attempt_id: Option<String>,
    },
    WifiProvision {
        #[serde(rename = "deviceId", default)]
        device_id: Option<String>,
        ssid: String,
        #[serde(default)]
        password: String,
        #[serde(rename = "blePsk", default)]
        ble_psk: Option<String>,
        #[serde(rename = "useEncryption", default)]
        use_encryption: Option<bool>,
        #[serde(rename = "attemptId", default)]
        attempt_id: Option<String>,
    },
    DeleteWifiCredential {
        ssid: String,
    },
    CancelConnection {
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
    Disconnect,
    Listen {
        enabled: bool,
    },
    #[serde(rename_all = "camelCase")]
    RobotVoice {
        connection_id: String,
        enabled: Option<bool>,
    },
    #[serde(rename_all = "camelCase")]
    FirmwareCheck { connection_id: String },
    #[serde(rename_all = "camelCase")]
    FirmwareUpdate {
        connection_id: String,
        current_version: String,
        target_version: String,
    },
    LocateVision(vision::LocateInput),
    InterpretWalk(walk_intent::Input),
    #[serde(rename_all = "camelCase")]
    AckPetRoute { pet_route_id: String },
    #[serde(rename_all = "camelCase")]
    PetRouteStatus { pet_route_id: String, message: String, done: bool },
    #[serde(rename_all = "camelCase")]
    BeginClassroom {
        task_id: String,
        pet_route_id: Option<String>,
        connection_id: String,
        capture_id: Option<u64>,
        voice_id: Option<u64>,
        pulse_profile: Option<ClassroomPulseProfile>,
    },
    #[serde(rename_all = "camelCase")]
    ClassroomStep {
        task_id: String,
        pet_route_id: Option<String>,
        sequence: u32,
        action: ClassroomAction,
    },
    #[serde(rename_all = "camelCase")]
    ClassroomStop {
        task_id: String,
        sequence: u32,
    },
    #[serde(rename_all = "camelCase")]
    EndClassroom {
        task_id: String,
    },
    Send {
        command: Command,
        #[serde(rename = "connectionId", default)]
        connection_id: Option<String>,
        #[serde(rename = "remoteCaptureId", default)]
        remote_capture_id: Option<u64>,
        #[serde(rename = "voiceId", default)]
        voice_id: Option<u64>,
    },
}

/// Each profile names a complete, reproducible joystick pulse. Legacy callers
/// omit the field to keep the original single-write calibration unchanged.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ClassroomPulseProfile {
    Gentle,
    Standard,
    Strong,
}

impl Request {
    fn remote_voice_action(&self) -> Result<Option<(u64, u64)>, &'static str> {
        match self {
            Self::Send {
                command:
                    Command::Dance
                    | Command::Wave
                    | Command::Handshake
                    | Command::Cheer
                    | Command::Walk
                    | Command::Run,
                remote_capture_id: Some(id),
                voice_id: Some(voice_id),
                ..
            } => Ok(Some((*id, *voice_id))),
            Self::Send {
                voice_id: Some(_), ..
            } => Err("Bumi 语音指令与遥控会话不匹配。"),
            _ => Ok(None),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum GuidedDirection {
    Forward,
    Left,
    Right,
    Backward,
    StrafeLeft,
    StrafeRight,
}

// The BLE mutex serializes work. Cancellation has a separate lock so it can
// interrupt an in-flight scan or GATT setup while that mutex is held.
#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
struct ConnectionAttempts {
    active: Option<(String, watch::Sender<()>)>,
    cancelled: std::collections::VecDeque<String>,
}

#[cfg(any(target_os = "macos", windows))]
impl ConnectionAttempts {
    fn start(&mut self, id: &str) -> Result<watch::Receiver<()>, String> {
        if self.cancelled.iter().any(|previous| previous == id) {
            return Err("已取消连接。".into());
        }
        let (stop, receiver) = watch::channel(());
        self.active = Some((id.to_owned(), stop));
        Ok(receiver)
    }

    fn cancel(&mut self, id: &str) {
        if self.active.as_ref().is_some_and(|(active, _)| active == id) {
            self.active = None;
        }
        // IPC can deliver cancel before scan/connect, or between those phases.
        if !self.cancelled.iter().any(|previous| previous == id) {
            if self.cancelled.len() == 32 {
                self.cancelled.pop_front();
            }
            self.cancelled.push_back(id.to_owned());
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub(super) enum Command {
    Battery,
    Status,
    Dance,
    Wave,
    Handshake,
    Cheer,
    StandUp,
    StandToFall,
    Walk,
    Run,
    StartTeach,
    StopTeach,
    SaveTeach {
        name: String,
    },
    TeachList,
    PlayTeach {
        id: u8,
    },
    DeleteTeach {
        id: u8,
    },
    Move {
        vx: i8,
        vyaw: i8,
        #[serde(default)]
        vy: i8,
    },
    Speak {
        text: String,
    },
    StopSpeak,
    Volume {
        percent: u8,
    },
    #[serde(skip_deserializing)]
    GetRobotVoice,
    #[serde(skip_deserializing)]
    SetRobotVoice { enabled: bool },
    AudioList,
    PlayAudio {
        filename: String,
    },
    StopAudio,
    DeleteAudio {
        filename: String,
    },
    #[serde(rename_all = "camelCase")]
    XmlyPlay {
        track_id: String,
        #[serde(default)]
        album_id: String,
        #[serde(default)]
        sort: Option<String>,
        #[serde(default)]
        current_time: u64,
        #[serde(default)]
        track_title: String,
        #[serde(default)]
        duration: u64,
    },
    XmlyPause,
    XmlyStop,
    XmlyNext,
    XmlyPrev,
}

#[derive(Clone, Copy)]
pub(super) enum RemoteDirection {
    Up,
    Down,
    Left { strafe: bool },
    Right { strafe: bool },
}

impl RemoteDirection {
    fn key_for_mode(self, strafe_mode: bool) -> Option<&'static str> {
        match self {
            Self::Up => Some("up"),
            Self::Down => Some("down"),
            Self::Left { strafe } if strafe == strafe_mode => Some("left"),
            Self::Right { strafe } if strafe == strafe_mode => Some("right"),
            _ => None,
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    fn motion(self) -> crate::remote_voice::buttons::directions::Motion {
        use crate::remote_voice::buttons::directions::Motion;
        match self {
            Self::Up => Motion::Forward,
            Self::Down => Motion::Backward,
            Self::Left { strafe: false } => Motion::TurnLeft,
            Self::Right { strafe: false } => Motion::TurnRight,
            Self::Left { strafe: true } => Motion::StrafeLeft,
            Self::Right { strafe: true } => Motion::StrafeRight,
        }
    }
}

impl Command {
    const STOP: Self = Self::Move {
        vx: 0,
        vyaw: 0,
        vy: 0,
    };
    /// Maximum magnitude of a single remote direction key.
    const REMOTE_AXIS_MAX: i8 = 80;
    const REMOTE_MANUAL_AXES: [i8; 4] = [40, 64, 72, Self::REMOTE_AXIS_MAX];

    fn motion_active(&self) -> Option<bool> {
        match self {
            Self::Move { vx, vyaw, vy } => Some(*vx != 0 || *vyaw != 0 || *vy != 0),
            _ => None,
        }
    }

    pub(super) fn is_audio(&self) -> bool {
        matches!(
            self,
            Self::Speak { .. }
                | Self::StopSpeak
                | Self::Volume { .. }
                | Self::AudioList
                | Self::PlayAudio { .. }
                | Self::StopAudio
                | Self::DeleteAudio { .. }
                | Self::XmlyPlay { .. }
                | Self::XmlyPause
                | Self::XmlyStop
                | Self::XmlyNext
                | Self::XmlyPrev
        )
    }

    fn remote_direction(&self) -> Result<Option<RemoteDirection>, &'static str> {
        let max = Self::REMOTE_AXIS_MAX;
        use RemoteDirection::*;
        match self {
            Self::Move {
                vx: 0,
                vyaw: 0,
                vy: 0,
            } => Ok(None),
            Self::Move { vx, vyaw: 0, vy: 0 } if (1..=max).contains(vx) => Ok(Some(Up)),
            Self::Move { vx, vyaw: 0, vy: 0 } if (-max..=-1).contains(vx) => Ok(Some(Down)),
            Self::Move { vx: 0, vyaw, vy: 0 } if (1..=max).contains(vyaw) => {
                Ok(Some(Left { strafe: false }))
            }
            Self::Move { vx: 0, vyaw, vy: 0 } if (-max..=-1).contains(vyaw) => {
                Ok(Some(Right { strafe: false }))
            }
            Self::Move { vx: 0, vyaw: 0, vy } if (1..=max).contains(vy) => {
                Ok(Some(Left { strafe: true }))
            }
            Self::Move { vx: 0, vyaw: 0, vy } if (-max..=-1).contains(vy) => {
                Ok(Some(Right { strafe: true }))
            }
            _ => Err("方向键仅支持单轴前后移动、转向或平移（幅度 1–80）。"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum LocomotionMode {
    Walk,
    Run,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum TransportKind {
    Ble,
    Wifi,
}

#[derive(Clone, Serialize)]
struct Device {
    id: String,
    name: String,
    rssi: Option<i16>,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase")]
pub(super) enum ToolbarRequest {
    Scan,
    Connect { id: String },
}

#[derive(Serialize)]
pub(super) struct ToolbarConnection {
    devices: Vec<Device>,
    connected: Option<Device>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Snapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    box_action_audio_requested: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    conversation_motion: Option<u8>,
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    guided_motion_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_motion_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_auto_route: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_menu_switch: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_classroom_keys_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_native_strafe: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_native_motion_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_lateral_mode_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_manual_speed_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_manual_speed_axes: Option<[i8; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_background_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_voice_command_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_classroom_voice_step_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_classroom_voice_status_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_classroom_voice_route_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_voice_gestures: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_voice_continue: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_voice_step_directions: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vision_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scene_vision_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scene_confidence_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    walk_intent_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scene_walk_path_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    walk_path_reference_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    automatic_walk_clearance_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    walk_floor_scale_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scene_inspection_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    search_view_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    walk_continue_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    single_frame_route_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    single_frame_estimated_step_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    single_frame_directions_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    single_frame_pulse_directions_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    single_frame_forward_count_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scene_spoken_choice: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    classroom_pulse_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    teach_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_control_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_history_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_auto_discovery_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    robot_camera_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    robot_audio_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    robot_voice_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    robot_voice_write_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    robot_voice_sent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    firmware_update_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    robot_unbind_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    firmware: Option<firmware::State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    robot_voice_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_files: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport: Option<TransportKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_auto_reconnect_name: Option<String>,
    #[cfg(any(target_os = "macos", windows))]
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_info: Option<wifi::CurrentWifiInfo>,
    #[cfg(any(target_os = "macos", windows))]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    wifi_devices: Vec<wifi_protocol::WifiRobotDevice>,
    #[cfg(any(target_os = "macos", windows))]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    wifi_credentials: Vec<wifi_history::SavedWifiCredential>,
    #[serde(skip_serializing_if = "Option::is_none")]
    walk_intent: Option<walk_intent::WalkIntent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vision_pose: Option<vision::VisionPose>,
    connection_id: Option<String>,
    devices: Vec<Device>,
    connected: Option<Device>,
    battery: Option<u8>,
    status: Option<i8>,
    moving: bool,
    walk_mode: bool,
    locomotion_mode: Option<LocomotionMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gait_confirmed: Option<bool>,
    teach_recording: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    teach_actions: Option<Vec<TeachAction>>,
    listening: bool,
}

#[cfg(any(target_os = "macos", windows))]
impl Snapshot {
    fn model_result(
        vision_pose: Option<vision::VisionPose>,
        walk_intent: Option<walk_intent::WalkIntent>,
    ) -> Self {
        Self {
            available: true,
            box_action_audio_requested: None,
            conversation_motion: None,
            guided_motion_version: Some(1),
            remote_motion_version: Some(2),
            remote_auto_route: Some(true),
            remote_menu_switch: Some(true),
            remote_classroom_keys_version: Some(1),
            remote_native_strafe: Some(true),
            remote_native_motion_version: Some(1),
            remote_lateral_mode_version: Some(1),
            remote_manual_speed_version: Some(1),
            remote_manual_speed_axes: Some(Command::REMOTE_MANUAL_AXES),
            remote_background_version: Some(1),
            remote_voice_command_version: Some(1),
            remote_classroom_voice_step_version: Some(1),
            remote_classroom_voice_status_version: Some(1),
            remote_classroom_voice_route_version: Some(2),
            remote_voice_gestures: Some(true),
            remote_voice_continue: Some(true),
            remote_voice_step_directions: Some(true),
            vision_version: Some(2),
            scene_vision_version: Some(1),
            scene_confidence_version: Some(1),
            scene_walk_path_version: Some(1),
            walk_path_reference_version: Some(1),
            automatic_walk_clearance_version: Some(1),
            walk_floor_scale_version: Some(1),
            scene_inspection_version: Some(1),
            search_view_version: Some(1),
            walk_continue_version: Some(1),
            single_frame_route_version: Some(1),
            single_frame_estimated_step_version: Some(1),
            single_frame_directions_version: Some(1),
            single_frame_pulse_directions_version: Some(1),
            single_frame_forward_count_version: Some(1),
            scene_spoken_choice: Some(true),
            classroom_pulse_version: Some(1),
            teach_version: Some(1),
            wifi_control_version: Some(1),
            wifi_history_version: Some(1),
            wifi_auto_discovery_version: Some(1),
            robot_camera_version: Some(1),
            robot_audio_version: Some(1),
            robot_voice_version: None,
            robot_voice_write_only: None,
            robot_voice_sent: None,
            firmware_update_version: None,
            robot_unbind_version: None,
            firmware: None,
            robot_voice_enabled: None,
            audio_files: None,
            transport: None,
            wifi_ip: None,
            wifi_auto_reconnect_name: None,
            wifi_info: None,
            wifi_devices: Vec::new(),
            wifi_credentials: Vec::new(),
            walk_intent_version: Some(1),
            walk_intent,
            vision_pose,
            connection_id: None,
            devices: Vec::new(),
            connected: None,
            battery: None,
            status: None,
            moving: false,
            walk_mode: false,
            locomotion_mode: None,
            gait_confirmed: None,
            teach_recording: false,
            teach_actions: None,
            listening: false,
        }
    }
}

pub(in crate::app) fn trusted_page(label: &str, url: &Url) -> bool {
    label == LABEL && url.path() == "/bumi-control.html" && local_page(url)
}

fn local_page(url: &Url) -> bool {
    if url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    matches!(
        (url.scheme(), url.host_str(), url.port()),
        ("tauri", Some("localhost"), None) | ("http", Some("tauri.localhost"), None)
    ) || (cfg!(debug_assertions)
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port() == Some(1430))
}

pub(super) async fn open(app: &AppHandle, connect_device: bool) -> Result<(), String> {
    open_window(app, true, connect_device).await.map(|_| ())
}

pub(super) async fn pet_route(
    app: &AppHandle,
    target: Option<&str>,
    forward_step: bool,
    forward_steps: Option<u64>,
    stop: bool,
    context: Option<&str>,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", windows))]
    {
        let control = app.state::<Arc<Control>>();
        if stop {
            let route = pet_route::stop(app, &control, "已取消桌宠导航。");
            if classroom::interrupt_pet_step(&control) || route { return Ok(()); }
        }
        if forward_step && !stop {
            let control = Arc::clone(control.inner());
            let app = app.clone();
            let context = context.ok_or("桌宠对话已切换。")?.to_owned();
            return tauri::async_runtime::spawn(async move {
                classroom::pet_forward_step(&app, &control, &context).await
            }).await.map_err(|error| error.to_string())?;
        }
        if !stop {
            return pet_route::handoff(app, target, forward_steps, context.ok_or("桌宠对话已切换。")?).await;
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    if !stop {
        let _ = (target, forward_step, forward_steps, context);
        return Err(UNSUPPORTED.into());
    }
    let window = app.get_webview_window(LABEL).ok_or("Bumi 控制窗口尚未就绪。")?;
    let payload = serde_json::json!({ "stop": true });
    if !window.url().is_ok_and(|url| trusted_page(window.label(), &url)) {
        return Err("Bumi 控制窗口尚未就绪。".into());
    }
    window.eval(format!("window.dispatchEvent(new CustomEvent('bumi:pet-route', {{detail: {payload}}}))"))
        .map_err(|error| error.to_string())
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn restore_saved_wifi(app: &AppHandle) {
    if app.get_webview_window(LABEL).is_some()
        || wifi_history::load_last_robot(&wifi_history::store_path(app)).is_none()
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = open_window(&app, false, false).await {
            eprintln!("Bumi: failed to restore Wi-Fi discovery: {error}");
        }
    });
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn restore_saved_wifi(_app: &AppHandle) {}

pub(super) async fn toolbar_connection(
    app: &AppHandle,
    request: ToolbarRequest,
) -> Result<ToolbarConnection, String> {
    #[cfg(any(target_os = "macos", windows))]
    {
        let (window, lifetime) = open_window(app, false, false).await?;
        let control = app.state::<Arc<Control>>();
        let request = match request {
            ToolbarRequest::Scan => Request::Scan { attempt_id: None },
            ToolbarRequest::Connect { id } => Request::Connect {
                id,
                attempt_id: None,
            },
        };
        let mut bluetooth = control.bluetooth.lock().await;
        super::membership::require(app)?;
        let snapshot = bluetooth
            .request(app, request, lifetime.clone(), lifetime, None, || Ok(()))
            .await?;
        drop(bluetooth);
        if let Some(id) = &snapshot.connection_id {
            // The local control renderer owns the existing RC003 input pipeline.
            // Its initial status also reads the link if the document is still loading.
            let _ = window.eval(format!(
                "window.dispatchEvent(new CustomEvent('bumi:toolbar-connected', {{ detail: {} }}))",
                serde_json::json!(id)
            ));
        }
        Ok(ToolbarConnection {
            devices: snapshot.devices,
            connected: snapshot.connected,
        })
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (app, request);
        Err(UNSUPPORTED.into())
    }
}

async fn open_window(
    app: &AppHandle,
    visible: bool,
    connect_device: bool,
) -> Result<(WebviewWindow, watch::Receiver<()>), String> {
    let handle = app.clone();
    let (done, result) = oneshot::channel();
    run_on_window_thread(app, move || {
        let result = super::membership::require(&handle).and_then(|()| {
            if handle
                .state::<Arc<AppCore>>()
                .quitting
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return Err("Keepwork 正在退出。".into());
            }
            let window = open_on_window_thread(&handle, visible, connect_device)
                .map_err(|error| error.to_string())?;
            let control = handle.state::<Arc<Control>>();
            let lifetime = control
                .window
                .lock()
                .unwrap()
                .as_ref()
                .ok_or("Bumi 控制会话已关闭。")?
                .subscribe();
            Ok((window, lifetime))
        });
        let _ = done.send(result);
    })
    .map_err(|error| error.to_string())?;
    result.await.map_err(|error| error.to_string())?
}

fn open_on_window_thread(
    app: &AppHandle,
    visible: bool,
    connect_device: bool,
) -> tauri::Result<WebviewWindow> {
    let control = app.state::<Arc<Control>>().inner().clone();
    if let Some(window) = app.get_webview_window(LABEL) {
        if visible {
            window.unminimize()?;
            window.show()?;
            window.set_focus()?;
            let _ = window.eval("window.dispatchEvent(new Event('bumi:console-shown'))");
        }
        if connect_device {
            request_device_connection(&window, CONNECT_EVENT)?;
        }
        return Ok(window);
    }

    let (lifetime, closed) = watch::channel(());
    *control.window.lock().unwrap() = Some(lifetime);
    let navigation_owner = (Arc::clone(&control), closed.clone());
    let theme = app.state::<Arc<AppCore>>().theme.current();
    // Tauri's overflow check already accounts for the title bar on Windows.
    let title_bar_margin = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(PAGE.into()))
        .title("Bumi 机器人")
        .visible(visible)
        .focused(visible)
        .inner_size(1062.0, 932.0)
        .min_inner_size(450.0, 440.0)
        .prevent_overflow_with_margin(tauri::LogicalSize::new(0.0, title_bar_margin))
        .theme(Some(theme.native()))
        .background_color(theme.background())
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        .initialization_script(&theme.document_theme_script())
        .on_navigation(move |url| {
            let allowed = trusted_page(LABEL, url);
            if allowed {
                let window = navigation_owner.0.window.lock().unwrap();
                if window
                    .as_ref()
                    .is_some_and(|current| current.subscribe().same_channel(&navigation_owner.1))
                {
                    navigation_owner.0.box_link.lock().unwrap().detach_console();
                    navigation_owner.0.unbind.clear();
                }
            }
            #[cfg(any(target_os = "macos", windows))]
            if allowed {
                // A reloaded document no longer owns its predecessor's IPC channel.
                navigation_owner.0.robot_camera.lock().unwrap().stop_control();
                *navigation_owner.0.chat.lock().unwrap() = Default::default();
                navigation_owner
                    .0
                    .voice_input
                    .lock()
                    .unwrap()
                    .revoke_window(&navigation_owner.1);
                classroom::end_window(&navigation_owner.0, &navigation_owner.1);
                navigation_owner
                    .0
                    .remote
                    .lock()
                    .unwrap()
                    .revoke_window(&navigation_owner.1);
            }
            allowed
        })
        .on_new_window(|url, _| super::platform::hardware_guide_popup(&url))
        .on_page_load(device_connection_on_load(
            connect_device,
            trusted_page,
            CONNECT_EVENT,
        ))
        .build();
    match window {
        Ok(window) => {
            #[cfg(windows)]
            {
                super::microphone_permission_windows::install(&window);
                super::startup::install_remote_accelerator_guard(&window);
            }
            #[cfg(any(target_os = "macos", windows))]
            {
                let discovery = bluetooth::start_wifi_discovery(app, &control, closed.clone());
                *control.wifi_discovery.lock().unwrap() = Some(discovery);
            }
            #[cfg(any(target_os = "macos", windows))]
            let event_window = window.clone();
            window.on_window_event(move |event| {
                #[cfg(any(target_os = "macos", windows))]
                if let WindowEvent::CloseRequested { api, .. } = event {
                    let quitting = event_window
                        .app_handle()
                        .state::<Arc<AppCore>>()
                        .quitting
                        .load(std::sync::atomic::Ordering::Relaxed);
                    if !quitting
                        && (crate::remote_voice::buttons::directions::owns_live_bumi_link(&closed)
                            || wifi_history::load_last_robot(&wifi_history::store_path(event_window.app_handle())).is_some())
                        && event_window.hide().is_ok()
                    {
                        api.prevent_close();
                        control.unbind.clear();
                        control.remote.lock().unwrap().revoke_foreground(&closed);
                        control.robot_camera.lock().unwrap().stop_control();
                        let _ = event_window
                            .eval("window.dispatchEvent(new Event('bumi:console-hidden'))");
                    }
                }
                #[cfg(any(target_os = "macos", windows))]
                if matches!(event, WindowEvent::Focused(false)) {
                    classroom::blur_window(&control, &closed);
                    control.remote.lock().unwrap().revoke_foreground(&closed);
                }
                if matches!(event, WindowEvent::Destroyed) {
                    control.close(&closed);
                }
            });
            Ok(window)
        }
        Err(error) => {
            control.close(&closed);
            Err(error)
        }
    }
}

impl Control {
    #[cfg(any(target_os = "macos", windows))]
    pub(super) async fn shutdown(&self) {
        self.conversation.interrupt();
        self.box_link.lock().unwrap().disconnect();
        let finished = self.robot_camera.lock().unwrap().stop(None);
        if let Some(mut finished) = finished {
            let _ = finished.changed().await;
        }
        self.wifi_discovery.lock().unwrap().take();
        let owner = self.window.lock().unwrap().take();
        if let Some(owner) = owner {
            let lifetime = owner.subscribe();
            self.remote.lock().unwrap().revoke_window(&lifetime);
            drop(owner);
            self.bluetooth.lock().await.close(&lifetime).await;
        }
    }

    fn close(self: &Arc<Self>, closed: &watch::Receiver<()>) {
        let mut window = self.window.lock().unwrap();
        if window
            .as_ref()
            .is_some_and(|current| current.subscribe().same_channel(closed))
        {
            window.take();
            self.unbind.clear();
            self.box_link.lock().unwrap().detach_console();
            self.robot_camera.lock().unwrap().stop(None);
            *self.chat.lock().unwrap() = Default::default();
            self.voice_input.lock().unwrap().revoke_window(closed);
            #[cfg(any(target_os = "macos", windows))]
            {
                self.wifi_discovery.lock().unwrap().take();
                *self.classroom.lock().unwrap() = classroom::Sessions::default();
                *self.attempts.lock().unwrap() = ConnectionAttempts::default();
                self.remote.lock().unwrap().revoke_window(closed);
            }
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            let control = Arc::clone(self);
            let closed = closed.clone();
            tauri::async_runtime::spawn(async move {
                control.bluetooth.lock().await.close(&closed).await;
            });
        }
    }
}

#[tauri::command]
pub(super) async fn bumi_control(
    window: WebviewWindow,
    control: tauri::State<'_, Arc<Control>>,
    request: Request,
    menu_ticket: Option<u64>,
) -> Result<Snapshot, String> {
    // The native menu owns the write. Never interpret a stale WebView
    // confirmation as an independent action-library button press.
    if menu_ticket.is_some() { return Err("本次菜单动作已失效。".into()); }
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err("只能在 Bumi 控制窗口操作机器人。".into());
    }
    if !matches!(
        &request,
        Request::ConversationMotion { level: 0 }
            | Request::CancelConnection { .. }
            | Request::Disconnect
            | Request::Listen { enabled: false }
            | Request::ClassroomStop { .. }
            | Request::EndClassroom { .. }
            | Request::Send {
                command: Command::Move {
                    vx: 0,
                    vyaw: 0,
                    vy: 0
                }
                | Command::StopTeach
                | Command::StopSpeak
                | Command::StopAudio
                | Command::XmlyStop
                | Command::XmlyPause,
                ..
            }
    ) {
        super::membership::require(window.app_handle())?;
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        let attempt_id = match &request {
            Request::Scan { attempt_id }
            | Request::Connect { attempt_id, .. }
            | Request::WifiScan { attempt_id, .. }
            | Request::WifiConnect { attempt_id, .. }
            | Request::WifiProvision { attempt_id, .. } => attempt_id.as_deref(),
            Request::CancelConnection { attempt_id } => Some(attempt_id.as_str()),
            _ => None,
        };
        if attempt_id.is_some_and(|id| id.is_empty() || id.len() > 128) {
            return Err("连接尝试 ID 无效。".into());
        }
        let lifetime = {
            let window_owner = control.window.lock().unwrap();
            let lifetime = window_owner
                .as_ref()
                .ok_or("Bumi 控制窗口已关闭。")?
                .subscribe();
            if let Request::CancelConnection { attempt_id } = &request {
                control.attempts.lock().unwrap().cancel(attempt_id);
            }
            lifetime
        };
        if let Request::ConversationMotion { level } = request {
            let mut reply = Snapshot::model_result(None, None);
            reply.conversation_motion = Some(control.conversation.configure(window.app_handle(), level)?);
            return Ok(reply);
        }
        // A console stop or another operator command also supersedes a menu
        // selection that is still settling or waiting for a status reply.
        if matches!(&request, Request::Disconnect | Request::Guide { .. }
            | Request::BeginClassroom { .. } | Request::ClassroomStop { .. })
            || matches!(&request, Request::Send { command, .. } if !command.is_audio()
                && !matches!(command, Command::Battery | Command::Status | Command::TeachList))
        {
            crate::remote_voice::teacher_keys::manual_input();
            if control.conversation.interrupt() {
                drop(control.bluetooth.lock().await);
            }
        }
        match request {
            Request::AckPetRoute { pet_route_id } => {
                pet_route::acknowledge(window.app_handle(), &control, &pet_route_id)?;
                return Ok(Snapshot::model_result(None, None));
            }
            Request::PetRouteStatus { pet_route_id, message, done } => {
                pet_route::status(window.app_handle(), &control, &pet_route_id, &message, done)?;
                return Ok(Snapshot::model_result(None, None));
            }
            Request::LocateVision(input) => {
                let pose = vision::locate(window.app_handle(), input, lifetime).await?;
                return Ok(Snapshot::model_result(Some(pose), None));
            }
            Request::InterpretWalk(input) => {
                let intent = walk_intent::interpret(window.app_handle(), input, lifetime).await?;
                return Ok(Snapshot::model_result(None, Some(intent)));
            }
            Request::BeginClassroom {
                task_id,
                pet_route_id,
                connection_id,
                capture_id,
                voice_id,
                pulse_profile,
            } => {
                return classroom::begin(
                    &window,
                    &control,
                    task_id,
                    connection_id,
                    capture_id,
                    voice_id,
                    pulse_profile,
                    &lifetime,
                    pet_route_id.as_deref(),
                )
            }
            Request::ClassroomStep {
                task_id,
                pet_route_id,
                sequence,
                action,
            } => {
                return classroom::step(
                    &window,
                    control.inner(),
                    lifetime,
                    task_id,
                    sequence,
                    action,
                    pet_route_id.as_deref(),
                )
                .await
            }
            Request::ClassroomStop { task_id, sequence } => {
                return classroom::stop(&window, &control, lifetime, &task_id, sequence).await
            }
            Request::EndClassroom { task_id } => {
                classroom::end(&control, Some(&task_id));
                return Ok(control.bluetooth.lock().await.snapshot());
            }
            Request::Disconnect
            | Request::Guide {
                direction: Some(_), ..
            } => classroom::end(&control, None),
            Request::Send { ref command, .. }
                if !command.is_audio()
                    && !matches!(
                        command,
                        Command::Battery | Command::Status | Command::TeachList
                    ) =>
            {
                classroom::end(&control, None)
            }
            _ => {}
        }
        if let Request::Guide {
            capture_id,
            press_id,
            direction,
            voice_id,
        } = request
        {
            return guided::request(
                &window,
                control.inner(),
                lifetime,
                capture_id,
                press_id,
                direction,
                voice_id,
            )
            .await;
        }
        if matches!(request, Request::Disconnect) {
            let attempt = control.wifi_auto_attempt.lock().unwrap().clone();
            if let Some(attempt) = attempt {
                control.attempts.lock().unwrap().cancel(&attempt);
            }
        }
        let mut bluetooth = match &request {
            Request::Status
            | Request::Disconnect
            | Request::WifiInfo
            | Request::DeleteWifiCredential { .. }
            | Request::CancelConnection { .. } => control.bluetooth.lock().await,
            // A remote refresh can overlap the stop from a native key edge.
            // Check the capture again after the serialized stop completes.
            Request::Send {
                command: Command::Move { .. },
                remote_capture_id: Some(_),
                ..
            } => control.bluetooth.lock().await,
            Request::Send { command, .. }
                if command.motion_active() == Some(false)
                    || matches!(command, Command::StopTeach) =>
            {
                control.bluetooth.lock().await
            }
            _ => control
                .bluetooth
                .try_lock()
                .map_err(|_| "蓝牙操作正在进行，请稍后重试。")?,
        };
        if matches!(request, Request::Disconnect) {
            let finished = control.robot_camera.lock().unwrap().stop(None);
            if let Some(mut finished) = finished {
                let _ = finished.changed().await;
            }
        }
        let operation_lifetime = match &request {
            Request::Scan {
                attempt_id: Some(id),
            }
            | Request::Connect {
                attempt_id: Some(id),
                ..
            }
            | Request::WifiScan {
                attempt_id: Some(id),
                ..
            }
            | Request::WifiConnect {
                attempt_id: Some(id),
                ..
            }
            | Request::WifiProvision {
                attempt_id: Some(id),
                ..
            } => {
                let mut attempts = control.attempts.lock().unwrap();
                if lifetime.has_changed().is_err() {
                    return Err("Bumi 控制窗口已关闭。".into());
                }
                attempts.start(id)?
            }
            _ => lifetime.clone(),
        };
        let voice_action = match &request {
            Request::Send { command, .. } => request.remote_voice_action()?
                .map(|(id, turn)| (id, turn, remote_input::posture_scope(command))),
            _ => None,
        };
        let voice_session = voice_action
            .map(|(id, turn, scope)| {
                remote_input::claim_voice(&window, &control, id, turn, scope)
                    .map(|(session, _)| session)
            })
            .transpose()?;
        let direction = match &request {
            Request::Send {
                command,
                remote_capture_id: Some(id),
                ..
            } if voice_action.is_none() => command.remote_direction()?.map(|key| (*id, key)),
            _ => None,
        };
        let verify = || match (direction, voice_action) {
            (Some((id, key)), _) => remote_input::verify_direction(&window, &control, id, key),
            (_, Some((id, voice_id, scope))) => {
                remote_input::verify_voice_write(&window, &control, id, voice_id, false, scope)
            }
            _ => Ok(()),
        };
        let gesture = teacher::console_gesture(&request);
        let sound = match &request {
            Request::Send { command, .. } => command.action_sound(),
            _ => None,
        };
        let settings = matches!(request, Request::Status);
        let result = bluetooth
            .request(
                window.app_handle(),
                request,
                lifetime,
                operation_lifetime,
                voice_session,
                verify,
            )
            .await;
        let mut result = box_link::audio::finish_action(window.app_handle(), &control, sound, result)?;
        if let Some((link, delay)) = gesture.filter(|(link, _)| result.connection_id.as_ref() == Some(&link.id)) {
            teacher::refresh_after_gesture(window.app_handle(), &link, crate::remote_voice::teacher_keys::stop_revision(),
                bluetooth.mark_gesture(), delay);
        }
        if settings {
            result.conversation_motion = Some(control.conversation.level(window.app_handle()));
        }
        Ok(result)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = control;
        if matches!(request, Request::Status) {
            return Ok(Snapshot {
                available: false,
                box_action_audio_requested: None,
                conversation_motion: None,
                guided_motion_version: None,
                remote_motion_version: None,
                remote_auto_route: None,
                remote_menu_switch: None,
                remote_classroom_keys_version: None,
                remote_native_strafe: None,
                remote_native_motion_version: None,
                remote_lateral_mode_version: None,
                remote_manual_speed_version: None,
                remote_manual_speed_axes: None,
                remote_background_version: None,
                remote_voice_command_version: None,
                remote_classroom_voice_step_version: None,
                remote_classroom_voice_status_version: None,
                remote_classroom_voice_route_version: None,
                remote_voice_gestures: None,
                remote_voice_continue: None,
                remote_voice_step_directions: None,
                vision_version: None,
                scene_vision_version: None,
                scene_confidence_version: None,
                scene_walk_path_version: None,
                walk_path_reference_version: None,
                automatic_walk_clearance_version: None,
                walk_floor_scale_version: None,
                scene_inspection_version: None,
                search_view_version: None,
                walk_continue_version: None,
                single_frame_route_version: None,
                single_frame_estimated_step_version: None,
                single_frame_directions_version: None,
                single_frame_pulse_directions_version: None,
                single_frame_forward_count_version: None,
                scene_spoken_choice: None,
                classroom_pulse_version: None,
                teach_version: None,
                wifi_control_version: None,
                wifi_history_version: None,
                wifi_auto_discovery_version: None,
                robot_camera_version: None,
                robot_audio_version: None,
                robot_voice_version: None,
                robot_voice_write_only: None,
                robot_voice_sent: None,
                firmware_update_version: None,
                robot_unbind_version: None,
                firmware: None,
                robot_voice_enabled: None,
                audio_files: None,
                transport: None,
                wifi_ip: None,
                wifi_auto_reconnect_name: None,
                walk_intent_version: None,
                walk_intent: None,
                vision_pose: None,
                connection_id: None,
                devices: Vec::new(),
                connected: None,
                battery: None,
                status: None,
                moving: false,
                walk_mode: false,
                locomotion_mode: None,
                gait_confirmed: None,
                teach_recording: false,
                teach_actions: None,
                listening: false,
            });
        }
        Err(UNSUPPORTED.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_postures_and_gaits_require_a_capture_and_exclude_other_commands() {
        let request = |command, remote_capture_id| Request::Send {
            command,
            connection_id: None,
            remote_capture_id,
            voice_id: Some(2),
        };
        for command in [
            Command::Dance,
            Command::Wave,
            Command::Handshake,
            Command::Cheer,
            Command::Walk,
            Command::Run,
        ] {
            assert!(request(command.clone(), None)
                .remote_voice_action()
                .is_err());
            assert_eq!(
                request(command, Some(7)).remote_voice_action(),
                Ok(Some((7, 2)))
            );
        }
        for other in [
            Command::StandUp,
            Command::StandToFall,
            Command::StartTeach,
            Command::STOP,
        ] {
            assert!(request(other, Some(7)).remote_voice_action().is_err());
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn cancelling_interrupts_only_its_attempt_and_rejects_late_ipc() {
        let mut attempts = ConnectionAttempts::default();
        let scanning = attempts.start("first").unwrap();
        attempts.cancel("cancelled-before-start");
        assert!(attempts.start("cancelled-before-start").is_err());
        assert_eq!(scanning.has_changed().ok(), Some(false));
        attempts.cancel("first");
        assert!(scanning.has_changed().is_err());
        assert!(attempts.start("first").is_err());
        let connecting = attempts.start("next").unwrap();
        attempts.cancel("first");
        assert_eq!(connecting.has_changed().ok(), Some(false));
        drop(attempts);
        assert!(connecting.has_changed().is_err());
    }

    #[test]
    fn legacy_bumi_requests_omit_attempt_identity() {
        for (input, id) in [
            (r#"{"operation":"scan"}"#, None),
            (r#"{"operation":"connect","id":"robot"}"#, None),
            (
                r#"{"operation":"scan","attemptId":"attempt"}"#,
                Some("attempt"),
            ),
            (
                r#"{"operation":"connect","id":"robot","attemptId":"attempt"}"#,
                Some("attempt"),
            ),
        ] {
            match serde_json::from_str::<Request>(input).unwrap() {
                Request::Scan { attempt_id } | Request::Connect { attempt_id, .. } => {
                    assert_eq!(attempt_id.as_deref(), id);
                }
                _ => panic!("unexpected request"),
            }
        }
    }

    #[test]
    fn commands_are_limited_to_the_local_bumi_document() {
        let url = Url::parse("tauri://localhost/bumi-control.html").unwrap();
        assert!(trusted_page(LABEL, &url));
        assert!(!trusted_page("main", &url));
        for url in [
            "http://tauri.localhost:8080/bumi-control.html",
            "https://keepwork.com/bumi-control.html",
            "tauri://localhost/bumi-simulator.html",
            "http://localhost:1430/bumi-control.html",
            "http://127.0.0.1:1431/bumi-control.html",
            "tauri://user@localhost/bumi-control.html",
            "tauri://localhost/remote-voice.html",
            "tauri://localhost/bumi-control.html?other",
            "tauri://localhost/bumi-control.html#other",
        ] {
            assert!(!trusted_page(LABEL, &Url::parse(url).unwrap()), "{url}");
        }
        assert_eq!(
            trusted_page(
                LABEL,
                &Url::parse("http://127.0.0.1:1430/bumi-control.html").unwrap()
            ),
            cfg!(debug_assertions)
        );
    }
}
