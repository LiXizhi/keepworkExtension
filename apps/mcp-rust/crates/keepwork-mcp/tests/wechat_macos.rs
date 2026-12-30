#![cfg(target_os = "macos")]

use std::process::Command;

#[test]
fn mac_wechat_verifies_controls_and_dispatches_at_most_once() {
    let executable = std::env::temp_dir().join(format!("wechat-ax-{}", uuid::Uuid::new_v4()));
    let build = Command::new("clang")
        .args(["-fobjc-arc", "-fblocks", "-Wall", "-Werror"])
        .args(["-framework", "AppKit", "-framework", "ApplicationServices"])
        .args(["-framework", "ScreenCaptureKit", "-framework", "Vision"])
        .args(["-framework", "CoreVideo"])
        .args(["-framework", "CoreMedia", "-framework", "VideoToolbox"])
        .args(["-framework", "Security", "-framework", "CoreGraphics"])
        .args(["tests/fixtures/wechat_macos.m", "-o"])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&executable).output();
    std::fs::remove_file(executable).unwrap();
    let run = run.unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}
