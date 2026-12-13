use aichat_rust_lib::{
    brain_folder::default_brain_folder,
    bridge::build_main_window_init_script,
    desktop_identity::{read_desktop_client, remember_desktop_client},
    desktop_lock::DesktopLock,
    dev_server::DevServer,
    files::NativeFiles,
    git_setup::check_git_with,
    login_startup::LoginStartup,
    menu::{is_allowed_host_command, menu_payload, MenuContextState},
    permissions::MediaGrants,
    security::{
        allowed_in_app_popup, allowed_navigation, assert_sender, external_url, trusted_page, ENTRY,
    },
    tray_channels::{channel_states, describe},
};
use serde_json::json;
use std::fs;
use std::io::{BufRead, Write};
use uuid::Uuid;

// A controlled real-server fixture for browser storage tests. Only this
// process's listener and temporary source/profile are created and removed.
fn source_origin_probe() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("aichat-source-origin-probe-{}", Uuid::new_v4()));
    fs::create_dir_all(&root)?;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let source = root.join("source");
        fs::create_dir_all(&source)?;
        fs::write(
            source.join("AIChat.html"),
            "<!doctype html><title>Source origin probe</title><p>Source origin probe</p>",
        )?;
        let bindings = root.join("source-ports.json");
        let start =
            || DevServer::start(&source, "AIChat.html", &bindings).map_err(std::io::Error::other);
        let report = |server: &DevServer| -> std::io::Result<()> {
            println!(
                "{}",
                json!({ "url": server.url(), "sourceDir": source, "bindingsPath": bindings })
            );
            std::io::stdout().flush()
        };
        let mut server = start()?;
        report(&server)?;
        for command in std::io::stdin().lock().lines() {
            match command?.trim() {
                "restart" => {
                    server.stop();
                    server = start()?;
                    report(&server)?;
                }
                "quit" => break,
                _ => return Err("Expected restart or quit".into()),
            }
        }
        server.stop();
        Ok(())
    })();
    let cleanup = fs::remove_dir_all(&root);
    result?;
    cleanup?;
    Ok(())
}

#[tokio::main]
async fn main() {
    if std::env::args().nth(1).as_deref() == Some("--source-origin-probe") {
        source_origin_probe().expect("source origin probe failed");
        return;
    }
    let root = std::env::temp_dir().join(format!("aichat-rust-desktop-smoke-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();

    // 1. Security & sender assertions
    let entry_origin = url::Url::parse(ENTRY).unwrap().origin().ascii_serialization();
    let cdn_origin = aichat_rust_lib::brand::CDN_ORIGIN;
    let cdn_host = aichat_rust_lib::brand::cdn_host();
    assert!(trusted_page(ENTRY, None));
    assert!(!trusted_page("https://evil.example/chat", None));
    assert!(allowed_navigation(
        &format!("{entry_origin}/tools/calendar/calendar.html"),
        None
    ));
    assert!(allowed_navigation(
        "https://open.weixin.qq.com/connect/qrconnect?appid=wxc97e44ce7c18725e",
        None
    ));
    assert!(allowed_navigation(
        &format!("{cdn_origin}/baifan/tools/calendar.html?locale=zh-CN&token=eyJ.demo"),
        None
    ));
    assert!(!allowed_navigation(
        &format!("https://{cdn_host}.evil.com/x"),
        None
    ));
    assert!(!allowed_navigation("https://evilkeepwork.com/x", None));
    assert!(!allowed_navigation(&format!("http://{cdn_host}/x"), None));
    assert!(!allowed_navigation("https://evil.example/chat", None));
    assert!(allowed_in_app_popup(
        "https://accounts.google.com/o/oauth2/v2/auth",
        None
    ));
    assert!(allowed_in_app_popup(
        "https://login.dingtalk.com/oauth2/auth",
        None
    ));
    assert!(!allowed_in_app_popup("https://evil.example/oauth", None));
    assert!(assert_sender("main", "main", true, ENTRY, None).is_ok());
    assert!(assert_sender("main", "main", false, ENTRY, None).is_err());
    assert_eq!(
        external_url("https://keepwork.com/docs"),
        Some("https://keepwork.com/docs".to_string())
    );

    // 2. Folder grants, workspace file ops, and default brain folder
    let files = NativeFiles::new(root.join("folder-grants.json"));
    let docs_dir = root.join("Documents");
    let preview = default_brain_folder(&files, &docs_dir, false).unwrap();
    assert!(!preview.exists);
    let prepared = default_brain_folder(&files, &docs_dir, true).unwrap();
    let root_id = prepared.id.unwrap();

    files
        .handle(
            "write",
            &json!({ "rootId": root_id, "path": "notes/test.md", "content": "Hello Rust Desktop" }),
        )
        .unwrap();
    let read_back = files
        .handle(
            "read",
            &json!({ "rootId": root_id, "path": "notes/test.md" }),
        )
        .unwrap();
    assert_eq!(read_back["content"], "Hello Rust Desktop");

    // 3. Media grants
    let media = MediaGrants::new(root.join("media-grants.json"));
    assert!(media.request_with_prompt(
        true,
        ENTRY,
        None,
        &["audio", "clipboard-sanitized-write"],
        |_, _| true,
        || {}
    ));
    assert!(media.is_granted(ENTRY, None, "microphone"));

    // 4. Git detection, login startup, and desktop identity
    let git_status = check_git_with(|_, _| Ok("git version 2.46.0\n".to_string()), "darwin");
    assert!(git_status.installed);
    assert_eq!(git_status.version, "2.46.0");

    let fake_exe = root.join("Keepwork");
    fs::write(&fake_exe, "exe").unwrap();
    // Login startup is opt-in: a packaged first launch records "off" and must
    // not register an OS login item behind the user's back.
    let startup = LoginStartup::new(
        root.join("settings.json"),
        root.join("LaunchAgents"),
        fake_exe.clone(),
        true,
    );
    assert!(!startup.ensure_default());
    assert!(!startup.is_enabled());
    #[cfg(target_os = "macos")]
    assert!(!startup.plist_path().exists());

    // An explicit opt-in is persisted and honoured by later launches.
    let opt_in = LoginStartup::new(
        root.join("opt-in-settings.json"),
        root.join("opt-in-LaunchAgents"),
        fake_exe.clone(),
        false,
    );
    assert!(opt_in.set_enabled(true).unwrap());
    assert!(opt_in.ensure_default());
    assert!(opt_in.is_enabled());

    // A packaged build registers the login item on opt-in and removes it on
    // opt-out. The macOS agent lives in a fixture directory, so no real
    // LaunchAgent is installed; Windows would touch HKCU, so it stays out of
    // this cross-platform smoke.
    #[cfg(target_os = "macos")]
    {
        let packaged = LoginStartup::new(
            root.join("packaged-settings.json"),
            root.join("packaged-LaunchAgents"),
            fake_exe.clone(),
            true,
        );
        assert!(packaged.set_enabled(true).unwrap());
        let plist = fs::read_to_string(packaged.plist_path()).unwrap();
        assert!(plist.contains("--background"));
        assert!(!packaged.set_enabled(false).unwrap());
        assert!(!packaged.plist_path().exists());
    }

    let mcp_home = root.join(".keepwork-mcp");
    remember_desktop_client(&mcp_home, "0.2.0", &fake_exe, true).unwrap();
    assert_eq!(read_desktop_client(&mcp_home).unwrap().version, "0.2.0");

    // 5. DevServer, DesktopLock, Menu, Tray, and Bridge script
    let aichat_src = root.join("aichat_src");
    fs::create_dir_all(&aichat_src).unwrap();
    fs::write(aichat_src.join("AIChat.html"), "<html>AIChat</html>").unwrap();
    let mut dev_srv =
        DevServer::start(&aichat_src, "AIChat.html", &root.join("source-ports.json")).unwrap();
    let resp = reqwest::get(dev_srv.url()).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    dev_srv.stop();

    let mut lock = DesktopLock::acquire(root.join("instance.lock.json"), false, false, |_| {})
        .unwrap()
        .unwrap();
    assert!(lock.wake_port() > 0);
    lock.release();

    assert!(is_allowed_host_command("check-updates"));
    assert!(is_allowed_host_command("help:check-updates"));
    let menu = menu_payload(
        "help",
        &MenuContextState {
            local_source_available: true,
            local_source_enabled: false,
            pet_visible: true,
            open_at_login: true,
            mcp_state: "running".to_string(),
            mcp_owner: "desktop".to_string(),
            mcp_error: String::new(),
            mcp_version: "0.2.88".to_string(),
            desktop_version: "0.2.2".to_string(),
            entry_url: ENTRY.to_string(),
            update_label: "桌面更新：idle".to_string(),
            update_error: String::new(),
        },
    )
    .unwrap();
    assert_eq!(menu["menuId"], "help");
    assert_eq!(menu["menu"]["id"], "help");
    assert_eq!(menu["items"], menu["menu"]["items"]);

    let tray_summary = describe(&channel_states(&json!({})), false, false);
    assert!(tray_summary.attention);

    let script = build_main_window_init_script("darwin", "data:image/png;base64,AA==");
    assert!(script.contains("window.aichatDesktop"));
    assert!(script.contains("keepwork-desktop-input-guard"));
    assert!(script.contains("contextmenu"));

    let _ = fs::remove_dir_all(&root);
    println!("desktop-smoke: OK");
}
