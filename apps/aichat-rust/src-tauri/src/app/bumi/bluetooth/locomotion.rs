use super::{Command, LocomotionMode, CLOSED, PERMISSION};
use tokio::sync::watch;

pub(super) fn check_teach_recording(recording: bool, command: &Command) -> Result<(), &'static str> {
    if !recording {
        return Ok(());
    }
    if matches!(
        command,
        Command::StopTeach
            | Command::SaveTeach { .. }
            | Command::Battery
            | Command::Status
            | Command::StopSpeak
            | Command::StopAudio
            | Command::XmlyStop
            | Command::XmlyPause
    ) || command.motion_active() == Some(false)
    {
        return Ok(());
    }
    Err("正在示教录制中，请先停止录制。")
}

// A mode-changing write may reach the robot even if it times out. Drop the old
// selection before writing and commit the returned mode only on success.
pub(super) fn prepare_locomotion_mode(
    current: &mut Option<LocomotionMode>,
    command: &Command,
) -> Result<Option<LocomotionMode>, &'static str> {
    let selected = match command {
        Command::Walk => Some(LocomotionMode::Walk),
        Command::Run => Some(LocomotionMode::Run),
        Command::Dance
        | Command::Wave
        | Command::Handshake
        | Command::Cheer
        | Command::StandUp
        | Command::StandToFall
        | Command::StartTeach
        | Command::StopTeach
        | Command::SaveTeach { .. }
        | Command::PlayTeach { .. } => None,
        _ if current.is_none() && command.motion_active() == Some(true) => {
            return Err("请先进入行走模式或全身行走模式，再控制移动。");
        }
        _ => return Ok(*current),
    };
    *current = None;
    Ok(selected)
}

pub(super) fn needs_voice_status(
    moving: bool,
    confirmed: bool,
    selecting_gait: bool,
    previous: Option<&watch::Receiver<bool>>,
    session: &watch::Receiver<bool>,
) -> Result<bool, &'static str> {
    if moving {
        return Err("请等机器人停止移动后再说指令。");
    }
    if confirmed {
        return Ok(false);
    }
    if selecting_gait || previous.is_some_and(|capture| capture.same_channel(session)) {
        return Ok(true);
    }
    Err("请先确认 Bumi 已进入所选步态，再开启遥控。")
}

pub(super) fn ensure_ready_for_posture(status: Option<i8>) -> Result<(), String> {
    match status {
        Some(1..=3) => Ok(()),
        Some(code) => Err(format!(
            "机器人当前状态码为 {code}。请等机器人站稳并进入准备或行走状态后重试。"
        )),
        None => Err("未能确认机器人当前状态，请稍后再说指令。".into()),
    }
}

pub(super) fn confirm_gait(
    mode: &mut Option<LocomotionMode>,
    confirmed: &mut bool,
    status_result: Result<(), String>,
) -> Result<(), String> {
    let result = status_result.and_then(|_| {
        if *confirmed {
            Ok(())
        } else {
            Err("机器人还未确认所选步态。请等机器人站稳后重新选择步态。".into())
        }
    });
    if result.is_err() {
        *mode = None;
        *confirmed = false;
    }
    result
}

pub(super) fn retry_gait_status(
    read: &Result<(), String>,
    status: Option<i8>,
    after_mode_write: bool,
) -> bool {
    match read {
        Ok(()) => after_mode_write && status == Some(1),
        Err(reason) => reason != CLOSED && reason != PERMISSION,
    }
}
