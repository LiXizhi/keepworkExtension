//! Local OpenSSH sessions and the separate legacy read-only sharing service.
//! Independent of local `/fs` grants and of chat write permissions.
mod askpass;
mod chat;
mod client;
mod config_hosts;
#[cfg(unix)]
mod confined;
#[cfg(windows)]
#[path = "confined_windows.rs"]
mod confined;
mod direct;
mod exports;
mod http;
#[cfg(unix)]
mod identities;
#[cfg(any(unix, windows))]
mod local;
mod password;
#[cfg(any(unix, windows))]
mod path_rules;
mod server;
mod sftp;
#[cfg(any(unix, windows))]
mod terminal_roots;
mod vault;

pub use askpass::run_helper;
#[cfg(any(not(any(target_vendor = "win7", feature = "win7-compat")), windows))]
pub(crate) use askpass::TerminalLogin;
pub use client::{available, Manager};
pub use http::route;
pub use server::serve_stdio;

pub const API: &str = "readonly-v1";
#[cfg(any(unix, windows))]
pub(crate) const TERMINAL_ROOTS_API: &str = "readonly-v1";
pub const COMMAND: &str = "keepwork-files-v1";
pub const MAX_FILE: usize = 8 * 1024 * 1024;
pub const CHUNK: usize = 4096;
pub const FRAME: usize = 14 * 1024;
pub const TTL: i64 = 60_000;
pub(crate) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
pub(crate) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c))
}
pub(crate) fn error() -> String {
    "ssh-files-unavailable".into()
}

pub(super) fn replace_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        }
        let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 1 | 8) } == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}
