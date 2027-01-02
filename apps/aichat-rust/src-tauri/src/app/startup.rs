//! Application bootstrap, bundled runtime discovery and event-loop setup.

use super::host_menu::setup_native_menu_and_tray;
use super::main_window::{
    dismiss_main_window, handle_main_page_load, show_main_window, sync_window_presentation,
    DismissAction,
};
use super::pet_audio_host::notify_pet_audio_stopped;
use super::pet_host::broadcast_pet_state;
use super::platform::open_in_system_browser;
use super::state::{resolve_profile_dir, AppCore};
use super::updates_window::{broadcast_update_status, check_for_updates};
use super::{commands, main_window, native_startup, pet_audio_host, pet_host, updates_window};
use crate::bridge::build_main_window_init_script_with_launch_capability;
use crate::deployment::{resolve_local_aichat_source_dir, startup_deployment};
use crate::desktop_identity::{default_mcp_home, remember_desktop_client};
use crate::desktop_lock::{DesktopLock, InstanceAction};
use crate::dev_server::DevServer;
use crate::files::NativeFiles;
#[cfg(target_os = "macos")]
use crate::launch_intents::parse_launch_url;
use crate::launch_intents::{launch_url_from_args, LaunchIntents};
use crate::login_startup::LoginStartup;
use crate::page_connection::PageConnection;
use crate::permissions::MediaGrants;
use crate::pet::PetController;
use crate::runtime::{
    current_runtime_platform, default_mcp_feed_url, RuntimeConfig, RuntimeSupervisor,
    LOCAL_MODEL_PORT, MCP_PORT,
};
use crate::security::{allowed_in_app_popup, allowed_navigation, ENTRY};
use crate::terminal::TerminalSessionManager;
use crate::theme::ThemePreference;
use crate::tray_channels::{channel_states, describe, fetch_tray_channels};
use crate::updates::{default_desktop_feed_url, UpdateManager};
use crate::APP_VERSION;
use crate::{pet_audio, pet_menu};
use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(target_os = "windows")]
use tauri::image::Image;
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent},
    Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

pub(super) fn handle_new_window(
    url: &url::Url,
    dev_url: Option<&str>,
    open_browser: impl FnOnce(&str) -> Result<(), String>,
) -> NewWindowResponse<tauri::Wry> {
    if allowed_in_app_popup(url.as_str(), dev_url) {
        return NewWindowResponse::Allow;
    }
    if let Err(err) = open_browser(url.as_str()) {
        eprintln!("open external window failed: {err}");
    }
    NewWindowResponse::Deny
}

fn local_source_startup_warning(error: &str, fallback_entry: &str) -> String {
    let origin = url::Url::parse(fallback_entry)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_else(|_| "配置的备用页面".to_string());
    format!(
        "本地源码服务未启动，已打开配置的备用页面（{origin}）。此页面与本地页面地址不同，原本地记录未搬迁。\n\n原因：{error}\n\n请检查源码目录或处理端口冲突后，通过“使用本地源码服务器…”重试。"
    )
}

/// Products this desktop can launch: the packaged Node runtime and the native
/// Rust daemon (v2 manifest, `engine: "rust"`).
const MCP_PRODUCT_NODE: &str = "keepwork-mcp-node-runtime";
const MCP_PRODUCT_RUST: &str = "keepwork-mcp-runtime";
const LOCAL_MODEL_PRODUCT: &str = "keepwork-local-model-node-runtime";

fn valid_mcp_runtime(dir: &Path, products: &[&str]) -> bool {
    crate::runtime::validate_runtime_dir_any(dir, products).is_ok()
}

/// Reuse the MCP runtime installed by DesktopLauncher when the app bundle does
/// not carry one (A+C bootstrap: bundled > launcher > CDN).
fn launcher_mcp_runtime(products: &[&str]) -> Option<PathBuf> {
    let releases = dirs::data_local_dir()?
        .join("Keepwork")
        .join("DesktopLauncher")
        .join("releases");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(releases).ok()? {
        let Ok(entry) = entry else { continue };
        let dir = entry.path().join("mcp");
        if !valid_mcp_runtime(&dir, products) {
            continue;
        }
        let modified = std::fs::metadata(dir.join("runtime.json"))
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map_or(true, |(time, _)| modified > *time) {
            best = Some((modified, dir));
        }
    }
    best.map(|(_, dir)| dir)
}

fn find_bundled_mcp_dir(resource_base: &Path, products: &[&str]) -> Option<PathBuf> {
    let arch = crate::runtime::current_runtime_arch();
    let roots = [
        resource_base.join("..").join("Resources"),
        resource_base.join("..").join("Resources").join("resources"),
        resource_base.join("resources"),
        resource_base.join("../..").join("resources"),
        resource_base.join("../../..").join("resources"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources"),
    ];
    let mut legacy = None;
    for root in roots {
        // scripts/bundle-mcp-runtime.cjs lays the app's own server out per slice,
        // so a universal macOS build can carry both arm64 and x64 runtimes.
        let per_arch = root.join("mcp-runtime").join(arch);
        if valid_mcp_runtime(&per_arch, products) {
            return Some(per_arch);
        }
        let flat = root.join("mcp-runtime");
        if legacy.is_none() && valid_mcp_runtime(&flat, products) {
            legacy = Some(flat);
        }
    }
    legacy
}

fn selected_mcp_product(engine: Option<&str>, bundle: Option<&Path>) -> &'static str {
    match engine {
        Some("node") => MCP_PRODUCT_NODE,
        Some(_) => MCP_PRODUCT_RUST,
        // A validated application bundle preserves explicitly built Node compatibility
        // packages. An unrelated DesktopLauncher runtime cannot choose this engine.
        None if bundle.is_some_and(|dir| {
            crate::runtime::validate_runtime_dir(dir, MCP_PRODUCT_NODE)
                .is_ok_and(|manifest| manifest.engine.eq_ignore_ascii_case("node"))
        }) =>
        {
            MCP_PRODUCT_NODE
        }
        None => MCP_PRODUCT_RUST,
    }
}

fn resolve_bundled_mcp_dir(resource_base: &Path, products: &[&str]) -> PathBuf {
    find_bundled_mcp_dir(resource_base, products)
        .or_else(|| launcher_mcp_runtime(products))
        .unwrap_or_else(|| {
            resource_base
                .join("resources")
                .join("mcp-runtime")
                .join(crate::runtime::current_runtime_arch())
        })
}

// Debug launches (including the exe directly) use the same source server
// as VS Code. Explicit loopback test fixtures may supply their own server.
fn use_local_source(packaged: bool, requested: bool, entry: &str) -> bool {
    requested || (!packaged && !url::Url::parse(entry).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            && !crate::security::has_credentials(&url)
    }))
}

pub fn run() {
    let packaged = !cfg!(debug_assertions);
    let launch_action = launch_url_from_args(std::env::args().skip(1));
    let background_launch =
        std::env::args().any(|a| a == "--background") && launch_action.is_none();
    let replace_existing = std::env::var("AICHAT_DESKTOP_REPLACE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let profile_dir = resolve_profile_dir(packaged);
    let _ = std::fs::create_dir_all(&profile_dir);

    let mcp_home = default_mcp_home();
    let _ = std::fs::create_dir_all(&mcp_home);

    if let Ok(exe) = std::env::current_exe() {
        let _ = remember_desktop_client(&mcp_home, APP_VERSION, &exe, packaged);
    }

    let settings_path = profile_dir.join("settings.json");
    let grants_path = profile_dir.join("folder-grants.json");
    let media_grants_path = profile_dir.join("media-grants.json");
    let pet_prefs_path = profile_dir.join("pet-preferences.json");
    let update_meta_path = profile_dir.join("update-metadata.json");
    let desktop_updates_dir = profile_dir.join("desktop-updates");
    let terminal_workspaces_dir = profile_dir.join("terminal-workspaces");
    let mcp_runtimes_dir = profile_dir.join("mcp-runtimes");
    let local_model_runtimes_dir = profile_dir.join("local-model-runtimes");

    let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("aichat-rust"));
    let resource_base = exe_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| profile_dir.clone());

    let bundle_override = std::env::var("AICHAT_MCP_BUNDLED_DIR")
        .ok()
        .map(PathBuf::from);
    let package_bundle = bundle_override
        .clone()
        .or_else(|| find_bundled_mcp_dir(&resource_base, &[MCP_PRODUCT_RUST, MCP_PRODUCT_NODE]));
    let mcp_product = selected_mcp_product(
        std::env::var("AICHAT_MCP_ENGINE").ok().as_deref(),
        package_bundle.as_deref(),
    );
    let bundled_mcp_dir =
        bundle_override.unwrap_or_else(|| resolve_bundled_mcp_dir(&resource_base, &[mcp_product]));
    // Independent feeds prevent a native runtime from downloading Node over itself.
    let mcp_is_rust = mcp_product == MCP_PRODUCT_RUST;
    let bundled_local_model_dir = std::env::var("AICHAT_LOCAL_MODEL_BUNDLED_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| resource_base.join("resources").join("local-model-runtime"));

    let mcp_feed_url =
        std::env::var("AICHAT_MCP_FEED_URL").unwrap_or_else(|_| default_mcp_feed_url(mcp_is_rust));

    let mcp_supervisor = Arc::new(RuntimeSupervisor::new(RuntimeConfig {
        id: "mcp".to_string(),
        products: vec![mcp_product.to_string()],
        port: MCP_PORT,
        health_path: "/health".to_string(),
        updates_enabled: true,
        bundled_dir: bundled_mcp_dir,
        store_dir: mcp_runtimes_dir,
        feed_url: mcp_feed_url,
    }));

    let local_model_supervisor = Arc::new(RuntimeSupervisor::new(RuntimeConfig {
        id: "local-model".to_string(),
        products: vec![LOCAL_MODEL_PRODUCT.to_string()],
        port: LOCAL_MODEL_PORT,
        health_path: "/v1/health".to_string(),
        updates_enabled: false,
        bundled_dir: bundled_local_model_dir,
        store_dir: local_model_runtimes_dir,
        feed_url: String::new(),
    }));

    let updates = Arc::new(UpdateManager::new(
        APP_VERSION.to_string(),
        update_meta_path,
        desktop_updates_dir,
        default_desktop_feed_url(),
        None,
    ));

    let launch_agents_dir = dirs::home_dir()
        .unwrap_or_else(|| profile_dir.clone())
        .join("Library")
        .join("LaunchAgents");
    let login_exe = {
        #[cfg(windows)]
        {
            let launcher = exe_path.with_file_name("Keepwork.exe");
            if packaged && launcher.is_file() {
                launcher
            } else {
                exe_path
            }
        }
        #[cfg(not(windows))]
        {
            exe_path
        }
    };
    let login_startup = LoginStartup::new(
        settings_path.clone(),
        launch_agents_dir,
        login_exe,
        packaged,
    );
    let _ = login_startup.ensure_default();

    let mut initial_entry = std::env::var("AICHAT_DESKTOP_DEV_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ENTRY.to_string());
    let mut initial_dev_srv: Option<DevServer> = None;
    let mut initial_local_source = false;
    let mut initial_local_source_error = None;

    let requested = std::env::var("AICHAT_DESKTOP_LOCAL_SOURCE").ok().as_deref() == Some("1");
    if use_local_source(packaged, requested, &initial_entry) {
        if let Some(src_dir) = resolve_local_aichat_source_dir() {
            match DevServer::start(
                &src_dir,
                "AIChat.html",
                &profile_dir.join("source-ports.json"),
            ) {
                Ok(srv) => {
                    initial_entry = srv.url();
                    eprintln!(
                        "[desktop] Local AIChat source: {} -> {initial_entry}",
                        src_dir.display()
                    );
                    initial_dev_srv = Some(srv);
                    initial_local_source = true;
                }
                Err(error) => {
                    initial_local_source_error = Some(format!(
                        "Cannot start local AIChat source at {}: {error}",
                        src_dir.display()
                    ));
                }
            }
        } else {
            initial_local_source_error = Some("找不到包含 AIChat.html 的本地源码目录。请设置 AICHAT_DESKTOP_SOURCE_DIR（或 AICHAT_SOURCE_DIR）。".to_string());
        }
    } else if packaged {
        (initial_entry, initial_dev_srv) = startup_deployment(
            &profile_dir.join("deployment.json"),
            &initial_entry,
            |error| eprintln!("[desktop] {error}"),
        );
    }
    if let Some(error) = initial_local_source_error.as_deref() {
        if !packaged {
            eprintln!("[desktop] 开发版仅加载本地 AIChat，启动失败。请检查源码目录和本机端口。{error}");
            return;
        }
        eprintln!(
            "[desktop] {}",
            local_source_startup_warning(error, &initial_entry)
        );
    }

    let mut launch_intents = LaunchIntents::new(settings_path.clone());
    if let Some(action) = launch_action.clone() {
        launch_intents.offer_action(action);
    }
    // Establish the launch default before the single-instance listener can
    // receive a newer Wake/Launch/Close intent. Setup must not overwrite it.
    let mut page_connection = PageConnection::default();
    page_connection.set_foreground(!background_launch);
    let core = Arc::new(AppCore {
        profile_dir: profile_dir.clone(),
        settings_path,
        theme: ThemePreference::new(profile_dir.join("desktop-theme.json")),
        mcp_home,
        files: NativeFiles::new(grants_path),
        terminals: TerminalSessionManager::new(terminal_workspaces_dir),
        media_grants: MediaGrants::new(media_grants_path),
        login_startup,
        mcp_supervisor,
        local_model_supervisor,
        updates,
        pet: Arc::new(PetController::new(pet_prefs_path)),
        pet_visibility: Default::default(),
        pet_camera_view: Mutex::new(None),
        pet_approval_return: Mutex::new(None),
        pet_audio: Arc::new(pet_audio::PetAudioRelay::default()),
        remote_voice: Arc::new(crate::remote_voice::RemoteVoice::new(&profile_dir)),
        membership: Default::default(),
        remote_demo: Default::default(),
        pet_menu: pet_menu::Session::default(),
        dev_server: Mutex::new(initial_dev_srv),
        entry_url: Mutex::new(initial_entry),
        local_source_enabled: AtomicBool::new(initial_local_source),
        zoom: Mutex::new(1.0),
        signed_in: AtomicBool::new(false),
        quitting: AtomicBool::new(false),
        pet_hide_handoff: AtomicBool::new(false),
        #[cfg(target_os = "macos")]
        pet_home_overlay: Mutex::new(None),
        #[cfg(target_os = "macos")]
        remote_home_return_to_main: AtomicBool::new(false),
        replacing_instance: AtomicBool::new(false),
        channels: Mutex::new(channel_states(&Value::Null)),
        lock: Mutex::new(None),
        page_connection: Mutex::new(page_connection),
        launch_intents: Mutex::new(launch_intents),
    });

    let icon_b64 = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../../icons/keepwork.png"));
    let icon_data_url = format!("data:image/png;base64,{icon_b64}");
    let init_script = build_main_window_init_script_with_launch_capability(
        current_runtime_platform(),
        &icon_data_url,
        &core.entry_url.lock().unwrap(),
        core.launch_intents.lock().unwrap().capability(),
    );

    let core_for_setup = Arc::clone(&core);
    #[cfg(windows)]
    let webview_failed = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let webview_failed_in_setup = Arc::clone(&webview_failed);

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(Arc::clone(&core))
        .manage(super::screenshot::ScreenshotAccess::default())
        .manage(Arc::new(super::bumi::Control::default()))
        .setup(move |app| {
            let app_handle = app.handle().clone();

            // Acquire single-instance lock
            let lock_file = core_for_setup.profile_dir.join("desktop-instance.json");
            let app_for_lock = app_handle.clone();
            let core_for_lock = Arc::clone(&core_for_setup);
            match DesktopLock::acquire_with_launch(
                lock_file,
                background_launch,
                replace_existing,
                launch_action,
                move |action| {
                    match action {
                        InstanceAction::Replace => {
                            core_for_lock.replacing_instance.store(true, Ordering::Relaxed);
                            core_for_lock.quitting.store(true, Ordering::Relaxed);
                            app_for_lock.exit(0);
                        }
                        InstanceAction::Wake => show_main_window(&app_for_lock, &core_for_lock),
                        InstanceAction::Launch(action) => super::launch::accept_launch_action(&app_for_lock, &core_for_lock, action),
                    }
                },
            ) {
                Ok(Some(lock)) => {
                    if let Ok(mut guard) = core_for_setup.lock.lock() {
                        *guard = Some(lock);
                    }
                }
                Ok(None) => {
                    // Another instance is already running and was notified
                    std::process::exit(0);
                }
                Err(_) => {}
            }

            let _ = setup_native_menu_and_tray(&app_handle, &core_for_setup);
            let _ = super::launch::listen_for_persona_notification_clicks(&app_handle);
            let dialogue_app = app_handle.clone();
            core_for_setup.remote_voice.dialogue.install(move |background| super::remote_dialogue::surface(&dialogue_app, background));
            let pet_app = app_handle.clone();
            #[cfg(any(target_os = "macos", windows))]
            {
                let tap_app = app_handle.clone();
                core_for_setup.remote_voice.set_single_tap(move || super::pet_host::prepare_pet_single_tap(&tap_app));
            }
            core_for_setup.remote_voice.set_recording_focus(move || {
                super::pet_host::focus_pet_for_remote_voice(&pet_app)
            });
            #[cfg(any(target_os = "macos", windows))]
            {
                super::bumi::chat::start_private_listener(&app_handle);
                #[cfg(debug_assertions)]
                super::bumi::conversation_motion::start_trace(&app_handle);
                #[cfg(windows)]
                super::bumi::start_npl_listener(app_handle.clone());
                let bumi_app = app_handle.clone();
                let listening_app = app_handle.clone();
                core_for_setup.remote_voice.set_main_listening(move || {
                    let control = listening_app.state::<Arc<super::bumi::Control>>();
                    super::bumi::conversation_motion::main_listening(control.inner().clone())
                });
                let box_app = app_handle.clone();
                core_for_setup.remote_voice.set_box_microphone(move || {
                    super::membership::require(&box_app).ok()?;
                    let control = box_app.state::<Arc<super::bumi::Control>>();
                    super::bumi::box_link::audio::remote_microphone(control.inner())
                });
                let feedback_app = app_handle.clone();
                core_for_setup.remote_voice.set_bumi_step_error(move |reason| {
                    super::bumi::remote_feedback::step_result(&feedback_app, Err(reason.to_owned()));
                });
                core_for_setup.remote_voice.set_bumi_target(move |pressed, source, robot_commands| {
                    use crate::remote_voice::VoiceTarget;
                    let target = super::bumi::remote_input::bind_voice(&bumi_app, pressed, source, robot_commands);
                    let delivery = match target {
                        VoiceTarget::Bumi(deliver) => Some(deliver),
                        VoiceTarget::Blocked => None,
                        _ => return target,
                    };
                    let console_focused = bumi_app.get_webview_window("bumi-control")
                        .is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false));
                    if !console_focused && (main_window::main_window_voice_foreground(&bumi_app)
                        || bumi_app.get_webview_window("pet").is_some_and(|pet| pet_host::pet_is_active(&pet).unwrap_or(false))) {
                        VoiceTarget::ChatAndBumi(delivery)
                    } else {
                        delivery.map_or(VoiceTarget::Blocked, VoiceTarget::Bumi)
                    }
                });
            }
            let key_activity_app = app_handle.clone();
            core_for_setup.remote_voice.set_key_activity_callback(move |activity, non_back_press| {
                // Menu has its own reveal operation. A slideshow Enter must
                // never wake a hidden robot and claim the following arrows.
                #[cfg(any(target_os = "macos", windows))]
                let non_back_press = non_back_press.filter(|_| {
                    !activity.pressed_keys.iter().any(|k| k == "menu"
                        || k == "ok" && (crate::remote_voice::teacher_keys::connected()
                            || crate::remote_voice::teacher_keys::menu_open()))
                });
                if let Some((generation, pressed)) = non_back_press {
                    let handle = key_activity_app.clone();
                    let _ = main_window::run_on_window_thread(&key_activity_app, move || {
                        if pressed.elapsed() < Duration::from_secs(1)
                            && handle.state::<Arc<AppCore>>().remote_voice.input_allowed(generation, pressed)
                        {
                            super::pet_host::restore_pet_on_remote_key(&handle);
                        }
                    });
                }
                let _ = key_activity_app.emit_to(
                    "remote-voice",
                    "aichat-desktop:remote-voice-keys",
                    activity,
                );
            });
            #[cfg(windows)]
            crate::remote_voice::home_windows::install();
            #[cfg(any(target_os = "macos", windows))]
            super::teacher::install(&app_handle);
            let back_app = app_handle.clone();
            core_for_setup.remote_voice.set_back_route(move |generation| {
                let pressed = std::time::Instant::now();
                let voice = back_app.state::<Arc<AppCore>>().remote_voice.clone();
                super::remote_voice_host::route_back(&back_app, pressed, move || {
                    voice.input_allowed(generation, pressed)
                })
            });
            #[cfg(windows)]
            {
                let ok_app = app_handle.clone();
                core_for_setup.remote_voice.set_ok_pressed(move |generation, pressed, robot_owned, dismiss| {
                    let handle = ok_app.clone();
                    let _ = main_window::run_on_window_thread(&ok_app, move || {
                        if pressed.elapsed() < Duration::from_secs(1)
                            && handle.state::<Arc<AppCore>>().remote_voice.input_allowed(generation, pressed)
                        {
                            let _ = super::pet_host::route_windows_pet_ok(&handle, robot_owned, dismiss);
                        }
                    });
                });
            }
            let home_app = app_handle.clone();
            core_for_setup.remote_voice.set_home_pressed(move |generation| {
                let handle = home_app.clone();
                let pressed = std::time::Instant::now();
                let _ = main_window::run_on_window_thread(&home_app, move || {
                    let fresh = pressed.elapsed() < Duration::from_secs(1);
                    let allowed = handle.state::<Arc<AppCore>>().remote_voice.input_allowed(generation, pressed);
                    crate::remote_voice::trace_home("window-thread", format_args!("fresh={fresh} allowed={allowed}"));
                    if fresh && allowed {
                        main_window::toggle_remote_home(&handle);
                    }
                });
            });
            let composer_app = app_handle.clone();
            core_for_setup.remote_voice.set_composer_focus(move |window_revision, hold_started| {
                super::remote_voice_host::prepare_main_composer(&composer_app, window_revision, hold_started)
            });
            let delivery_app = app_handle.clone();
            core_for_setup.remote_voice.set_composer_delivery(move |generation, window_revision, text, auto_send| {
                super::remote_voice_host::deliver_main_composer(&delivery_app, generation, window_revision, text, auto_send)
            });
            let voice_app = app_handle.clone();
            let voice_foreground_app = app_handle.clone();
            core_for_setup.remote_voice.set_membership_allowed(false);
            core_for_setup.remote_voice.start_automatic(move || {
                super::remote_voice_host::show_voice_setup_if_focused(&voice_app)
            }, move || {
                main_window::main_window_voice_foreground(&voice_foreground_app)
            });

            // Configure main window navigation guard, close-to-tray, and initialization script
            let entry_target = core_for_setup
                .entry_url
                .lock()
                .map(|g| g.clone())
                .unwrap_or_else(|_| ENTRY.to_string());

            let core_for_nav = Arc::clone(&core_for_setup);
            let core_for_page_load = Arc::clone(&core_for_setup);
            let core_for_popup = Arc::clone(&core_for_setup);
            // The local recovery document remains internal, using the same
            // WebView/storage as chat. Only native controls are ever presented
            // until a trusted entry document reports its first content.
            let shell_url = if tauri::is_dev() {
                app.config().build.dev_url.clone()
            } else { None }.unwrap_or_else(|| {
                if cfg!(target_os = "windows") { "http://tauri.localhost/" } else { "tauri://localhost/" }.parse().unwrap()
            });
            let (connection_script, initial_generation) = {
                let mut connection = core_for_setup.page_connection.lock().unwrap();
                connection.shell_url = Some(shell_url.clone());
                // Reserve the attempt before the hidden shell can bootstrap.
                // Navigation follows the first daemon attempt asynchronously.
                let generation = connection.begin(&entry_target, false).unwrap();
                let script = include_str!("../../../src/pageConnection.js").replacen("export function", "function", 1);
                let appearance = include_str!("../../../src/pageTheme.js").replacen("export function", "function", 1);
                (format!("(() => {{\n{appearance}\n{script}\ninstallPageConnection({}, {}, installPageTheme);\n}})();", json!(connection.token), json!(shell_url.as_str())), generation)
            };
            sync_window_presentation(&app_handle, false);
            let mut main_builder = WebviewWindowBuilder::new(
                app,
                "main",
                // Keep the requested URL identical to the script/native shell
                // identity; App("index.html") strips '/' on custom schemes.
                WebviewUrl::External(shell_url.clone()),
            )
            .title("KeepWork 第二大脑")
            .inner_size(1360.0, 900.0)
            .min_inner_size(640.0, 480.0)
            .resizable(true)
            .theme(Some(core_for_setup.theme.current().native()))
            .background_color(core_for_setup.theme.current().background())
            .visible(false)
            .focused(false)
            // The pet keeps calls on this document while the main window is
            // hidden. WebKit's default inactive scheduling can suspend speech
            // callbacks after cancel/restart, leaving the next reply silent.
            .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
            .initialization_script(main_window::HOME_TEXT_GUARD)
            .initialization_script(&connection_script)
            .initialization_script(&init_script)
            .on_navigation(move |nav_url| {
                let dev_url = core_for_nav.current_dev_url();
                let url_str = nav_url.as_str();
                if core_for_nav.page_connection.lock().unwrap().is_shell(nav_url) || allowed_navigation(url_str, dev_url.as_deref()) {
                    return true;
                }
                if let Err(err) = open_in_system_browser(url_str) {
                    eprintln!("open external navigation failed: {err}");
                }
                false
            })
            .on_page_load(move |window, payload| {
                // on_navigation also sees iframe navigations. Only a committed
                // main document replaces the owner of pet commands and PTYs.
                // Finished can arrive after the new page has published its pet
                // snapshot, so it must leave that state intact.
                if payload.event() == PageLoadEvent::Started {
                    #[cfg(any(target_os = "macos", windows))]
                    {
                        crate::remote_voice::reply_keys_windows::clear_if(|_, _| true);
                        crate::remote_voice::reply_keys_windows::clear_main();
                    }
                    core_for_page_load.pet_camera_view.lock().unwrap().take();
                    core_for_page_load.remote_voice.dialogue.exit("navigation");
                    super::remote_phone_view::sync(window.app_handle());
                    core_for_page_load.pet_approval_return.lock().unwrap().take();
                    core_for_page_load.launch_intents.lock().unwrap().invalidate_document();
                    super::screenshot::close_screenshot_presentation(window.app_handle());
                    #[cfg(any(target_os = "macos", windows))]
                    crate::remote_voice::teacher_keys::dismiss();
                    super::bumi::chat::invalidate_main(window.app_handle());
                    #[cfg(any(target_os = "macos", windows))]
                    super::browser_surface::reset(&window);
                    if let Some(identity) = core_for_page_load.pet_audio.reset_page() {
                        notify_pet_audio_stopped(window.app_handle(), identity, "录音页面已重新加载", false);
                    }
                }
                if payload.event() == PageLoadEvent::Finished
                    && crate::security::trusted_page(
                        payload.url().as_str(), core_for_page_load.current_dev_url().as_deref(),
                    )
                {
                    super::events::broadcast_to_main(
                        window.app_handle(), "pet-appearance", &json!(core_for_page_load.pet.displayed_appearance()),
                    );
                }
                if handle_main_page_load(
                    payload.event(),
                    &core_for_page_load.terminals,
                    &core_for_page_load.pet,
                ) {
                    core_for_page_load.signed_in.store(false, Ordering::Relaxed);
                    pet_host::sync_pet_visibility(window.app_handle(), &core_for_page_load);
                    broadcast_pet_state(window.app_handle(), &core_for_page_load);
                }
            })
            .on_new_window(move |url, _features| {
                handle_new_window(&url, core_for_popup.current_dev_url().as_deref(), open_in_system_browser)
            });

            #[cfg(target_os = "macos")]
            {
                main_builder = main_builder
                    .title_bar_style(tauri::TitleBarStyle::Overlay)
                    .hidden_title(true);
            }
            #[cfg(target_os = "windows")]
            {
                // Keep WebView2's HTML drag events and File objects for the chat composer.
                main_builder = main_builder
                    .disable_drag_drop_handler()
                    .decorations(false)
                    .icon(Image::from_bytes(include_bytes!("../../icons/titlebar-k.png"))?)?;
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                main_builder = main_builder.decorations(false);
            }

            let main_win = main_builder.build();
            #[cfg(windows)]
            let main_win = main_win.map_err(|error| {
                webview_failed_in_setup.store(true, Ordering::Relaxed);
                error
            });
            let main_win = main_win?;
            #[cfg(target_os = "macos")]
            main_window::size_webview_with_appkit(&main_win)?;
            #[cfg(windows)]
            super::microphone_permission_windows::install(&main_win);
            super::membership::monitor(app_handle.clone(), Arc::clone(&core_for_setup));
            #[cfg(windows)]
            install_remote_accelerator_guard(&main_win);
            super::pet_approval::observe_main(&main_win, Arc::clone(&core_for_setup));
            #[cfg(target_os = "macos")]
            super::pet_host::watch_main_narration_ok(&main_win)?;
            main_window::observe_main_minimize(&main_win)?;
            #[cfg(target_os = "macos")]
            crate::navigation::install_frame_navigation(&main_win, &entry_target)?;
            #[cfg(windows)]
            signal_launcher_webview_ready();

            // The main window is the only startup surface: attach the native
            // overlay inside it before the first runtime attempt, then reveal
            // the window with the overlay covering the still-loading document.
            let app_for_startup = app_handle.clone();
            let core_for_startup = Arc::clone(&core_for_setup);
            native_startup::install(
                &app_handle,
                core_for_setup.theme.current().native(),
                move |action| match action {
                    native_startup::Action::Retry => {
                        main_window::reload_main_window(&app_for_startup, &core_for_startup)
                    }
                    native_startup::Action::Hide => {
                        dismiss_main_window(&app_for_startup, &core_for_startup, DismissAction::Close);
                    }
                },
            )?;
            sync_window_presentation(&app_handle, false);

            if let Some(error) = initial_local_source_error.take() {
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                app_handle.dialog()
                    .message(local_source_startup_warning(&error, &entry_target))
                    .title("本地源码服务未启动")
                    .kind(MessageDialogKind::Error)
                    .show(|_| {});
            }

            let app_for_close = app_handle.clone();
            let core_for_close = Arc::clone(&core_for_setup);
            main_win.on_window_event(move |event| {
                if matches!(event, WindowEvent::Destroyed) {
                    core_for_close.remote_voice.sync_main_window_state(false, false);
                    #[cfg(windows)]
                    crate::browser_surface_windows::reset_all();
                    if let Some(identity) = core_for_close.pet_audio.reset_page() {
                        notify_pet_audio_stopped(&app_for_close, identity, "录音页面已关闭", false);
                    }
                }
                if let WindowEvent::CloseRequested { api, .. } = event {
                    if !core_for_close.quitting.load(Ordering::Relaxed) {
                        api.prevent_close();
                        dismiss_main_window(&app_for_close, &core_for_close, DismissAction::Close);
                    }
                }
            });

            // Background runtime supervisor & self-update scheduler
            let app_bg = app_handle.clone();
            let core_bg = Arc::clone(&core_for_setup);
            tauri::async_runtime::spawn(async move {
                // The in-window native loading layer can paint while MCP initializes.
                // Keep the daemon's first attempt before chat's first /health
                // probe; an unavailable optional runtime still permits chat.
                let mcp = core_bg.mcp_supervisor.ensure_started(true).await;
                if cfg!(windows) && matches!(mcp.state.as_str(), "running" | "attached") {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(2),
                        super::bumi_bridge::enable_on_launch(&core_bg.mcp_home),
                    ).await;
                }
                let app_for_entry = app_bg.clone();
                let core_for_entry = Arc::clone(&core_bg);
                let _ = app_bg.run_on_main_thread(move || {
                    main_window::navigate_page_connection(&app_for_entry, &core_for_entry, &entry_target, initial_generation);
                });
                let _ = core_bg.local_model_supervisor.ensure_started(false).await;
                broadcast_update_status(&app_bg, &core_bg);

                // Initial update check after 15s, then every 6 hours
                let app_upd = app_bg.clone();
                let core_upd = Arc::clone(&core_bg);
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(15)).await;
                    loop {
                        let (_, newly_staged) = check_for_updates(&app_upd, &core_upd).await;
                        if newly_staged {
                            use tauri_plugin_notification::NotificationExt;
                            let _ = app_upd
                                .notification()
                                .builder()
                                .title("Keepwork MCP 更新已就绪")
                                .body("本地 MCP 服务新版本已下载完成，可在「检查更新」窗口或下次重启后生效。")
                                .show();
                        }
                        tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
                    }
                });

                // 60s heartbeat for runtimes and tray channel status.
                // This is also the Rust MCP retry timer: a failed launch waits
                // one minute and stops after five attempts.
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    let _ = core_bg.mcp_supervisor.ensure_started(false).await;
                    #[cfg(target_os = "macos")]
                    super::host_menu::refresh_mac_help(&app_bg);
                    let _ = core_bg.local_model_supervisor.ensure_started(false).await;
                    let channels = fetch_tray_channels(MCP_PORT, &core_bg.mcp_home).await;
                    if let Ok(mut guard) = core_bg.channels.lock() {
                        *guard = channels.clone();
                    }
                    let signed_in = core_bg.signed_in.load(Ordering::Relaxed);
                    let main_vis = app_bg
                        .get_webview_window("main")
                        .and_then(|w| w.is_visible().ok())
                        .unwrap_or(false);
                    let summary = describe(&channels, signed_in, main_vis);
                    if let Some(tray) = app_bg.tray_by_id("main-tray") {
                        let _ = tray.set_tooltip(Some(&summary.tooltip));
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            super::bumi::bumi_control,
            super::bumi::unbind::bumi_unbind,
            super::bumi::simulator::bumi_open_paracraft,
            super::bumi::simulator::bumi_simulator_close,
            super::bumi::simulator::bumi_simulator_screenshot,
            super::bumi::simulator::bumi_simulator_locate,
            super::bumi::simulator::bumi_simulator_twin,
            super::bumi::simulator::bumi_simulator_program,
            super::bumi::simulator_menu::bumi_simulator_menu,
            super::bumi::simulator_layout::bumi_simulator_layout,
            super::bumi::simulator_layout::bumi_classroom_layout_result,
            super::bumi::box_link::bumi_box_link,
            super::bumi::box_link::bumi_box_camera,
            super::bumi::robot_camera::bumi_robot_camera,
            super::bumi::box_link::audio::bumi_box_audio,
            super::bumi::box_link::audio::bumi_box_read_aloud,
            super::bumi::box_link::audio::bumi_box_microphone,
            super::bumi::box_link::audio::bumi_box_save_recording,
            super::bumi::chat::desktop_bumi_classroom,
            super::bumi::chat::bumi_chat_handoff,
            super::bumi::remote_input::bumi_remote_input,
            super::bumi::remote_input::bumi_remote_voice_status,
            super::bumi::voice_input::bumi_voice_input,
            super::browser_surface::desktop_browser_surface,
            super::browser_surface::desktop_wechat_web,
            super::screenshot::desktop_capture_screenshot,
            super::screenshot::desktop_list_screenshot_displays,
            super::screenshot::desktop_present_screenshot_editor,
            super::screenshot::desktop_get_screenshot_permission,
            super::screenshot::desktop_set_screenshot_permission,
            super::pet_approval::desktop_return_to_pet_after_approval,
            super::pet_approval::desktop_reveal_pet_approval,
            super::remote_phone_view::desktop_present_pet_camera,
            main_window::desktop_page_connection_status,
            main_window::desktop_retry_page_connection,
            main_window::desktop_page_connection_attempt,
            main_window::desktop_main_document_ready,
            commands::desktop_report_startup_signin,
            super::launch::desktop_get_launch_intent,
            super::launch::desktop_show_persona_notification,
            super::launch::desktop_wechat_connect_click,
            #[cfg(windows)]
            super::wechat_picture_folder::desktop_wechat_picture_folder,
            #[cfg(windows)]
            super::wechat_picture_folder::video::desktop_wechat_video,
            super::launch::desktop_acknowledge_launch_intent,
            pet_host::desktop_publish_pet_state,
            super::teacher::desktop_teacher_session,
            pet_host::desktop_remote_voice_handoff,
            pet_host::desktop_pet_result,
            pet_audio_host::desktop_pet_audio,
            pet_audio_host::desktop_pet_audio_event,
            commands::desktop_check_git,
            commands::desktop_install_git,
            commands::desktop_roots,
            commands::desktop_pick_folder,
            super::file_export::desktop_save_markdown_export,
            super::file_export::desktop_save_video,
            commands::desktop_default_brain_folder,
            commands::desktop_revoke_folder,
            commands::desktop_file,
            commands::desktop_terminal,
            commands::desktop_status,
            commands::desktop_classroom_device_status,
            commands::desktop_bumi_bridge,
            commands::desktop_bumi_connection,
            commands::desktop_remote_voice_connection,
            updates_window::desktop_check_updates,
            updates_window::desktop_install_update,
            commands::desktop_run_menu_command,
            commands::desktop_open_menu,
            commands::desktop_set_menu_language,
            commands::desktop_titlebar_action,
            commands::desktop_sync_theme,
            pet_host::desktop_pet_action,
            updates_window::updates_window_status,
            updates_window::updates_window_check,
            updates_window::updates_window_apply_mcp,
            updates_window::updates_window_apply_desktop,
            super::remote_voice_host::remote_voice_status,
            super::remote_voice_host::remote_voice_set_demo_mode,
            super::remote_voice_host::remote_voice_enter_demo,
            super::remote_dialogue::remote_voice_dialogue_closed,
            super::remote_voice_host::remote_voice_start,
            super::remote_voice_host::remote_voice_stop,
            super::remote_voice_host::remote_voice_begin_input,
            super::remote_voice_host::remote_voice_set_auto_start,
            super::remote_voice_host::remote_voice_set_auto_send_after_hold,
            super::remote_voice_host::remote_voice_set_windows_key_mode,
            super::remote_voice_host::remote_voice_refresh_devices,
        ])
        .build(tauri::generate_context!())
        .map(|app| {
            let voice = Arc::clone(&core.remote_voice);
            let core_for_events = Arc::clone(&core);
            let automatic_exit_started = Arc::new(AtomicBool::new(false));
            let automatic_exit_finished = Arc::new(AtomicBool::new(false));
            app.run(move |app, event| {
                #[cfg(target_os = "macos")]
                main_window::handle_dock_reopen(app, &event);
                #[cfg(target_os = "macos")]
                if let tauri::RunEvent::Opened { urls } = &event {
                    for action in urls.iter().filter_map(|url| parse_launch_url(url.as_str())) {
                        super::launch::accept_launch_action(app, &core_for_events, action);
                    }
                }
                #[cfg(not(target_os = "macos"))]
                let _ = (&app, &core_for_events);
                // Keep BLE/WinRT teardown, Bumi cleanup, and DMG/installer checks
                // off the event thread so WinRT callbacks cannot race DLL unload.
                // Hiding the main window never requests process exit.
                if let tauri::RunEvent::ExitRequested { code, api, .. } = &event {
                    let exit_code = code.unwrap_or(0);
                    let quitting = core_for_events.quitting.load(Ordering::Relaxed);
                    let replacing = core_for_events.replacing_instance.load(Ordering::Relaxed);
                    let should_install_updates = *code == Some(0) && quitting && !replacing;
                    let needs_async_shutdown = should_install_updates
                        || quitting
                        || replacing
                        || voice.has_active_workers();
                    if needs_async_shutdown && !automatic_exit_finished.load(Ordering::Acquire) {
                        api.prevent_exit();
                        if automatic_exit_started.swap(true, Ordering::AcqRel) {
                            return;
                        }
                        core_for_events.remote_demo.stop(&voice);
                        let finished = Arc::clone(&automatic_exit_finished);
                        let core = Arc::clone(&core_for_events);
                        let voice = Arc::clone(&voice);
                        let app = app.clone();
                        #[cfg(any(target_os = "macos", windows))]
                        let bumi = app.state::<Arc<super::bumi::Control>>().inner().clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = voice
                                .shutdown_and_wait(std::time::Duration::from_secs(4))
                                .await;
                            #[cfg(any(target_os = "macos", windows))]
                            bumi.shutdown().await;
                            if should_install_updates {
                                tauri::async_runtime::spawn_blocking(move || {
                                    if let Err(error) = core.updates.install_on_exit() {
                                        core.updates.record_install_failure(&error);
                                        eprintln!("自动更新未启动，保留下载包供下次重试：{error}");
                                    }
                                    finished.store(true, Ordering::Release);
                                    app.exit(exit_code);
                                });
                            } else {
                                finished.store(true, Ordering::Release);
                                app.exit(exit_code);
                            }
                        });
                        return;
                    }
                }
                if matches!(event, tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }) {
                    core_for_events.remote_demo.stop(&voice);
                    voice.shutdown();
                }
            });
        });
    #[cfg(windows)]
    if let Err(error) = result {
        eprintln!("error while running KeepWork 第二大脑 (aichat-rust): {error}");
        // Only window initialization failure authorizes the native launcher's one-time CEF fallback.
        // Page/network failures and arbitrary process crashes never use this exit code.
        std::process::exit(if webview_failed.load(Ordering::Relaxed) {
            86
        } else {
            2
        });
    }
    #[cfg(not(windows))]
    finish_tauri_run(result);
}

#[cfg(not(windows))]
fn finish_tauri_run(result: tauri::Result<()>) {
    // The CEF launcher exit protocol applies only to Windows. Preserve the
    // original failure message and panic unwinding on native WebView platforms.
    result.expect("error while running KeepWork 第二大脑 (aichat-rust)");
}

#[cfg(windows)]
pub(super) fn install_remote_accelerator_guard(window: &tauri::WebviewWindow) {
    use webview2_com::AcceleratorKeyPressedEventHandler;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_APPS, VK_BROWSER_BACK, VK_BROWSER_REFRESH, VK_F5,
    };

    // Refresh is handled per WebView2 controller. Only the main window also owns Back and Menu.
    let main = window.label() == "main";
    let _ = window.with_webview(move |view| unsafe {
        let controller = view.controller();
        let mut token = 0;
        let _ = controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut vk = 0u32;
                args.VirtualKey(&mut vk)?;
                let key = vk as u16;
                if matches!(key, VK_F5 | VK_BROWSER_REFRESH)
                    || (main && matches!(key, VK_BROWSER_BACK | VK_APPS))
                {
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        );
    });
}

#[cfg(windows)]
fn signal_launcher_webview_ready() {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
        let mut args = std::env::args_os();
        let event = args
            .find(|arg| arg == "--webview-ready-event")
            .and_then(|_| args.next());
        if let Some(event) = event {
            if !event
                .to_string_lossy()
                .starts_with("Local\\Keepwork.WebView.Ready.")
            {
                return;
            }
            let name: Vec<u16> = event.encode_wide().chain(Some(0)).collect();
            unsafe {
                let handle = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
                if !handle.is_null() {
                    SetEvent(handle);
                    CloseHandle(handle);
                }
            }
        }
    }
}

#[cfg(all(test, not(windows)))]
mod native_startup_tests {
    #[test]
    fn successful_event_loop_returns_normally() {
        super::finish_tauri_run(Ok(()));
    }

    #[test]
    fn startup_failure_preserves_panic_and_unwinds_local_resources() {
        use std::cell::Cell;
        use std::panic::{catch_unwind, AssertUnwindSafe};

        struct Cleanup<'a>(&'a Cell<bool>);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }

        let cleaned_up = Cell::new(false);
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _cleanup = Cleanup(&cleaned_up);
            super::finish_tauri_run(Err(tauri::Error::AssetNotFound(
                "controlled-startup-failure".to_string(),
            )));
        }))
        .expect_err("native startup errors must unwind rather than exit the process");
        assert!(cleaned_up.get());
        let message = panic.downcast_ref::<String>().expect("panic message");
        assert!(message.starts_with("error while running KeepWork 第二大脑 (aichat-rust)"));
        assert!(message.contains("controlled-startup-failure"));
    }
}

#[cfg(test)]
mod local_source_startup_tests {
    #[test]
    fn debug_uses_source_even_without_vscode_and_release_keeps_its_deployment() {
        use super::{use_local_source, ENTRY};
        assert!(use_local_source(false, false, ENTRY));
        assert!(use_local_source(false, true, ENTRY));
        assert!(!use_local_source(true, false, ENTRY));
        assert!(use_local_source(true, true, ENTRY));
        assert!(!use_local_source(false, false, "http://127.0.0.1/"));
        assert!(!use_local_source(false, false, "http://localhost:3001/AIChat.html"));
        assert!(use_local_source(false, false, "https://localhost.example.com/"));
    }

    #[test]
    fn fallback_notice_keeps_failure_details_without_exposing_url_credentials() {
        let error = "Cannot reuse saved local source address 127.0.0.1:3001: Address in use";
        let notice = super::local_source_startup_warning(
            error,
            "https://user:secret@keepwork.com/chat?token=private-token#private-fragment",
        );
        assert!(notice.contains(error));
        assert!(notice.contains("https://keepwork.com"));
        assert!(notice.contains("地址不同"));
        assert!(notice.contains("原本地记录未搬迁"));
        assert!(notice.contains("重试"));
        for secret in ["user", "secret", "private-token", "private-fragment"] {
            assert!(!notice.contains(secret));
        }
    }
}

#[cfg(test)]
mod bundled_runtime_tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    fn write_runtime(dir: &Path) {
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::create_dir_all(dir.join("dist")).unwrap();
        fs::write(dir.join("bin").join("node"), b"#!/bin/sh\n").unwrap();
        fs::write(dir.join("dist").join("cli.cjs"), b"// mcp\n").unwrap();
        fs::write(
            dir.join("runtime.json"),
            r#"{"product":"keepwork-mcp-node-runtime","platform":"darwin","arch":"arm64","version":"0.1.45","commit":"0123456789abcdef0123456789abcdef01234567","node":"bin/node","entry":"dist/cli.cjs"}"#,
        )
        .unwrap();
    }

    #[test]
    fn missing_and_corrupt_bundles_keep_the_rust_recovery_feed() {
        let root = std::env::temp_dir().join(format!("aichat-mcp-recovery-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let missing = root.join("missing");
        for bundle in [None, Some(missing.as_path()), Some(root.as_path())] {
            let product = selected_mcp_product(None, bundle);
            assert_eq!(product, MCP_PRODUCT_RUST);
            assert!(default_mcp_feed_url(product == MCP_PRODUCT_RUST).contains("/mcp-stable-rs/"));
        }
        fs::write(root.join("runtime.json"), "invalid manifest").unwrap();
        assert_eq!(selected_mcp_product(None, Some(&root)), MCP_PRODUCT_RUST);
        write_runtime(&root);
        fs::remove_file(root.join("dist/cli.cjs")).unwrap();
        assert_eq!(selected_mcp_product(None, Some(&root)), MCP_PRODUCT_RUST);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_engine_overrides_compatible_node_and_rust_bundles() {
        let root = std::env::temp_dir().join(format!("aichat-mcp-engine-{}", Uuid::new_v4()));
        write_runtime(&root);
        assert_eq!(selected_mcp_product(None, Some(&root)), MCP_PRODUCT_NODE);
        assert_eq!(
            selected_mcp_product(Some("rust"), Some(&root)),
            MCP_PRODUCT_RUST
        );
        assert_eq!(
            selected_mcp_product(Some("node"), Some(&root)),
            MCP_PRODUCT_NODE
        );
        assert_eq!(selected_mcp_product(Some("node"), None), MCP_PRODUCT_NODE);
        assert!(!default_mcp_feed_url(false).contains("/mcp-stable-rs/"));

        let file = root.join("runtime.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        manifest["product"] = json!(MCP_PRODUCT_RUST);
        manifest["engine"] = json!("rust");
        fs::write(&file, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(valid_mcp_runtime(&root, &[MCP_PRODUCT_RUST]));
        assert_eq!(selected_mcp_product(None, Some(&root)), MCP_PRODUCT_RUST);
        assert_eq!(
            selected_mcp_product(Some("node"), Some(&root)),
            MCP_PRODUCT_NODE
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn conflicting_node_manifest_does_not_select_node_recovery() {
        let root = std::env::temp_dir().join(format!("aichat-mcp-conflict-{}", Uuid::new_v4()));
        write_runtime(&root);
        let file = root.join("runtime.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        manifest["engine"] = json!("rust");
        fs::write(&file, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert_eq!(selected_mcp_product(None, Some(&root)), MCP_PRODUCT_RUST);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bundled_runtime_is_resolved_per_architecture() {
        let resource_base =
            std::env::temp_dir().join(format!("aichat-rust-bundle-{}", Uuid::new_v4()));
        let arch = crate::runtime::current_runtime_arch();
        let per_arch = resource_base
            .join("resources")
            .join("mcp-runtime")
            .join(arch);
        let legacy = resource_base.join("resources").join("mcp-runtime");
        write_runtime(&per_arch);
        write_runtime(&legacy);
        crate::runtime::validate_runtime_dir(&per_arch, "keepwork-mcp-node-runtime")
            .expect("fixture runtime must validate");

        assert_eq!(
            resolve_bundled_mcp_dir(&resource_base, &[MCP_PRODUCT_NODE]),
            per_arch,
            "the slice bundled by scripts/bundle-mcp-runtime.cjs must win over a flat runtime"
        );
        fs::remove_dir_all(&resource_base).unwrap();
    }

    #[test]
    fn flat_bundled_runtime_still_works_for_older_layouts() {
        let resource_base =
            std::env::temp_dir().join(format!("aichat-rust-flat-{}", Uuid::new_v4()));
        let legacy = resource_base.join("resources").join("mcp-runtime");
        write_runtime(&legacy);

        assert_eq!(
            resolve_bundled_mcp_dir(&resource_base, &[MCP_PRODUCT_NODE]),
            legacy
        );
        fs::remove_dir_all(&resource_base).unwrap();
    }
}
