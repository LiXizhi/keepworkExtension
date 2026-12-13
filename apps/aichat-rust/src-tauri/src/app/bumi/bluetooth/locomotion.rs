use super::{Command, LocomotionMode, CLOSED, PERMISSION};
use std::time::Instant;
#[cfg(any(windows, test))]
use std::time::Duration;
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

// A firmware gesture invalidates the old gait. Only a fresh status reply on
// this same connection may restore it. A STOP write is not a status reply.
impl super::Connection {
    // The action library and teacher menu share one write, including the
    // final ownership check. Never retry a gesture after an uncertain write.
    pub(super) async fn send_operator_command(
        &mut self,
        command: Command,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&super::AppHandle>,
        remote_capture_id: Option<u64>,
        verify: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        if command.motion_active().is_none()
            && !command.is_audio()
            && !matches!(command, Command::Status | Command::Battery | Command::TeachList)
        {
            self.voice_posture_owner = None;
        }
        if command.motion_active() == Some(true) && remote_capture_id.is_some() && !self.gait_confirmed {
            return Err("请查询并确认机器人已进入所选步态。".into());
        }
        verify()?;
        self.send(command, lifetime, monitor, remote_capture_id).await
    }

    #[cfg(any(windows, test))]
    pub(super) async fn check_menu_status(
        &mut self,
        lifetime: &mut watch::Receiver<()>,
        monitor: Option<&super::AppHandle>,
        verify: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        let preflight = async {
            self.read_gait_status(lifetime, monitor, false, &verify).await?;
            if self.status == Some(0) { return Err("小布米还没起身，请先起身。".to_owned()); }
            ensure_ready_for_posture(self.status)
        };
        tokio::pin!(preflight);
        loop {
            tokio::select! {
                result = &mut preflight => return result,
                _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => verify()?,
            }
        }
    }

    pub(super) fn finish_drive(&mut self) {
        // A menu sends zero even if already stationary. Only the first
        // successful zero after actual drive input starts the settling time.
        if self.moving {
            self.last_walk_end = Some(Instant::now());
        }
        self.moving = false;
        self.motion_owner = None;
    }

    pub(super) fn invalidate_gesture(&mut self, command: &Command) {
        if matches!(command, Command::Walk | Command::Run | Command::StandUp | Command::StandToFall
            | Command::StartTeach | Command::StopTeach | Command::SaveTeach { .. }
            | Command::Wave | Command::Handshake | Command::Cheer | Command::Dance | Command::PlayTeach { .. })
        {
            self.pending_gesture = None;
        }
    }

    pub(super) fn observe_gait(&mut self, status: i8) {
        self.status = Some(status);
        let observed = match status {
            2 => Some(LocomotionMode::Walk),
            3 => Some(LocomotionMode::Run),
            _ => None,
        };
        if self.pending_gesture.is_some() && !self.teach_recording && !self.moving {
            if observed.is_some() {
                self.locomotion_mode = observed;
                self.last_walk_end = Some(Instant::now());
                self.pending_gesture = None;
            } else if matches!(status, 0 | 26 | 30) {
                self.pending_gesture = None;
            }
        }
        self.gait_confirmed = observed.is_some() && self.locomotion_mode == observed;
    }
}

// Same settling allowance as the console handshake. Time spent choosing
// the menu entry counts. Never hold the transport lock during the wait.
#[cfg(any(windows, test))]
fn settle_remaining(end: Option<Instant>, now: Instant) -> Duration {
    end.map_or(Duration::ZERO, |end| Duration::from_millis(700)
        .saturating_sub(now.saturating_duration_since(end)))
}

#[cfg(windows)]
impl super::Bluetooth {
    pub(in crate::app::bumi) fn wave_settle_remaining(&self, link: &super::BumiLink) -> Result<Duration, String> {
        self.check_menu_owner(link)?;
        Ok(settle_remaining(self.connection.as_ref().and_then(|c| c.last_walk_end), Instant::now()))
    }

    pub(in crate::app::bumi) fn mark_gesture(&mut self) -> Option<std::time::Instant> {
        let connection = self.connection.as_mut()?;
        connection.pending_gesture = Some(std::time::Instant::now());
        connection.pending_gesture
    }

    pub(in crate::app::bumi) fn pending_gesture(&self) -> Option<std::time::Instant> {
        self.connection.as_ref()?.pending_gesture
    }

    // No mode, motion or gesture writes. Yield the transport to a new stop
    // even when firmware does not answer its status query.
    pub(in crate::app::bumi) async fn refresh_gesture(
        &mut self, link: &super::BumiLink, stamp: std::time::Instant, revision: u64,
    ) -> Option<bool> {
        use crate::remote_voice::teacher_keys;
        let current = || link.is_live() && teacher_keys::stop_revision() == revision
            && teacher_keys::stop_ready();
        if !current() || !self.owned_by(&link.window) { return None; }
        let c = self.connection.as_mut()?;
        if c.id != link.id || c.pending_gesture != Some(stamp) || c.moving || c.teach_recording {
            return None;
        }
        {
            let mut lifetime = link.window.clone();
            let query = c.send(Command::Status, &mut lifetime, None, None);
            tokio::pin!(query);
            let deadline = tokio::time::sleep(std::time::Duration::from_millis(550));
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    result = &mut query => { if result.is_err() { return Some(false); } break; }
                    _ = &mut deadline => return Some(false),
                    _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => if !current() { return None; }
                }
            }
        }
        current().then_some(c.pending_gesture.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_wait_for_the_remaining_part_of_a_recent_walk() {
        let now = Instant::now();
        assert_eq!(settle_remaining(None, now), Duration::ZERO);
        assert_eq!(settle_remaining(Some(now), now + Duration::from_millis(520)), Duration::from_millis(180));
        assert_eq!(settle_remaining(Some(now), now + Duration::from_secs(1)), Duration::ZERO);
    }
}
