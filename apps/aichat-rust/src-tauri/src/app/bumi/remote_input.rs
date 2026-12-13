#[cfg(any(target_os = "macos", windows))]
use super::simulator_menu::present_robot_menu;
#[cfg(any(target_os = "macos", windows))]
use super::{bluetooth::RemoteWrite, Command, RemoteDirection};
use super::{trusted_page, Control};
use serde::Serialize;
use std::sync::Arc;
#[cfg(any(target_os = "macos", windows))]
use tauri::{ipc::Channel, AppHandle, Manager};
use tauri::{ipc::JavaScriptChannelId, Webview, WebviewWindow};

#[cfg(any(target_os = "macos", windows))]
use crate::remote_voice::buttons::directions::{
    active_bumi_connection, live_bumi_link, owns_background_remote, BumiConnection, BumiLink,
    DirectionReader, Directions, Motion, StrafePulse,
};
#[cfg(any(target_os = "macos", windows))]
use crate::remote_voice::{BumiDelivery, VoiceTarget};
#[cfg(any(target_os = "macos", windows))]
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
#[cfg(any(target_os = "macos", windows))]
use tokio::sync::watch;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DirectionEvent {
    keys: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    strafe: Option<bool>,
    #[cfg(any(target_os = "macos", windows))]
    #[serde(skip_serializing_if = "Option::is_none")]
    motion: Option<Option<Motion>>,
    #[cfg(any(target_os = "macos", windows))]
    #[serde(skip_serializing_if = "Option::is_none")]
    menu_index: Option<Option<usize>>,
    #[cfg(any(target_os = "macos", windows))]
    #[serde(skip_serializing_if = "Option::is_none")]
    menu_teach_actions: Option<Vec<super::TeachAction>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    parallel_robot: bool,
    /// A paired classroom consumes successful GATT writes via its read-only twin.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    follows_command_pose: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    native_stopped: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    menu_stopped: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    native_confirm: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    strafe_report: Option<String>,
    sampled_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_unavailable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    voice_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    voice_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    voice_id: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    voice_step: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    voice_route: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    voice_forward_step: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    voice_posture: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    voice_dictation: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    voice_stop: bool,
}

#[cfg(any(target_os = "macos", windows))]
const STALE: Duration = Duration::from_millis(500);

#[cfg(any(target_os = "macos", windows))]
const MOTION_REFRESH: Duration = Duration::from_millis(100);

#[cfg(any(target_os = "macos", windows))]
struct NativeMotion {
    direction: Motion,
    axis: i8,
    pulse: Option<StrafePulse>,
    revision: u64,
    next_write: Option<Instant>,
    wrote: bool,
    first_write: Option<Instant>,
    frames: u32,
    blocked: Option<&'static str>,
    zero_written: Option<Instant>,
}

#[cfg(any(target_os = "macos", windows))]
impl NativeMotion {
    fn new(
        direction: Motion,
        axis: i8,
        pulse: Option<StrafePulse>,
        revision: u64,
        now: Instant,
    ) -> Self {
        Self {
            direction,
            axis,
            pulse,
            revision,
            next_write: Some(now),
            wrote: false,
            first_write: None,
            frames: 0,
            blocked: None,
            zero_written: None,
        }
    }

    fn written(&mut self, now: Instant) {
        self.wrote = true;
        if self.pulse.is_some() {
            self.first_write.get_or_insert(now);
            self.frames += 1;
        }
    }

    fn busy(&mut self, now: Instant, native_motion: bool) {
        if self.pulse.is_some() && (self.wrote || !native_motion) {
            // No write was submitted. Recheck this same live pulse and its
            // owner after brief contention instead of dropping a whole refresh.
            self.next_write = Some(now + Duration::from_millis(10));
        } else if !self.wrote && native_motion {
            self.next_write = None;
        }
        self.blocked = Some("蓝牙正在处理其他操作");
    }

    fn strafe_report(&self) -> Option<String> {
        let pulse = self.pulse?;
        let side = if pulse.motion == Motion::StrafeLeft {
            "左"
        } else {
            "右"
        };
        let Some(first) = self.first_write else {
            return Some(format!(
                "{side}双击已识别 · 侧移帧 0 条 · {}",
                self.blocked.unwrap_or("点动结束前未写出侧移指令")
            ));
        };
        let stop = match self.zero_written {
            Some(zero) => format!("首帧至零速 {} 毫秒", zero.duration_since(first).as_millis()),
            None => "本次点动未确认零速写入".into(),
        };
        Some(format!("{side}双击 · 侧移帧 {} 条 · {stop}", self.frames))
    }

    fn matches(&self, state: &Directions, now: Instant) -> bool {
        if let Some(pulse) = self.pulse {
            state.strafe_pulse(now) == Some(pulse)
        } else {
            state.revision == self.revision && state.motion_at(now) == Some(self.direction)
        }
    }

    fn due(&mut self, now: Instant) -> bool {
        if !self.next_write.is_some_and(|at| now >= at) {
            return false;
        }
        self.next_write = Some(now + MOTION_REFRESH);
        true
    }
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
struct MotionDelivery {
    direction: Option<Motion>,
    strafe: Option<StrafePulse>,
    issued: bool,
}

#[cfg(any(target_os = "macos", windows))]
impl MotionDelivery {
    fn end_if_changed(
        &mut self,
        direction: Option<Motion>,
        strafe: Option<StrafePulse>,
    ) -> (bool, bool) {
        if (self.direction, self.strafe) == (direction, strafe) {
            return (false, false);
        }
        self.strafe = None;
        (
            self.direction.take().is_some(),
            std::mem::take(&mut self.issued),
        )
    }
}

#[cfg(any(target_os = "macos", windows, test))]
#[derive(Default)]
struct VoiceTurn {
    revision: u64,
    state: VoiceState,
    scope: VoiceScope,
}

#[cfg(any(target_os = "macos", windows, test))]
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum VoiceScope {
    #[default]
    Legacy,
    ForegroundRoute,
    ForegroundForward,
    ForegroundPosture(std::mem::Discriminant<super::Command>),
    BackgroundForward,
    BackgroundDestination,
}

#[cfg(any(target_os = "macos", windows, test))]
pub(super) fn posture_scope(command: &super::Command) -> VoiceScope {
    VoiceScope::ForegroundPosture(std::mem::discriminant(command))
}

#[cfg(any(target_os = "macos", windows, test))]
fn voice_scope(
    foreground: bool,
    background: bool,
    classroom_armed: bool,
    robot_commands: bool,
) -> Option<VoiceScope> {
    if classroom_armed && foreground {
        Some(VoiceScope::ForegroundRoute)
    } else if robot_commands || (classroom_armed && background) {
        Some(VoiceScope::Legacy)
    } else {
        None
    }
}

#[cfg(any(target_os = "macos", windows, test))]
#[derive(Default, PartialEq)]
enum VoiceState {
    #[default]
    Recording,
    Delivered,
    Consumed,
    Rejected,
}

#[cfg(any(target_os = "macos", windows, test))]
impl VoiceTurn {
    fn classify_foreground(&mut self, text: &str, message: &mut DirectionEvent) {
        use super::Command;
        use crate::remote_voice::bumi_speech::{is_forward_step, is_motion_instruction, is_stop, normalized_command};
        let phrase = normalized_command(text);
        let posture = match phrase.strip_suffix('吧').unwrap_or(phrase) {
            "挥手" => Some(Command::Wave),
            "握手" | "握个手" => Some(Command::Handshake),
            "欢呼" => Some(Command::Cheer),
            "跳舞" | "跳个舞" | "跳支舞" | "跳一支舞" => Some(Command::Dance),
            "进入行走模式" => Some(Command::Walk),
            "进入全身行走模式" => Some(Command::Run),
            _ => None,
        };
        if is_forward_step(text) {
            self.scope = VoiceScope::ForegroundForward;
            message.voice_forward_step = true;
        } else if is_stop(text) {
            // Stop only cancels. A stop transcript cannot authorize another action.
            self.state = VoiceState::Rejected;
            message.voice_stop = true;
        } else if let Some(command) = posture {
            self.scope = posture_scope(&command);
            message.voice_posture = true;
        } else if is_motion_instruction(text) {
            message.voice_route = true;
        } else {
            self.state = VoiceState::Rejected;
            message.voice_dictation = true;
        }
    }

    fn begin(&mut self, scoped: bool) -> Option<u64> {
        self.revision = self.revision.checked_add(1)?;
        self.state = VoiceState::Recording;
        self.scope = if scoped { VoiceScope::ForegroundRoute } else { VoiceScope::Legacy };
        Some(self.revision)
    }

    fn publish(&mut self, revision: u64) -> bool {
        if self.revision != revision || self.state != VoiceState::Recording {
            return false;
        }
        self.state = VoiceState::Delivered;
        true
    }

    fn consume(&mut self, revision: u64) -> bool {
        if self.revision != revision || self.state != VoiceState::Delivered {
            return false;
        }
        self.state = VoiceState::Consumed;
        true
    }

    fn allows(&self, requested: VoiceScope, foreground_armed: bool) -> bool {
        self.scope == VoiceScope::Legacy || (self.scope == requested && foreground_armed)
    }

    fn take_background_forward(&mut self, revision: u64, background_at_press: bool, text: &str) -> bool {
        if !background_at_press || self.scope != VoiceScope::Legacy
            || !crate::remote_voice::bumi_speech::is_forward_step(text) || !self.consume(revision)
        {
            return false;
        }
        self.scope = VoiceScope::BackgroundForward;
        true
    }

    fn current_action(&self, revision: u64) -> bool {
        self.revision == revision && self.state == VoiceState::Consumed
    }
}

#[cfg(any(target_os = "macos", windows))]
struct Capture {
    id: u64,
    drive: bool,
    classroom_keys: bool,
    native_strafe: bool,
    native_motion: bool,
    manual_axis: i8,
    background: bool,
    link: Option<BumiLink>,
    voice_channel: Option<Channel<DirectionEvent>>,
    voice_step_armed_at: Option<Instant>,
    voice_turn: VoiceTurn,
    armed_at: Instant,
    window: watch::Receiver<()>,
    cancel: watch::Sender<bool>,
    reader: Option<Arc<DirectionReader>>,
    last_sample: Instant,
    delivered_revision: u64,
    motion: MotionDelivery,
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
pub(super) struct Sessions {
    active: Option<Capture>,
    simulator: Option<Capture>,
}

#[cfg(any(target_os = "macos", windows))]
impl Sessions {
    fn slot(&mut self, simulation: bool) -> &mut Option<Capture> {
        if simulation {
            &mut self.simulator
        } else {
            &mut self.active
        }
    }

    #[cfg(windows)]
    pub(super) fn teacher_owns(&self, capture_id: u64, link: &BumiLink) -> bool {
        self.active.as_ref().is_some_and(|capture| {
            capture.id == capture_id
                && capture.drive
                && capture.classroom_keys
                && !*capture.cancel.borrow()
                && capture.link.as_ref().is_some_and(|owner| owner.id == link.id)
        })
    }

    #[cfg(windows)]
    pub(super) fn interrupt_teacher(&mut self, link: &BumiLink) -> Option<u64> {
        let active = self.active.as_mut()?;
        if active.link.as_ref()?.id != link.id {
            return None;
        }
        active.voice_turn.state = VoiceState::Rejected;
        active.motion = MotionDelivery::default();
        Some(active.id)
    }

    fn simulator_listening(&self) -> bool {
        self.simulator
            .as_ref()
            .is_some_and(|capture| capture.reader.is_some() && !*capture.cancel.borrow())
    }

    fn voice_capture(
        &mut self,
        id: u64,
        lifetime: &watch::Receiver<()>,
    ) -> Result<&mut Capture, &'static str> {
        self.active
            .as_mut()
            .filter(|capture| {
                capture.id == id
                    && capture.window.same_channel(lifetime)
                    && capture.voice_live()
                    && capture.reader.is_some()
            })
            .ok_or("遥控器尚未就绪。请先连接 Bumi 和小米 RC003。")
    }

    pub(super) fn revoke_foreground(&mut self, lifetime: &watch::Receiver<()>) {
        if let Some(capture) = self
            .active
            .as_mut()
            .filter(|c| c.window.same_channel(lifetime))
        {
            if capture.voice_step_armed_at.is_some() {
                capture.voice_step_armed_at = Some(Instant::now());
            }
            if matches!(capture.voice_turn.scope, VoiceScope::ForegroundForward
                | VoiceScope::ForegroundPosture(_) | VoiceScope::ForegroundRoute) {
                capture.voice_turn.state = VoiceState::Rejected;
            }
            if !capture.background {
                capture.cancel.send_replace(true);
            }
        }
    }

    pub(super) fn revoke_window(&mut self, lifetime: &watch::Receiver<()>) {
        for capture in [&self.active, &self.simulator].into_iter().flatten() {
            if capture.window.same_channel(lifetime) {
                capture.cancel.send_replace(true);
            }
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
async fn wait_for_release(mut stopped: watch::Receiver<bool>) {
    // The sender drops when the capture slot has been released.
    while stopped.changed().await.is_ok() {}
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn current_capture(core: &Control) -> Option<u64> {
    core.remote
        .lock()
        .unwrap()
        .active
        .as_ref()
        .map(|capture| capture.id)
}

#[cfg(any(target_os = "macos", windows))]
fn focused(window: &WebviewWindow) -> bool {
    window.is_focused().unwrap_or(false) && window.is_visible().unwrap_or(false)
}

#[cfg(any(target_os = "macos", windows))]
fn running(window: &WebviewWindow) -> bool {
    !window
        .app_handle()
        .state::<Arc<super::AppCore>>()
        .quitting
        .load(std::sync::atomic::Ordering::Acquire)
}

#[cfg(any(target_os = "macos", windows))]
impl Capture {
    fn voice_live(&self) -> bool {
        self.link.as_ref().is_some_and(BumiLink::is_live)
            && self.voice_channel.is_some()
            && !*self.cancel.borrow()
            && self.window.has_changed().is_ok()
            && self.last_sample.elapsed() < STALE
    }
}

/// A direction reader already enforces a single, connected RC003 and detects a
/// changed HID source. Retain its exact capture, not a window label, across ASR.
#[cfg(any(target_os = "macos", windows))]
pub(in super::super) fn bind_voice(
    app: &AppHandle,
    pressed: Instant,
    source: &str,
    robot_commands: bool,
) -> VoiceTarget {
    let control = app.state::<Arc<Control>>();
    let (classroom_armed, background) = control
        .remote
        .lock()
        .unwrap()
        .active
        .as_ref()
        .map(|capture| (capture.voice_step_armed_at.is_some(), capture.background))
        .unwrap_or_default();
    let foreground = classroom_armed
        && app
            .get_webview_window(super::LABEL)
            .is_some_and(|window| focused(&window));
    let Some(scope) = voice_scope(foreground, background, classroom_armed, robot_commands) else {
        return VoiceTarget::Desktop;
    };
    if scope == VoiceScope::ForegroundRoute {
        return live_bumi_link()
            .and_then(|link| bind_capture_voice(app, &link, pressed, source, scope, robot_commands))
            .map_or(VoiceTarget::Blocked, VoiceTarget::Bumi);
    }
    if let Some(link) = live_bumi_link().filter(|_| background) {
        return bind_capture_voice(app, &link, pressed, source, scope, robot_commands)
            .map_or(VoiceTarget::Blocked, VoiceTarget::Bumi);
    }
    if !robot_commands {
        return VoiceTarget::Desktop;
    }
    match active_bumi_connection() {
        Some(BumiConnection::Bluetooth(link)) => bind_capture_voice(app, &link, pressed, source, scope, robot_commands)
            .map_or(VoiceTarget::Blocked, VoiceTarget::Bumi),
        Some(BumiConnection::Simulator) => VoiceTarget::Blocked,
        None => VoiceTarget::Desktop,
    }
}

#[cfg(any(target_os = "macos", windows))]
fn bind_capture_voice(
    app: &AppHandle,
    link: &BumiLink,
    pressed: Instant,
    source: &str,
    scope: VoiceScope,
    robot_commands: bool,
) -> Option<BumiDelivery> {
    let core = app.state::<Arc<Control>>().inner().clone();
    if !core
        .remote
        .lock()
        .unwrap()
        .active
        .as_ref()
        .is_some_and(Capture::voice_live)
    {
        return None;
    }
    let window = app.get_webview_window(super::LABEL)?;
    if !running(&window) {
        return None;
    }
    let foreground = focused(&window);
    let step = scope == VoiceScope::ForegroundRoute;
    let voice = app.state::<Arc<super::AppCore>>().remote_voice.clone();
    let generation = voice.active_generation()?;
    let (owner, revision, background_at_press, key_revision) = {
        let mut sessions = core.remote.lock().unwrap();
        let capture = sessions.active.as_mut()?;
        if !capture.voice_live()
            || capture
                .link
                .as_ref()
                .is_none_or(|armed| armed.id != link.id)
            || pressed < capture.armed_at
            || capture.reader.is_none()
            || (!foreground && !capture.background)
            || voice_scope(foreground, capture.background, capture.voice_step_armed_at.is_some(), robot_commands)
                != Some(scope)
            || ((step || !robot_commands)
                && capture.voice_step_armed_at.is_none_or(|armed| pressed < armed))
        {
            return None;
        }
        let key_revision = capture.reader.as_ref()?.state().ok()?.revision;
        (capture.cancel.subscribe(), capture.voice_turn.begin(step)?, !foreground && capture.background, key_revision)
    };
    let link = link.clone();
    // Bind delayed destination recognition to the conversation at recording time.
    let pet_context = app.state::<Arc<super::AppCore>>().pet.snapshot()["context"]
        .as_str().map(str::to_owned);
    #[cfg(windows)]
    let source = source.to_owned();
    #[cfg(not(windows))]
    let _ = source;
    Some(Arc::new(move |outcome| {
        const EXPIRED: &str = "本次 Bumi 遥控已结束或已有新的录音，请重新按住语音键。";
        if !running(&window)
            || !window
                .url()
                .is_ok_and(|url| trusted_page(window.label(), &url))
        {
            return Err(EXPIRED.into());
        }
        let foreground = focused(&window);
        let mut sessions = core.remote.lock().unwrap();
        let capture = sessions
            .active
            .as_mut()
            .filter(|capture| {
                (foreground || capture.background)
                    && capture.voice_live()
                    && capture.cancel.subscribe().same_channel(&owner)
                    && (!step || (foreground && capture.voice_step_armed_at.is_some()))
            })
            .ok_or(EXPIRED)?;
        // STOP must still reach the controller while a direction is held.
        let reader = capture.reader.as_ref().ok_or(EXPIRED)?;
        reader.state()?;
        #[cfg(windows)]
        let outcome = if reader.matches_voice_source(&source) {
            outcome
        } else {
            Err("无法确认语音与方向键来自同一只 RC003。请检查所选遥控器，再重新按住语音键。")
        };
        if !capture.voice_turn.publish(revision) {
            return Err(EXPIRED.into());
        }
        if let Ok(text) = outcome {
            let background_route = background_at_press && capture.voice_turn.scope == VoiceScope::Legacy;
            let destination = crate::remote_voice::bumi_speech::addressed_destination(text).filter(|_| background_route);
            let forward_steps = crate::remote_voice::bumi_speech::addressed_forward_steps(text).filter(|_| background_route);
            let forward = capture.voice_turn.take_background_forward(revision, background_at_press, text);
            if forward || ((destination.is_some() || forward_steps.is_some()) && capture.voice_turn.consume(revision)) {
                if !forward { capture.voice_turn.scope = VoiceScope::BackgroundDestination; }
                let token = BackgroundStep {
                    capture: capture.id,
                    revision,
                    key_revision,
                    owner: owner.clone(),
                    delivered: Instant::now(),
                    service: Arc::clone(&voice),
                    generation,
                    pressed,
                    scope: capture.voice_turn.scope,
                };
                let link = link.clone();
                let core = Arc::clone(&core);
                let app = window.app_handle().clone();
                drop(sessions);
                let destination = destination.map(str::to_owned);
                let context_at_press = pet_context.clone();
                tauri::async_runtime::spawn(async move {
                    if destination.is_some() || forward_steps.is_some() {
                        let weak = Arc::downgrade(&core);
                        let state = Arc::downgrade(app.state::<Arc<super::AppCore>>().inner());
                        let guard = Arc::new(move || {
                            let context = context_at_press.as_deref().ok_or("桌宠对话已切换。")?;
                            if !state.upgrade().is_some_and(|s| s.pet.snapshot()["context"].as_str() == Some(context)) {
                                return Err("录音后桌宠会话已切换，请重新说出目的地。".into());
                            }
                            let core = weak.upgrade().ok_or(EXPIRED_VOICE)?;
                            token.verify(&core, &link)
                        });
                        super::pet_route::handoff_for_voice(&app, destination.as_deref(), forward_steps, guard).await;
                        return;
                    }
                    let result = super::classroom::remote_forward_step(&app, &core, &link, &token).await;
                    super::remote_feedback::step_result(&app, result);
                });
                // The native owner sends both the movement and zero. Do not also
                // enqueue this turn in a webview that may resume much later.
                return Ok(());
            }
        }
        let mut message = event(Vec::new(), Duration::ZERO, None);
        message.voice_step = step;
        match outcome {
            Ok(text) => {
                if step {
                    capture.voice_turn.classify_foreground(text, &mut message);
                }
                message.voice_command = Some(text.to_owned());
            }
            Err(reason) => {
                capture.voice_turn.state = VoiceState::Rejected;
                message.voice_error = Some(reason.to_owned());
            }
        }
        message.voice_id = Some(revision);
        let channel = capture.voice_channel.clone().ok_or(EXPIRED)?;
        drop(sessions);
        if outcome.is_ok_and(crate::remote_voice::bumi_speech::is_stop) {
            core.conversation.interrupt();
        }
        if background_at_press && outcome.is_ok_and(crate::remote_voice::bumi_speech::is_stop) {
            super::classroom::interrupt_pet_step(&core);
            super::pet_route::stop_connection(window.app_handle(), &core, &link.id, "已收到遥控器停止口令，取消导航。");
        }
        channel
            .send(message)
            .map_err(|_| "Bumi 控制窗口已关闭。".to_owned())?;
        outcome.map(|_| ()).map_err(str::to_owned)
    }))
}

#[cfg(any(target_os = "macos", windows))]
pub(super) struct BackgroundStep {
    pub(super) capture: u64,
    revision: u64,
    key_revision: u64,
    owner: watch::Receiver<bool>,
    delivered: Instant,
    service: Arc<crate::remote_voice::RemoteVoice>,
    generation: u64,
    pressed: Instant,
    scope: VoiceScope,
}

#[cfg(any(target_os = "macos", windows))]
impl BackgroundStep {
    pub(super) fn verify_fresh(&self) -> Result<(), String> {
        if self.delivered.elapsed() >= STALE {
            return Err("本次单步口令已过期，请重新录音。".into());
        }
        Ok(())
    }

    pub(super) fn verify(&self, core: &Control, link: &BumiLink) -> Result<(), String> {
        if !link.is_live() || !self.service.input_allowed(self.generation, self.pressed) {
            return Err("机器人连接或遥控器语音服务已结束，本次移动已取消。".into());
        }
        let sessions = core.remote.lock().unwrap();
        let active = sessions.active.as_ref().filter(|c| {
            c.id == self.capture && c.background && c.voice_live()
                && c.cancel.subscribe().same_channel(&self.owner)
                && c.link.as_ref().is_some_and(|live| live.id == link.id && live.window.same_channel(&link.window))
                && c.voice_turn.scope == self.scope
                && c.voice_turn.current_action(self.revision)
        }).ok_or("本次遥控移动已取消，连接、授权或语音口令已改变。")?;
        let state = active.reader.as_ref().ok_or(EXPIRED_VOICE)?.state()?;
        if state.revision != self.key_revision || active.delivered_revision != self.key_revision
            || !state.keys.is_empty() || state.motion_at(Instant::now()).is_some() {
            return Err("请松开遥控器按键，等机器人停稳后再发送行走口令。".into());
        }
        Ok(())
    }
}

#[cfg(any(target_os = "macos", windows))]
fn with_idle_voice<T>(
    window: &WebviewWindow,
    control: &Control,
    id: u64,
    action: impl FnOnce(&mut Capture) -> Result<T, String>,
) -> Result<T, String> {
    const BLOCKED: &str = "请松开方向键，并确认 Bumi 窗口仍在遥控。";
    if !running(window) {
        return Err(BLOCKED.into());
    }
    let foreground = focused(window);
    let mut sessions = control.remote.lock().unwrap();
    let capture = sessions
        .active
        .as_mut()
        .filter(|c| c.id == id && c.voice_live() && (foreground || c.background))
        .ok_or(BLOCKED)?;
    let state = capture.reader.as_ref().ok_or(BLOCKED)?.state()?;
    if !state.keys.is_empty()
        || state.revision != capture.delivered_revision
        || (capture.classroom_keys && state.motion_at(Instant::now()).is_some())
    {
        return Err(BLOCKED.into());
    }
    action(capture)
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn verify_voice_idle(
    window: &WebviewWindow,
    control: &Control,
    id: u64,
) -> Result<(), String> {
    with_idle_voice(window, control, id, |_| Ok(()))
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn conversation_idle(control: &Control) -> bool {
    let sessions = control.remote.lock().unwrap();
    sessions.active.as_ref().is_none_or(|c| {
        c.drive && !*c.cancel.borrow() && c.reader.as_ref().is_some_and(|r| r.state().is_ok_and(|s| {
            s.keys.is_empty() && s.menu_index().is_none() && s.motion_at(Instant::now()).is_none()
                && c.delivered_revision == s.revision
        }))
    })
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn verify_pet_step_idle(control: &Control) -> Result<(), String> {
    let sessions = control.remote.lock().unwrap();
    let Some(capture) = sessions.active.as_ref().filter(|capture| capture.drive) else {
        return Ok(());
    };
    let blocked = "请松开小米遥控器上的按键，再发送单步口令。";
    let state = capture.reader.as_ref().ok_or(blocked)?.state()?;
    if !state.keys.is_empty() || state.motion_at(Instant::now()).is_some() {
        return Err(blocked.into());
    }
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
const EXPIRED_VOICE: &str = "Bumi 语音指令已过期，或已经执行。";

#[cfg(any(target_os = "macos", windows))]
pub(super) fn claim_voice(
    window: &WebviewWindow,
    control: &Control,
    id: u64,
    voice_id: u64,
    requested: VoiceScope,
) -> Result<(watch::Receiver<bool>, bool), String> {
    let foreground = focused(window);
    with_idle_voice(window, control, id, |capture| {
        if !capture.voice_turn.allows(requested, foreground && capture.voice_step_armed_at.is_some())
            || !capture.voice_turn.consume(voice_id)
        {
            return Err(EXPIRED_VOICE.into());
        }
        Ok((capture.cancel.subscribe(), capture.voice_turn.scope == VoiceScope::ForegroundRoute))
    })
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn verify_route_voice(
    window: &WebviewWindow,
    control: &Control,
    id: u64,
    voice_id: u64,
) -> Result<(), String> {
    if !focused(window) {
        return Err(EXPIRED_VOICE.into());
    }
    with_idle_voice(window, control, id, |capture| {
        if capture.voice_step_armed_at.is_none()
            || capture.voice_turn.scope != VoiceScope::ForegroundRoute
            || !capture.voice_turn.current_action(voice_id)
        {
            return Err(EXPIRED_VOICE.into());
        }
        Ok(())
    })
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn verify_voice_write(
    window: &WebviewWindow,
    control: &Control,
    id: u64,
    voice_id: u64,
    first: bool,
    requested: VoiceScope,
) -> Result<(), String> {
    let foreground = focused(window);
    with_idle_voice(window, control, id, |capture| {
        if !capture.voice_turn.allows(requested, foreground && capture.voice_step_armed_at.is_some()) {
            return Err(EXPIRED_VOICE.into());
        }
        let turn = &mut capture.voice_turn;
        let authorized = if first {
            turn.consume(voice_id)
        } else {
            turn.current_action(voice_id)
        };
        if !authorized {
            return Err(EXPIRED_VOICE.into());
        }
        Ok(())
    })
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn cancel_drive(control: &Control, capture_id: u64) {
    if let Some(capture) = control
        .remote
        .lock()
        .unwrap()
        .active
        .as_ref()
        .filter(|c| c.id == capture_id && c.drive)
    {
        capture.cancel.send_replace(true);
    }
}

#[cfg(any(target_os = "macos", windows))]
fn teacher_permits(state: &Directions) -> bool {
    #[cfg(windows)]
    {
        use crate::remote_voice::teacher_keys;
        teacher_keys::drive_allowed() && teacher_keys::stop_ready()
            && state.teacher_epoch == teacher_keys::stop_revision()
    }
    #[cfg(not(windows))]
    {
        let _ = state;
        true
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn verify_direction(
    window: &WebviewWindow,
    control: &Control,
    id: u64,
    direction: RemoteDirection,
) -> Result<(), String> {
    if running(window) {
        let foreground = focused(window);
        let mut session = control.remote.lock().unwrap();
        if let Some(capture) = &mut session.active {
            if capture.drive
                && !capture.native_motion
                && (foreground || capture.background)
                && capture.id == id
                && capture.link.as_ref().is_some_and(BumiLink::is_live)
                && !*capture.cancel.borrow()
                && capture.last_sample.elapsed() < STALE
            {
                if let Some(reader) = &capture.reader {
                    let state = reader.state()?;
                    let permitted = if !teacher_permits(&state) {
                        false
                    } else if capture.classroom_keys {
                        let motion = direction.motion();
                        let now = Instant::now();
                        match motion {
                            Motion::StrafeLeft | Motion::StrafeRight => {
                                !capture.native_strafe
                                    && capture.motion.strafe.is_some_and(|pulse| {
                                        pulse.motion == motion
                                            && state.strafe_pulse(now) == Some(pulse)
                                    })
                            }
                            _ => {
                                state.revision == capture.delivered_revision
                                    && capture.motion.direction == Some(motion)
                                    && state.motion_at(now) == Some(motion)
                            }
                        }
                    } else {
                        state.revision == capture.delivered_revision
                            && direction
                                .key_for_mode(state.strafe)
                                .is_some_and(|key| state.permits(key))
                    };
                    if permitted {
                        capture.motion.issued = true;
                        return Ok(());
                    }
                }
            }
        }
    }
    Err("遥控方向键已释放或遥控会话已结束。".into())
}

#[cfg(any(target_os = "macos", windows))]
fn event(keys: Vec<String>, age: Duration, error: Option<String>) -> DirectionEvent {
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    DirectionEvent {
        keys,
        strafe: None,
        motion: None,
        menu_index: None,
        menu_teach_actions: None,
        parallel_robot: false,
        follows_command_pose: false,
        native_stopped: false,
        menu_stopped: false,
        native_confirm: false,
        strafe_report: None,
        sampled_at: epoch.saturating_sub(age).as_millis() as u64,
        error,
        device_unavailable: None,
        voice_command: None,
        voice_error: None,
        voice_id: None,
        voice_step: false,
        voice_route: false,
        voice_forward_step: false,
        voice_posture: false,
        voice_dictation: false,
        voice_stop: false,
    }
}

#[tauri::command]
pub(crate) async fn bumi_remote_input(
    window: WebviewWindow,
    webview: Webview,
    control: tauri::State<'_, Arc<Control>>,
    enabled: bool,
    capture_id: u64,
    events: Option<JavaScriptChannelId>,
    drive: Option<bool>,
    voice_commands: Option<bool>,
    voice_step: Option<bool>,
    menu_switch: Option<bool>,
    classroom_keys: Option<bool>,
    native_strafe: Option<bool>,
    native_motion: Option<bool>,
    lateral: Option<bool>,
    manual_axis: Option<i8>,
    background: Option<bool>,
    connection_id: Option<String>,
    simulation: Option<bool>,
) -> Result<String, String> {
    let url = window.url().map_err(|error| error.to_string())?;
    let classroom_window = super::simulator::trusted_page(window.label(), &url);
    if !classroom_window && !trusted_page(window.label(), &url) {
        return Err("只能在虚拟教室或 Bumi 控制窗口读取遥控方向键。".into());
    }
    if enabled {
        super::super::membership::require(window.app_handle())?;
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (
            control,
            enabled,
            capture_id,
            events,
            webview,
            drive,
            voice_commands,
            voice_step,
            menu_switch,
            classroom_keys,
            native_strafe,
            native_motion,
            lateral,
            manual_axis,
            background,
            connection_id,
            simulation,
        );
        Err(super::UNSUPPORTED.into())
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        let core = control.inner().clone();
        let lifetime = if classroom_window {
            let owner = core.simulator.lock().unwrap();
            owner
                .as_ref()
                .ok_or("虚拟教室窗口已关闭。")?
                .lifetime
                .subscribe()
        } else {
            let owner = core.window.lock().unwrap();
            owner.as_ref().ok_or("Bumi 控制窗口已关闭。")?.subscribe()
        };
        if !enabled {
            let stopped = {
                let mut session = core.remote.lock().unwrap();
                session
                    .slot(classroom_window)
                    .as_ref()
                    .filter(|c| c.id == capture_id && c.window.same_channel(&lifetime))
                    .map(|capture| {
                        capture.cancel.send_replace(true);
                        capture.cancel.subscribe()
                    })
            };
            if let Some(stopped) = stopped {
                wait_for_release(stopped).await;
            }
            return Ok(String::new());
        }
        if let Some(step) = voice_step {
            if classroom_window || events.is_some() || !running(&window) || !focused(&window) {
                return Err("请在 Bumi 控制窗口设置遥控器行走口令。".into());
            }
            if step {
                core.remote.lock().unwrap().voice_capture(capture_id, &lifetime)?;
                window
                    .app_handle()
                    .state::<Arc<super::AppCore>>()
                    .remote_voice
                    .ensure_classroom_input()?;
            }
            let mut sessions = core.remote.lock().unwrap();
            let capture = sessions.voice_capture(capture_id, &lifetime)?;
            if capture.voice_step_armed_at.is_some() != step {
                capture.voice_turn.state = VoiceState::Rejected;
                capture.voice_step_armed_at = step.then(Instant::now);
            }
            return Ok(String::new());
        }
        if manual_axis.is_some_and(|axis| !Command::REMOTE_MANUAL_AXES.contains(&axis)) {
            return Err("无效的手动遥控速度。".into());
        }
        // With no event channel, update the owned native capture in place.
        if events.is_none() && (lateral.is_some() || manual_axis.is_some()) {
            if classroom_window || !running(&window) || !focused(&window) {
                return Err("请先激活 Bumi 控制窗口。".into());
            }
            let mut sessions = core.remote.lock().unwrap();
            let capture = sessions
                .active
                .as_mut()
                .filter(|capture| {
                    capture.id == capture_id
                        && capture.window.same_channel(&lifetime)
                        && capture.native_motion
                        && !*capture.cancel.borrow()
                        && capture.link.as_ref().is_some_and(BumiLink::is_live)
                })
                .ok_or("遥控会话已结束，请重新启用。")?;
            let reader = capture.reader.as_ref().ok_or("遥控器尚未就绪。")?;
            if manual_axis.is_some()
                && (capture.motion.direction.is_some()
                    || capture.motion.issued
                    || !reader.state()?.keys.is_empty())
            {
                return Err("请松开遥控按键，等机器人停稳后再调整速度。".into());
            }
            if let Some(lateral) = lateral {
                reader.set_lateral(lateral)?;
            }
            if let Some(axis) = manual_axis {
                capture.manual_axis = axis;
            }
            return Ok(String::new());
        }
        let channel = events.ok_or("缺少遥控按键接收通道。")?.channel_on(webview);
        let (cancel, mut cancelled) = watch::channel(false);
        let drive = drive.unwrap_or(false);
        let simulation = simulation.unwrap_or(false);
        let menu_switch = menu_switch.unwrap_or(false);
        let classroom_keys = classroom_keys.unwrap_or(false);
        let native_strafe = native_strafe.unwrap_or(false);
        if native_strafe && (!drive || !classroom_keys || simulation) {
            return Err("侧移点动需要真机遥控会话。".into());
        }
        let background = background.unwrap_or(false);
        if background && (classroom_window || !drive || !classroom_keys) {
            return Err("只有已连接的 Bumi 可以在后台遥控。".into());
        }
        let native_motion = native_motion.unwrap_or(false);
        if native_motion && !background {
            return Err("原生方向键控制需要真机后台遥控会话。".into());
        }
        if lateral == Some(true) && !native_motion {
            return Err("侧移模式需要原生方向键控制。".into());
        }
        if manual_axis.is_some() && !native_motion {
            return Err("调整遥控器速度需要原生方向键控制。".into());
        }
        if !running(&window) || (!background && !focused(&window)) {
            return Err("请先激活遥控窗口。".into());
        }
        if simulation != classroom_window {
            return Err("遥控模式与当前窗口不符。".into());
        }
        if simulation
            && (drive
                || menu_switch
                || classroom_keys
                || voice_commands == Some(true)
                || connection_id.is_some())
        {
            return Err("虚拟教室仅接收方向键、确认键和菜单键。".into());
        }
        if classroom_keys && menu_switch {
            return Err("请只选择一种遥控器按键模式。".into());
        }
        let link = {
            let link = if drive {
                match live_bumi_link() {
                    Some(link)
                        if link.window.same_channel(&lifetime)
                            && connection_id.as_ref().is_none_or(|id| *id == link.id) =>
                    {
                        Some(link)
                    }
                    _ => return Err("Bumi 蓝牙连接已改变，请重新开启遥控。".into()),
                }
            } else {
                None
            };
            let mut session = core.remote.lock().unwrap();
            let slot = session.slot(simulation);
            if slot.is_some() {
                return Err("方向键监听尚未结束，请稍后重试。".into());
            }
            *slot = Some(Capture {
                id: capture_id,
                drive,
                classroom_keys,
                native_strafe,
                native_motion,
                manual_axis: manual_axis.unwrap_or(Command::REMOTE_AXIS_MAX),
                background,
                link: link.clone(),
                voice_channel: if drive && voice_commands == Some(true) {
                    Some(channel.clone())
                } else {
                    None
                },
                voice_turn: VoiceTurn::default(),
                voice_step_armed_at: None,
                armed_at: Instant::now(),
                window: lifetime.clone(),
                cancel,
                reader: None,
                last_sample: Instant::now(),
                delivered_revision: 0,
                motion: MotionDelivery::default(),
            });
            link
        };
        if !simulation {
            core.guide.lock().unwrap().arm(capture_id);
            super::classroom::end_window(&core, &lifetime);
        }
        let normalized_keys = classroom_keys || simulation;
        let setup = DirectionReader::open(
            menu_switch,
            simulation,
            normalized_keys,
            background,
            lateral,
            link.clone(),
        )
        .and_then(|(reader, edges, state)| {
            if *cancelled.borrow()
                || !running(&window)
                || (!background && !focused(&window))
                || lifetime.has_changed().is_err()
            {
                return Err("Bumi 窗口已失去焦点。".into());
            }
            if link.as_ref().is_some_and(|link| !link.is_live()) {
                return Err("机器人蓝牙连接已断开。".into());
            }
            let mut initial = event(Vec::new(), Duration::ZERO, None);
            initial.strafe = state
                .lateral_mode()
                .or_else(|| menu_switch.then_some(false));
            initial.native_confirm = cfg!(windows) && drive && !simulation;
            initial.motion = normalized_keys.then_some(None);
            initial.menu_index = normalized_keys.then_some(state.menu_index());
            initial.parallel_robot = simulation && owns_background_remote();
            initial.follows_command_pose = initial.parallel_robot;
            channel.send(initial).map_err(|e| e.to_string())?;
            Ok((Arc::new(reader), edges, state))
        });
        let (reader, mut edges, mut state) = match setup {
            Ok(result) => result,
            Err(error) => {
                core.remote.lock().unwrap().slot(simulation).take();
                return Err(error);
            }
        };
        core.remote
            .lock()
            .unwrap()
            .slot(simulation)
            .as_mut()
            .unwrap()
            .reader = Some(Arc::clone(&reader));
        let device = reader.device.clone();
        tauri::async_runtime::spawn(async move {
            let mut timer = tokio::time::interval(MOTION_REFRESH);
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut last = Instant::now();
            let mut native: Option<NativeMotion> = None;
            let mut published_menu = None;
            let mut published_teach_actions: Option<Arc<[super::TeachAction]>> = None;
            let mut device_unavailable = false;
            let reason = loop {
                let mut age = Duration::ZERO;
                let mut must_stop = false;
                let mut menu_press = false;
                let deadline = state
                    .next_motion_deadline(last)
                    .into_iter()
                    .chain(native.as_ref().and_then(|drive| drive.next_write))
                    .min();
                tokio::select! {
                    biased;
                    _ = cancelled.changed() => break "方向键监听已停止。",
                    edge = edges.recv() => match edge {
                        Ok((at, next)) => {
                            age = at.elapsed();
                            if drive && classroom_keys {
                                let menu_held = |state: &Directions| state.keys.iter().any(|key| key == "menu");
                                menu_press = menu_held(&next) && !menu_held(&state);
                            }
                            #[cfg(windows)]
                            if drive && !simulation && classroom_keys && age < STALE {
                                if let Some(link) = &link {
                                    super::teacher::confirm_selection(window.app_handle(), link, capture_id, &state, &next, Arc::clone(&reader));
                                }
                            }
                            state = next;
                            must_stop = state.keys.first().is_none_or(|key| !state.permits(key));
                            if !simulation && !state.keys.is_empty() {
                                if core.conversation.interrupt() {
                                    drop(core.bluetooth.lock().await);
                                }
                                super::classroom::interrupt_pet_step(&core);
                                super::classroom::end_window(&core, &lifetime);
                            }
                        }
                        Err(_) => break "遥控按键状态不同步，请重新启用。",
                    },
                    _ = async {
                        if let Some(deadline) = deadline {
                            tokio::time::sleep_until(deadline.into()).await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {}
                    _ = timer.tick() => {}
                }
                if last.elapsed() >= STALE || age >= STALE {
                    break "遥控输入已超时，请重新启用。";
                }
                if !running(&window)
                    || (!background && !focused(&window))
                    || lifetime.has_changed().is_err()
                {
                    break "遥控窗口已失去焦点。";
                }
                if link.as_ref().is_some_and(|link| !link.is_live()) {
                    break "机器人蓝牙连接已断开。";
                }
                let Ok(live_state) = reader.state() else {
                    device_unavailable = true;
                    break "遥控器已断开或来源发生变化。";
                };
                last = Instant::now();
                let enabled = simulation || !drive || teacher_permits(&state);
                let motion = state.motion_at(last).filter(|_| enabled);
                let pulse = state.strafe_pulse(last).filter(|_| enabled);
                let mut motion_ended = false;
                let stop_previous = core
                    .remote
                    .lock()
                    .unwrap()
                    .slot(simulation)
                    .as_mut()
                    .is_some_and(|capture| {
                        capture.last_sample = last;
                        capture.delivered_revision = state.revision;
                        if menu_press {
                            capture.voice_turn.state = VoiceState::Rejected;
                        }
                        if classroom_keys {
                            let (ended, must_stop) = capture.motion.end_if_changed(motion, pulse);
                            motion_ended = ended;
                            return must_stop;
                        }
                        must_stop && std::mem::take(&mut capture.motion.issued)
                    });
                // Complete the stop before enabling the next movement.
                let menu_link = link.as_ref().filter(|_| menu_press);
                let mut menu_stopped = false;
                if stop_previous || menu_link.is_some() {
                    if menu_press {
                        core.guide.lock().unwrap().interrupt(capture_id);
                    }
                    let mut bluetooth = core.bluetooth.lock().await;
                    let stopped = if let Some(link) = menu_link {
                        bluetooth
                            .stop_for_menu(&lifetime, link, window.app_handle())
                            .await
                    } else {
                        bluetooth
                            .stop_remote_with_monitor(
                                &lifetime,
                                capture_id,
                                Some(window.app_handle()),
                            )
                            .await
                    };
                    match stopped {
                        Ok(true) => {
                            menu_stopped = menu_press;
                            if let Some(drive) = &mut native {
                                drive.zero_written = Some(Instant::now());
                            }
                        }
                        Ok(false) => {}
                        Err(_) => break "遥控停止指令未确认，请现场确认机器人已停稳。",
                    }
                }
                if last.elapsed() >= STALE {
                    break "遥控输入已超时，请重新启用。";
                }
                let native_direction =
                    motion.filter(|_| native_motion || (native_strafe && pulse.is_some()));
                // Side steps keep their pulse across the second key release. Other
                // directions must still match the exact key revision at write time.
                let mut strafe_report = None;
                if native.as_ref().map(|drive| (drive.direction, drive.pulse))
                    != native_direction.map(|direction| (direction, pulse))
                    || native.as_ref().is_some_and(|drive| {
                        drive.pulse.is_none() && drive.revision != state.revision
                    })
                {
                    strafe_report = native.as_ref().and_then(NativeMotion::strafe_report);
                    native = native_direction.map(|direction| {
                        // Keep this speed for the entire press or double-tap pulse.
                        let axis = core
                            .remote
                            .lock()
                            .unwrap()
                            .active
                            .as_ref()
                            .filter(|capture| capture.id == capture_id)
                            .map_or(Command::REMOTE_AXIS_MAX, |capture| capture.manual_axis);
                        NativeMotion::new(direction, axis, pulse, state.revision, last)
                    });
                }
                if let (Some(drive), Some(link)) = (&mut native, &link) {
                    if drive.due(last) && drive.matches(&live_state, last) {
                        if let Ok(mut bluetooth) = core.bluetooth.try_lock() {
                            let now = Instant::now();
                            if !*cancelled.borrow()
                                && (background || focused(&window))
                                && running(&window)
                                && reader.state().is_ok_and(|state| teacher_permits(&state) && drive.matches(&state, now))
                            {
                                match bluetooth
                                    .write_remote_motion(
                                        window.app_handle(),
                                        &lifetime,
                                        link,
                                        capture_id,
                                        drive.direction,
                                        drive.axis,
                                        drive.wrote,
                                    )
                                    .await
                                {
                                    Ok(RemoteWrite::Sent) => {
                                        drive.written(Instant::now());
                                        if let Some(capture) =
                                            core.remote.lock().unwrap().active.as_mut()
                                        {
                                            capture.motion.issued = true;
                                        }
                                    }
                                    Ok(RemoteWrite::Blocked(reason)) => {
                                        drive.blocked = Some(reason);
                                        drive.next_write = None;
                                        if std::mem::take(&mut drive.wrote) {
                                            match bluetooth.stop_remote_with_monitor(
                                                &lifetime, capture_id, Some(window.app_handle()),
                                            ).await {
                                                Ok(true) => drive.zero_written = Some(Instant::now()),
                                                Ok(false) => {}
                                                Err(_) => break "遥控停止指令未确认，请现场确认机器人已停稳。",
                                            }
                                            motion_ended = true;
                                        }
                                    }
                                    Err(_) => break "遥控移动未确认，请现场确认机器人已停稳。",
                                }
                            }
                        } else {
                            drive.busy(Instant::now(), native_motion);
                        }
                    }
                }
                if classroom_keys {
                    if let Some(capture) = core.remote.lock().unwrap().slot(simulation).as_mut() {
                        capture.motion.direction = motion;
                        capture.motion.strafe = pulse;
                    }
                }
                let mut sample = event(state.keys.clone(), age, None);
                sample.strafe = state
                    .lateral_mode()
                    .or_else(|| menu_switch.then_some(state.strafe));
                sample.strafe_report = strafe_report;
                let reported_motion = if native_direction.is_some() {
                    motion.filter(|_| native.as_ref().is_some_and(|drive| drive.wrote))
                } else {
                    motion
                };
                sample.motion = normalized_keys.then_some(reported_motion);
                let menu_index = state.menu_index();
                sample.menu_index = normalized_keys.then_some(menu_index);
                let teach_actions = state.menu_teach_actions();
                sample.menu_teach_actions = teach_actions
                    .filter(|actions| {
                        published_teach_actions
                            .as_ref()
                            .is_none_or(|last| !Arc::ptr_eq(last, actions))
                    })
                    .map(|actions| actions.to_vec());
                published_teach_actions = teach_actions.cloned();
                sample.parallel_robot = simulation && owns_background_remote();
                sample.follows_command_pose = sample.parallel_robot;
                sample.native_stopped = (native_motion || native_strafe) && motion_ended;
                sample.menu_stopped = menu_stopped;
                sample.native_confirm = cfg!(windows) && drive && !simulation;
                if channel.send(sample).is_err() && !native_motion {
                    break "方向键接收通道已断开。";
                }
                if drive && classroom_keys && !*cancelled.borrow() {
                    let selection =
                        menu_index.filter(|_| !core.remote.lock().unwrap().simulator_listening());
                    if selection != published_menu {
                        published_menu = selection;
                        present_robot_menu(window.app_handle(), selection, teach_actions.cloned());
                    }
                }
            };
            // Revoke before waiting for a slow GATT write. Any queued move
            // must pass the capture check again after acquiring the BLE lock.
            if let Some(capture) = core.remote.lock().unwrap().slot(simulation).as_ref() {
                capture.cancel.send_replace(true);
            }
            if published_menu.is_some() {
                present_robot_menu(window.app_handle(), None, None);
            }
            let mut final_sample = event(Vec::new(), Duration::ZERO, Some(reason.into()));
            final_sample.device_unavailable = device_unavailable.then_some(true);
            let _ = channel.send(final_sample);
            if !simulation {
                super::classroom::end_window(&core, &lifetime);
            }
            if drive {
                let _ = core
                    .bluetooth
                    .lock()
                    .await
                    .stop_remote_with_monitor(&lifetime, capture_id, Some(window.app_handle()))
                    .await;
            }
            drop(reader);
            core.remote.lock().unwrap().slot(simulation).take();
        });
        Ok(device)
    }
}

#[tauri::command]
pub(in crate::app) fn bumi_remote_voice_status(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<super::AppCore>>,
) -> Result<serde_json::Value, String> {
    if !window.url().is_ok_and(|url| trusted_page(window.label(), &url)) {
        return Err("只能在 Bumi 控制窗口读取遥控器语音状态。".into());
    }
    super::super::membership::require(window.app_handle())?;
    let snapshot = state.remote_voice.snapshot();
    Ok(serde_json::json!({ "state": snapshot.state, "error": snapshot.error }))
}

#[cfg(test)]
mod tests {
    use super::VoiceTurn;

    #[test]
    fn opted_in_robot_voice_has_a_background_scope_without_the_console() {
        use super::{voice_scope, VoiceScope};
        assert!(voice_scope(true, true, true, false) == Some(VoiceScope::ForegroundRoute));
        assert!(voice_scope(false, true, true, false) == Some(VoiceScope::Legacy));
        assert!(voice_scope(false, true, false, true) == Some(VoiceScope::Legacy));
        assert!(voice_scope(false, true, false, false).is_none());
        assert!(voice_scope(false, false, true, false).is_none());
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn classroom_and_robot_release_only_their_own_capture() {
        use super::{watch, Capture, Command, Instant, Sessions};

        fn capture(window: watch::Receiver<()>, drive: bool) -> (Capture, watch::Receiver<bool>) {
            let (cancel, cancelled) = watch::channel(false);
            (
                Capture {
                    id: 1,
                    drive,
                    classroom_keys: true,
                    native_strafe: drive,
                    native_motion: drive,
                    manual_axis: Command::REMOTE_AXIS_MAX,
                    background: drive,
                    link: None,
                    voice_channel: None,
                    voice_turn: VoiceTurn::default(),
                    voice_step_armed_at: None,
                    armed_at: Instant::now(),
                    window,
                    cancel,
                    reader: None,
                    last_sample: Instant::now(),
                    delivered_revision: 0,
                    motion: Default::default(),
                },
                cancelled,
            )
        }
        let (_robot, robot) = watch::channel(());
        let (_classroom, classroom) = watch::channel(());
        let (active, robot_cancelled) = capture(robot.clone(), true);
        let (simulator, classroom_cancelled) = capture(classroom.clone(), false);
        let mut sessions = Sessions {
            active: Some(active),
            simulator: Some(simulator),
        };
        let active = sessions.active.as_mut().unwrap();
        let pressed = Instant::now();
        active.voice_step_armed_at = Some(pressed);
        let turn = active.voice_turn.begin(true).unwrap();
        sessions.revoke_foreground(&robot);
        assert!(!*robot_cancelled.borrow());
        let active = sessions.active.as_mut().unwrap();
        assert!(active.voice_step_armed_at.is_some_and(|armed| armed >= pressed));
        assert!(!active.voice_turn.publish(turn));
        sessions.revoke_window(&classroom);
        assert!(*classroom_cancelled.borrow());
        assert!(!*robot_cancelled.borrow());
        drop(sessions.slot(true).take());
        assert!(classroom_cancelled.has_changed().is_err());
        assert!(sessions.slot(false).is_some());
        sessions.revoke_window(&robot);
        assert!(*robot_cancelled.borrow());
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn both_rapid_double_releases_keep_the_original_pulse_until_its_zero_frame() {
        use super::{Directions, Duration, Instant, MotionDelivery, NativeMotion};
        use crate::app::bumi::{bluetooth::remote_motion_command, protocol::frame, Command};

        for (key, lateral) in [("left", 0x50), ("right", 0xb0)] {
            let mut state = Directions::for_capture(false, false, true, false);
            let key = [key.to_owned()];
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);

            state.update_at(&key, at(0));
            state.update_at(&[], at(60));
            assert_eq!(state.motion_at(at(140)), None);
            state.update_at(&key, at(140));
            let pulse = state.strafe_pulse(at(140)).unwrap();
            let pressed_revision = state.revision;
            state.update_at(&[], at(145));
            assert_ne!(state.revision, pressed_revision);
            assert_eq!(state.strafe_pulse(at(145)), Some(pulse));

            let mut drive = NativeMotion::new(
                pulse.motion,
                80,
                Some(pulse),
                pressed_revision,
                pulse.started,
            );
            let mut delivery = MotionDelivery {
                direction: Some(pulse.motion),
                strafe: Some(pulse),
                issued: false,
            };
            let mut writes = Vec::new();
            for ms in (155..1340).step_by(10) {
                assert_eq!(
                    delivery.end_if_changed(state.motion_at(at(ms)), state.strafe_pulse(at(ms))),
                    (false, false)
                );
                if drive.due(at(ms)) && drive.matches(&state, at(ms)) {
                    writes.push(frame(remote_motion_command(pulse.motion, drive.axis)).unwrap());
                    delivery.issued = true;
                }
            }
            assert_eq!(state.next_motion_deadline(at(1339)), Some(at(1340)));
            let (ended, must_stop) =
                delivery.end_if_changed(state.motion_at(at(1340)), state.strafe_pulse(at(1340)));
            assert!(ended && must_stop);
            if must_stop {
                writes.push(frame(Command::STOP).unwrap());
            }
            assert!(!drive.matches(&state, at(1340)));
            assert_eq!(delivery.end_if_changed(None, None), (false, false));
            let mut expected = vec![vec![0x55, 0xaa, 8, 0x13, 0, 0, lateral, 8]; 12];
            expected.push(vec![0x55, 0xaa, 8, 0x13, 0, 0, 0, 8]);
            assert_eq!(writes, expected);
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn side_step_contention_counts_only_real_writes_and_keeps_the_stop_deadline() {
        use super::{Directions, Duration, Instant, NativeMotion};
        for (key, side) in [("left", "左"), ("right", "右")] {
            let mut state = Directions::for_capture(false, false, true, true);
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);
            state.update_at(&[key.into()], at(0));
            state.update_at(&[], at(80));
            state.update_at(&[key.into()], at(160));
            let pulse = state.strafe_pulse(at(160)).unwrap();
            state.update_at(&[], at(210));
            let mut drive =
                NativeMotion::new(pulse.motion, 80, Some(pulse), state.revision, at(160));
            drive.busy(at(160), true);
            assert!(!drive.due(at(260)));
            assert_eq!(
                drive.strafe_report().unwrap(),
                format!("{side}双击已识别 · 侧移帧 0 条 · 蓝牙正在处理其他操作")
            );

            let mut drive =
                NativeMotion::new(pulse.motion, 80, Some(pulse), state.revision, at(160));
            assert!(drive.due(at(160)));
            drive.written(at(170));
            assert!(drive.due(at(260)));
            drive.busy(at(260), true);
            assert!(!drive.due(at(269)));
            assert!(drive.due(at(270)) && drive.matches(&state, at(270)));
            drive.written(at(275));
            for ms in (370..1360).step_by(100) {
                assert!(drive.due(at(ms)) && drive.matches(&state, at(ms)));
                drive.written(at(ms + 5));
            }
            assert!(!drive.matches(&state, at(1360)));
            assert!(drive.strafe_report().unwrap().contains("未确认零速"));
            drive.zero_written = Some(at(1370));
            assert_eq!(
                drive.strafe_report().unwrap(),
                format!("{side}双击 · 侧移帧 12 条 · 首帧至零速 1200 毫秒")
            );
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn a_new_same_side_double_press_cannot_refresh_the_previous_pulse() {
        use super::{Directions, Duration, Instant, NativeMotion};
        let mut state = Directions::for_capture(false, false, true, false);
        let left = ["left".into()];
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for (down, up) in [(0, 40), (100, 120)] {
            state.update_at(&left, at(down));
            state.update_at(&[], at(up));
        }
        let pulse = state.strafe_pulse(at(120)).unwrap();
        let previous =
            NativeMotion::new(pulse.motion, 80, Some(pulse), state.revision, pulse.started);
        for (down, up) in [(200, 240), (300, 320)] {
            state.update_at(&left, at(down));
            state.update_at(&[], at(up));
        }
        assert!(state.strafe_pulse(at(330)).is_some());
        assert!(!previous.matches(&state, at(330)));
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn native_direction_refresh_and_stop_require_no_renderer_sample() {
        use super::{Directions, Duration, Instant, MotionDelivery, NativeMotion};
        use crate::app::bumi::{bluetooth::remote_motion_command, protocol::frame, Command};

        for (key, axis, expected) in [
            ("up", 80, [0x50, 0, 0]),
            ("down", 80, [0xb0, 0, 0]),
            ("left", 80, [0, 0x50, 0]),
            ("right", 80, [0, 0xb0, 0]),
            ("up", 64, [0x40, 0, 0]),
            ("right", 72, [0, 0xb8, 0]),
        ] {
            let mut state = Directions::for_capture(false, false, true, true);
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);
            let keys = [key.to_owned()];
            state.update_at(&keys, at(0));
            let direction = state.motion_at(at(210)).unwrap();
            let mut drive = NativeMotion::new(direction, axis, None, state.revision, at(210));
            for ms in [210, 310] {
                assert!(drive.due(at(ms)) && drive.matches(&state, at(ms)));
                assert_eq!(
                    &frame(remote_motion_command(drive.direction, drive.axis)).unwrap()[4..7],
                    &expected
                );
            }

            state.update_at(&[], at(320));
            let mut delivery = MotionDelivery {
                direction: Some(direction),
                issued: true,
                ..Default::default()
            };
            assert!(!drive.matches(&state, at(320)));
            assert_eq!(
                delivery.end_if_changed(state.motion_at(at(320)), None),
                (true, true)
            );
            assert_eq!(&frame(Command::STOP).unwrap()[4..7], &[0, 0, 0]);
            state.update_at(&keys, at(330));
            assert!(
                !drive.matches(&state, at(600)),
                "a second press has a different revision"
            );
        }
    }

    #[test]
    fn only_the_current_complete_voice_turn_can_authorize_one_dance() {
        let mut turn = VoiceTurn::default();
        let first = turn.begin(false).unwrap();
        assert!(!turn.consume(first));
        let second = turn.begin(false).unwrap();
        assert!(!turn.publish(first));
        assert!(turn.publish(second));
        assert!(!turn.current_action(second));
        assert!(!turn.publish(second));
        assert!(turn.consume(second));
        assert!(turn.current_action(second));
        assert!(!turn.consume(second));
        assert!(!turn.publish(second));
        let third = turn.begin(false).unwrap();
        assert!(!turn.current_action(second));
        assert!(turn.publish(third));
        turn.begin(false);
        assert!(!turn.consume(third));
    }

    #[test]
    fn classroom_turn_can_only_be_claimed_once_for_route_planning() {
        let mut turn = VoiceTurn::default();
        let voice = turn.begin(true).unwrap();
        assert!(turn.scope == super::VoiceScope::ForegroundRoute);
        assert!(turn.publish(voice));
        assert!(turn.consume(voice));
        assert!(!turn.consume(voice));
        turn.begin(false);
        assert!(turn.scope == super::VoiceScope::Legacy);
        assert!(!turn.current_action(voice));
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn foreground_transcripts_grant_only_the_action_spoken() {
        use super::{event, Duration, VoiceScope};
        for (text, forward, route, stop) in [
            ("小布米，向前走一步。", true, false, false),
            ("沿着左边的空地走，绕开椅子。", false, true, false),
            ("停下来！", false, false, true),
            ("今天深圳多少度？", false, false, false),
            ("小布米，向前走一步吗？", false, false, false),
        ] {
            let mut turn = VoiceTurn::default();
            let revision = turn.begin(true).unwrap();
            assert!(turn.publish(revision));
            let mut message = event(Vec::new(), Duration::ZERO, None);
            turn.classify_foreground(text, &mut message);
            assert_eq!(message.voice_forward_step, forward);
            assert_eq!(message.voice_route, route);
            assert_eq!(message.voice_stop, stop);
            assert_eq!(message.voice_dictation, !(forward || route || stop));
            assert_eq!(turn.scope == VoiceScope::ForegroundForward, forward);
            assert_eq!(turn.consume(revision), forward || route);
            assert!(!turn.consume(revision));
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn foreground_posture_matches_only_the_spoken_action_while_armed() {
        use super::{event, posture_scope, Command, Duration, VoiceScope};
        let mut turn = VoiceTurn::default();
        let revision = turn.begin(true).unwrap();
        assert!(turn.publish(revision));
        let mut message = event(Vec::new(), Duration::ZERO, None);
        turn.classify_foreground("小布米：挥手。", &mut message);
        assert!(message.voice_posture);
        assert!(!message.voice_route);
        assert!(!turn.allows(posture_scope(&Command::Handshake), true));
        assert!(!turn.allows(VoiceScope::ForegroundForward, true));
        assert!(!turn.allows(VoiceScope::ForegroundRoute, true));
        assert!(!turn.allows(posture_scope(&Command::Wave), false));
        assert!(turn.allows(posture_scope(&Command::Wave), true));
        assert!(turn.consume(revision));
        assert!(!turn.consume(revision));
    }

    #[test]
    fn a_background_forward_command_is_taken_once_before_renderer_dispatch() {
        let mut turn = VoiceTurn::default();
        let revision = turn.begin(false).unwrap();
        assert!(!turn.take_background_forward(revision, true, "小布米，向前走一步。"));
        assert!(turn.publish(revision));
        for phrase in ["小布米，向前走一步吗？", "小布米，走到灭火器旁边", "今天深圳多少度？"] {
            assert!(!turn.take_background_forward(revision, true, phrase));
        }
        assert!(!turn.take_background_forward(revision, false, "向前走一步"));
        assert!(turn.take_background_forward(revision, true, "小布米，向前走一步。"));
        assert!(!turn.take_background_forward(revision, true, "小布米，向前走一步。"));
        assert!(turn.current_action(revision));
        assert!(!turn.allows(super::VoiceScope::Legacy, true));
        turn.begin(false).unwrap();
        assert!(!turn.current_action(revision));
        let foreground = turn.begin(true).unwrap();
        assert!(turn.publish(foreground));
        assert!(!turn.take_background_forward(foreground, true, "向前走一步"));
    }
}
