// One foreground task or desktop pet step owns one robot connection. Native timing starts immediately
// before the GATT write and does not depend on its acknowledgement or the UI.
use super::{
    bluetooth::Bluetooth, pet_route, remote_input, Command, Control, LocomotionMode, Request, Snapshot,
};
use super::{ClassroomAction as Action, ClassroomPulseProfile as Profile};
use crate::remote_voice::buttons::directions::{live_bumi_link, BumiLink};
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewWindow};
use tokio::sync::watch;
use tokio::time::{sleep_until, Instant};

const REFRESH_MS: u64 = 100;

#[derive(Clone, Copy)]
struct Pulse {
    axis: i8,
    duration: Duration,
    repeat: bool,
}

impl Pulse {
    fn for_conversation(action: Action) -> Result<Self, String> {
        match action {
            // Reuse the console's gentle pulse for yaw in both directions.
            // A 34/127, 240 ms pulse was written but produced no visible turn.
            Action::Left | Action::Right => Ok(Self::for_profile(Some(Profile::Gentle))),
            Action::Forward | Action::Backward => Ok(Self {
                axis: 30,
                duration: Duration::from_millis(200),
                repeat: true,
            }),
            _ => Err("无效的对话点动。".into()),
        }
    }

    fn for_single_step(mode: LocomotionMode) -> Self {
        // Match the console's standard walking pulse. Keep the shorter
        // pulse for the remote's full-body gait.
        Self::for_profile(Some(match mode {
            LocomotionMode::Walk => Profile::Standard,
            LocomotionMode::Run => Profile::Gentle,
        }))
    }

    fn for_profile(profile: Option<Profile>) -> Self {
        let (axis, millis) = match profile {
            Some(Profile::Strong) => (80, 1000),
            Some(Profile::Standard) => (64, 800),
            Some(Profile::Gentle) | None => (40, 400),
        };
        Self {
            axis,
            duration: Duration::from_millis(millis),
            repeat: profile.is_some(),
        }
    }
}
const EXPIRED: &str = "课堂任务已停止，请重新发送指令。";

impl Action {
    fn command(self, axis: i8) -> Command {
        let (vx, vyaw) = match self {
            Self::Forward => (axis, 0),
            Self::Backward => (-axis, 0),
            Self::Left => (0, axis),
            Self::Right => (0, -axis),
            Self::Handshake => return Command::Handshake,
            Self::Wave => return Command::Wave,
            Self::AskDoorOrLectern => {
                return Command::Speak {
                    text: "靠门的那位，还是靠讲台的那位？".into(),
                }
            }
            Self::AskWhich => {
                return Command::Speak {
                    text: "您指的是哪一位？".into(),
                }
            }
            Self::Greet => {
                return Command::Speak {
                    text: "你好呀！".into(),
                }
            }
        };
        Command::Move { vx, vyaw, vy: 0 }
    }
}

struct Task {
    id: String,
    pulse: Pulse,
    connection: String,
    capture: Option<u64>,
    voice_session: Option<watch::Receiver<bool>>,
    route_voice: Option<u64>,
    pet_route: Option<Arc<pet_route::Grant>>,
    owner: watch::Sender<()>,
    sequence: u32,
}

#[derive(Default)]
pub(super) struct Sessions {
    active: Option<Task>,
    pet_step: Option<watch::Sender<()>>,
    // The renderer allocates pageNonce-counter IDs. One watermark per opened
    // document rejects a delayed begin even when end arrived first.
    latest: HashMap<String, u64>,
}

fn task_number(id: &str) -> Result<(&str, u64), String> {
    let (page, counter) = id.rsplit_once('-').ok_or(EXPIRED)?;
    let number: u64 = counter.parse().map_err(|_| EXPIRED)?;
    if page.is_empty()
        || id.len() > 100
        || number == 0
        || !page.bytes().all(|b| b.is_ascii_alphanumeric())
        || number.to_string() != counter
    {
        return Err(EXPIRED.into());
    }
    Ok((page, number))
}

impl Sessions {
    fn interrupt(&mut self, id: &str, sequence: u32) -> bool {
        let Some(task) = self
            .active
            .as_mut()
            .filter(|t| t.id == id && sequence >= t.sequence)
        else {
            return false;
        };
        task.sequence = sequence;
        task.owner.send_replace(());
        true
    }

    fn remember(&mut self, id: &str) -> Result<(), String> {
        let (page, number) = task_number(id)?;
        let latest = self.latest.entry(page.to_owned()).or_default();
        if number <= *latest {
            return Err(EXPIRED.into());
        }
        *latest = number;
        Ok(())
    }

    fn end(&mut self, id: Option<&str>) {
        if let Some(id) = id {
            let _ = self.remember(id);
        }
        if self
            .active
            .as_ref()
            .is_some_and(|task| id.is_none_or(|id| task.id == id))
        {
            self.active = None;
        }
    }
}

pub(super) fn active(core: &Control) -> bool {
    core.classroom.lock().unwrap().active.is_some()
}

pub(super) fn end(core: &Control, id: Option<&str>) {
    if id.is_none() { pet_route::revoke(core); }
    let mut sessions = core.classroom.lock().unwrap();
    if id.is_none() {
        if let Some(step) = &sessions.pet_step {
            step.send_replace(());
        }
    }
    sessions.end(id);
}

pub(super) fn interrupt_pet_step(core: &Control) -> bool {
    let sessions = core.classroom.lock().unwrap();
    if let Some(step) = &sessions.pet_step {
        step.send_replace(());
        true
    } else {
        false
    }
}

pub(super) fn end_window(core: &Control, lifetime: &watch::Receiver<()>) {
    let owner = core.window.lock().unwrap();
    if owner
        .as_ref()
        .is_some_and(|w| w.subscribe().same_channel(lifetime))
    {
        pet_route::revoke(core);
        core.classroom.lock().unwrap().end(None);
    }
}

pub(super) fn blur_window(core: &Control, lifetime: &watch::Receiver<()>) {
    let owner = core.window.lock().unwrap();
    if owner.as_ref().is_some_and(|w| w.subscribe().same_channel(lifetime)) {
        let mut sessions = core.classroom.lock().unwrap();
        if sessions.active.as_ref().is_some_and(|task| task.pet_route.is_none()) {
            sessions.end(None);
        }
    }
}

pub(super) fn end_pet_route(core: &Control, id: &str) {
    let mut sessions = core.classroom.lock().unwrap();
    if sessions.active.as_ref().and_then(|t| t.pet_route.as_ref()).is_some_and(|g| g.id == id) {
        sessions.end(None);
    }
}

fn foreground(window: &WebviewWindow) -> bool {
    window.is_focused().unwrap_or(false) && window.is_visible().unwrap_or(false)
}

pub(super) fn begin(
    window: &WebviewWindow,
    core: &Control,
    id: String,
    connection: String,
    capture: Option<u64>,
    voice: Option<u64>,
    pulse_profile: Option<Profile>,
    lifetime: &watch::Receiver<()>,
    pet_route_id: Option<&str>,
) -> Result<Snapshot, String> {
    task_number(&id)?;
    if capture.is_some() != voice.is_some() || (pet_route_id.is_some() && capture.is_some())
        || (pet_route_id.is_none() && !foreground(window)) {
        return Err("请保持控制窗口在前台，用当前控制会话开始课堂任务。".into());
    }
    let bluetooth = core
        .bluetooth
        .try_lock()
        .map_err(|_| "请先等机器人停稳。")?;
    let snapshot = bluetooth.snapshot();
    if !bluetooth.owned_by(lifetime)
        || snapshot.connection_id.as_deref() != Some(&connection)
        || snapshot.moving
        || snapshot.teach_recording
        || (pet_route_id.is_some() && snapshot.gait_confirmed != Some(true))
        || snapshot.locomotion_mode != Some(LocomotionMode::Walk)
    {
        return Err("请先连接机器人，进入行走模式并等它站稳。".into());
    }
    // No synchronous Tauri window query while the classroom mutex is held:
    // the event loop can itself be delivering a blur that revokes this task.
    let (voice_session, route_voice) = match (capture, voice) {
        (Some(capture), Some(voice)) => {
            let (session, route_only) =
                remote_input::claim_voice(window, core, capture, voice, remote_input::VoiceScope::ForegroundRoute)?;
            (Some(session), route_only.then_some(voice))
        }
        _ => (None, None),
    };
    let pet_route = if let Some(route) = pet_route_id {
        remote_input::verify_pet_step_idle(core)?;
        Some(pet_route::claim(window.app_handle(), core, route, &connection, &id)?)
    } else { None };
    let window_owner = core.window.lock().unwrap();
    if !window_owner
        .as_ref()
        .is_some_and(|w| w.subscribe().same_channel(lifetime))
    {
        return Err(EXPIRED.into());
    }
    let mut sessions = core.classroom.lock().unwrap();
    if sessions.active.is_some()
        || sessions.pet_step.is_some()
        || (pet_route.is_none() && remote_input::current_capture(core) != capture)
    {
        return Err("请先结束当前任务或方向键遥控。".into());
    }
    sessions.remember(&id)?;
    if let Some(route) = &pet_route { pet_route::active(core, &route.id, &id)?; }
    sessions.active = Some(Task {
        id,
        pulse: Pulse::for_profile(pulse_profile),
        connection,
        capture,
        voice_session,
        route_voice,
        pet_route,
        owner: watch::channel(()).0,
        sequence: 0,
    });
    Ok(snapshot)
}

async fn write(
    bluetooth: &mut Bluetooth,
    app: &AppHandle,
    lifetime: &watch::Receiver<()>,
    capture: Option<u64>,
    voice_session: Option<watch::Receiver<bool>>,
    command: Command,
    verify: impl Fn() -> Result<(), String>,
) -> Result<Snapshot, String> {
    bluetooth
        .request(
            app,
            Request::Send {
                command,
                connection_id: None,
                remote_capture_id: capture,
                voice_id: None,
            },
            lifetime.clone(),
            lifetime.clone(),
            voice_session,
            verify,
        )
        .await
}

pub(super) async fn stop(
    window: &WebviewWindow,
    core: &Control,
    lifetime: watch::Receiver<()>,
    id: &str,
    sequence: u32,
) -> Result<Snapshot, String> {
    // Interrupt an in-flight GATT operation without first taking its BLE lock.
    let accepted = core.classroom.lock().unwrap().interrupt(id, sequence);
    let mut bluetooth = core.bluetooth.lock().await;
    let snapshot = bluetooth.snapshot();
    let matches = accepted
        && bluetooth.owned_by(&lifetime)
        && core
            .classroom
            .lock()
            .unwrap()
            .active
            .as_ref()
            .is_some_and(|t| {
                t.id == id
                    && sequence == t.sequence
                    && snapshot.connection_id.as_ref() == Some(&t.connection)
            });
    if !matches {
        // Native focus loss can revoke a settled task before its renderer receives
        // blur. Return the idle snapshot without touching another task. The
        // renderer verifies the connection; an explicit chat Stop has its own write.
        if !snapshot.moving
            && bluetooth.owned_by(&lifetime)
            && core.classroom.lock().unwrap().active.is_none()
        {
            return Ok(snapshot);
        }
        return Err("原课堂会话或机器人连接已改变，未能确认停步。".into());
    }
    write(
        &mut bluetooth,
        window.app_handle(),
        &lifetime,
        None,
        None,
        Command::STOP,
        || Ok(()),
    )
    .await
}

// A single physical pulse can require several joystick keepalives. Use the
// original write time for both the refresh slots and hard deadline. A slow
// BLE acknowledgement skips missed slots; it never creates a queue of writes.
pub(super) struct PulseClock {
    pulse: Pulse,
    started: watch::Sender<Option<Instant>>,
}

impl PulseClock {
    fn new(pulse: Pulse) -> Self {
        Self {
            pulse,
            started: watch::channel(None).0,
        }
    }

    fn before_write(&self) -> Result<(), String> {
        let now = Instant::now();
        let at = *self.started.borrow();
        match at {
            Some(at) if now >= at + self.pulse.duration => Err("本次点动已到时限。".into()),
            Some(_) => Ok(()),
            None => {
                self.started.send_replace(Some(now));
                Ok(())
            }
        }
    }

    async fn wait_for_refresh(&self) -> Result<bool, String> {
        let at = (*self.started.borrow()).ok_or(EXPIRED)?;
        let slot = at.elapsed().as_millis() as u64 / REFRESH_MS + 1;
        let next = at + Duration::from_millis(slot * REFRESH_MS);
        if !self.pulse.repeat || next >= at + self.pulse.duration {
            return Ok(false);
        }
        sleep_until(next).await;
        Ok(Instant::now() < at + self.pulse.duration)
    }

    pub(super) async fn run(&self, frames: impl Future<Output = Result<(), String>>) -> Result<(), String> {
        let mut started = self.started.subscribe();
        let deadline = async {
            let at = (*started
                .wait_for(Option::is_some)
                .await
                .map_err(|_| EXPIRED)?)
            .ok_or(EXPIRED)?;
            sleep_until(at + self.pulse.duration).await;
            Ok::<(), String>(())
        };
        tokio::pin!(deadline);
        tokio::select! {
            biased;
            result = frames => { result?; deadline.await }
            result = &mut deadline => { result?; Err("移动写入超时，已请求停止。".into()) }
        }
    }

    pub(super) fn for_program() -> Self {
        Self::new(Pulse {
            axis: Command::REMOTE_AXIS_MAX,
            duration: Duration::from_millis(400),
            repeat: true,
        })
    }

    // Only the first frame may acquire motion ownership. Later frames refresh it.
    pub(super) async fn next_program_frame(&self) -> Result<Option<(i8, bool)>, String> {
        let refreshing = self.started.borrow().is_some();
        if refreshing && !self.wait_for_refresh().await? {
            return Ok(None);
        }
        self.before_write()?;
        Ok(Some((self.pulse.axis, refreshing)))
    }
}

pub(super) async fn step(
    window: &WebviewWindow,
    core: &Arc<Control>,
    lifetime: watch::Receiver<()>,
    id: String,
    sequence: u32,
    action: Action,
    pet_route_id: Option<&str>,
) -> Result<Snapshot, String> {
    let mut bluetooth = core
        .bluetooth
        .try_lock()
        .map_err(|_| "蓝牙操作尚未结束。")?;
    let (owner, capture, voice_session, route_voice, pet_route, command, settings) = {
        let mut sessions = core.classroom.lock().unwrap();
        let task = sessions
            .active
            .as_mut()
            .filter(|t| t.id == id)
            .ok_or(EXPIRED)?;
        let command = action.command(task.pulse.axis);
        let snapshot = bluetooth.snapshot();
        if !bluetooth.owned_by(&lifetime)
            || !pet_route::permits_step(task.pet_route.as_ref().map(|g| g.id.as_str()),
                pet_route_id, sequence, action, snapshot.gait_confirmed)
            || task.pet_route.as_ref().and_then(|grant| grant.forward_steps)
                .is_some_and(|count| u64::from(sequence) > count || !matches!(action, Action::Forward))
            || task.sequence.checked_add(1) != Some(sequence)
            || snapshot.connection_id.as_deref() != Some(&task.connection)
            || snapshot.moving
            || snapshot.teach_recording
            || (task.route_voice.is_some()
                && !matches!(action, Action::Forward | Action::Left | Action::Right))
            || (command.motion_active() == Some(true)
                && snapshot.locomotion_mode != Some(LocomotionMode::Walk))
        {
            return Err(EXPIRED.into());
        }
        task.sequence = sequence;
        (
            task.owner.subscribe(),
            task.capture,
            task.voice_session.clone(),
            task.route_voice,
            task.pet_route.clone(),
            command,
            task.pulse,
        )
    };
    let verify = || {
        if !matches!(owner.has_changed(), Ok(false))
            || (pet_route.is_none() && !foreground(window))
            || voice_session
                .as_ref()
                .is_some_and(|s| *s.borrow() || s.has_changed().is_err())
        {
            return Err(EXPIRED.into());
        }
        if let Some(grant) = &pet_route {
            pet_route::active(core, &grant.id, &id)?;
            grant.verify(window.app_handle())?;
            grant.verify_camera(core)?;
            remote_input::verify_pet_step_idle(core)?;
        } else if let Some(capture) = capture {
            if let Some(voice_id) = route_voice {
                remote_input::verify_route_voice(window, core, capture, voice_id)?;
            } else {
                remote_input::verify_voice_idle(window, core, capture)?;
            }
        } else if remote_input::current_capture(core).is_some() {
            return Err(EXPIRED.into());
        }
        Ok(())
    };
    verify()?;
    let mut cancelled = owner.clone();
    let guard = async {
        loop {
            tokio::select! {
                _ = cancelled.changed() => break,
                _ = tokio::time::sleep(Duration::from_millis(40)) => {
                    if verify().is_err() { break; }
                }
            }
        }
    };
    if command.motion_active() != Some(true) {
        // Keep the originating capture's posture ownership across a greeting.
        // Speech does not select a new gait and needs no posture-status query.
        let posture = if matches!(command, Command::Wave | Command::Handshake) {
            voice_session.clone()
        } else {
            None
        };
        let sound = command.action_sound();
        let result = tokio::select! {
            biased;
            _ = guard => Err(EXPIRED.into()),
            result = write(&mut bluetooth, window.app_handle(), &lifetime, capture, posture, command, verify) => result,
        };
        return super::box_link::audio::finish_action(window.app_handle(), core, sound, result);
    }
    run_pulse(
        &mut bluetooth,
        window.app_handle(),
        &lifetime,
        capture,
        command,
        settings,
        |_| verify(),
        guard,
    )
    .await
}

pub(super) async fn conversation_pulse(
    bluetooth: &mut Bluetooth,
    app: &AppHandle,
    link: &BumiLink,
    action: Action,
    verify: impl Fn() -> Result<(), String>,
    guard: impl Future<Output = ()>,
) -> Result<(), String> {
    // Small, fixed limits. The slider affects frequency, never motor speed.
    let pulse = Pulse::for_conversation(action)?;
    run_pulse(bluetooth, app, &link.window, None, action.command(pulse.axis), pulse,
        |_| verify(), guard).await.map(|_| ())
}

async fn run_pulse(
    bluetooth: &mut Bluetooth,
    app: &AppHandle,
    lifetime: &watch::Receiver<()>,
    capture: Option<u64>,
    command: Command,
    settings: Pulse,
    verify: impl Fn(bool) -> Result<(), String>,
    guard: impl Future<Output = ()>,
) -> Result<Snapshot, String> {
    let clock = PulseClock::new(settings);
    let movement = async {
        loop {
            write(
                bluetooth,
                app,
                lifetime,
                capture,
                None,
                command.clone(),
                || {
                    verify(clock.started.borrow().is_none())?;
                    clock.before_write()
                },
            )
            .await?;
            if !clock.wait_for_refresh().await? {
                return Ok(());
            }
        }
    };
    let result = tokio::select! {
        biased;
        _ = guard => Err(EXPIRED.into()),
        result = clock.run(movement) => result,
    };
    // Even a timeout or cancellation can mean the motor received the command.
    let stopped = write(bluetooth, app, lifetime, None, None, Command::STOP, || {
        Ok(())
    })
    .await
    .map_err(|e| format!("停止指令未确认，请现场确认机器人已停稳。{e}"))?;
    result?;
    Ok(stopped)
}

pub(super) async fn pet_forward_step(app: &AppHandle, core: &Control, context: &str) -> Result<(), String> {
    let link = live_bumi_link().ok_or("请先连接 Bumi 机器人。")?;
    forward_step(app, core, &link, None, Some(context)).await
}

pub(super) async fn remote_forward_step(
    app: &AppHandle,
    core: &Control,
    link: &BumiLink,
    turn: &remote_input::BackgroundStep,
) -> Result<(), String> {
    forward_step(app, core, link, Some(turn), None).await
}

async fn forward_step(
    app: &AppHandle,
    core: &Control,
    link: &BumiLink,
    turn: Option<&remote_input::BackgroundStep>,
    context: Option<&str>,
) -> Result<(), String> {
    super::super::membership::require(app)?;
    if core.conversation.interrupt() {
        drop(core.bluetooth.lock().await);
    }
    let mut bluetooth = core
        .bluetooth
        .try_lock()
        .map_err(|_| "请先等机器人停稳，再发送单步口令。")?;
    let snapshot = bluetooth.snapshot();
    if !bluetooth.owned_by(&link.window)
        || snapshot.connection_id.as_deref() != Some(&link.id)
        || snapshot.moving
        || snapshot.teach_recording
    {
        return Err("请确认 Bumi 仍已连接并停稳，且已结束示教录制。".into());
    }
    let mode = match snapshot.locomotion_mode {
        Some(LocomotionMode::Walk) => LocomotionMode::Walk,
        Some(LocomotionMode::Run) if turn.is_some() => LocomotionMode::Run,
        _ => return Err("请先让 Bumi 进入行走步态，再发送单步口令。".into()),
    };
    let owner = {
        let mut sessions = core.classroom.lock().unwrap();
        if sessions.active.is_some() || sessions.pet_step.is_some() {
            return Err("请等上一个 Bumi 任务结束，再发送单步口令。".into());
        }
        let (stop, owner) = watch::channel(());
        sessions.pet_step = Some(stop);
        owner
    };
    let verify = || {
        super::super::membership::require(app)?;
        if !matches!(owner.has_changed(), Ok(false)) || !link.is_live() {
            return Err("本次单步已取消或 Bumi 连接已改变。".into());
        }
        if let Some(turn) = turn {
            return turn.verify(core, link);
        }
        pet_route::verify_pet_context(app, context.ok_or("桌宠对话已切换。")?)?;
        remote_input::verify_pet_step_idle(core)
    };
    let mut cancelled = owner.clone();
    let guard = async {
        loop {
            tokio::select! {
                _ = cancelled.changed() => break,
                _ = tokio::time::sleep(Duration::from_millis(40)) => {
                    if verify().is_err() { break; }
                }
            }
        }
    };
    let result = async {
        verify()?;
        if snapshot.gait_confirmed != Some(true) {
            let status = write(
                &mut bluetooth,
                app,
                &link.window,
                None,
                None,
                Command::Status,
                verify,
            )
            .await
            .map_err(|_| "未收到 Bumi 的步态确认，请确认机器人已进入行走模式。")?;
            if status.gait_confirmed != Some(true)
                || status.locomotion_mode != Some(mode)
            {
                return Err("Bumi 尚未确认行走步态，请确认机器人已进入行走模式。".into());
            }
        }
        verify()?;
        let pulse = Pulse::for_single_step(mode);
        run_pulse(
            &mut bluetooth,
            app,
            &link.window,
            turn.map(|remote| remote.capture),
            Action::Forward.command(pulse.axis),
            pulse,
            |first_write| {
                verify()?;
                if first_write {
                    if let Some(turn) = turn {
                        turn.verify_fresh()?;
                    }
                }
                Ok(())
            },
            guard,
        )
        .await
        .map(|_| ())
    }
    .await;
    core.classroom.lock().unwrap().pet_step.take();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pet_and_background_forward_refresh_a_single_bounded_pulse() {
        for (mode, axis, duration) in [
            (LocomotionMode::Walk, 64, 800),
            (LocomotionMode::Run, 40, 400),
        ] {
            let pulse = Pulse::for_single_step(mode);
            assert!(matches!(
                Action::Forward.command(pulse.axis),
                Command::Move { vx, vyaw: 0, vy: 0 } if vx == axis
            ));
            let clock = PulseClock::new(pulse);
            let start = Instant::now();
            let mut writes = Vec::new();
            clock
                .run(async {
                    loop {
                        clock.before_write()?;
                        writes.push(start.elapsed().as_millis());
                        if !clock.wait_for_refresh().await? {
                            return Ok(());
                        }
                    }
                })
                .await
                .unwrap();
            assert_eq!(writes, (0..duration).step_by(100).collect::<Vec<_>>());
            assert_eq!(start.elapsed().as_millis(), duration);
        }
    }

    #[test]
    fn a_pet_step_can_be_interrupted_without_a_camera_control_window() {
        let core = Control::default();
        let (stop, owner) = watch::channel(());
        core.classroom.lock().unwrap().pet_step = Some(stop);
        assert!(matches!(owner.has_changed(), Ok(false)));
        assert!(interrupt_pet_step(&core));
        assert!(matches!(owner.has_changed(), Ok(true)));
    }

    #[test]
    fn calibrated_pulses_are_single_axis_and_greetings_use_existing_commands() {
        for (action, expected) in [
            (Action::Forward, (40, 0)),
            (Action::Backward, (-40, 0)),
            (Action::Left, (0, 40)),
            (Action::Right, (0, -40)),
        ] {
            assert!(
                matches!(action.command(40), Command::Move { vx, vyaw, vy: 0 } if (vx, vyaw) == expected)
            );
        }
        assert!(
            matches!(Action::AskDoorOrLectern.command(40), Command::Speak { text } if text == "靠门的那位，还是靠讲台的那位？")
        );
        assert!(
            matches!(Action::AskWhich.command(40), Command::Speak { text } if text == "您指的是哪一位？")
        );
        assert!(matches!(Action::Greet.command(40), Command::Speak { text } if text == "你好呀！"));
    }

    #[test]
    fn late_begin_and_duplicate_ids_cannot_reclaim_the_robot() {
        let mut sessions = Sessions::default();
        sessions.end(Some("page1-4"));
        for id in ["page1-1", "page1-4", "page1-04", "page1-+6"] {
            assert!(sessions.remember(id).is_err());
        }
        sessions.remember("page1-5").unwrap();
        sessions.end(Some("page1-3"));
        assert!(sessions.remember("page1-5").is_err());
        sessions.remember("page2-1").unwrap();
    }

    #[test]
    fn a_stop_invalidates_pending_pulses_and_never_cancels_a_newer_owner() {
        let (owner, active) = watch::channel(());
        let mut sessions = Sessions {
            active: Some(Task {
                id: "lesson-2".into(),
                pulse: Pulse::for_profile(None),
                sequence: 1,
                connection: "robot-2".into(),
                capture: None,
                voice_session: None,
                route_voice: None,
                pet_route: None,
                owner,
            }),
            ..Sessions::default()
        };
        assert!(!sessions.interrupt("lesson-1", 10));
        assert!(!sessions.interrupt("lesson-2", 0));
        sessions.end(Some("lesson-1"));
        assert!(!active.has_changed().unwrap());
        assert!(sessions.interrupt("lesson-2", 3));
        assert!(active.has_changed().unwrap());
        let task = sessions.active.as_ref().unwrap();
        assert_eq!(task.sequence.checked_add(1), Some(4));
        let next = task.owner.subscribe();
        assert!(!next.has_changed().unwrap());
        sessions.end(Some("lesson-2"));
        assert!(next.has_changed().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn program_blocks_acquire_once_each_and_refresh_until_400_ms() {
        for _ in 0..4 {
            let clock = PulseClock::for_program();
            let start = Instant::now();
            let mut frames = Vec::new();
            clock
                .run(async {
                    while let Some((axis, refreshing)) = clock.next_program_frame().await? {
                        assert_eq!(axis, Command::REMOTE_AXIS_MAX);
                        frames.push((start.elapsed().as_millis(), refreshing));
                    }
                    Ok(())
                })
                .await
                .unwrap();
            assert_eq!(frames, [(0, false), (100, true), (200, true), (300, true)]);
            assert_eq!(start.elapsed(), Duration::from_millis(400));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn conversation_turn_uses_gentle_pulses_in_both_directions_without_extending_steps() {
        for (action, expected, millis, writes) in [
            (Action::Left, (0, 40), 400, &[0, 100, 200, 300][..]),
            (Action::Right, (0, -40), 400, &[0, 100, 200, 300][..]),
            (Action::Forward, (30, 0), 200, &[0, 100][..]),
            (Action::Backward, (-30, 0), 200, &[0, 100][..]),
        ] {
            let pulse = Pulse::for_conversation(action).unwrap();
            assert!(matches!(action.command(pulse.axis), Command::Move { vx, vyaw, vy: 0 }
                if (vx, vyaw) == expected));
            let cmd = action.command(pulse.axis);
            let ble = crate::app::bumi::protocol::frame(cmd.clone()).unwrap();
            assert_eq!(&ble[3..7], &[0x13, expected.0 as u8, expected.1 as u8, 0]);
            let tcp = crate::app::bumi::wifi_protocol::command_to_tcp_json(&cmd).unwrap();
            assert_eq!(tcp["cmd"], "move");
            assert_eq!(tcp["data"]["vy"], 0.0);
            for (name, axis) in [("vx", expected.0), ("vyaw", expected.1)] {
                assert_eq!((tcp["data"][name].as_f64().unwrap() * 127.0).round() as i8, axis);
            }
            let start = Instant::now();
            let clock = PulseClock::new(pulse);
            let mut times = Vec::new();
            clock.run(async {
                loop {
                    clock.before_write()?;
                    times.push(start.elapsed().as_millis());
                    if !clock.wait_for_refresh().await? {
                        return Ok(());
                    }
                }
            }).await.unwrap();
            assert_eq!(times, writes);
            assert_eq!(start.elapsed(), Duration::from_millis(millis));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn one_native_pulse_refreshes_on_schedule_without_extending_the_deadline() {
        for (profile, axis, millis, count) in [
            (None, 40, 400, 1),
            (Some(Profile::Gentle), 40, 400, 4),
            (Some(Profile::Standard), 64, 800, 8),
            (Some(Profile::Strong), 80, 1000, 10),
        ] {
            let pulse = Pulse::for_profile(profile);
            let start = Instant::now();
            let clock = PulseClock::new(pulse);
            let mut writes = Vec::new();
            clock
                .run(async {
                    loop {
                        clock.before_write()?;
                        writes.push(start.elapsed().as_millis());
                        if !clock.wait_for_refresh().await? {
                            return Ok(());
                        }
                    }
                })
                .await
                .unwrap();
            assert_eq!(pulse.axis, axis);
            assert_eq!(start.elapsed(), Duration::from_millis(millis));
            assert_eq!(writes, (0..count).map(|i| i * 100).collect::<Vec<_>>());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_transport_skips_refresh_slots() {
        let pulse = Pulse::for_profile(Some(Profile::Standard));
        let start = Instant::now();
        let clock = PulseClock::new(pulse);
        let mut sends = Vec::new();
        clock
            .run(async {
                loop {
                    clock.before_write()?;
                    sends.push(start.elapsed().as_millis());
                    tokio::time::sleep(Duration::from_millis(140)).await;
                    if !clock.wait_for_refresh().await? {
                        return Ok(());
                    }
                }
            })
            .await
            .unwrap();
        assert_eq!(sends, [0, 200, 400, 600]);
        assert_eq!(start.elapsed(), pulse.duration);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_refresh_after_an_acknowledged_frame_expires_at_the_original_deadline() {
        let clock = PulseClock::new(Pulse::for_profile(Some(Profile::Standard)));
        let start = Instant::now();
        let mut writes = 0;
        let result = clock
            .run(async {
                clock.before_write()?;
                writes += 1;
                assert!(clock.wait_for_refresh().await?);
                clock.before_write()?;
                writes += 1;
                std::future::pending().await
            })
            .await;
        assert!(result.is_err());
        assert_eq!(writes, 2);
        assert_eq!(start.elapsed(), Duration::from_millis(800));
    }

    #[test]
    fn begin_rejects_an_unknown_requested_profile() {
        let mut begin = serde_json::json!({
            "operation": "beginClassroom", "taskId": "page-1", "connectionId": "test"
        });
        assert!(matches!(
            serde_json::from_value::<Request>(begin.clone()),
            Ok(Request::BeginClassroom {
                pulse_profile: None,
                ..
            })
        ));
        begin["pulseProfile"] = "strong".into();
        assert!(matches!(
            serde_json::from_value::<Request>(begin.clone()),
            Ok(Request::BeginClassroom {
                pulse_profile: Some(Profile::Strong),
                ..
            })
        ));
        begin["pulseProfile"] = "unsupported".into();
        assert!(serde_json::from_value::<Request>(begin).is_err());
    }

    #[tokio::test]
    async fn a_stalled_write_cannot_extend_the_native_pulse_deadline() {
        for profile in [None, Some(Profile::Standard)] {
            let pulse = Pulse::for_profile(profile);
            let clock = PulseClock::new(pulse);
            clock
                .started
                .send_replace(Some(Instant::now() - pulse.duration));
            assert!(clock.run(std::future::pending()).await.is_err());
            assert!(clock.before_write().is_err());
        }
    }
}
