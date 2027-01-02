//! Native ATVV dictation. Audio goes directly to Keepwork ASR; transcripts are
//! delivered only to the current editor and are never persisted or sent to MCP.
#[path = "remote_voice/asr.rs"]
pub(crate) mod asr;
#[path = "remote_voice/atvv.rs"]
mod atvv;
#[path = "remote_voice/box_mic.rs"]
pub(crate) mod box_mic;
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
#[cfg(any(target_os = "macos", windows))]
#[path = "remote_voice/teacher_keys.rs"]
pub(crate) mod teacher_keys;
#[cfg(any(target_os = "macos", windows))]
#[path = "remote_voice/reply_keys_windows.rs"]
pub(crate) mod reply_keys_windows;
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
    AutoSendDraft,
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
    pub(crate) foreground: bool,
    pub(crate) revision: u64,
}

/// Subscribe after binding and also compare the current value: a transition may
/// already have happened before this receiver was created.
#[derive(Clone)]
pub(crate) struct RecordingWindow {
    expected: MainWindowVoiceState,
    changes: watch::Receiver<MainWindowVoiceState>,
    on_audio: Option<Arc<MainListening>>,
}
// The sender lives only while audio is flowing to the focused composer.
type MainListening = dyn Fn() -> tokio::sync::oneshot::Sender<()> + Send + Sync;

impl RecordingWindow {
    pub(crate) fn from_receiver(changes: watch::Receiver<MainWindowVoiceState>) -> Self {
        let expected = *changes.borrow();
        Self { expected, changes, on_audio: None }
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
#[cfg(any(target_os = "macos", windows, test))]
#[path = "remote_voice/bumi_speech.rs"]
pub(crate) mod bumi_speech;
pub(crate) enum VoiceTarget {
    Desktop,
    Bumi(BumiDelivery),
    // Bind both candidates on key-down. Only the complete transcript selects a recipient.
    ChatAndBumi(Option<BumiDelivery>),
    Blocked,
}
#[cfg(any(target_os = "macos", windows))]
impl VoiceTarget {
    fn bumi_delivery(&self) -> Option<BumiDelivery> {
        match self {
            Self::Bumi(deliver) => Some(Arc::clone(deliver)),
            Self::ChatAndBumi(deliver) => deliver.clone(),
            _ => None,
        }
    }
}
type BumiTargetCallback = dyn Fn(Instant, &str, bool) -> VoiceTarget + Send + Sync;
type RecordingFocusCallback = dyn Fn() -> RecordingTarget + Send + Sync;
type SingleTapCallback = dyn Fn() -> Option<gestures::SingleTapAction> + Send + Sync;
type ComposerFocusCallback = dyn Fn(u64, bool) -> RecordingFocus + Send + Sync;

#[derive(Debug, PartialEq)]
#[allow(dead_code)]
pub(crate) enum ComposerDelivery {
    NotApplicable,
    Inserted,
    Submitted,
}
pub(crate) type ComposerDeliveryRequest =
    Result<Option<tokio::sync::oneshot::Receiver<Result<ComposerDelivery, String>>>, String>;
type ComposerDeliveryCallback =
    dyn Fn(u64, Option<u64>, &str, bool) -> ComposerDeliveryRequest + Send + Sync;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceConfig {
    pub device: String,
    pub auto_start: bool,
    pub auto_send_after_hold: bool,
    pub robot_voice_commands: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_key_mode: Option<WindowsKeyMode>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowsKeyMode {
    Focus,
    #[default]
    Hook,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            device: String::new(),
            auto_start: true,
            auto_send_after_hold: false,
            robot_voice_commands: false,
            windows_key_mode: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDevice {
    pub id: String,
    pub name: String,
    pub connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paired: Option<bool>,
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

    pub(crate) fn tv_release(voice: &RemoteVoice) -> Result<(), String> {
        home_windows::smoke_tv_edge(true)?;
        voice.clear(voice.active_generation().ok_or("Missing TV fixture generation")?);
        Ok(())
    }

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

        /// Simulate the first decoded audio chunk on this press's bound target.
        pub(crate) fn first_audio_feedback(&self) -> Result<(), String> {
            let owner = self.owner.as_ref().ok_or("Missing smoke recording target")?;
            (owner.notify)(RecordingPhase::Recording);
            Ok(())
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
    workers: watch::Sender<usize>,
    recording_focus: std::sync::OnceLock<Box<RecordingFocusCallback>>,
    single_tap: std::sync::OnceLock<Box<SingleTapCallback>>,
    bumi_target: std::sync::OnceLock<Box<BumiTargetCallback>>,
    box_microphone: std::sync::OnceLock<Box<dyn Fn() -> Option<box_mic::BoxMicrophone> + Send + Sync>>,
    bumi_step_error: std::sync::OnceLock<Box<dyn Fn(&str) + Send + Sync>>,
    composer_focus: std::sync::OnceLock<Box<ComposerFocusCallback>>,
    main_listening: std::sync::OnceLock<Arc<MainListening>>,
    composer_delivery: std::sync::OnceLock<Box<ComposerDeliveryCallback>>,
    #[cfg(windows)]
    ok_pressed: std::sync::OnceLock<Box<dyn Fn(u64, Instant, bool, bool) + Send + Sync>>,
    home_pressed: std::sync::OnceLock<Box<dyn Fn(u64) + Send + Sync>>,
    back_route: std::sync::OnceLock<Box<dyn Fn(u64) -> Result<BackRoute, String> + Send + Sync>>,
    key_activity_callback: std::sync::OnceLock<Box<dyn Fn(RemoteKeyActivity, Option<(u64, Instant)>) + Send + Sync>>,
}
/// Opt-in diagnostics for the device-scoped Home path.
pub(crate) fn trace_home(stage: &str, detail: std::fmt::Arguments<'_>) {
    use std::io::Write;
    static PATH: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
    let Some(path) = PATH.get_or_init(|| std::env::var_os("KEEPWORK_REMOTE_HOME_TRACE")) else {
        return;
    };
    if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = log.write_all(format!("{stage} {detail}\n").as_bytes());
    }
}

fn is_pet_back_key(key: &str) -> bool {
    matches!(key, "back" | "tv")
}

fn has_non_back_key_press(previous: &[String], current: &[String]) -> bool {
    current
        .iter()
        // Keep reporting slide keys to the key guide without revealing a
        // dismissed pet. Otherwise the next repeat becomes a robot press.
        .filter(|key| !matches!(key.as_str(), "up" | "down" | "left" | "right"))
        .any(|key| !is_pet_back_key(key) && !previous.contains(key))
}

impl RemoteVoice {
    pub fn new(profile: &Path) -> Self {
        let config_path = profile.join("remote-voice/config.json");
        // Missing preferences opt into the requested paired-device default.
        // A damaged/unreadable file cannot silently undo a saved opt-out.
        let (mut config, error) = match std::fs::read(&config_path) {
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
        config.windows_key_mode = cfg!(windows).then(|| config.windows_key_mode.unwrap_or_default());
        let (auto_events, _) = watch::channel(());
        let (demo_mode, _) = watch::channel(DemoMode::default());
        let (main_window, _) = watch::channel(MainWindowVoiceState::default());
        let (workers, _) = watch::channel(0);
        Self {
            config_path,
            auto_events,
            demo_mode,
            main_window,
            workers,
            recording_focus: std::sync::OnceLock::new(),
            single_tap: std::sync::OnceLock::new(),
            bumi_target: std::sync::OnceLock::new(),
            box_microphone: std::sync::OnceLock::new(),
            bumi_step_error: std::sync::OnceLock::new(),
            composer_focus: std::sync::OnceLock::new(),
            main_listening: std::sync::OnceLock::new(),
            composer_delivery: std::sync::OnceLock::new(),
            dialogue: Arc::new(dialogue::Dialogue::default()),
            #[cfg(windows)]
            ok_pressed: std::sync::OnceLock::new(),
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
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn teacher_ready(&self) -> bool {
        self.toolbar_status().state == "connected"
    }
    pub(crate) fn toolbar_phase(&self) -> &'static str {
        Self::connection_phase(&self.inner.lock().unwrap())
    }
    fn connection_phase(inner: &Inner) -> &'static str {
        let snapshot = &inner.snapshot;
        match snapshot.state.as_str() {
            // Input guards stay armed across a Windows link loss so a key can wake
            // the remote. Only a live session phase may report a connected toolbar.
            "scanning" => "searching",
            "connecting" | "pairing" | "preparing-microphone" => "connecting",
            "reconnecting" | "sleeping" | "stopping" => "reconnecting",
            _ if snapshot.running && inner.native.as_deref().is_some_and(NativeInput::is_armed) => {
                "connected"
            }
            "waiting-selection" if snapshot.running => "searching",
            _ if Self::toolbar_has_choices(inner) => "select",
            _ => "idle",
        }
    }
    pub(crate) fn toolbar_status(&self) -> ToolbarStatus {
        let inner = self.inner.lock().unwrap();
        let snapshot = &inner.snapshot;
        let state = Self::connection_phase(&inner);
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
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn set_single_tap(&self, callback: impl Fn() -> Option<gestures::SingleTapAction> + Send + Sync + 'static) {
        let _ = self.single_tap.set(Box::new(callback));
    }

    pub(crate) fn prepare_single_tap(&self, generation: u64) -> Option<gestures::SingleTapAction> {
        if !self.input_allowed(generation, Instant::now()) {
            return None;
        }
        self.single_tap.get()?()
    }
    pub(crate) fn set_box_microphone(
        &self,
        start: impl Fn() -> Option<box_mic::BoxMicrophone> + Send + Sync + 'static,
    ) {
        let _ = self.box_microphone.set(Box::new(start));
    }
    pub(crate) fn set_bumi_target(
        &self,
        callback: impl Fn(Instant, &str, bool) -> VoiceTarget + Send + Sync + 'static,
    ) {
        let _ = self.bumi_target.set(Box::new(callback));
    }
    fn robot_voice_commands(&self) -> bool {
        self.inner.lock().unwrap().snapshot.config.robot_voice_commands
    }
    pub(crate) fn set_bumi_step_error(&self, callback: impl Fn(&str) + Send + Sync + 'static) {
        let _ = self.bumi_step_error.set(Box::new(callback));
    }
    fn report_bumi_step_error(&self, generation: u64, reason: &'static str) {
        if self.input_allowed(generation, Instant::now()) {
            if let Some(report) = self.bumi_step_error.get() {
                report(reason);
            }
        }
    }
    fn voice_target_at(&self, at: Instant, source: &str) -> VoiceTarget {
        self.bumi_target
            .get()
            .map_or(VoiceTarget::Desktop, |callback| {
                callback(at, source, self.robot_voice_commands())
            })
    }
    pub(crate) fn set_composer_focus(
        &self,
        callback: impl Fn(u64, bool) -> RecordingFocus + Send + Sync + 'static,
    ) {
        let _ = self.composer_focus.set(Box::new(callback));
    }

    pub(crate) fn set_main_listening(&self, callback: impl Fn() -> tokio::sync::oneshot::Sender<()> + Send + Sync + 'static) {
        let _ = self.main_listening.set(Arc::new(callback));
    }

    /// Called on the window thread. The initial value is hidden until the native
    /// window is actually visible, so startup can never route speech to a stale intent.
    pub(crate) fn sync_main_window_state(&self, visible: bool, focused: bool) {
        let foreground = visible && focused;
        self.main_window.send_if_modified(|state| {
            if state.visible == visible && state.foreground == foreground {
                return false;
            }
            state.visible = visible;
            state.foreground = foreground;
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
        state.foreground && state.revision == revision
    }
    pub(crate) fn main_window_recording_window(&self, revision: u64) -> Option<RecordingWindow> {
        let expected = self.main_window_voice_state();
        (expected.foreground && expected.revision == revision)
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
        (!expected.foreground && target.window_revision == Some(expected.revision))
            .then(|| RecordingWindow::from_receiver(self.main_window.subscribe()))
    }
    fn input_target_current(&self, generation: u64, owner: Option<&RecordingFeedback>) -> bool {
        let Some(target) = owner else {
            return self.input_allowed(generation, Instant::now());
        };
        let state = *self.main_window.borrow();
        self.input_allowed(generation, Instant::now())
            && if target.pet_delivery.is_some() {
                !state.foreground && target.window_revision == Some(state.revision)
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
        callback: impl Fn(u64, Option<u64>, &str, bool) -> ComposerDeliveryRequest + Send + Sync + 'static,
    ) {
        let _ = self.composer_delivery.set(Box::new(callback));
    }
    #[cfg(windows)]
    pub(crate) fn set_ok_pressed(&self, callback: impl Fn(u64, Instant, bool, bool) + Send + Sync + 'static) {
        let _ = self.ok_pressed.set(Box::new(callback));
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
        callback: impl Fn(RemoteKeyActivity, Option<(u64, Instant)>) + Send + Sync + 'static,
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
    fn prepare_composer(&self, window_revision: Option<u64>, hold_started: bool) -> RecordingFocus {
        if self.demo_mode.borrow().active {
            return Err("演示图解正在使用遥控器。".into());
        }
        self.composer_focus
            .get()
            .map_or(Ok(None), |callback| callback(window_revision.unwrap_or(0), hold_started))
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn prepare_recording_focus(&self, generation: u64) -> RecordingTarget {
        if !self.input_allowed(generation, Instant::now()) {
            return Err("语音输入已停止。".into());
        }
        // Bind the press to the foreground chat or to the pet.
        let window = self.main_window_voice_state();
        if window.foreground {
            let revision = window.revision;
            let ready = self.prepare_composer(Some(revision), true)?;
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

    pub(crate) fn ensure_classroom_input(self: &Arc<Self>) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.snapshot.state == "stopping" {
            return Err("遥控器语音正在停止，请稍后重新勾选。".into());
        }
        if inner.snapshot.running {
            return Ok(());
        }
        if Self::toolbar_has_choices(&inner) {
            return Err("请先在「编辑 → 遥控器语音输入」选择遥控器。".into());
        }
        let config = inner.snapshot.config.clone();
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
        mut config: VoiceConfig,
        save: bool,
        toolbar_attempt: bool,
    ) -> Result<(), String> {
        config.windows_key_mode = inner.snapshot.config.windows_key_mode;
        // This preference has its own settings command; starting with a
        // legacy or stale config must not overwrite the saved choice.
        config.auto_send_after_hold = inner.snapshot.config.auto_send_after_hold;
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
            native_input::set_windows_key_mode(config.windows_key_mode.unwrap_or_default());
            let _ = inner.buttons.start();
            let guard_error = native.enable_remote_buttons().err();
            inner.buttons.set_guard_error(guard_error.as_deref());
            inner.buttons.set_demo_mode(self.demo_mode.borrow().active);
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            let service = Arc::clone(self);
            let worker = WorkerGuard::acquire(&self.workers);
            tauri::async_runtime::spawn(async move {
                let _worker = worker;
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
                    let non_back_press = has_non_back_key_press(
                        &inner.key_activity.pressed_keys,
                        &pressed_keys,
                    );
                    inner.key_activity.revision += 1;
                    inner.key_activity.pressed_keys = pressed_keys;
                    updates.push((inner.key_activity.clone(), non_back_press));
                }
            }
            updates
        };
        for (activity, non_back_press) in updates {
            self.publish_key_activity(
                Some(activity),
                non_back_press.then(|| (generation, Instant::now())),
            );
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
    fn publish_key_activity(
        &self,
        activity: Option<RemoteKeyActivity>,
        non_back_press: Option<(u64, Instant)>,
    ) {
        if let (Some(callback), Some(activity)) = (self.key_activity_callback.get(), activity) {
            callback(activity, non_back_press);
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
        self.publish_key_activity(activity, None);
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
        self.publish_key_activity(activity, None);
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
        self.publish_key_activity(activity, None);
    }

    pub fn has_active_workers(&self) -> bool {
        *self.workers.borrow() > 0
    }

    /// Signals all background BLE workers to stop and waits up to `limit` for
    /// them to finish releasing WinRT/CoreBluetooth handles before process exit.
    pub async fn shutdown_and_wait(&self, limit: std::time::Duration) -> bool {
        self.shutdown();
        let mut rx = self.workers.subscribe();
        if *rx.borrow_and_update() == 0 {
            return true;
        }
        tokio::time::timeout(limit, async {
            while *rx.borrow_and_update() > 0 {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await
        .is_ok()
    }
    #[cfg(windows)]
    pub fn set_windows_key_mode(&self, mode: WindowsKeyMode) -> Result<VoiceSnapshot, String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.automatic.shutdown {
            return Err("客户端正在退出。".into());
        }
        let mut config = inner.snapshot.config.clone();
        config.windows_key_mode = Some(mode);
        atomic_json_write(&self.config_path, &config)?;
        inner.snapshot.config = config;
        native_input::set_windows_key_mode(mode);
        Ok(Self::snapshot_locked(&inner))
    }

    pub(crate) fn auto_send_after_hold(&self) -> bool {
        self.inner.lock().unwrap().snapshot.config.auto_send_after_hold
    }

    pub fn set_auto_send_after_hold(&self, enabled: bool) -> Result<VoiceSnapshot, String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.automatic.shutdown {
            return Err("客户端正在退出。".into());
        }
        let mut config = inner.snapshot.config.clone();
        config.auto_send_after_hold = enabled;
        atomic_json_write(&self.config_path, &config)?;
        inner.snapshot.config = config;
        Ok(Self::snapshot_locked(&inner))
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
        self.publish_key_activity(activity, None);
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
            let worker = WorkerGuard::acquire(&self.workers);
            tauri::async_runtime::spawn(async move {
                let _worker = worker;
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
        if cfg!(target_os = "windows") && inner.snapshot.devices.is_empty() {
            inner.snapshot.state = "waiting-pairing-mode".into();
            inner.snapshot.error = "同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式。".into();
        } else {
            inner.snapshot.state = "waiting-selection".into();
            inner.snapshot.error = if inner.snapshot.devices.is_empty() {
                "未找到可选择的遥控器，请先配对并按键唤醒，再刷新设备。".into()
            } else {
                String::new()
            };
        }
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
            let worker = WorkerGuard::acquire(&self.workers);
            tauri::async_runtime::spawn(async move {
                let _worker = worker;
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
                inner.snapshot.devices.clear();
            }
            Ok(paired::Probe::Retry(message)) => {
                inner.snapshot.state = "waiting-paired".into();
                inner.snapshot.error = message;
                inner.snapshot.devices.clear();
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
            Ok(paired::Probe::WaitingForWake(devices)) => {
                inner.snapshot.state = "waiting-selection".into();
                inner.snapshot.devices = devices;
                inner.snapshot.error = paired::MULTIPLE_IDLE.into();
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
                inner.snapshot.devices.clear();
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
    pub(crate) fn active_generation(&self) -> Option<u64> {
        let inner = self.inner.lock().unwrap();
        Self::session_current(&inner, inner.generation).then_some(inner.generation)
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
    fn complete_connection(&self, generation: u64, device: &str, idle: bool) {
        let mut inner = self.inner.lock().unwrap();
        if !Self::session_current(&inner, generation) {
            return;
        }
        if idle {
            inner.snapshot.state = "ready".into();
            inner.snapshot.error.clear();
        }
        if inner.snapshot.config.device == device {
            return;
        }
        let mut config = inner.snapshot.config.clone();
        config.device = device.to_owned();
        match atomic_json_write(&self.config_path, &config) {
            Ok(()) => {
                if let Some(session) = &mut inner.session_config {
                    session.device.clone_from(&config.device);
                }
                inner.snapshot.config = config;
            }
            Err(error) => {
                inner.snapshot.error = format!("遥控器已连接，但保存设备失败：{error}")
                    .chars()
                    .take(500)
                    .collect();
            }
        }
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
        auto_send: bool,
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
        let Some(ack) = callback(generation, window_revision, text, auto_send)? else {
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
            Ok(Ok(Ok(ComposerDelivery::Submitted))) => Ok(Some(Delivery::Submitted)),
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
        self.deliver_text(generation, owner, text, complete, true).await
    }
    async fn deliver_text(
        &self,
        generation: u64,
        owner: Option<&RecordingFeedback>,
        text: &str,
        complete: bool,
        native_fallback: bool,
    ) -> bool {
        let started = Instant::now();
        if !self.input_target_current(generation, owner) {
            return false;
        }
        // Mixed chat/robot dictation keeps command words literal. Partial ASR never submits.
        let auto_send = (complete || !native_fallback) && self.auto_send_after_hold()
            && owner.and_then(|target| target.window_revision).is_some()
            && !text.trim().is_empty()
            && !native_input::is_clear_command(text) && !native_input::is_submit_command(text);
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
            drop(inner);
            if auto_send && outcome == Delivery::Pasted {
                if let Some(owner) = owner {
                    (owner.notify)(RecordingPhase::AutoSendDraft);
                }
            }
            return outcome == Delivery::Pasted;
        }
        match self
            .deliver_composer_text(
                generation,
                owner.and_then(|target| target.window_revision),
                text,
                complete,
                auto_send,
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
            Ok(None) if !native_fallback => {
                self.update(generation, "input-blocked", "聊天输入框未就绪，请重新录音。", None);
                return false;
            }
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
        #[cfg(windows)]
        {
            let ok_at = {
                let inner = self.inner.lock().unwrap();
                if Self::session_current(&inner, generation) {
                    inner.buttons.take_ok()
                } else {
                    None
                }
            };
            if let Some((at, dismiss)) = ok_at {
                if self.input_allowed(generation, at) {
                    if let Some(callback) = self.ok_pressed.get() {
                        // The robot still receives the original key. Only the
                        // narration action may also observe it.
                        callback(generation, at, teacher_keys::menu_open(), dismiss);
                    }
                }
            }
        }
        let pressed = {
            let inner = self.inner.lock().unwrap();
            Self::session_current(&inner, generation)
                && !self.demo_mode.borrow().active
                && inner.buttons.poll_home()
        };
        if pressed {
            trace_home("dispatched", format_args!("generation={generation}"));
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
            "scanning" | "connecting" | "pairing" | "reconnecting" | "preparing-microphone"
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
            } else if !cancelled
                && matches!(
                    inner.snapshot.state.as_str(),
                    "waiting-selection" | "waiting-pairing-mode"
                )
            {
                inner.automatic.block();
            } else {
                inner.snapshot.state = "stopped".into();
                inner.snapshot.error.clear();
            }
            activity
        };
        self.publish_key_activity(activity, None);
    }
}
impl Drop for RemoteVoice {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct WorkerGuard {
    workers: watch::Sender<usize>,
}

impl WorkerGuard {
    fn acquire(workers: &watch::Sender<usize>) -> Self {
        workers.send_modify(|count| *count += 1);
        Self {
            workers: workers.clone(),
        }
    }
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        self.workers
            .send_modify(|count| *count = count.saturating_sub(1));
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
#[path = "remote_voice/tests.rs"]
mod tests;
