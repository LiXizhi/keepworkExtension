//! Native ATVV dictation. Audio goes directly to Keepwork ASR; transcripts are
//! delivered only to the current editor and are never persisted or sent to MCP.
#[path = "remote_voice/asr.rs"]
pub(crate) mod asr;
#[path = "remote_voice/atvv.rs"]
mod atvv;
#[path = "remote_voice/auto_start.rs"]
mod auto_start;
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[path = "remote_voice/ble.rs"]
mod ble;
#[path = "remote_voice/buttons.rs"]
pub(crate) mod buttons;
#[path = "remote_voice/dialogue.rs"]
pub(crate) mod dialogue;
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[path = "remote_voice/focus_highlight.rs"]
mod focus_highlight;
#[path = "remote_voice/gestures.rs"]
mod gestures;
#[cfg(windows)]
#[path = "remote_voice/home_windows.rs"]
pub mod home_windows;
#[path = "remote_voice/native_input.rs"]
pub mod native_input;
#[path = "remote_voice/paired.rs"]
mod paired;
#[cfg(any(target_os = "macos", windows))]
pub(crate) use paired::connected_xiaomi_remote_names;
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[path = "remote_voice/power.rs"]
mod power;

use crate::files::atomic_json_write;
use auto_start::AutoPolicy;
use buttons::{ButtonStatus, Buttons};
use native_input::{Delivery, NativeInput};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::watch;

pub(crate) type RecordingFocus = Result<Option<tokio::sync::oneshot::Receiver<bool>>, String>;
pub(crate) enum RecordingPhase {
    Recording,
    Preview(String),
    Transcribing,
    NoAudio,
    End,
}
/// A caption shows the newest words. Keep the full transcript only in the recognizer.
pub(crate) fn preview_tail(text: &str) -> &str {
    let start = text.char_indices().rev().nth(159).map_or(0, |(i, _)| i);
    &text[start..]
}

pub(crate) type PetDelivery =
    dyn Fn(&str, &str) -> Result<tokio::sync::oneshot::Receiver<bool>, String> + Send + Sync;

pub(crate) struct RecordingFeedback {
    pub(crate) pet_delivery: Option<Box<PetDelivery>>,
    pub(crate) focus: Option<tokio::sync::oneshot::Receiver<bool>>,
    // A bound main or pet capture may deliver only during this exact presentation.
    pub(crate) window_revision: Option<u64>,
    pub(crate) notify: Box<dyn Fn(RecordingPhase) + Send + Sync>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct MainWindowVoiceState {
    pub(crate) visible: bool,
    pub(crate) revision: u64,
}

/// Subscribe after binding and also compare the current value: a transition may
/// already have happened before this receiver was created.
#[derive(Clone)]
pub(crate) struct RecordingWindow {
    expected: MainWindowVoiceState,
    changes: watch::Receiver<MainWindowVoiceState>,
}
impl RecordingWindow {
    pub(crate) fn from_receiver(changes: watch::Receiver<MainWindowVoiceState>) -> Self {
        let expected = *changes.borrow();
        Self { expected, changes }
    }
    pub(crate) fn visible(&self) -> bool {
        self.expected.visible
    }
    pub(crate) fn current(&self) -> bool {
        *self.changes.borrow() == self.expected
    }
    pub(crate) async fn changed(&mut self) {
        let _ = self.changes.changed().await;
    }
}
pub(crate) fn recording_window_current(window: &Option<RecordingWindow>) -> bool {
    window.as_ref().is_none_or(RecordingWindow::current)
}
pub(crate) async fn recording_window_changed(window: &mut Option<RecordingWindow>) {
    match window {
        Some(window) => window.changed().await,
        None => std::future::pending().await,
    }
}
impl Drop for RecordingFeedback {
    fn drop(&mut self) {
        (self.notify)(RecordingPhase::End);
    }
}
pub(crate) type RecordingTarget = Result<Option<RecordingFeedback>, String>;
/// Bound at the physical key-down. A Bumi recording can only deliver a complete
/// transcript to this capture, even if another window gains focus before release.
pub(crate) type BumiDelivery = Arc<dyn Fn(Result<&str, &str>) -> Result<(), String> + Send + Sync>;
pub(crate) enum VoiceTarget {
    Desktop,
    Bumi(BumiDelivery),
    Blocked,
}
#[cfg(any(target_os = "macos", windows))]
impl VoiceTarget {
    fn bumi_delivery(&self) -> Option<BumiDelivery> {
        match self {
            Self::Bumi(deliver) => Some(Arc::clone(deliver)),
            _ => None,
        }
    }
}
type BumiTargetCallback = dyn Fn(Instant, &str) -> VoiceTarget + Send + Sync;
type RecordingFocusCallback = dyn Fn() -> RecordingTarget + Send + Sync;
type ComposerFocusCallback = dyn Fn(u64) -> RecordingFocus + Send + Sync;

#[derive(Debug, PartialEq)]
#[allow(dead_code)]
pub(crate) enum ComposerDelivery {
    NotApplicable,
    Inserted,
}
pub(crate) type ComposerDeliveryRequest =
    Result<Option<tokio::sync::oneshot::Receiver<Result<ComposerDelivery, String>>>, String>;
type ComposerDeliveryCallback =
    dyn Fn(u64, Option<u64>, &str) -> ComposerDeliveryRequest + Send + Sync;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceConfig {
    pub device: String,
    pub auto_start: bool,
}
impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            device: String::new(),
            auto_start: true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDevice {
    pub id: String,
    pub name: String,
    pub connected: bool,
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteKeyActivity {
    pub revision: u64,
    pub pressed_keys: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSnapshot {
    pub supported: bool,
    pub running: bool,
    pub state: String,
    pub error: String,
    pub device: String,
    pub devices: Vec<VoiceDevice>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub diagnostic: String,
    pub config: VoiceConfig,
    pub buttons: ButtonStatus,
    pub auto_paused: bool,
    pub key_revision: u64,
    pub pressed_keys: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct ToolbarStatus {
    state: &'static str,
    devices: Vec<VoiceDevice>,
    error: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct DemoMode {
    active: bool,
    changed_at: Option<Instant>,
}

impl DemoMode {
    fn blocks(self, at: Instant) -> bool {
        self.active || self.changed_at.is_some_and(|changed_at| at <= changed_at)
    }
}

struct Inner {
    generation: u64,
    membership_allowed: bool,
    cancel: Option<watch::Sender<bool>>,
    native: Option<Arc<NativeInput>>,
    buttons: Buttons,
    snapshot: VoiceSnapshot,
    automatic: AutoPolicy,
    toolbar_start: bool,
    session_config: Option<VoiceConfig>,
    resume_config: Option<VoiceConfig>,
    voice_pressed: bool,
    key_activity: RemoteKeyActivity,
}
pub(crate) enum BackRoute {
    Pet,
    MainComposer,
    Native,
}

#[cfg(all(feature = "dev-bins", windows))]
pub(crate) mod windows_smoke {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::oneshot;

    /// Hold an actual production edit acknowledgement at the fixture boundary.
    /// Dropping the wrapped receiver still cancels the production wait immediately.
    pub(crate) struct AcknowledgementGate {
        arrived: Mutex<Option<oneshot::Sender<()>>>,
        release: Mutex<Option<oneshot::Sender<()>>>,
        released: Mutex<Option<oneshot::Receiver<()>>>,
    }
    impl AcknowledgementGate {
        pub(crate) fn new() -> (Arc<Self>, oneshot::Receiver<()>) {
            let (arrived, waiting) = oneshot::channel();
            let (release, released) = oneshot::channel();
            (
                Arc::new(Self {
                    arrived: Mutex::new(Some(arrived)),
                    release: Mutex::new(Some(release)),
                    released: Mutex::new(Some(released)),
                }),
                waiting,
            )
        }
        pub(crate) fn hold<T: Send + 'static>(
            &self,
            acknowledgement: oneshot::Receiver<T>,
        ) -> oneshot::Receiver<T> {
            let arrived = self.arrived.lock().unwrap().take();
            let mut released = self.released.lock().unwrap().take();
            let (mut forward, result) = oneshot::channel::<T>();
            tauri::async_runtime::spawn(async move {
                let outcome = tokio::select! {
                    biased;
                    _ = forward.closed() => return,
                    outcome = acknowledgement => outcome,
                };
                if let Some(arrived) = arrived {
                    let _ = arrived.send(());
                }
                if let Some(released) = released.as_mut() {
                    tokio::select! {
                        biased;
                        _ = forward.closed() => {},
                        _ = released => {
                            if let Ok(outcome) = outcome {
                                let _ = forward.send(outcome);
                            }
                        },
                    }
                }
            });
            result
        }
        pub(crate) fn release(&self) {
            if let Some(release) = self.release.lock().unwrap().take() {
                let _ = release.send(());
            }
        }
    }

    /// A synthetic physical press with production owner and revision binding.
    /// No BLE, HID, microphone or cloud connection is started by this fixture.
    pub(crate) struct Press {
        voice: std::sync::Weak<RemoteVoice>,
        generation: u64,
        owner: Option<Arc<RecordingFeedback>>,
        window: Option<RecordingWindow>,
    }

    impl Press {
        pub(crate) fn is_pet(&self) -> bool {
            self.owner
                .as_ref()
                .is_some_and(|owner| owner.pet_delivery.is_some())
        }

        pub(crate) fn hold_pet_acknowledgement(
            &mut self,
            gate: Arc<AcknowledgementGate>,
        ) -> Result<(), String> {
            if !self.is_pet() {
                return Err("主窗口按键必须使用生产输入框的投递回调".into());
            }
            let owner = self.owner.as_mut().ok_or("验证按键没有 owner")?;
            let owner = Arc::get_mut(owner).ok_or("验证按键的 owner 被意外共享")?;
            let pet = owner.pet_delivery.take().ok_or("桌宠投递已结束")?;
            owner.pet_delivery = Some(Box::new(move |action, text| {
                pet(action, text).map(|ack| gate.hold(ack))
            }));
            Ok(())
        }

        pub(crate) async fn confirm(&mut self) -> Result<(), String> {
            let focus = self.owner.as_mut().map_or(Ok(None), |owner| {
                Arc::get_mut(owner)
                    .ok_or_else(|| "验证按键的 owner 被意外共享".to_string())
                    .map(|owner| owner.focus.take())
            });
            super::ble::confirm_composer(focus, self.window.clone())
                .await
                .map_err(|error| format!("{error:?}"))
        }

        pub(crate) async fn deliver(&mut self, text: &str) -> Result<bool, String> {
            if !self.window.as_ref().is_none_or(RecordingWindow::current) {
                return Ok(false);
            }
            let voice = self
                .voice
                .upgrade()
                .ok_or_else(|| "验证会话已关闭".to_string())?;
            Ok(voice
                .deliver_recognition(self.generation, self.owner.as_deref(), text, true)
                .await)
        }
    }

    pub(crate) fn bind(voice: &Arc<RemoteVoice>) -> Result<Press, String> {
        let generation = {
            let mut inner = voice.inner.lock().map_err(|_| "验证会话不可用")?;
            inner.generation = inner.generation.wrapping_add(1);
            let generation = inner.generation;
            let (cancel, _) = watch::channel(false);
            inner.cancel = Some(cancel);
            inner.native = None;
            inner.membership_allowed = true;
            inner.snapshot.running = true;
            inner.snapshot.state = "ready".into();
            generation
        };
        let owner = voice.prepare_recording_focus(generation)?;
        let window = voice.recording_window(owner.as_ref());
        Ok(Press {
            voice: Arc::downgrade(voice),
            generation,
            owner: owner.map(Arc::new),
            window,
        })
    }
}

pub struct RemoteVoice {
    pub(crate) dialogue: Arc<dialogue::Dialogue>,
    config_path: PathBuf,
    inner: Mutex<Inner>,
    demo_mode: watch::Sender<DemoMode>,
    main_window: watch::Sender<MainWindowVoiceState>,
    auto_events: watch::Sender<()>,
    recording_focus: std::sync::OnceLock<Box<RecordingFocusCallback>>,
    bumi_target: std::sync::OnceLock<Box<BumiTargetCallback>>,
    composer_focus: std::sync::OnceLock<Box<ComposerFocusCallback>>,
    composer_delivery: std::sync::OnceLock<Box<ComposerDeliveryCallback>>,
    home_pressed: std::sync::OnceLock<Box<dyn Fn(u64) + Send + Sync>>,
    back_route: std::sync::OnceLock<Box<dyn Fn(u64) -> Result<BackRoute, String> + Send + Sync>>,
    key_activity_callback: std::sync::OnceLock<Box<dyn Fn(RemoteKeyActivity) + Send + Sync>>,
}
impl RemoteVoice {
    pub fn new(profile: &Path) -> Self {
        let config_path = profile.join("remote-voice/config.json");
        // Missing preferences opt into the requested paired-device default.
        // A damaged/unreadable file cannot silently undo a saved opt-out.
        let (config, error) = match std::fs::read(&config_path) {
            Ok(bytes) => match serde_json::from_slice::<VoiceConfig>(&bytes) {
                Ok(config) => (config, String::new()),
                Err(_) => (
                    VoiceConfig {
                        auto_start: false,
                        ..Default::default()
                    },
                    "遥控器配置无法读取，自动开启已暂停。请在设置中重新选择自动开启。".into(),
                ),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (VoiceConfig::default(), String::new())
            }
            Err(_) => (
                VoiceConfig {
                    auto_start: false,
                    ..Default::default()
                },
                "无法读取遥控器配置，自动开启已暂停。请检查配置文件权限。".into(),
            ),
        };
        let (auto_events, _) = watch::channel(());
        let (demo_mode, _) = watch::channel(DemoMode::default());
        let (main_window, _) = watch::channel(MainWindowVoiceState::default());
        Self {
            config_path,
            auto_events,
            demo_mode,
            main_window,
            recording_focus: std::sync::OnceLock::new(),
            bumi_target: std::sync::OnceLock::new(),
            composer_focus: std::sync::OnceLock::new(),
            composer_delivery: std::sync::OnceLock::new(),
            dialogue: Arc::new(dialogue::Dialogue::default()),
            home_pressed: std::sync::OnceLock::new(),
            back_route: std::sync::OnceLock::new(),
            key_activity_callback: std::sync::OnceLock::new(),
            inner: Mutex::new(Inner {
                generation: 0,
                membership_allowed: true,
                cancel: None,
                native: None,
                buttons: Buttons::new(),
                automatic: AutoPolicy::default(),
                toolbar_start: false,
                session_config: None,
                resume_config: None,
                voice_pressed: false,
                key_activity: RemoteKeyActivity::default(),
                snapshot: VoiceSnapshot {
                    supported: cfg!(any(target_os = "windows", target_os = "macos")),
                    running: false,
                    state: if error.is_empty() {
                        "stopped"
                    } else {
                        "auto-error"
                    }
                    .into(),
                    error,
                    device: String::new(),
                    devices: Vec::new(),
                    diagnostic: String::new(),
                    config,
                    buttons: Buttons::new().status(),
                    auto_paused: false,
                    key_revision: 0,
                    pressed_keys: Vec::new(),
                },
            }),
        }
    }
    pub fn snapshot(&self) -> VoiceSnapshot {
        let inner = self.inner.lock().unwrap();
        Self::snapshot_locked(&inner)
    }
    pub(crate) fn toolbar_status(&self) -> ToolbarStatus {
        let inner = self.inner.lock().unwrap();
        let snapshot = &inner.snapshot;
        let state = match snapshot.state.as_str() {
            // Input guards stay armed across a Windows link loss so a key can wake
            // the remote. Only a live session phase may report a connected toolbar.
            "scanning" => "searching",
            "connecting" | "preparing-microphone" => "connecting",
            "reconnecting" | "sleeping" | "stopping" => "reconnecting",
            _ if snapshot.running && inner.native.as_deref().is_some_and(NativeInput::is_armed) => {
                "connected"
            }
            "waiting-selection" if snapshot.running => "searching",
            _ if Self::toolbar_has_choices(&inner) => "select",
            _ => "idle",
        };
        ToolbarStatus {
            state,
            devices: if state == "select" {
                snapshot.devices.clone()
            } else {
                Vec::new()
            },
            error: if state == "connected" {
                String::new()
            } else {
                snapshot.error.clone()
            },
        }
    }
    pub(crate) fn should_show_setup(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        !inner.toolbar_start
            && matches!(
                inner.snapshot.state.as_str(),
                "needs-permission" | "waiting-selection"
            )
    }
    pub(crate) fn pet_readiness(&self) -> String {
        let inner = self.inner.lock().unwrap();
        let voice = &inner.snapshot;
        if voice.state == "waiting-paired"
            && voice.config.device.is_empty()
            && voice.device.is_empty()
        {
            return String::new();
        }
        voice.state.clone()
    }
    pub(crate) fn set_recording_focus(
        &self,
        callback: impl Fn() -> RecordingTarget + Send + Sync + 'static,
    ) {
        let _ = self.recording_focus.set(Box::new(callback));
    }
    pub(crate) fn set_bumi_target(
        &self,
        callback: impl Fn(Instant, &str) -> VoiceTarget + Send + Sync + 'static,
    ) {
        let _ = self.bumi_target.set(Box::new(callback));
    }
    fn voice_target_at(&self, at: Instant, source: &str) -> VoiceTarget {
        self.bumi_target
            .get()
            .map_or(VoiceTarget::Desktop, |callback| callback(at, source))
    }
    pub(crate) fn set_composer_focus(
        &self,
        callback: impl Fn(u64) -> RecordingFocus + Send + Sync + 'static,
    ) {
        let _ = self.composer_focus.set(Box::new(callback));
    }

    /// Called on the window thread. The initial value is hidden until the native
    /// window is actually visible, so startup can never route speech to a stale intent.
    pub(crate) fn sync_main_window_visible(&self, visible: bool) {
        self.main_window.send_if_modified(|state| {
            if state.visible == visible {
                return false;
            }
            state.visible = visible;
            state.revision = state.revision.wrapping_add(1);
            true
        });
    }
    pub(crate) fn main_window_visible(&self) -> bool {
        self.main_window.borrow().visible
    }
    pub(crate) fn main_window_voice_state(&self) -> MainWindowVoiceState {
        *self.main_window.borrow()
    }
    pub(crate) fn subscribe_main_window(&self) -> watch::Receiver<MainWindowVoiceState> {
        self.main_window.subscribe()
    }
    fn main_window_voice_current(&self, revision: u64) -> bool {
        let state = *self.main_window.borrow();
        state.visible && state.revision == revision
    }
    pub(crate) fn main_window_recording_window(&self, revision: u64) -> Option<RecordingWindow> {
        let expected = self.main_window_voice_state();
        (expected.visible && expected.revision == revision)
            .then(|| RecordingWindow::from_receiver(self.main_window.subscribe()))
    }
    pub(crate) fn recording_window(
        &self,
        owner: Option<&RecordingFeedback>,
    ) -> Option<RecordingWindow> {
        let target = owner?;
        if target.pet_delivery.is_none() {
            return self.main_window_recording_window(target.window_revision?);
        }
        let expected = self.main_window_voice_state();
        (!expected.visible && target.window_revision == Some(expected.revision))
            .then(|| RecordingWindow::from_receiver(self.main_window.subscribe()))
    }
    fn input_target_current(&self, generation: u64, owner: Option<&RecordingFeedback>) -> bool {
        let Some(target) = owner else {
            return self.input_allowed(generation, Instant::now());
        };
        let state = *self.main_window.borrow();
        self.input_allowed(generation, Instant::now())
            && if target.pet_delivery.is_some() {
                !state.visible && target.window_revision == Some(state.revision)
            } else {
                target
                    .window_revision
                    .is_none_or(|revision| self.main_window_voice_current(revision))
            }
    }
    pub(crate) fn composer_delivery_allowed(
        &self,
        generation: u64,
        window_revision: Option<u64>,
    ) -> bool {
        window_revision.is_none_or(|revision| self.main_window_voice_current(revision))
            && (generation == 0 || self.input_allowed(generation, Instant::now()))
    }
    pub(crate) fn set_composer_delivery(
        &self,
        callback: impl Fn(u64, Option<u64>, &str) -> ComposerDeliveryRequest + Send + Sync + 'static,
    ) {
        let _ = self.composer_delivery.set(Box::new(callback));
    }
    pub(crate) fn set_home_pressed(&self, callback: impl Fn(u64) + Send + Sync + 'static) {
        let _ = self.home_pressed.set(Box::new(callback));
    }
    pub(crate) fn set_back_route(
        &self,
        callback: impl Fn(u64) -> Result<BackRoute, String> + Send + Sync + 'static,
    ) {
        let _ = self.back_route.set(Box::new(callback));
    }
    pub(crate) fn set_key_activity_callback(
        &self,
        callback: impl Fn(RemoteKeyActivity) + Send + Sync + 'static,
    ) {
        let _ = self.key_activity_callback.set(Box::new(callback));
    }
    pub(crate) fn set_demo_mode(&self, active: bool) -> bool {
        let inner = self.inner.lock().unwrap();
        if self.demo_mode.borrow().active != active {
            inner.buttons.set_demo_mode(active);
            #[cfg(target_os = "macos")]
            dialogue::set_demo_mode(active);
            self.demo_mode.send_replace(DemoMode {
                active,
                changed_at: Some(Instant::now()),
            });
        }
        active
    }
    fn prepare_composer(&self, window_revision: Option<u64>) -> RecordingFocus {
        if self.demo_mode.borrow().active {
            return Err("演示图解正在使用遥控器。".into());
        }
        self.composer_focus
            .get()
            .map_or(Ok(None), |callback| callback(window_revision.unwrap_or(0)))
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn prepare_recording_focus(&self, generation: u64) -> RecordingTarget {
        if !self.input_allowed(generation, Instant::now()) {
            return Err("语音输入已停止。".into());
        }
        // A physical press binds exactly one owner. The main window has priority
        // while visible, including when another application currently has focus.
        let window = self.main_window_voice_state();
        if window.visible {
            let revision = window.revision;
            let ready = self.prepare_composer(Some(revision))?;
            let mut feedback = focus_highlight::start();
            feedback.focus = ready;
            feedback.window_revision = Some(revision);
            return Ok(Some(feedback));
        }
        // The host can inspect the pet state without holding the voice lock.
        let pet = self
            .recording_focus
            .get()
            .map_or(Ok(None), |callback| callback())?;
        let mut target = pet.unwrap_or_else(focus_highlight::start);
        if target.pet_delivery.is_some() {
            target.window_revision = Some(window.revision);
        }
        Ok(Some(target))
    }
    fn snapshot_locked(inner: &Inner) -> VoiceSnapshot {
        let mut snapshot = inner.snapshot.clone();
        snapshot.buttons = inner.buttons.status();
        snapshot.auto_paused = inner.automatic.suppressed && snapshot.config.auto_start;
        snapshot.key_revision = inner.key_activity.revision;
        snapshot.pressed_keys = inner.key_activity.pressed_keys.clone();
        snapshot
    }

    pub fn start(self: &Arc<Self>, config: VoiceConfig) -> Result<VoiceSnapshot, String> {
        let mut inner = self.inner.lock().unwrap();
        self.start_locked(&mut inner, config, false)?;
        Ok(Self::snapshot_locked(&inner))
    }

    pub(crate) fn connect_from_toolbar(self: &Arc<Self>, id: Option<String>) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let mut config = inner.snapshot.config.clone();
        if Self::toolbar_has_choices(&inner) {
            let id = id
                .filter(|id| inner.snapshot.devices.iter().any(|device| device.id == *id))
                .ok_or("请选择当前列表中的遥控器。")?;
            config.device = id;
        } else if id.is_some() {
            return Err("遥控器列表已更新，请重新查找。".into());
        }
        self.start_locked(&mut inner, config, true)
    }

    fn toolbar_has_choices(inner: &Inner) -> bool {
        !inner.snapshot.running
            && !inner.snapshot.devices.is_empty()
            && (matches!(
                inner.snapshot.state.as_str(),
                "waiting-selection" | "needs-permission"
            ) || (inner.toolbar_start && inner.snapshot.state == "error"))
    }

    fn start_locked(
        self: &Arc<Self>,
        inner: &mut Inner,
        mut config: VoiceConfig,
        toolbar: bool,
    ) -> Result<(), String> {
        config.device = config.device.trim().to_string();
        if config.device.len() > 256 || config.device.contains('\0') {
            return Err("蓝牙设备 ID 无效。".into());
        }
        if !inner.membership_allowed {
            return Err("此功能仅限 Keepwork SVIP 会员使用。".into());
        }
        if !inner.snapshot.supported {
            return Err("遥控器语音输入目前支持 Windows 和 macOS。".into());
        }
        if inner.snapshot.running {
            return Err("语音输入正在运行或停止中，请稍后重试。".into());
        }
        if inner.automatic.shutdown {
            return Err("客户端正在退出。".into());
        }
        if inner.automatic.asleep() {
            return Err("电脑休眠中，请在唤醒后启动。".into());
        }
        inner.resume_config = None;
        inner.toolbar_start = toolbar;
        // Both verified desktop entry points require an explicit start to request input consent.
        #[cfg(target_os = "macos")]
        if let Err(error) = NativeInput::request_permissions() {
            // Preserve the selected target. A matching automatic preference may
            // keep checking consent; a different unsaved target requires retry.
            if !toolbar
                && config.auto_start
                && inner.snapshot.config.auto_start
                && inner.snapshot.config.device == config.device
            {
                inner.automatic.explicit_start();
            } else {
                inner.automatic.block();
            }
            inner.snapshot.state = "needs-permission".into();
            inner.snapshot.error = error;
            self.auto_events.send_replace(());
            return Ok(());
        }
        inner.automatic.explicit_start();
        // The titlebar selection applies to this session. Preferences are edited in settings.
        let result = self.launch_locked(inner, config, !toolbar, toolbar);
        if result.is_err() {
            inner.automatic.block();
        }
        self.auto_events.send_replace(());
        result
    }
    fn launch_locked(
        self: &Arc<Self>,
        inner: &mut Inner,
        config: VoiceConfig,
        save: bool,
        toolbar_attempt: bool,
    ) -> Result<(), String> {
        let native = Arc::new(NativeInput::new()?);
        if save {
            atomic_json_write(&self.config_path, &config)?;
            inner.snapshot.config = config.clone();
        }
        let (cancel, receiver) = watch::channel(false);
        inner.generation += 1;
        let generation = inner.generation;
        inner.session_config = Some(config.clone());
        inner.cancel = Some(cancel);
        inner.native = Some(Arc::clone(&native));
        inner.snapshot.running = true;
        inner.snapshot.state = "scanning".into();
        inner.snapshot.error.clear();
        inner.snapshot.device.clear();
        inner.snapshot.diagnostic.clear();
        #[cfg(windows)]
        {
            let _ = inner.buttons.start();
            let guard_error = native.enable_remote_buttons().err();
            inner.buttons.set_guard_error(guard_error.as_deref());
            inner.buttons.set_demo_mode(self.demo_mode.borrow().active);
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            let service = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                let result =
                    ble::run(&service, generation, config, receiver, toolbar_attempt).await;
                service.finish(generation, result.err());
            });
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let _ = (generation, receiver, toolbar_attempt);
        Ok(())
    }
    pub(crate) fn update_key_activity(&self, generation: u64, voice_pressed: Option<bool>) {
        let updates = {
            let mut inner = self.inner.lock().unwrap();
            if inner.generation != generation || inner.cancel.as_ref().is_none_or(|c| *c.borrow()) {
                return;
            }
            let mut updates = Vec::new();
            let mut states = inner.buttons.take_pressed_states().into_iter().peekable();
            while let Some(mut pressed_keys) = states.next() {
                // Publish queued HID edges before applying the new ATVV voice edge.
                if states.peek().is_none() {
                    inner.voice_pressed = voice_pressed.unwrap_or(inner.voice_pressed);
                }
                if inner.voice_pressed {
                    pressed_keys.push("voice".into());
                }
                pressed_keys.sort();
                if pressed_keys != inner.key_activity.pressed_keys {
                    inner.key_activity.revision += 1;
                    inner.key_activity.pressed_keys = pressed_keys;
                    updates.push(inner.key_activity.clone());
                }
            }
            updates
        };
        for activity in updates {
            self.publish_key_activity(Some(activity));
        }
    }
    fn clear_key_activity(inner: &mut Inner) -> Option<RemoteKeyActivity> {
        if !inner.voice_pressed && inner.key_activity.pressed_keys.is_empty() {
            return None;
        }
        inner.voice_pressed = false;
        inner.key_activity.revision += 1;
        inner.key_activity.pressed_keys.clear();
        Some(inner.key_activity.clone())
    }
    fn publish_key_activity(&self, activity: Option<RemoteKeyActivity>) {
        if let (Some(callback), Some(activity)) = (self.key_activity_callback.get(), activity) {
            callback(activity);
        }
    }
    pub fn stop(&self) -> VoiceSnapshot {
        let (snapshot, activity) = {
            let mut inner = self.inner.lock().unwrap();
            inner.automatic.pause();
            let activity = Self::stop_locked(&mut inner);
            self.auto_events.send_replace(());
            (Self::snapshot_locked(&inner), activity)
        };
        self.publish_key_activity(activity);
        snapshot
    }
    pub(crate) fn set_membership_allowed(&self, allowed: bool) {
        let activity = {
            let mut inner = self.inner.lock().unwrap();
            if inner.membership_allowed == allowed {
                return;
            }
            inner.membership_allowed = allowed;
            inner.automatic.invalidate_probe();
            self.auto_events.send_replace(());
            if allowed || (inner.cancel.is_none() && inner.resume_config.is_none()) {
                None
            } else {
                Self::stop_locked(&mut inner)
            }
        };
        self.publish_key_activity(activity);
    }
    fn stop_locked(inner: &mut Inner) -> Option<RemoteKeyActivity> {
        inner.resume_config = None;
        inner.snapshot.devices.clear();
        inner.snapshot.diagnostic.clear();
        if let Some(cancel) = &inner.cancel {
            let _ = cancel.send(true);
        }
        inner.buttons.stop();
        if let Some(native) = &inner.native {
            native.stop();
        }
        inner.snapshot.state = if inner.snapshot.running {
            "stopping"
        } else {
            "stopped"
        }
        .into();
        inner.snapshot.error.clear();
        Self::clear_key_activity(inner)
    }
    pub fn shutdown(&self) {
        let activity = {
            let mut inner = self.inner.lock().unwrap();
            inner.automatic.close();
            let activity = Self::stop_locked(&mut inner);
            self.auto_events.send_replace(());
            activity
        };
        self.publish_key_activity(activity);
    }
    pub fn set_auto_start(&self, enabled: bool) -> Result<VoiceSnapshot, String> {
        let (snapshot, activity) = {
            let mut inner = self.inner.lock().unwrap();
            if inner.automatic.shutdown {
                return Err("客户端正在退出。".into());
            }
            let mut config = inner.snapshot.config.clone();
            config.auto_start = enabled;
            atomic_json_write(&self.config_path, &config)?;
            inner.snapshot.config = config;
            let activity = if enabled {
                if !inner.snapshot.running {
                    inner.toolbar_start = false;
                }
                inner.automatic.explicit_start();
                if !inner.snapshot.running {
                    inner.snapshot.state = "waiting-paired".into();
                    inner.snapshot.error.clear();
                }
                None
            } else {
                inner.automatic.pause();
                Self::stop_locked(&mut inner)
            };
            self.auto_events.send_replace(());
            (Self::snapshot_locked(&inner), activity)
        };
        self.publish_key_activity(activity);
        Ok(snapshot)
    }

    /// Explicit, local settings action. Discovery never arms keyboard input,
    /// opens a microphone, or connects to any candidate.
    pub fn refresh_devices(self: &Arc<Self>) -> Result<VoiceSnapshot, String> {
        let mut inner = self.inner.lock().unwrap();
        if !inner.snapshot.supported {
            return Err("遥控器语音输入目前支持 Windows 和 macOS。".into());
        }
        if inner.snapshot.running {
            return Err("请先停止语音输入，再刷新遥控器。".into());
        }
        if inner.automatic.shutdown {
            return Err("客户端正在退出。".into());
        }
        if inner.automatic.asleep() {
            return Err("电脑休眠中，请在唤醒后刷新。".into());
        }
        inner.toolbar_start = false;
        inner.automatic.block();
        inner.resume_config = None;
        inner.generation += 1;
        let generation = inner.generation;
        let (cancel, receiver) = watch::channel(false);
        inner.cancel = Some(cancel);
        inner.snapshot.running = true;
        inner.snapshot.state = "scanning".into();
        inner.snapshot.error.clear();
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            let service = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                let result = ble::scan_devices(&receiver).await;
                match result {
                    Ok(devices) => {
                        service.offer_devices(generation, devices);
                        service.finish(generation, None);
                    }
                    Err(error) => service.finish(generation, Some(error)),
                }
            });
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let _ = (generation, receiver);
        self.auto_events.send_replace(());
        Ok(Self::snapshot_locked(&inner))
    }

    fn offer_devices(&self, generation: u64, devices: Vec<VoiceDevice>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.generation != generation || inner.cancel.as_ref().is_none_or(|c| *c.borrow()) {
            return;
        }
        inner.snapshot.devices = devices;
        inner.snapshot.state = "waiting-selection".into();
        inner.snapshot.error = if inner.snapshot.devices.is_empty() {
            "未找到可选择的遥控器，请先配对并按键唤醒，再刷新设备。".into()
        } else {
            String::new()
        };
    }

    fn power_changed(&self, sleeping: bool) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.automatic.power_changed(sleeping) {
            return;
        }
        // Revoke the old recording synchronously. Its BLE task owns subscription cleanup.
        // A wake without a prior sleep notification can also invalidate a stale connection.
        if let Some(cancel) = inner.cancel.as_ref().filter(|c| !*c.borrow()) {
            cancel.send_replace(true);
            inner.resume_config = inner.session_config.take().map(|mut config| {
                if config.device.is_empty() {
                    config.device.clone_from(&inner.snapshot.device);
                }
                config
            });
        }
        if inner.resume_config.is_some() {
            inner.snapshot.state = if sleeping { "sleeping" } else { "reconnecting" }.into();
            inner.snapshot.error.clear();
            inner.snapshot.diagnostic.clear();
        }
        self.auto_events.send_replace(());
    }

    fn take_resume(inner: &mut Inner) -> Option<VoiceConfig> {
        if !inner.membership_allowed
            || inner.snapshot.running
            || inner.automatic.asleep()
            || inner.automatic.shutdown
        {
            return None;
        }
        inner.resume_config.take()
    }

    /// Passive inventory only until a paired remote is confirmed. The monitor
    /// never creates a voice session after Stop/Off/manual Start/Exit wins.
    pub fn start_automatic(
        self: &Arc<Self>,
        show_setup: impl Fn() -> bool + Send + 'static,
        foreground: impl Fn() -> bool + Send + 'static,
    ) {
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            power::observe(self);
            let mut inner = self.inner.lock().unwrap();
            if inner.automatic.monitor_started || inner.automatic.shutdown {
                return;
            }
            inner.automatic.monitor_started = true;
            let mut changes = self.auto_events.subscribe();
            let weak = Arc::downgrade(self);
            tauri::async_runtime::spawn(async move {
                let mut setup_shown = false;
                loop {
                    let Some(service) = weak.upgrade() else {
                        return;
                    };
                    // BLE discovery can find ambiguity after passive admission.
                    // Offer setup beside a focused main window, never steal
                    // focus from another app or repeatedly reopen it.
                    if !setup_shown && service.snapshot().state == "waiting-selection" {
                        setup_shown = show_setup();
                    }
                    let ticket = {
                        let mut inner = service.inner.lock().unwrap();
                        if inner.automatic.shutdown {
                            return;
                        }
                        if let Some(config) = Self::take_resume(&mut inner) {
                            // The previous generation is fully disarmed before a new one starts.
                            if let Err(error) =
                                service.launch_locked(&mut inner, config, false, false)
                            {
                                inner.automatic.block();
                                inner.snapshot.state = "error".into();
                                inner.snapshot.error = error;
                            }
                        }
                        inner
                            .automatic
                            .ticket(
                                inner.membership_allowed && inner.snapshot.config.auto_start,
                                inner.snapshot.running,
                            )
                            .map(|revision| (revision, inner.snapshot.config.clone()))
                    };
                    drop(service);
                    if let Some((revision, config)) = ticket {
                        let result = tokio::select! {
                            biased;
                            _=changes.changed()=>continue,
                            result=tokio::time::timeout(std::time::Duration::from_secs(10), paired::paired_remote(&config.device))=>result.unwrap_or_else(|_| Ok(paired::Probe::Retry("检查已配对遥控器超时，正在等待重试。".into()))),
                        };
                        if let Some(service) = weak.upgrade() {
                            let bluetooth_permission =
                                matches!(&result, Ok(paired::Probe::NeedsBluetoothPermission));
                            let needs_permission = service.apply_auto_probe(revision, result);
                            if bluetooth_permission {
                                let request = {
                                    let focused = foreground();
                                    let mut inner = service.inner.lock().unwrap();
                                    let enabled = inner.membership_allowed
                                        && inner.snapshot.config.auto_start;
                                    let running = inner.snapshot.running;
                                    inner
                                        .automatic
                                        .request_bluetooth(revision, enabled, running, focused)
                                };
                                if request {
                                    drop(service);
                                    #[cfg(target_os = "macos")]
                                    tokio::select! {
                                        biased;
                                        _ = changes.changed() => continue,
                                        _ = ble::prepare_bluetooth() => {},
                                    }
                                }
                            } else if needs_permission && !setup_shown {
                                setup_shown = show_setup();
                            }
                        }
                    }
                    tokio::select! {
                        biased;
                        result=changes.changed()=>if result.is_err() { return; },
                        _=tokio::time::sleep(std::time::Duration::from_secs(3))=>{},
                    }
                }
            });
        }
    }
    fn apply_auto_probe(
        self: &Arc<Self>,
        revision: u64,
        result: Result<paired::Probe, String>,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if !inner.automatic.accepts(
            revision,
            inner.membership_allowed && inner.snapshot.config.auto_start,
            inner.snapshot.running,
        ) {
            return false;
        }
        match result {
            Ok(paired::Probe::Waiting) => {
                inner.snapshot.state = "waiting-paired".into();
                inner.snapshot.error.clear();
            }
            Ok(paired::Probe::Retry(message)) => {
                inner.snapshot.state = "waiting-paired".into();
                inner.snapshot.error = message;
            }
            Ok(paired::Probe::NeedsPermission(message)) => {
                inner.snapshot.state = "needs-permission".into();
                inner.snapshot.error = message.into();
                return true;
            }
            Ok(paired::Probe::NeedsBluetoothPermission) => {
                inner.snapshot.state = "needs-permission".into();
                inner.snapshot.error = "已检测到遥控器。请在 Keepwork 位于前台时允许系统蓝牙授权；授权后将自动继续连接。".into();
                return true;
            }
            Ok(paired::Probe::NeedsSelection(devices)) => {
                inner.automatic.block();
                inner.snapshot.state = "waiting-selection".into();
                inner.snapshot.devices = devices;
                inner.snapshot.error.clear();
                return true;
            }
            Ok(paired::Probe::Available(device)) => {
                let mut runtime_config = inner.snapshot.config.clone();
                if runtime_config.device.is_empty() {
                    runtime_config.device = device;
                }
                inner.automatic.explicit_start();
                if let Err(error) = self.launch_locked(&mut inner, runtime_config, false, false) {
                    inner.automatic.block();
                    inner.snapshot.state = "auto-error".into();
                    inner.snapshot.error = error;
                }
            }
            Err(error) => {
                inner.automatic.block();
                inner.snapshot.state = "auto-error".into();
                inner.snapshot.error = error.chars().take(500).collect();
            }
        }
        false
    }
    pub(crate) fn current(&self, generation: u64) -> bool {
        let inner = self.inner.lock().unwrap();
        Self::session_current(&inner, generation)
    }
    fn session_current(inner: &Inner, generation: u64) -> bool {
        inner.membership_allowed
            && inner.generation == generation
            && inner.snapshot.running
            && inner.cancel.as_ref().is_some_and(|c| !*c.borrow())
    }
    pub(crate) fn input_allowed(&self, generation: u64, at: Instant) -> bool {
        let inner = self.inner.lock().unwrap();
        Self::session_current(&inner, generation) && !self.demo_mode.borrow().blocks(at)
    }
    fn update(&self, generation: u64, state: &str, error: &str, device: Option<String>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.generation != generation || inner.cancel.as_ref().is_none_or(|c| *c.borrow()) {
            return;
        }
        inner.snapshot.state = state.into();
        inner.snapshot.error = error.chars().take(500).collect();
        if let Some(device) = device {
            inner.snapshot.diagnostic.clear();
            inner.snapshot.device = device.chars().take(256).collect();
        }
    }
    fn set_diagnostic(&self, generation: u64, report: String) {
        let mut inner = self.inner.lock().unwrap();
        if inner.generation == generation
            && inner.snapshot.running
            && inner
                .cancel
                .as_ref()
                .is_some_and(|cancel| !*cancel.borrow())
        {
            inner.snapshot.diagnostic = report.chars().take(12_000).collect();
        }
    }
    fn arm(&self, generation: u64) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.generation != generation || inner.cancel.as_ref().is_none_or(|c| *c.borrow()) {
            return Err("已停止。".into());
        }
        inner.native.as_ref().ok_or("系统输入未就绪。")?.start()?;
        if inner.toolbar_start {
            inner.snapshot.devices.clear();
        }
        // Dictation remains available when the optional TV/Home listener fails.
        // Buttons owns the persistent error returned by every settings snapshot.
        let _ = inner.buttons.start();
        inner.buttons.set_demo_mode(self.demo_mode.borrow().active);
        Ok(())
    }
    fn disarm(&self, generation: u64) {
        let inner = self.inner.lock().unwrap();
        if inner.generation == generation {
            dialogue::release_device();
            #[cfg(not(windows))]
            inner.buttons.stop();
            if let Some(native) = &inner.native {
                native.disarm_ptt();
            }
        }
        drop(inner);
        self.update_key_activity(generation, Some(false));
    }
    async fn deliver_composer_text(
        &self,
        generation: u64,
        window_revision: Option<u64>,
        text: &str,
        complete: bool,
    ) -> Result<Option<Delivery>, String> {
        if !self.composer_delivery_allowed(generation, window_revision) || text.trim().is_empty() {
            return Ok(Some(Delivery::Cancelled));
        }
        if text.len() > 64_000 || text.contains('\0') {
            return Err("识别文字超出长度限制或包含无效字符。".into());
        }
        // Exact, complete commands keep their existing native semantics. A
        // partial command and ordinary sentences remain literal dictation.
        if complete
            && (native_input::is_clear_command(text) || native_input::is_submit_command(text))
        {
            return Ok(None);
        }
        let Some(callback) = self.composer_delivery.get() else {
            return Ok(None);
        };
        {
            let inner = self.inner.lock().unwrap();
            if inner
                .native
                .as_deref()
                .is_some_and(NativeInput::modifiers_down)
            {
                return Ok(Some(Delivery::ModifiersHeld));
            }
        }
        // Never hold the voice mutex while the UI resolves/edits its composer.
        let Some(ack) = callback(generation, window_revision, text)? else {
            return if window_revision.is_some() {
                Err("聊天输入框无法接收文字，请检查输入框后重试。".into())
            } else {
                Ok(None)
            };
        };
        let result = if window_revision.is_some() {
            let mut window = self.main_window_recording_window(window_revision.unwrap_or(0));
            tokio::select! {
                biased;
                _ = recording_window_changed(&mut window) => {
                    return Ok(Some(Delivery::Cancelled));
                }
                result = tokio::time::timeout(std::time::Duration::from_secs(1), ack) => result,
            }
        } else {
            tokio::time::timeout(std::time::Duration::from_secs(1), ack).await
        };
        if !self.composer_delivery_allowed(generation, window_revision) {
            return Ok(Some(Delivery::Cancelled));
        }
        match result {
            Ok(Ok(Ok(ComposerDelivery::Inserted))) => Ok(Some(Delivery::Pasted)),
            Ok(Ok(Ok(ComposerDelivery::NotApplicable))) => Ok(None),
            Ok(Ok(Err(error))) => Err(error),
            _ => Err("聊天框未确认文字写入，请先检查草稿；没有重复粘贴。".into()),
        }
    }
    async fn deliver_recognition(
        &self,
        generation: u64,
        owner: Option<&RecordingFeedback>,
        text: &str,
        complete: bool,
    ) -> bool {
        let started = Instant::now();
        if !self.input_target_current(generation, owner) {
            return false;
        }
        if let Some(edit) = owner.and_then(|target| target.pet_delivery.as_ref()) {
            {
                let mut inner = self.inner.lock().unwrap();
                if inner.generation != generation
                    || inner.cancel.as_ref().is_none_or(|c| *c.borrow())
                {
                    return false;
                }
                if inner
                    .native
                    .as_deref()
                    .is_some_and(NativeInput::modifiers_down)
                {
                    Self::input_result(&mut inner.snapshot, Ok(Delivery::ModifiersHeld));
                    return false;
                }
            }
            if text.len() > 64_000 || text.contains('\0') {
                self.update(
                    generation,
                    "input-blocked",
                    "识别文字过长或包含无效字符。",
                    None,
                );
                return false;
            }
            let (action, outcome) = if complete && native_input::is_clear_command(text) {
                ("clear", Delivery::Cleared)
            } else if complete && native_input::is_submit_command(text) {
                ("submit", Delivery::Submitted)
            } else {
                ("insert", Delivery::Pasted)
            };
            let accepted = match edit(action, if action == "insert" { text } else { "" }) {
                Ok(reply) => {
                    let mut window = self.recording_window(owner);
                    tokio::select! {
                        biased;
                        _ = recording_window_changed(&mut window) => {
                            return false;
                        }
                        result = tokio::time::timeout(std::time::Duration::from_secs(1), reply) => {
                            matches!(result, Ok(Ok(true)))
                        }
                    }
                }
                Err(_) => false,
            };
            if !self.input_target_current(generation, owner) {
                return false;
            }
            if !accepted {
                self.update(
                    generation,
                    "input-blocked",
                    "桌宠输入框已关闭或已切换。",
                    None,
                );
                return false;
            }
            if !self.input_target_current(generation, owner) {
                return false;
            }
            let mut inner = self.inner.lock().unwrap();
            if inner.generation != generation || inner.cancel.as_ref().is_none_or(|c| *c.borrow()) {
                return false;
            }
            Self::input_result(&mut inner.snapshot, Ok(outcome));
            return outcome == Delivery::Pasted;
        }
        match self
            .deliver_composer_text(
                generation,
                owner.and_then(|target| target.window_revision),
                text,
                complete,
            )
            .await
        {
            Ok(Some(delivery)) => {
                let pasted = delivery == Delivery::Pasted;
                let mut inner = self.inner.lock().unwrap();
                if inner.generation != generation
                    || inner.cancel.as_ref().is_none_or(|c| *c.borrow())
                {
                    return false;
                }
                Self::input_result(&mut inner.snapshot, Ok(delivery));
                return pasted;
            }
            Err(error) => {
                self.update(generation, "input-blocked", &error, None);
                return false;
            }
            // Only an explicitly untouched, inapplicable target may use the
            // legacy current-focus native path. Unknown edits never get replayed.
            Ok(None) => {}
        }
        if !self.input_target_current(generation, owner) {
            return false;
        }
        let mut inner = self.inner.lock().unwrap();
        if !Self::session_current(&inner, generation) || self.demo_mode.borrow().blocks(started) {
            return false;
        }
        let Some(native) = &inner.native else {
            return false;
        };
        let result = if complete {
            native.deliver(text)
        } else {
            native.deliver_literal(text)
        };
        let pasted = matches!(result, Ok(Delivery::Pasted));
        Self::input_result(&mut inner.snapshot, result);
        pasted
    }
    fn poll_clear(&self, generation: u64) -> bool {
        let inner = self.inner.lock().unwrap();
        Self::session_current(&inner, generation)
            && !self.demo_mode.borrow().active
            && inner.buttons.poll_clear()
    }
    fn dispatch_home(&self, generation: u64) {
        self.update_key_activity(generation, None);
        let pressed = {
            let inner = self.inner.lock().unwrap();
            Self::session_current(&inner, generation)
                && !self.demo_mode.borrow().active
                && inner.buttons.poll_home()
        };
        if pressed {
            if let Some(callback) = self.home_pressed.get() {
                callback(generation);
            }
        }
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub(super) fn dispatch_idle_buttons(&self, generation: u64) {
        self.dispatch_home(generation);
        if self.poll_clear(generation) {
            self.clear(generation);
        }
    }
    fn finish_pet_back(&self, generation: u64) {
        if !matches!(
            self.snapshot().state.as_str(),
            "scanning" | "connecting" | "reconnecting" | "preparing-microphone"
        ) {
            self.update(generation, "ready", "", None);
        }
    }
    // The BLE loop cancels the utterance before invoking this mutation.
    fn clear(&self, generation: u64) {
        let started = Instant::now();
        if !self.input_allowed(generation, started) || self.dialogue.exit("back") {
            return;
        }
        // The window queries may need the UI thread. Keep the voice mutex free.
        if let Some(route) = self.back_route.get() {
            match route(generation) {
                Ok(BackRoute::Pet) => {
                    self.finish_pet_back(generation);
                    return;
                }
                Err(error) => {
                    self.update(generation, "input-blocked", &error, None);
                    return;
                }
                Ok(BackRoute::MainComposer) => {
                    self.update(generation, "cleared", "", None);
                    return;
                }
                Ok(BackRoute::Native) => {}
            }
        }
        let native = {
            let inner = self.inner.lock().unwrap();
            if !Self::session_current(&inner, generation) || self.demo_mode.borrow().blocks(started)
            {
                return;
            }
            let Some(native) = inner.native.clone() else {
                return;
            };
            native
        };
        // A cold external editor can take a few seconds to expose its text field.
        // Keep settings and session cancellation available during that AX lookup.
        let result = native.clear_back();
        let mut inner = self.inner.lock().unwrap();
        if inner.generation != generation || inner.cancel.as_ref().is_none_or(|c| *c.borrow()) {
            return;
        }
        Self::input_result(&mut inner.snapshot, result);
    }
    fn input_result(snapshot: &mut VoiceSnapshot, result: Result<Delivery, String>) {
        match result {
            Ok(Delivery::Submitted) => {
                snapshot.state = "submitted".into();
                snapshot.error.clear();
            }
            Ok(Delivery::Pasted) => {
                snapshot.state = "pasted".into();
                snapshot.error.clear();
            }
            Ok(Delivery::Cleared) => {
                snapshot.state = "cleared".into();
                snapshot.error.clear();
            }
            Ok(Delivery::NotEditable) => {
                snapshot.state = "input-blocked".into();
                snapshot.error =
                    "当前录音/识别已取消。请先点击可编辑输入框，再清空；未发送删除按键。".into();
            }
            Ok(Delivery::ModifiersHeld) => {
                snapshot.state = "input-blocked".into();
                snapshot.error =
                    "请先松开 Ctrl、Alt、Shift、Command 或 Win 修饰键，再重新录制。".into();
            }
            Ok(Delivery::Cancelled) => {}
            Err(error) => {
                snapshot.state = "error".into();
                snapshot.error = error;
            }
        }
    }
    fn finish(&self, generation: u64, error: Option<String>) {
        let activity = {
            let mut inner = self.inner.lock().unwrap();
            if inner.generation != generation {
                return;
            }
            inner.buttons.stop();
            if let Some(native) = inner.native.take() {
                native.stop();
            }
            let cancelled = inner.cancel.take().is_none_or(|c| *c.borrow());
            inner.session_config = None;
            inner.snapshot.running = false;
            let activity = Self::clear_key_activity(&mut inner);
            if inner.resume_config.is_some() {
                inner.snapshot.state = if inner.automatic.asleep() {
                    "sleeping"
                } else {
                    "reconnecting"
                }
                .into();
                inner.snapshot.error.clear();
                self.auto_events.send_replace(());
            } else if let Some(error) = error.filter(|_| !cancelled) {
                // The BLE loop has already handled retryable radio/transport failures.
                inner.automatic.block();
                inner.snapshot.state = "error".into();
                inner.snapshot.error = error;
            } else if !cancelled && inner.snapshot.state == "waiting-selection" {
                inner.automatic.block();
            } else {
                inner.snapshot.state = "stopped".into();
                inner.snapshot.error.clear();
            }
            activity
        };
        self.publish_key_activity(activity);
    }
}
impl Drop for RemoteVoice {
    fn drop(&mut self) {
        self.shutdown();
    }
}
pub(super) async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    loop {
        if *cancel.borrow() {
            return;
        }
        if cancel.changed().await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_configuration_keeps_device_and_opts_into_pairing_without_restoring_legacy_environment() {
        let dir = std::env::temp_dir().join(format!("voice-migration-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("remote-voice")).unwrap();
        std::fs::write(
            dir.join("remote-voice/config.json"),
            br#"{"python":"old-exe","model":"old-model","device":"RC003"}"#,
        )
        .unwrap();
        let voice = RemoteVoice::new(&dir);
        let snapshot = voice.snapshot();
        assert_eq!(snapshot.config.device, "RC003");
        assert!(snapshot.config.auto_start);
        assert!(!snapshot.running);
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(!json.contains("old-exe") && !json.contains("old-model"));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[tokio::test]
    async fn cancelled_generation_never_changes_status_or_delivers_late_text() {
        let voice = RemoteVoice::new(Path::new("unused-voice-fixture"));
        let (cancel, _receiver) = watch::channel(false);
        {
            let mut inner = voice.inner.lock().unwrap();
            inner.generation = 1;
            inner.cancel = Some(cancel);
            inner.snapshot.running = true;
        }
        voice.update(1, "recording", "", None);
        voice.set_diagnostic(1, "selected device metadata".into());
        assert_eq!(voice.snapshot().diagnostic, "selected device metadata");
        assert_eq!(voice.snapshot().state, "recording");
        voice.stop();
        voice.set_diagnostic(1, "late metadata".into());
        assert!(voice.snapshot().diagnostic.is_empty());
        voice.update(1, "pasted", "", None);
        voice
            .deliver_recognition(1, None, "private transcript", true)
            .await;
        voice
            .deliver_recognition(1, None, "发送提示词。", true)
            .await;
        assert_eq!(voice.snapshot().state, "stopping");
        voice.finish(1, Some("late network failure".into()));
        assert_eq!(voice.snapshot().state, "stopped");
        assert!(!serde_json::to_string(&voice.snapshot())
            .unwrap()
            .contains("private transcript"));
    }

    #[test]
    fn key_activity_deduplicates_edges_and_stale_generations_cannot_change_the_guide() {
        let voice = RemoteVoice::new(Path::new("unused-voice-fixture"));
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        voice.set_key_activity_callback(move |activity| sink.lock().unwrap().push(activity));
        let (cancel, _receiver) = watch::channel(false);
        {
            let mut inner = voice.inner.lock().unwrap();
            inner.generation = 3;
            inner.cancel = Some(cancel);
            inner.snapshot.running = true;
        }
        voice.update_key_activity(3, Some(true));
        voice.update_key_activity(3, Some(true));
        assert_eq!(voice.snapshot().pressed_keys, ["voice"]);
        voice.update_key_activity(2, Some(false));
        assert_eq!(voice.snapshot().pressed_keys, ["voice"]);
        voice.update_key_activity(3, Some(false));
        assert!(voice.snapshot().pressed_keys.is_empty());
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].revision, 1);
        assert_eq!(events[0].pressed_keys, ["voice"]);
        assert_eq!(events[1].revision, 2);
        assert!(events[1].pressed_keys.is_empty());
    }

    #[tokio::test]
    async fn demo_mode_continues_key_activity_and_requires_a_fresh_action_after_exit() {
        let _exclusive = dialogue::TEST_OWNER_LOCK.lock().await;
        let voice = RemoteVoice::new(Path::new("unused-voice-fixture"));
        let (cancel, _receiver) = watch::channel(false);
        {
            let mut inner = voice.inner.lock().unwrap();
            inner.generation = 1;
            inner.cancel = Some(cancel);
            inner.snapshot.running = true;
        }
        let before = Instant::now();
        assert!(voice.input_allowed(1, before));
        assert!(voice.set_demo_mode(true));
        let during = Instant::now();
        let blocked_during_demo = !voice.input_allowed(1, during);
        voice.update_key_activity(1, Some(true));
        let pressed = voice.snapshot().pressed_keys;
        voice.update_key_activity(1, Some(false));
        let released = voice.snapshot().pressed_keys;
        let enabled = voice.set_demo_mode(false);

        assert!(blocked_during_demo);
        assert_eq!(pressed, ["voice"]);
        assert!(released.is_empty());
        assert!(!enabled);
        assert!(!voice.input_allowed(1, before));
        assert!(!voice.input_allowed(1, during));
        let after =
            voice.demo_mode.borrow().changed_at.unwrap() + std::time::Duration::from_nanos(1);
        assert!(voice.input_allowed(1, after));
    }

    #[test]
    fn diagnostic_is_bounded_local_metadata_for_only_the_current_device_generation() {
        let voice = RemoteVoice::new(Path::new("unused-voice-fixture"));
        assert!(serde_json::to_value(voice.snapshot())
            .unwrap()
            .get("diagnostic")
            .is_none());
        let (cancel, _receiver) = watch::channel(false);
        {
            let mut inner = voice.inner.lock().unwrap();
            inner.generation = 2;
            inner.cancel = Some(cancel);
            inner.snapshot.running = true;
        }
        voice.set_diagnostic(2, "语".repeat(20_000));
        assert_eq!(voice.snapshot().diagnostic.chars().count(), 12_000);
        voice.set_diagnostic(1, "previous generation".into());
        assert_eq!(voice.snapshot().diagnostic.chars().count(), 12_000);
        voice.update(2, "connecting", "", Some("another-device".into()));
        assert!(voice.snapshot().diagnostic.is_empty());
        voice.set_diagnostic(2, "current metadata".into());
        voice.finish(2, Some("missing supported service".into()));
        assert_eq!(
            voice.snapshot().diagnostic,
            "current metadata",
            "failure retains a report for copying"
        );
        voice.set_diagnostic(2, "late metadata after finish".into());
        assert_eq!(voice.snapshot().diagnostic, "current metadata");
        voice.stop();
        assert!(voice.snapshot().diagnostic.is_empty());
    }

    fn auto_profile(name: &str) -> PathBuf {
        let profile =
            std::env::temp_dir().join(format!("voice-auto-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(profile.join("remote-voice")).unwrap();
        profile
    }
    fn assert_no_native_session(voice: &RemoteVoice) {
        let inner = voice.inner.lock().unwrap();
        assert_eq!(inner.generation, 0);
        assert!(inner.native.is_none());
        assert!(inner.cancel.is_none());
        assert!(!inner.snapshot.running);
        assert!(!inner.buttons.poll_clear());
        assert!(!inner.buttons.poll_home());
    }

    fn selection_fixture() -> Vec<VoiceDevice> {
        [
            "12345678-1234-5678-1234-567812345671",
            "12345678-1234-5678-1234-567812345672",
        ]
        .into_iter()
        .map(|id| VoiceDevice {
            id: id.into(),
            name: "同名遥控器".into(),
            connected: true,
        })
        .collect()
    }

    #[test]
    fn ambiguous_inventory_offers_choices_without_input_or_persisting_a_default() {
        let profile = auto_profile("selection");
        let voice = Arc::new(RemoteVoice::new(&profile));
        let revision = voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .unwrap();
        let devices = selection_fixture();
        assert!(
            voice.apply_auto_probe(revision, Ok(paired::Probe::NeedsSelection(devices.clone())))
        );
        let snapshot = voice.snapshot();
        assert_eq!(snapshot.state, "waiting-selection");
        assert_eq!(snapshot.devices, devices);
        assert!(snapshot.config.device.is_empty());
        assert!(!voice.config_path.exists());
        assert_no_native_session(&voice);
        // Losing the other candidate cannot silently turn a pending choice into
        // automatic admission. Only a fresh, explicit settings action resumes it.
        voice.apply_auto_probe(
            revision,
            Ok(paired::Probe::Available(devices[0].id.clone())),
        );
        assert_eq!(voice.snapshot().state, "waiting-selection");
        assert_no_native_session(&voice);
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn discovery_cleanup_preserves_choices_but_stop_and_new_generations_revoke_late_results() {
        for stop in [false, true] {
            let profile = auto_profile("selection-cleanup");
            let voice = RemoteVoice::new(&profile);
            let (cancel, _receiver) = watch::channel(false);
            {
                let mut inner = voice.inner.lock().unwrap();
                inner.generation = 1;
                inner.cancel = Some(cancel);
                inner.snapshot.running = true;
            }
            voice.offer_devices(0, selection_fixture());
            assert!(
                voice.snapshot().devices.is_empty(),
                "obsolete discovery must not publish devices"
            );
            voice.offer_devices(1, selection_fixture());
            if stop {
                voice.stop();
                voice.offer_devices(1, selection_fixture());
            }
            voice.finish(1, None);
            let snapshot = voice.snapshot();
            assert!(!snapshot.running);
            assert_eq!(
                snapshot.state,
                if stop { "stopped" } else { "waiting-selection" }
            );
            assert_eq!(snapshot.devices.len(), if stop { 0 } else { 2 });
            assert!(snapshot.config.device.is_empty());
            assert!(!voice.config_path.exists());
            voice.offer_devices(1, selection_fixture());
            assert_eq!(
                voice.snapshot().state,
                snapshot.state,
                "completed discovery no longer owns the state"
            );
            drop(voice);
            std::fs::remove_dir_all(profile).unwrap();
        }
    }

    #[test]
    fn selected_target_persists_through_preference_changes_restart_and_wake() {
        let profile = auto_profile("selected-target");
        let config = VoiceConfig {
            device: selection_fixture()[1].id.clone(),
            auto_start: false,
        };
        atomic_json_write(&profile.join("remote-voice/config.json"), &config).unwrap();
        let voice = RemoteVoice::new(&profile);
        voice.set_auto_start(true).unwrap();
        let reopened = RemoteVoice::new(&profile);
        assert_eq!(reopened.snapshot().config.device, config.device);
        let (cancel, _receiver) = watch::channel(false);
        {
            let mut inner = voice.inner.lock().unwrap();
            inner.session_config = Some(inner.snapshot.config.clone());
            inner.snapshot.running = true;
            inner.cancel = Some(cancel);
            inner.generation = 1;
        }
        voice.power_changed(true);
        voice.finish(1, None);
        voice.power_changed(false);
        assert_eq!(
            RemoteVoice::take_resume(&mut voice.inner.lock().unwrap())
                .unwrap()
                .device,
            config.device
        );
        drop((voice, reopened));
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn automatic_start_defaults_true_for_new_and_valid_legacy_configs_but_preserves_explicit_false()
    {
        assert!(VoiceConfig::default().auto_start);
        for (json, expected) in [
            (None, true),
            (Some("{}"), true),
            (Some(r#"{"device":"saved-device"}"#), true),
            (
                Some(r#"{"device":"saved-device","autoStart":false}"#),
                false,
            ),
        ] {
            let profile = auto_profile("config");
            let path = profile.join("remote-voice/config.json");
            if let Some(json) = json {
                std::fs::write(&path, json).unwrap();
            }
            let voice = RemoteVoice::new(&profile);
            assert_eq!(voice.snapshot().config.auto_start, expected);
            assert_no_native_session(&voice);
            if let Some(json) = json {
                assert_eq!(std::fs::read_to_string(&path).unwrap(), json);
            } else {
                assert!(
                    !path.exists(),
                    "reading defaults does not write preferences"
                );
            }
            drop(voice);
            std::fs::remove_dir_all(profile).unwrap();
        }
    }

    #[test]
    fn damaged_or_unreadable_preferences_fail_closed_without_overwriting_user_data() {
        let profile = auto_profile("damaged");
        let path = profile.join("remote-voice/config.json");
        let damaged = b"{this is not valid json";
        std::fs::write(&path, damaged).unwrap();
        let voice = RemoteVoice::new(&profile);
        assert!(!voice.snapshot().config.auto_start);
        assert_eq!(voice.snapshot().state, "auto-error");
        assert!(!voice.snapshot().error.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        assert_no_native_session(&voice);
        drop(voice);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap(); // Read error works on every platform without chmod/elevation.
        let voice = RemoteVoice::new(&profile);
        assert!(!voice.snapshot().config.auto_start && path.is_dir());
        assert_no_native_session(&voice);
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn automatic_preference_persists_while_manual_stop_only_suppresses_this_process() {
        let profile = auto_profile("preference");
        let voice = RemoteVoice::new(&profile);
        voice.stop();
        assert!(voice.snapshot().config.auto_start && voice.snapshot().auto_paused);
        let reopened = RemoteVoice::new(&profile);
        assert!(reopened.snapshot().config.auto_start && !reopened.snapshot().auto_paused);
        assert!(!voice.set_auto_start(false).unwrap().config.auto_start);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(voice.config_path.clone()).unwrap()).unwrap();
        assert_eq!(saved["autoStart"], false);
        let disabled = RemoteVoice::new(&profile);
        assert!(!disabled.snapshot().config.auto_start);
        assert!(voice.set_auto_start(true).unwrap().config.auto_start);
        let enabled = RemoteVoice::new(&profile);
        assert!(enabled.snapshot().config.auto_start && !enabled.snapshot().auto_paused);
        for instance in [&voice, &reopened, &disabled, &enabled] {
            assert_no_native_session(instance);
        }
        drop((voice, reopened, disabled, enabled));
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn stop_off_manual_start_intent_and_shutdown_all_reject_late_paired_probe_results() {
        for intent in 0..4 {
            let profile = auto_profile("stale");
            let voice = Arc::new(RemoteVoice::new(&profile));
            let revision = voice
                .inner
                .lock()
                .unwrap()
                .automatic
                .ticket(true, false)
                .unwrap();
            match intent {
                0 => {
                    voice.stop();
                }
                1 => {
                    voice.set_auto_start(false).unwrap();
                }
                2 => voice.inner.lock().unwrap().automatic.explicit_start(),
                _ => voice.shutdown(),
            }
            let state = voice.snapshot().state;
            // This is deliberately an invalidated Some result: never exercise
            // the valid launch branch or create a real BLE/native session.
            voice.apply_auto_probe(
                revision,
                Ok(paired::Probe::Available(
                    "stale-device-must-never-launch".into(),
                )),
            );
            voice.apply_auto_probe(revision, Err("stale permission error".into()));
            assert_eq!(voice.snapshot().state, state);
            assert_no_native_session(&voice);
            drop(voice);
            std::fs::remove_dir_all(profile).unwrap();
        }
    }

    #[test]
    fn missing_setup_keeps_rechecking_passively_and_stop_cancels_the_hint() {
        let profile = auto_profile("permission");
        let voice = Arc::new(RemoteVoice::new(&profile));
        let ticket = voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .unwrap();
        assert!(voice.apply_auto_probe(ticket, Ok(paired::Probe::NeedsPermission("Bluetooth"))));
        assert_eq!(voice.snapshot().state, "needs-permission");
        assert_no_native_session(&voice);
        assert!(!voice.apply_auto_probe(ticket, Ok(paired::Probe::Waiting)));
        assert_eq!(voice.snapshot().state, "waiting-paired");
        voice.stop();
        assert!(!voice.apply_auto_probe(ticket, Ok(paired::Probe::NeedsPermission("Bluetooth"))));
        assert_eq!(voice.snapshot().state, "stopped");
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn no_paired_device_does_not_launch_and_probe_errors_block_repeated_automatic_attempts() {
        let profile = auto_profile("empty-or-denied");
        let voice = Arc::new(RemoteVoice::new(&profile));
        let revision = voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .unwrap();
        voice.apply_auto_probe(revision, Ok(paired::Probe::Waiting));
        assert_eq!(voice.snapshot().state, "waiting-paired");
        assert_no_native_session(&voice);
        voice.apply_auto_probe(revision, Err("permission denied fixture".into()));
        assert_eq!(voice.snapshot().state, "auto-error");
        assert!(voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .is_none());
        voice.apply_auto_probe(revision, Ok(paired::Probe::Waiting));
        assert_eq!(voice.snapshot().error, "permission denied fixture");
        assert_no_native_session(&voice);
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    fn active_voice_before_sleep(
        auto_start: bool,
    ) -> (RemoteVoice, watch::Receiver<bool>, PathBuf) {
        let profile = auto_profile("wake");
        let voice = RemoteVoice::new(&profile);
        let (cancel, stopped) = watch::channel(false);
        {
            let mut inner = voice.inner.lock().unwrap();
            inner.snapshot.config.auto_start = auto_start;
            inner.session_config = Some(inner.snapshot.config.clone());
            inner.snapshot.device = "connected-remote".into();
            inner.snapshot.running = true;
            inner.generation = 1;
            inner.cancel = Some(cancel);
        }
        (voice, stopped, profile)
    }

    #[test]
    fn toolbar_never_reports_a_disconnected_or_stopping_session_as_connected() {
        let (voice, _stopped, profile) = active_voice_before_sleep(true);
        let native = Arc::new(NativeInput::new().unwrap());
        native.enable_remote_buttons().unwrap();
        native.start().unwrap();
        voice.inner.lock().unwrap().native = Some(native);
        voice.update(1, "ready", "", None);
        assert_eq!(voice.toolbar_status().state, "connected");

        // Windows retains the input guards while the BLE link is down so a
        // button press can wake the remote. Input readiness is not link health.
        voice.update(1, "reconnecting", "遥控器蓝牙已断开。", None);
        assert!(voice
            .inner
            .lock()
            .unwrap()
            .native
            .as_deref()
            .is_some_and(NativeInput::is_armed));
        assert_eq!(voice.toolbar_status().state, "reconnecting");
        assert_eq!(voice.snapshot().state, "reconnecting");

        voice.update(1, "ready", "", None);
        assert_eq!(voice.toolbar_status().state, "connected");
        voice.power_changed(true);
        assert_eq!(voice.toolbar_status().state, "reconnecting");
        voice.power_changed(false);
        assert_eq!(voice.toolbar_status().state, "reconnecting");

        voice.stop();
        assert_eq!(voice.toolbar_status().state, "reconnecting");
        voice.finish(1, None);
        assert_eq!(voice.toolbar_status().state, "idle");
        assert_eq!(voice.snapshot().state, "stopped");
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn wake_restarts_only_the_previous_remote_after_cleanup_even_with_auto_start_off() {
        for auto in [false, true] {
            for wake_before_cleanup in [false, true] {
                let (voice, stopped, profile) = active_voice_before_sleep(auto);
                voice.power_changed(true);
                assert!(*stopped.borrow());
                assert!(!voice.current(1));
                assert_eq!(voice.snapshot().state, "sleeping");
                if wake_before_cleanup {
                    voice.power_changed(false);
                }
                assert!(RemoteVoice::take_resume(&mut voice.inner.lock().unwrap()).is_none());
                voice.finish(1, Some("old Bluetooth error".into()));
                if !wake_before_cleanup {
                    assert!(RemoteVoice::take_resume(&mut voice.inner.lock().unwrap()).is_none());
                    voice.power_changed(false);
                }
                voice.power_changed(false);
                let mut inner = voice.inner.lock().unwrap();
                let selected = RemoteVoice::take_resume(&mut inner).unwrap();
                assert_eq!(selected.device, "connected-remote");
                assert_eq!(selected.auto_start, auto);
                assert!(RemoteVoice::take_resume(&mut inner).is_none());
                drop(inner);
                drop(voice);
                std::fs::remove_dir_all(profile).unwrap();
            }
        }
    }

    #[test]
    fn stop_off_and_exit_win_even_if_wake_and_old_cleanup_are_pending() {
        for intent in 0..3 {
            let (voice, _, profile) = active_voice_before_sleep(true);
            voice.power_changed(true);
            match intent {
                0 => {
                    voice.stop();
                }
                1 => {
                    voice.set_auto_start(false).unwrap();
                }
                _ => voice.shutdown(),
            }
            voice.power_changed(false);
            voice.finish(1, None);
            let mut inner = voice.inner.lock().unwrap();
            assert!(RemoteVoice::take_resume(&mut inner).is_none());
            assert!(inner
                .automatic
                .ticket(inner.snapshot.config.auto_start, false)
                .is_none());
            drop(inner);
            drop(voice);
            std::fs::remove_dir_all(profile).unwrap();
        }
    }

    #[test]
    fn wake_invalidates_stale_inventory_and_transient_probe_errors_stay_retryable() {
        let profile = auto_profile("wake-probe");
        let voice = Arc::new(RemoteVoice::new(&profile));
        let old = voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .unwrap();
        voice.power_changed(true);
        assert!(voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .is_none());
        voice.power_changed(false);
        voice.apply_auto_probe(old, Err("stale failure".into()));
        let fresh = voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .unwrap();
        voice.apply_auto_probe(fresh, Ok(paired::Probe::Retry("radio starting".into())));
        assert_eq!(voice.snapshot().state, "waiting-paired");
        assert!(voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .accepts(fresh, true, false));
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[tokio::test]
    async fn main_composer_acknowledges_literal_text_without_native_paste_or_holding_voice_lock() {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        let voice = Arc::new(voice);
        voice.sync_main_window_visible(true);
        let weak = Arc::downgrade(&voice);
        let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
        assert_eq!(owner.window_revision, Some(1));
        let edits = Arc::new(Mutex::new(Vec::new()));
        let recorded = edits.clone();
        voice.set_composer_delivery(move |generation, window_revision, text| {
            assert_eq!(window_revision, Some(1));
            let current = weak.upgrade().unwrap();
            assert!(
                current.inner.try_lock().is_ok(),
                "UI delivery must not inherit the voice lock"
            );
            assert_eq!(generation, 1);
            recorded.lock().unwrap().push(text.to_owned());
            let (send, ack) = tokio::sync::oneshot::channel();
            send.send(Ok(ComposerDelivery::Inserted)).unwrap();
            Ok(Some(ack))
        });
        for (text, complete) in [
            ("你好\n第二行 <img onerror=alert(1)>", true),
            ("发送提示词", false),
            ("清除提示词", false),
        ] {
            assert!(
                voice
                    .deliver_recognition(1, Some(&owner), text, complete)
                    .await
            );
            assert_eq!(voice.snapshot().state, "pasted");
            assert_eq!(edits.lock().unwrap().last().unwrap(), text);
        }
        for text in ["发送提示词。", "清除提示词"] {
            assert_eq!(
                voice
                    .deliver_composer_text(1, Some(1), text, true)
                    .await
                    .unwrap(),
                None
            );
        }
        assert_eq!(
            edits.lock().unwrap().len(),
            3,
            "exact complete commands must not become literal edits"
        );
        voice.stop();
        assert!(!voice.deliver_recognition(1, None, "late", true).await);
        assert_eq!(edits.lock().unwrap().len(), 3);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[tokio::test]
    async fn only_an_explicitly_untouched_composer_can_decline_to_native_delivery() {
        for synchronous in [true, false] {
            let (voice, _stop, profile) = active_voice_before_sleep(true);
            voice.set_composer_delivery(move |_, _, _| {
                if synchronous {
                    return Ok(None);
                }
                let (send, ack) = tokio::sync::oneshot::channel();
                send.send(Ok(ComposerDelivery::NotApplicable)).unwrap();
                Ok(Some(ack))
            });
            assert_eq!(
                voice
                    .deliver_composer_text(1, None, "literal", true)
                    .await
                    .unwrap(),
                None
            );
            std::fs::remove_dir_all(profile).unwrap();
        }
    }

    #[tokio::test]
    async fn rejected_dropped_and_timed_out_composer_edits_never_fall_back_or_report_pasted() {
        for mode in 0..4 {
            let (voice, _stop, profile) = active_voice_before_sleep(true);
            let held = Arc::new(Mutex::new(None));
            let pending = held.clone();
            voice.set_composer_delivery(move |_, _, _| {
                if mode == 0 {
                    return Err("主聊天已切换".into());
                }
                let (send, ack) = tokio::sync::oneshot::channel();
                match mode {
                    1 => {
                        send.send(Err("编辑已取消".into())).unwrap();
                    }
                    2 => drop(send),
                    _ => {
                        *pending.lock().unwrap() = Some(send);
                    }
                }
                Ok(Some(ack))
            });
            assert!(
                !voice
                    .deliver_recognition(1, None, "never replay this", true)
                    .await
            );
            let snapshot = voice.snapshot();
            assert_eq!(snapshot.state, "input-blocked");
            assert!(!snapshot.error.is_empty());
            assert!(!serde_json::to_string(&snapshot)
                .unwrap()
                .contains("never replay this"));
            std::fs::remove_dir_all(profile).unwrap();
        }
    }

    #[tokio::test]
    async fn cancelling_a_composer_request_preserves_stop_and_never_falls_back() {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        let pending = Arc::new(Mutex::new(None));
        let slot = pending.clone();
        voice.set_composer_delivery(move |_, _, _| {
            let (send, ack) = tokio::sync::oneshot::channel();
            *slot.lock().unwrap() = Some(send);
            Ok(Some(ack))
        });
        let edit = voice.deliver_composer_text(1, None, "cancelled", true);
        let cancel = async {
            tokio::task::yield_now().await;
            voice.stop();
            pending
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(Ok(ComposerDelivery::Inserted))
                .unwrap();
        };
        let (result, ()) = tokio::join!(edit, cancel);
        assert_eq!(result.unwrap(), Some(Delivery::Cancelled));
        assert_eq!(voice.snapshot().state, "stopping");
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[tokio::test]
    async fn pet_final_edits_use_the_press_owner_including_partial_commands_and_rejected_edits() {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        let edits = Arc::new(Mutex::new(Vec::new()));
        let recorded = edits.clone();
        let owner = RecordingFeedback {
            focus: None,
            window_revision: Some(voice.main_window_voice_state().revision),
            notify: Box::new(|_| {}),
            pet_delivery: Some(Box::new(move |action, text| {
                recorded
                    .lock()
                    .unwrap()
                    .push((action.to_owned(), text.to_owned()));
                let (reply, ack) = tokio::sync::oneshot::channel();
                reply.send(text != "hidden").unwrap();
                Ok(ack)
            })),
        };
        for (text, complete, action, state) in [
            ("draft", true, "insert", "pasted"),
            ("发送提示词。", true, "submit", "submitted"),
            ("清除提示词", true, "clear", "cleared"),
            ("发送提示词", false, "insert", "pasted"),
            ("hidden", true, "insert", "input-blocked"),
        ] {
            voice
                .deliver_recognition(1, Some(&owner), text, complete)
                .await;
            assert_eq!(voice.snapshot().state, state);
            assert_eq!(
                edits.lock().unwrap().last().unwrap(),
                &(
                    action.into(),
                    if action == "insert" { text } else { "" }.into()
                )
            );
        }
        voice.stop();
        voice
            .deliver_recognition(1, Some(&owner), "late", true)
            .await;
        assert_eq!(edits.lock().unwrap().len(), 5);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn pet_focus_cannot_rebind_after_main_is_shown_and_hidden() {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        let voice = Arc::new(voice);
        let window = Arc::downgrade(&voice);
        voice.set_recording_focus(move || {
            let voice = window.upgrade().unwrap();
            voice.sync_main_window_visible(true);
            voice.sync_main_window_visible(false);
            Ok(Some(RecordingFeedback {
                pet_delivery: Some(Box::new(|_, _| unreachable!())),
                focus: None,
                window_revision: None,
                notify: Box::new(|_| {}),
            }))
        });
        let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
        assert!(!voice.input_target_current(1, Some(&owner)));
        assert!(voice.recording_window(Some(&owner)).is_none());
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn each_press_rebinds_the_visible_main_window_or_pet_and_duplicate_state_keeps_owner() {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        let targets = Arc::new(Mutex::new(Vec::new()));
        let recorded = targets.clone();
        voice.set_composer_focus(move |revision| {
            recorded.lock().unwrap().push(format!("main:{revision}"));
            let (ready, focus) = tokio::sync::oneshot::channel();
            ready.send(true).unwrap();
            Ok(Some(focus))
        });
        let recorded = targets.clone();
        voice.set_recording_focus(move || {
            recorded.lock().unwrap().push("pet".into());
            Ok(Some(RecordingFeedback {
                pet_delivery: Some(Box::new(|_, _| {
                    let (ready, ack) = tokio::sync::oneshot::channel();
                    ready.send(true).unwrap();
                    Ok(ack)
                })),
                focus: None,
                window_revision: None,
                notify: Box::new(|_| {}),
            }))
        });
        for visible in [true, true, false, false, true, false] {
            voice.sync_main_window_visible(visible);
            let state = voice.main_window_voice_state();
            let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
            assert_eq!(owner.window_revision, Some(state.revision));
            assert_eq!(owner.pet_delivery.is_some(), !visible);
            assert!(voice.input_target_current(1, Some(&owner)));
        }
        assert_eq!(
            &*targets.lock().unwrap(),
            &["main:1", "main:1", "pet", "pet", "main:3", "pet"]
        );
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[tokio::test]
    async fn visible_main_switch_cancels_late_edit_acknowledgements() {
        assert_window_switch_cancels_late_edit_acknowledgements(true).await;
    }

    #[tokio::test]
    async fn hidden_main_switch_cancels_late_edit_acknowledgements() {
        assert_window_switch_cancels_late_edit_acknowledgements(false).await;
    }

    async fn assert_window_switch_cancels_late_edit_acknowledgements(visible: bool) {
        {
            let (voice, _stop, profile) = active_voice_before_sleep(true);
            let voice = Arc::new(voice);
            let edits = Arc::new(Mutex::new(Vec::new()));
            let pending = Arc::new(Mutex::new(None));
            voice.sync_main_window_visible(visible);
            voice.update(1, "ready", "", None);
            let revision = voice.main_window_voice_state().revision;
            let slot = pending.clone();
            let recorded = edits.clone();
            let current_voice = Arc::downgrade(&voice);
            voice.set_composer_delivery(move |generation, window_revision, text| {
                let current = current_voice.upgrade().unwrap();
                assert!(current.main_window_visible(), "visible={visible}");
                assert!(
                    current.composer_delivery_allowed(generation, window_revision),
                    "visible={visible}"
                );
                recorded.lock().unwrap().push(text.to_owned());
                let (ready, ack) = tokio::sync::oneshot::channel();
                *slot.lock().unwrap() = Some(PendingEdit::Main(ready));
                Ok(Some(ack))
            });
            let slot = pending.clone();
            let recorded = edits.clone();
            voice.set_recording_focus(move || {
                let slot = slot.clone();
                let recorded = recorded.clone();
                Ok(Some(RecordingFeedback {
                    pet_delivery: Some(Box::new(move |_, text| {
                        recorded.lock().unwrap().push(text.to_owned());
                        let (ready, ack) = tokio::sync::oneshot::channel();
                        *slot.lock().unwrap() = Some(PendingEdit::Pet(ready));
                        Ok(ack)
                    })),
                    focus: None,
                    window_revision: None,
                    notify: Box::new(|_| {}),
                }))
            });
            let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
            assert_eq!(owner.window_revision, Some(revision));
            assert_eq!(owner.pet_delivery.is_some(), !visible);
            let worker = {
                let voice = voice.clone();
                tokio::spawn(async move {
                    voice
                        .deliver_recognition(1, Some(&owner), "late transcript", true)
                        .await
                })
            };
            for _ in 0..100 {
                if pending.lock().unwrap().is_some() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert_eq!(edits.lock().unwrap().as_slice(), ["late transcript"]);
            assert!(voice.input_allowed(1, Instant::now()));
            voice.sync_main_window_visible(!visible);
            match pending.lock().unwrap().take().unwrap() {
                PendingEdit::Main(ready) if visible => {
                    ready.send(Ok(ComposerDelivery::Inserted)).unwrap()
                }
                PendingEdit::Pet(ready) if !visible => ready.send(true).unwrap(),
                _ => panic!("press changed input target"),
            }
            assert!(!worker.await.unwrap());
            assert_eq!(voice.snapshot().state, "ready");
            let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
            assert!(voice.input_target_current(1, Some(&owner)));
            assert_eq!(owner.pet_delivery.is_some(), visible);
            {
                let result = voice.deliver_recognition(1, Some(&owner), "fresh transcript", true);
                tokio::pin!(result);
                for _ in 0..100 {
                    if pending.lock().unwrap().is_some() {
                        break;
                    }
                    assert!(futures_util::poll!(&mut result).is_pending());
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                match pending
                    .lock()
                    .unwrap()
                    .take()
                    .expect("fresh edit reached its target")
                {
                    PendingEdit::Main(ready) if !visible => {
                        ready.send(Ok(ComposerDelivery::Inserted)).unwrap()
                    }
                    PendingEdit::Pet(ready) if visible => ready.send(true).unwrap(),
                    _ => panic!("second press retained the cancelled target"),
                }
                assert!(result.as_mut().await);
            }
            voice.sync_main_window_visible(visible);
            assert!(
                !voice
                    .deliver_recognition(1, Some(&owner), "late fresh transcript", true)
                    .await
            );
            assert_eq!(
                &*edits.lock().unwrap(),
                &["late transcript", "fresh transcript"]
            );
            drop(voice);
            std::fs::remove_dir_all(profile).unwrap();
        }
    }

    enum PendingEdit {
        Main(tokio::sync::oneshot::Sender<Result<ComposerDelivery, String>>),
        Pet(tokio::sync::oneshot::Sender<bool>),
    }

    #[tokio::test]
    async fn main_window_visibility_does_not_depend_on_focus_and_duplicate_state_does_not_invalidate_a_press(
    ) {
        let (voice, _stop, profile) = active_voice_before_sleep(true);
        voice.sync_main_window_visible(true);
        let revision = voice.main_window_voice_state().revision;
        let owner = voice.prepare_recording_focus(1).unwrap().unwrap();
        // Native focus notifications do not alter visibility or microphone ownership.
        voice.sync_main_window_visible(true);
        assert_eq!(voice.main_window_voice_state().revision, revision);
        assert!(voice.input_target_current(1, Some(&owner)));
        voice.sync_main_window_visible(false);
        assert!(!voice.input_target_current(1, Some(&owner)));
        assert!(!voice.composer_delivery_allowed(1, Some(revision)));
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn membership_revocation_cancels_voice_and_rejects_old_pairing_probes() {
        let (voice, cancelled, profile) = active_voice_before_sleep(true);
        let voice = Arc::new(voice);
        let revision = voice
            .inner
            .lock()
            .unwrap()
            .automatic
            .ticket(true, false)
            .unwrap();
        voice.set_membership_allowed(false);
        assert!(*cancelled.borrow());
        assert!(!voice.input_allowed(1, Instant::now()));
        assert!(voice.start(VoiceConfig::default()).is_err());
        voice.set_membership_allowed(true);
        assert!(!voice.apply_auto_probe(revision, Ok(paired::Probe::NeedsPermission("stale"))));
        assert!(!voice.input_allowed(1, Instant::now()));
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[tokio::test]
    async fn disabling_automatic_start_cancels_an_existing_session_and_prevents_late_voice_actions()
    {
        let profile = auto_profile("off-cancels");
        let voice = RemoteVoice::new(&profile);
        let (cancel, receiver) = watch::channel(false);
        {
            let mut inner = voice.inner.lock().unwrap();
            inner.generation = 1;
            inner.cancel = Some(cancel);
            inner.snapshot.running = true;
        }
        let snapshot = voice.set_auto_start(false).unwrap();
        assert!(!snapshot.config.auto_start && *receiver.borrow());
        assert_eq!(snapshot.state, "stopping");
        voice
            .deliver_recognition(1, None, "late transcript", true)
            .await;
        voice.deliver_recognition(1, None, "发送提示词", true).await;
        assert_eq!(voice.snapshot().state, "stopping");
        voice.finish(1, Some("late backend error".into()));
        assert!(!voice.snapshot().running);
        assert_eq!(voice.snapshot().state, "stopped");
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
    }

    /// Real hardware only, e.g.
    /// `KEEPWORK_LIVE_REMOTE=E8:55:40:EE:4D:D9 cargo test -j 2 --lib live_remote_session -- --ignored --nocapture`.
    /// Each cycle waits for the remote to sleep, starts a session, and the tester presses
    /// a key on the remote; the report lists start→ready and key-press→ready times.
    #[cfg(target_os = "windows")]
    #[tokio::test]
    #[ignore = "live BLE: needs the paired Xiaomi remote and a key press"]
    async fn live_remote_session_reaches_ready_across_reconnects_without_repairing() {
        use std::sync::atomic::Ordering;
        use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothLEDevice};
        let Ok(address) = std::env::var("KEEPWORK_LIVE_REMOTE") else {
            return;
        };
        let cycles: usize = std::env::var("KEEPWORK_LIVE_CYCLES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3);
        let numeric =
            u64::from_str_radix(&address.replace(':', ""), 16).expect("bluetooth address");
        let device = BluetoothLEDevice::FromBluetoothAddressAsync(numeric)
            .unwrap()
            .await
            .unwrap();
        let os_connected = || {
            device
                .ConnectionStatus()
                .map(|status| status == BluetoothConnectionStatus::Connected)
                .unwrap_or(false)
        };
        let profile = auto_profile("live-session");
        let voice = Arc::new(RemoteVoice::new(&profile));
        voice.set_membership_allowed(true);
        let pause = std::time::Duration::from_millis(50);
        let mut report = Vec::new();
        for cycle in 1..=cycles {
            // Let the remote drop its link so every cycle measures a wake-up reconnect.
            let sleep_by = Instant::now();
            while os_connected() && sleep_by.elapsed() < std::time::Duration::from_secs(90) {
                tokio::time::sleep(pause).await;
            }
            // The second cycle exercises the stale-cache refresh against the real remote.
            ble::SIMULATE_MISSING_ATVV.store(cycle == 2, Ordering::SeqCst);
            let started = Instant::now();
            let mut wake_at = os_connected().then_some(started);
            voice
                .start(VoiceConfig {
                    device: address.clone(),
                    auto_start: false,
                })
                .expect("explicit start");
            eprintln!("[live] cycle {cycle}: session started; press a key on the remote");
            let mut last = String::new();
            let mut last_error = String::new();
            let outcome = loop {
                if wake_at.is_none() && os_connected() {
                    wake_at = Some(Instant::now());
                    eprintln!(
                        "[live] cycle {cycle} +{} ms: OS link connected (remote woke)",
                        started.elapsed().as_millis()
                    );
                }
                let snapshot = voice.snapshot();
                if snapshot.state != last {
                    eprintln!(
                        "[live] cycle {cycle} +{} ms {}",
                        started.elapsed().as_millis(),
                        snapshot.state
                    );
                    last = snapshot.state.clone();
                }
                if snapshot.error != last_error {
                    eprintln!(
                        "[live] cycle {cycle} +{} ms   error: {}",
                        started.elapsed().as_millis(),
                        snapshot.error
                    );
                    last_error = snapshot.error.clone();
                }
                if snapshot.state == "ready" {
                    break Ok(());
                }
                if !snapshot.running {
                    break Err(snapshot.error);
                }
                if started.elapsed() > std::time::Duration::from_secs(120) {
                    break Err("timeout waiting for the remote".into());
                }
                tokio::time::sleep(pause).await;
            };
            let elapsed = started.elapsed();
            let since_wake = wake_at.map(|at| elapsed - at.duration_since(started));
            let diagnostic = voice.snapshot().diagnostic;
            let line = format!(
                "[live] cycle {cycle} {} start->ready {} ms, key press->ready {} ms\n{diagnostic}",
                if outcome.is_ok() { "ready" } else { "FAILED" },
                elapsed.as_millis(),
                since_wake.map_or("n/a".into(), |time| format!("{} ms", time.as_millis()))
            );
            eprintln!("{line}");
            report.push(line);
            voice.stop();
            while voice.snapshot().running {
                tokio::time::sleep(pause).await;
            }
            if let Err(error) = outcome {
                drop(voice);
                std::fs::remove_dir_all(&profile).unwrap();
                panic!("cycle {cycle} failed: {error}");
            }
        }
        drop(voice);
        std::fs::remove_dir_all(profile).unwrap();
        eprintln!("[live] report\n{}", report.join("\n"));
    }
}
