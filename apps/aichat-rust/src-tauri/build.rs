#[cfg(windows)]
#[allow(dead_code)]
#[path = "src/installer_stop.rs"]
mod installer_stop;

#[path = "build_support/macos_resources.rs"]
mod macos_resources;

#[path = "build_support/windows_manifest.rs"]
mod windows_manifest;

fn main() {
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
    );
    let frontend_dist = manifest_dir.join("../dist");
    // Standalone smoke binaries embed production pages without the Tauri CLI.
    // Rebuild their generated context after the separate frontend build.
    for entry in std::fs::read_dir(&frontend_dist).expect("Read frontend dist") {
        let path = entry.expect("Read frontend dist entry").path();
        if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    let manifest = manifest_dir.join("windows-app-manifest.xml");
    let mut attributes = tauri_build::Attributes::new();
    if let Some(args) = windows_manifest::linker_args(
        &std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default(),
        &std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default(),
        &manifest,
    ) {
        // Tauri's resource file is linked only into bins. Library test harnesses
        // also import Common Controls v6 (e.g. SetWindowSubclass), so embed the
        // same manifest in every executable, as Tauri does for its own tests.
        println!("cargo:rerun-if-changed={}", manifest.display());
        for arg in args {
            println!("cargo:rustc-link-arg={arg}");
        }
        // Keep icons/version resources, with just one manifest resource per exe.
        attributes = attributes
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
        println!("cargo:rustc-link-lib=framework=ImageIO");
        println!("cargo:rustc-link-lib=framework=CoreWLAN");
        println!("cargo:rustc-link-lib=framework=CoreLocation");
        println!("cargo:rerun-if-changed=src/app/screenshot_macos.m");
        let mut native = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_DEV_BINS").is_some() {
            native.file("src/app/screenshot_fixture_macos.m");
            println!("cargo:rerun-if-changed=src/app/screenshot_fixture_macos.m");
            native.file("src/app/startup_smoke_macos.m");
            println!("cargo:rerun-if-changed=src/app/startup_smoke_macos.m");
        }
        native
            .file("src/app/screenshot_macos.m")
            .file("src/navigation_macos.m")
            .file("src/local_mcp_macos.m")
            .file("src/browser_surface_macos.m")
            .file("src/wechat_web_macos.m")
            .file("src/app/native_startup_macos.m")
            .file("src/app/main_minimize_macos.m")
            .file("src/app/pet_overlay_macos.m")
            .file("src/app/remote_phone_macos.m")
            .file("src/app/box_wifi_macos.m")
            .file("src/remote_voice/native_input_macos.m")
            .file("src/remote_voice/demo_input_macos.m")
            .file("src/remote_voice/highlight_macos.m")
            .file("src/remote_voice/buttons_macos.m")
            .file("src/remote_voice/power_macos.m")
            .file("src/remote_voice/paired_macos.m")
            .flag("-fobjc-arc")
            .compile("keepwork_frame_navigation");
        println!("cargo:rerun-if-changed=src/navigation_macos.m");
        println!("cargo:rerun-if-changed=src/local_mcp_macos.m");
        println!("cargo:rerun-if-changed=src/browser_surface_macos.m");
        println!("cargo:rerun-if-changed=src/wechat_web_macos.m");
        println!("cargo:rerun-if-changed=src/app/native_startup_macos.m");
        println!("cargo:rerun-if-changed=src/app/main_minimize_macos.m");
        println!("cargo:rerun-if-changed=src/app/pet_overlay_macos.m");
        println!("cargo:rerun-if-changed=src/app/remote_phone_macos.m");
        println!("cargo:rerun-if-changed=src/app/box_wifi_macos.m");
        println!("cargo:rerun-if-changed=src/remote_voice/native_input_macos.m");
        println!("cargo:rerun-if-changed=src/remote_voice/demo_input_macos.m");
        println!("cargo:rerun-if-changed=src/remote_voice/highlight_macos.m");
        println!("cargo:rerun-if-changed=src/remote_voice/chromium_ax_macos.h");
        println!("cargo:rerun-if-changed=src/remote_voice/buttons_macos.m");
        println!("cargo:rerun-if-changed=src/remote_voice/hid_transport_macos.h");
        println!("cargo:rerun-if-changed=src/remote_voice/power_macos.m");
        println!("cargo:rerun-if-changed=src/remote_voice/paired_macos.m");
    }
    #[cfg(windows)]
    if std::env::var("PROFILE").as_deref() == Ok("debug") {
        // Tauri copies bundled resources next to the executable. A detached
        // development MCP can outlive the desktop and lock that destination.
        // Reuse native handle-based ownership checks, scoped to this build's
        // MCP resources; never stop a daemon merely because it owns port 8089.
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
        let target = out.ancestors().nth(3).expect("Cargo target directory");
        let runtime = target.join("resources/mcp-runtime");
        installer_stop::stop_bundled_mcp(&runtime).unwrap_or_else(|error| {
            panic!(
                "Cannot release development MCP resources at {}: {error}",
                runtime.display()
            )
        });
    }
    // Build scripts run on the host; only the target OS determines which
    // resource-copy workaround applies (including Unix cross-compilation).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || std::env::var("PROFILE").as_deref() != Ok("debug")
    {
        tauri_build::try_build(attributes).expect("Tauri build failed");
        return;
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let target = out.ancestors().nth(3).expect("Cargo target directory");
    let manifest = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
    );
    let mut guard = macos_resources::ResourceCopyGuard::prepare(
        &manifest.join("resources/mcp-runtime"),
        &target.join("resources/mcp-runtime"),
        &out,
    )
    .unwrap_or_else(|error| panic!("Cannot prepare macOS development MCP resources: {error}"));
    match tauri_build::try_build(attributes) {
        Ok(()) => {
            guard.commit().unwrap_or_else(|error| {
                panic!("Cannot finish macOS development MCP resource copy: {error}")
            });
        }
        Err(error) => {
            guard.rollback().unwrap_or_else(|recovery| {
                panic!("Tauri build failed: {error}; MCP resource recovery failed: {recovery}")
            });
            panic!("Tauri build failed: {error}");
        }
    }
}
