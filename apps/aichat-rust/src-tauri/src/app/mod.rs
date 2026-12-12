//! Application composition. Domain modules above this layer remain independent
//! of Tauri window and command wiring.

mod browser_surface;
mod bumi_bridge;
mod commands;
mod teacher;
#[cfg(windows)]
pub(crate) use teacher::dispatch_stop;
mod events;
mod host_menu;
mod launch;
mod main_window;
mod markdown_export;
mod membership;
#[cfg(windows)]
mod microphone_permission_windows;
mod native_startup;
mod pet_approval;
mod pet_audio_host;
#[cfg(windows)]
mod pet_focus_windows;
#[cfg(target_os = "macos")]
mod pet_home_overlay;
mod pet_host;
mod platform;
mod remote_demo;
mod remote_dialogue;
mod remote_phone_view;
mod remote_voice_host;
mod screenshot;
mod sender;
mod startup;
#[cfg(all(feature = "dev-bins", target_os = "macos"))]
mod startup_smoke;
mod state;
mod updates_window;
#[cfg(all(feature = "dev-bins", windows))]
mod voice_arbitration_smoke;

pub use host_menu::execute_host_command;
pub use main_window::show_main_window;
pub use pet_host::ensure_pet_window;
pub use platform::{open_in_system_browser, reveal_path_in_os};
pub use startup::run;
#[cfg(all(feature = "dev-bins", target_os = "macos"))]
pub use startup_smoke::run_startup_smoke;
pub use state::{resolve_profile_dir, AppCore, DesktopStatus};
pub use updates_window::open_updates_window;
#[cfg(all(feature = "dev-bins", windows))]
pub use voice_arbitration_smoke::run_voice_arbitration_smoke;
mod bumi;
