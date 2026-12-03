#[cfg(windows)]
fn main() {
    let profile = std::env::args()
        .find_map(|arg| {
            arg.strip_prefix("--profile-dir=")
                .map(std::path::PathBuf::from)
        })
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("keepwork-voice-smoke-{}", uuid::Uuid::new_v4()))
        });
    let pet_only = std::env::args().any(|arg| arg == "--pet-only");
    let pet_visibility_only = std::env::args().any(|arg| arg == "--pet-visibility-only");
    std::env::set_var("AICHAT_DESKTOP_DEV_URL", "http://127.0.0.1/");
    std::process::exit(aichat_rust_lib::run_voice_arbitration_smoke(
        profile,
        pet_only,
        pet_visibility_only,
    ));
}

#[cfg(not(windows))]
fn main() {
    println!("voice-arbitration-smoke: SKIP (real WebView2 fixture requires Windows)");
    std::process::exit(77);
}
