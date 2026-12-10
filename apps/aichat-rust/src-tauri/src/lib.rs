pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
// Desktop windowing, child processes and system tray adapters only run on computers.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
include!("desktop_modules.rs");

#[cfg(any(target_os = "android", target_os = "ios"))]
mod mobile;
