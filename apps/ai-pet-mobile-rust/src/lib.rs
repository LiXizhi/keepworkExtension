//! Verify a mobile animation before it enters or leaves the on-device cache.
pub mod e2ee;
pub mod realtime;
mod scenes;
pub use e2ee::kw_tunnel_derive_keys;
pub use realtime::{
    kw_realtime_create, kw_realtime_destroy, kw_realtime_feed_local_event,
    kw_realtime_feed_server_json, kw_realtime_should_send_uplink,
};
pub use scenes::kw_pet_scene;
use sha2::{Digest, Sha256};
use std::{ffi::CStr, fs::File, io::Read, os::raw::c_char, path::Path};

fn matches_scene(path: &Path, expected: &[u8]) -> bool {
    if expected.len() != 64 || !expected.iter().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let Ok(mut file) = File::open(path) else { return false };
    let Ok(stat) = file.metadata() else { return false };
    if !stat.is_file() || stat.len() == 0 || stat.len() > 16 * 1024 * 1024 {
        return false;
    }
    let mut hash = Sha256::new();
    let mut buffer = [0; 16384];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hash.update(&buffer[..n]),
            Err(_) => return false,
        }
    }
    format!("{:x}", hash.finalize()).as_bytes().eq_ignore_ascii_case(expected)
}

/// Returns 1 when the file matches the pinned SHA-256, otherwise 0.
///
/// # Safety
/// Each non-null argument must point to a valid NUL-terminated C string for this call.
#[no_mangle]
pub unsafe extern "C" fn kw_scene_verify(path: *const c_char, digest: *const c_char) -> i32 {
    if path.is_null() || digest.is_null() {
        return 0;
    }
    let Ok(path) = CStr::from_ptr(path).to_str() else { return 0 };
    matches_scene(Path::new(path), CStr::from_ptr(digest).to_bytes()) as i32
}

// Keep mobile Chat navigation aligned with the Rust desktop client. Local
// desktop fallback URLs are deliberately outside the mobile remote web view.
#[allow(dead_code)]
#[path = "../../aichat-rust/src-tauri/src/brand.rs"]
pub mod brand;

#[allow(dead_code)]
#[path = "../../aichat-rust/src-tauri/src/security.rs"]
mod desktop_security;

/// # Safety
/// The argument must be null or point to a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn kw_chat_navigation_allowed(raw: *const c_char) -> i32 {
    if raw.is_null() { return 0; }
    let Ok(raw) = CStr::from_ptr(raw).to_str() else { return 0 };
    (url::Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "https" && url.host_str() != Some("tauri.localhost")
    }) && desktop_security::allowed_navigation(raw, None)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_stale_or_modified_content() {
        let path = std::env::temp_dir().join(format!("kw-mobile-hash-{}", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        let hash = b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(matches_scene(&path, hash));
        std::fs::write(&path, b"abcd").unwrap();
        assert!(!matches_scene(&path, hash));
        std::fs::remove_file(&path).unwrap();
        assert!(!matches_scene(&path, hash));
    }
}
