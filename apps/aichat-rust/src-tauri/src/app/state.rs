//! Shared application state and desktop status snapshots.

use crate::desktop_lock::DesktopLock;
use crate::dev_server::DevServer;
use crate::files::NativeFiles;
use crate::launch_intents::LaunchIntents;
use crate::login_startup::{load_settings, save_settings, DesktopSettings, LoginStartup};
use crate::page_connection::{self, PageConnection};
use crate::permissions::MediaGrants;
use crate::pet::PetController;
use crate::runtime::{
    current_runtime_arch, current_runtime_platform, RuntimeStatusSnapshot, RuntimeSupervisor,
};
use crate::security::ENTRY;
use crate::terminal::TerminalSessionManager;
use crate::theme::{DesktopTheme, ThemePreference};
use crate::tray_channels::ChannelStatus;
use crate::updates::{UpdateManager, UpdatesSnapshot};
use crate::APP_VERSION;
use crate::{pet_audio, pet_menu};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopStatus {
    pub version: String,
    pub theme: DesktopTheme,
    pub platform: String,
    pub arch: String,
    pub entry_url: String,
    pub local_source: bool,
    pub mcp: RuntimeStatusSnapshot,
    pub local_model: RuntimeStatusSnapshot,
    pub updates: UpdatesSnapshot,
    pub page_connection: page_connection::ConnectionSnapshot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PetBackRoute {
    Unhandled,
    WaitForDouble,
    Hide,
    Reveal,
}

#[derive(Default)]
pub struct PetVisibility {
    temporarily_hidden: AtomicBool,
    back: Mutex<Option<Instant>>,
}

impl PetVisibility {
    pub(super) const DOUBLE_BACK: Duration = Duration::from_millis(400);

    pub fn temporarily_hidden(&self) -> bool {
        self.temporarily_hidden.load(Ordering::Relaxed)
    }

    pub fn hide_temporarily(&self) {
        self.back.lock().unwrap().take();
        self.temporarily_hidden.store(true, Ordering::Relaxed);
    }

    pub fn present(&self) {
        self.temporarily_hidden.store(false, Ordering::Relaxed);
        self.back.lock().unwrap().take();
    }

    /// Track the gesture using physical press times, before renderer edits.
    pub fn route_back(&self, pressed: Instant, pet_enabled: bool, collapsed: bool) -> PetBackRoute {
        if !pet_enabled {
            self.back.lock().unwrap().take();
            return PetBackRoute::Unhandled;
        }
        let mut back = self.back.lock().unwrap();
        if self.temporarily_hidden() {
            let second = back
                .take()
                .is_some_and(|previous| pressed.duration_since(previous) <= Self::DOUBLE_BACK);
            if second {
                return PetBackRoute::Reveal;
            }
            *back = Some(pressed);
            return PetBackRoute::WaitForDouble;
        }
        if !collapsed {
            back.take();
            return PetBackRoute::Unhandled;
        }
        let second = back
            .take()
            .is_some_and(|previous| pressed.duration_since(previous) <= Self::DOUBLE_BACK);
        if second {
            PetBackRoute::Hide
        } else {
            *back = Some(pressed);
            PetBackRoute::WaitForDouble
        }
    }
}

pub struct AppCore {
    pub profile_dir: PathBuf,
    pub settings_path: PathBuf,
    pub theme: ThemePreference,
    pub mcp_home: PathBuf,
    pub files: NativeFiles,
    pub terminals: TerminalSessionManager,
    pub media_grants: MediaGrants,
    pub login_startup: LoginStartup,
    pub mcp_supervisor: Arc<RuntimeSupervisor>,
    pub local_model_supervisor: Arc<RuntimeSupervisor>,
    pub updates: Arc<UpdateManager>,
    pub pet: Arc<PetController>,
    pub pet_visibility: PetVisibility,
    pub(super) pet_camera_view: Mutex<Option<(String, uuid::Uuid)>>,
    pub(super) pet_approval_return: Mutex<Option<super::pet_approval::ReturnTicket>>,
    pub pet_audio: Arc<pet_audio::PetAudioRelay>,
    pub remote_voice: Arc<crate::remote_voice::RemoteVoice>,
    pub(super) membership: super::membership::Membership,
    pub(super) remote_demo: super::remote_demo::Capture,
    pub pet_menu: pet_menu::Session,
    #[cfg(target_os = "macos")]
    pub pet_home_overlay: Mutex<Option<crate::pet::WorkArea>>,
    #[cfg(target_os = "macos")]
    pub remote_home_return_to_main: AtomicBool,
    pub dev_server: Mutex<Option<DevServer>>,
    pub entry_url: Mutex<String>,
    pub local_source_enabled: AtomicBool,
    /// 当前 WebView 缩放比例（Tauri 2.12 没有 zoom 读取接口，需要自己记账）。
    pub zoom: Mutex<f64>,
    pub signed_in: AtomicBool,
    pub quitting: AtomicBool,
    /// Hiding a focused pet lets the OS activate main. That one Focused event
    /// belongs to the hide and must not restore the pet.
    pub pet_hide_handoff: AtomicBool,
    /// Instance takeover exits must not also replace the application bundle.
    pub replacing_instance: AtomicBool,
    pub channels: Mutex<Vec<ChannelStatus>>,
    pub lock: Mutex<Option<DesktopLock>>,
    pub page_connection: Mutex<PageConnection>,
    pub launch_intents: Mutex<LaunchIntents>,
}

impl AppCore {
    pub fn current_dev_url(&self) -> Option<String> {
        let entry = self.entry_url.lock().ok().map(|s| s.clone())?;
        if entry != ENTRY {
            Some(entry)
        } else {
            None
        }
    }

    pub fn settings(&self) -> DesktopSettings {
        load_settings(&self.settings_path)
    }

    pub fn update_settings<F>(&self, mutator: F) -> DesktopSettings
    where
        F: FnOnce(&mut DesktopSettings),
    {
        let mut s = self.settings();
        mutator(&mut s);
        let _ = save_settings(&self.settings_path, &s);
        s
    }

    pub fn status_snapshot(&self) -> DesktopStatus {
        let mcp = self.mcp_supervisor.snapshot();
        let local_model = self.local_model_supervisor.snapshot();
        let updates = self.updates.snapshot(&mcp);
        let entry_url = self
            .entry_url
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| ENTRY.to_string());
        DesktopStatus {
            version: APP_VERSION.to_string(),
            theme: self.theme.current(),
            platform: current_runtime_platform().to_string(),
            arch: current_runtime_arch().to_string(),
            entry_url: entry_url.clone(),
            local_source: self.local_source_enabled.load(Ordering::Relaxed),
            mcp,
            local_model,
            updates,
            page_connection: self.page_connection.lock().unwrap().snapshot(&entry_url),
        }
    }
}

#[cfg(test)]
mod pet_visibility_tests {
    use super::*;

    #[test]
    fn double_back_hides_then_double_back_reveals() {
        let visibility = PetVisibility::default();
        let first = Instant::now();
        assert_eq!(
            visibility.route_back(first, true, true),
            PetBackRoute::WaitForDouble
        );
        assert_eq!(
            visibility.route_back(first + Duration::from_millis(100), true, true),
            PetBackRoute::Hide
        );
        visibility.hide_temporarily();
        assert!(visibility.temporarily_hidden());

        let reveal = first + Duration::from_secs(1);
        assert_eq!(
            visibility.route_back(reveal, true, false),
            PetBackRoute::WaitForDouble
        );
        assert_eq!(
            visibility.route_back(reveal + Duration::from_millis(100), true, false),
            PetBackRoute::Reveal
        );
        visibility.present();
        assert!(!visibility.temporarily_hidden());

        // A successful reveal never leaves a timestamp for another pair.
        assert_eq!(
            visibility.route_back(reveal + Duration::from_millis(200), true, true),
            PetBackRoute::WaitForDouble
        );
    }

    #[test]
    fn expired_visible_backs_never_hide() {
        let visibility = PetVisibility::default();
        let first = Instant::now();
        assert_eq!(
            visibility.route_back(first, true, true),
            PetBackRoute::WaitForDouble
        );
        assert_eq!(
            visibility.route_back(
                first + PetVisibility::DOUBLE_BACK + Duration::from_millis(1),
                true,
                true,
            ),
            PetBackRoute::WaitForDouble
        );
        assert!(!visibility.temporarily_hidden());
    }

    #[test]
    fn clearing_or_collapsing_a_visible_pet_does_not_start_a_double_back() {
        let visibility = PetVisibility::default();
        let first = Instant::now();
        assert_eq!(
            visibility.route_back(first, true, false),
            PetBackRoute::Unhandled
        );
        assert_eq!(
            visibility.route_back(first + Duration::from_millis(100), true, true),
            PetBackRoute::WaitForDouble
        );

        // Opening the panel before the second Back also clears the old pair.
        assert_eq!(
            visibility.route_back(first + Duration::from_millis(150), true, false),
            PetBackRoute::Unhandled
        );
        assert_eq!(
            visibility.route_back(first + Duration::from_millis(200), true, true),
            PetBackRoute::WaitForDouble
        );
    }

    #[test]
    fn hidden_single_backs_never_reveal() {
        let visibility = PetVisibility::default();
        let first = Instant::now();
        visibility.hide_temporarily();
        assert_eq!(
            visibility.route_back(first, true, false),
            PetBackRoute::WaitForDouble
        );
        assert_eq!(
            visibility.route_back(
                first + PetVisibility::DOUBLE_BACK + Duration::from_millis(1),
                true,
                false,
            ),
            PetBackRoute::WaitForDouble
        );
        assert!(visibility.temporarily_hidden());
    }

    #[test]
    fn double_back_never_overrides_the_saved_preference() {
        let visibility = PetVisibility::default();
        let pressed = Instant::now();
        visibility.hide_temporarily();
        assert_eq!(
            visibility.route_back(pressed, false, false),
            PetBackRoute::Unhandled
        );
        assert_eq!(
            visibility.route_back(pressed + Duration::from_millis(10), false, false),
            PetBackRoute::Unhandled
        );
        assert!(visibility.temporarily_hidden());

        // Re-enabling the saved preference explicitly presents the pet.
        visibility.present();
        assert_eq!(
            visibility.route_back(pressed, true, true),
            PetBackRoute::WaitForDouble
        );
        assert_eq!(
            visibility.route_back(pressed + Duration::from_millis(100), true, true),
            PetBackRoute::Hide
        );
    }
}

pub fn resolve_profile_dir(packaged: bool) -> PathBuf {
    for arg in std::env::args() {
        if let Some(dir) = arg.strip_prefix("--user-data-dir=") {
            if !dir.trim().is_empty() {
                return PathBuf::from(dir.trim());
            }
        }
    }
    if let Ok(custom) = std::env::var("AICHAT_DESKTOP_USER_DATA_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom.trim());
        }
    }
    let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
    if packaged {
        base.join("AIChat Desktop")
    } else {
        base.join("aichat-desktop")
    }
}
