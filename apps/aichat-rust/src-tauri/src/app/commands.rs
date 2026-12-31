//! Main-window Bridge v1 commands for files, terminals and desktop chrome.

use super::events::broadcast_to_main;
use super::host_menu::execute_host_command;
use super::platform::{open_in_system_browser, reveal_path_in_os};
use super::sender::verify_main_sender;
use super::state::{AppCore, DesktopStatus};
use crate::brain_folder::{default_brain_folder, desktop_brain_folder, BrainFolderInfo};
use crate::deployment::resolve_local_aichat_source_dir;
use crate::files::{FolderGrant, NativeFiles};
use crate::git_setup::{check_git, install_git, GitInstallResult, GitStatus};
use crate::menu::{
    canonical_host_command, is_allowed_host_command, is_allowed_page_command, menu_payload,
    MenuContextState,
};
use crate::security::ENTRY;
use crate::theme::DesktopTheme;
use crate::APP_VERSION;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Manager, WebviewWindow};

#[tauri::command]
pub(super) fn desktop_report_startup_signin(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    signed_in: bool,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    if state.signed_in.swap(signed_in, Ordering::Relaxed) != signed_in {
        super::pet_host::sync_pet_visibility_from_page(window.app_handle(), &state);
    }
    Ok(signed_in)
}

#[tauri::command]
pub(super) fn desktop_check_git(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<GitStatus, String> {
    verify_main_sender(&window, &state)?;
    Ok(check_git())
}

#[tauri::command]
pub(super) fn desktop_install_git(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<GitInstallResult, String> {
    verify_main_sender(&window, &state)?;
    Ok(install_git())
}

#[tauri::command]
pub(super) fn desktop_roots(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<Vec<FolderGrant>, String> {
    verify_main_sender(&window, &state)?;
    Ok(state.files.roots())
}

#[tauri::command]
pub(super) async fn desktop_pick_folder(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<Option<FolderGrant>, String> {
    verify_main_sender(&window, &state)?;
    use tauri_plugin_dialog::DialogExt;
    let picked = app.dialog().file().blocking_pick_folder();
    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path_buf = file_path
        .into_path()
        .map_err(|e| format!("Invalid folder path: {e}"))?;
    // The caller owns this selection. Only the native Open Folder menu
    // broadcasts a selection to the active workspace.
    state.files.grant(&path_buf).map(Some)
}

#[tauri::command]
pub(super) fn desktop_default_brain_folder(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    prepare: bool,
    location: Option<String>,
) -> Result<BrainFolderInfo, String> {
    verify_main_sender(&window, &state)?;
    match location.as_deref() {
        None => {
            let documents = dirs::document_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| state.profile_dir.clone());
            default_brain_folder(&state.files, &documents, prepare)
        }
        Some("desktop") => {
            let desktop = dirs::desktop_dir()
                .filter(|path| Some(path.as_path()) != dirs::home_dir().as_deref())
                .ok_or("Desktop folder is unavailable")?;
            desktop_brain_folder(&state.files, &desktop, prepare)
        }
        _ => Err("Invalid folder request".to_string()),
    }
}

#[tauri::command]
pub(super) fn desktop_revoke_folder(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    root_id: String,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    revoke_folder_with_cleanup(&state.files, &root_id, || state.terminals.close_all())
}

fn revoke_folder_with_cleanup(
    files: &NativeFiles,
    root_id: &str,
    close_terminals: impl FnOnce(),
) -> Result<bool, String> {
    let removed = files.revoke(root_id)?;
    if removed {
        close_terminals();
    }
    Ok(removed)
}

#[tauri::command]
pub(super) fn desktop_file(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    op: String,
    args: Value,
) -> Result<Value, String> {
    verify_main_sender(&window, &state)?;
    if op == "reveal" {
        let root_id = args.get("rootId").and_then(|v| v.as_str()).unwrap_or("");
        let rel = args
            .get("path")
            .or_else(|| args.get("rel"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let mode = args
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or("reveal");
        let (_grant, target, rel_slash) = state.files.resolve(root_id, rel, true, false)?;
        if mode == "open" {
            use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
            let file_name = target
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| rel_slash.clone());
            let confirmed = app
                .dialog()
                .message(format!("使用系统默认应用打开「{file_name}」吗？"))
                .title("打开文件确认")
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "打开".to_string(),
                    "取消".to_string(),
                ))
                .blocking_show();
            if !confirmed {
                return Ok(json!({ "ok": false, "cancelled": true }));
            }
        }
        reveal_path_in_os(&target, mode)?;
        return Ok(json!({ "ok": true, "rel": rel_slash, "mode": mode }));
    }
    state.files.handle(&op, &args)
}

#[tauri::command]
pub(super) fn desktop_terminal(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    op: String,
    args: Value,
) -> Result<Value, String> {
    verify_main_sender(&window, &state)?;
    state
        .terminals
        .handle("desktop:main", &state.files, &op, &args)
}

#[tauri::command]
pub(super) fn desktop_status(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<DesktopStatus, String> {
    verify_main_sender(&window, &state)?;
    Ok(state.status_snapshot())
}

#[tauri::command]
pub(super) async fn desktop_classroom_device_status(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    token: Option<String>,
) -> Result<Value, String> {
    verify_main_sender(&window, &state)?;
    let access = state.membership.refresh(window.app_handle(), &state).await;
    if access != super::membership::Access::Granted {
        return Ok(json!({ "access": access }));
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        use crate::remote_voice::{buttons::directions, connected_xiaomi_remote_names};
        static PROBE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let remote_names = if let Ok(_permit) = PROBE.try_acquire() {
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                connected_xiaomi_remote_names(),
            )
            .await
            .ok()
            .flatten()
        } else {
            None
        };
        let access = state.membership.access();
        if access != super::membership::Access::Granted {
            return Ok(json!({ "access": access }));
        }
        let bumi_name = directions::connected_bumi_name();
        let mut status = json!({
            "access": access,
            "xiaomiRemoteConnected": remote_names.as_ref().map(|names| !names.is_empty()),
            "xiaomiRemoteNames": remote_names,
            "bumiConnected": bumi_name.is_some(),
            "bumiName": bumi_name,
        });
        if verify_device_connect_sender(&window, &state, token.as_deref().unwrap_or_default())
            .is_ok()
        {
            status["remoteVoice"] = json!(state.remote_voice.toolbar_status());
            let control = window.state::<Arc<super::bumi::Control>>();
            status["boxConnected"] =
                json!(super::bumi::box_link::toolbar_connected(control.inner()));
        }
        Ok(status)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = token;
        Ok(json!({ "access": access, "xiaomiRemoteConnected": null, "bumiConnected": null }))
    }
}

#[tauri::command]
pub(super) async fn desktop_bumi_bridge(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    token: String,
    action: super::bumi_bridge::Action,
    english: bool,
) -> Result<super::bumi_bridge::Info, String> {
    use super::bumi_bridge;
    use tauri_plugin_dialog::DialogExt;

    let verify = || {
        verify_main_sender(&window, &state)?;
        verify_device_connect_sender(&window, &state, &token)
    };
    verify()?;
    state
        .membership
        .refresh(window.app_handle(), &state)
        .await
        .require()?;
    verify()?;
    let reply = bumi_bridge::control(&state.mcp_home, action).await;
    if action == bumi_bridge::Action::View {
        verify()?;
        state.membership.access().require()?;
        window
            .dialog()
            .message(bumi_bridge::details(&reply, english))
            .title(if english { "Bumi Bluetooth Bridge" } else { "Bumi 蓝牙桥接服务" })
            .show(|_| {});
    }
    reply.map_err(String::from)
}

#[tauri::command]
pub(super) async fn desktop_bumi_connection(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    token: String,
    request: super::bumi::ToolbarRequest,
) -> Result<super::bumi::ToolbarConnection, String> {
    verify_main_sender(&window, &state)?;
    verify_device_connect_sender(&window, &state, &token)?;
    super::bumi::toolbar_connection(window.app_handle(), request).await
}

#[tauri::command]
pub(super) async fn desktop_remote_voice_connection(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    token: String,
    id: Option<String>,
) -> Result<crate::remote_voice::ToolbarStatus, String> {
    verify_main_sender(&window, &state)?;
    verify_device_connect_sender(&window, &state, &token)?;
    state
        .membership
        .refresh(window.app_handle(), &state)
        .await
        .require()?;
    // The main document can navigate while membership is being checked.
    verify_main_sender(&window, &state)?;
    verify_device_connect_sender(&window, &state, &token)?;
    state.remote_voice.connect_from_toolbar(id)?;
    Ok(state.remote_voice.toolbar_status())
}

fn verify_device_connect_sender(
    window: &WebviewWindow,
    state: &AppCore,
    token: &str,
) -> Result<(), String> {
    // The bundled fallback has its own titlebar. The remote page must present
    // the capability kept by the injected titlebar.
    let url = window.url().map_err(|error| error.to_string())?;
    let shell = state.page_connection.lock().unwrap().is_shell(&url);
    let desktop_chrome =
        !token.is_empty() && state.launch_intents.lock().unwrap().capability() == token;
    if shell || desktop_chrome {
        Ok(())
    } else {
        Err("Unauthorized device connection request".into())
    }
}

#[tauri::command]
pub(super) async fn desktop_run_menu_command(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    id: String,
    show_membership_error: Option<bool>,
    connect_device: Option<String>,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    // 页面动作（含旧 id 别名映射到的新页面 id）只投递给 AIChat 页面。
    let canonical = canonical_host_command(&id)
        .unwrap_or(id.as_str())
        .to_string();
    if is_allowed_page_command(&id) || is_allowed_page_command(&canonical) {
        broadcast_to_main(
            &app,
            "menu-message",
            &json!({ "type": "command", "id": canonical }),
        );
        return Ok(true);
    }
    if !is_allowed_host_command(&id) {
        return Err(format!("Unsupported menu command: {id}"));
    }
    if let Some(token) = &connect_device {
        if !matches!(canonical.as_str(), "bumi-control" | "remote-voice") {
            return Err("Unauthorized device connection request".into());
        }
        verify_device_connect_sender(&window, &state, token)?;
    }
    if let Err(error) = execute_host_command(&app, &state, &id, connect_device.is_some()).await {
        if show_membership_error == Some(true) && super::membership::is_membership_error(&error) {
            super::host_menu::show_host_error(&app, &error);
        }
        return Err(error);
    }
    Ok(true)
}

// Help refreshes during downloads. Keep it independent of settings files and source discovery.
pub(super) fn help_context(state: &AppCore) -> MenuContextState {
    let mcp = state.mcp_supervisor.snapshot();
    let updates = state.updates.snapshot(&mcp);
    let entry_url = state
        .entry_url
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| ENTRY.to_string());
    let update_label = if !mcp.pending_version.trim().is_empty() {
        "MCP 更新将在退出并重新打开后生效".to_string()
    } else {
        format!("桌面更新：{}", updates.desktop.state)
    };
    MenuContextState {
        mcp_state: mcp.state,
        mcp_owner: mcp.owner,
        mcp_error: mcp.error,
        mcp_version: mcp.version,
        desktop_version: APP_VERSION.to_string(),
        entry_url,
        update_label,
        update_error: updates.desktop.error,
        ..Default::default()
    }
}

#[tauri::command]
pub(super) fn desktop_set_menu_language(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    language: String,
) -> Result<(), String> {
    verify_main_sender(&window, &state)?;
    if language != "en" && language != "zh-CN" {
        return Err("Unsupported menu language".into());
    }
    #[cfg(target_os = "macos")]
    super::host_menu::setup_mac_native_menu(&app, &state, &language).map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    Ok(())
}

#[tauri::command]
pub(super) async fn desktop_open_menu(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    menu_id: String,
    left: i32,
    bottom: i32,
    render_mode: Option<String>,
) -> Result<Value, String> {
    verify_main_sender(&window, &state)?;
    if render_mode.as_deref().is_some_and(|mode| mode != "shell") {
        return Err("Unsupported menu render mode".to_string());
    }
    let ctx = if menu_id == "help" {
        help_context(&state)
    } else {
        MenuContextState {
            local_source_available: resolve_local_aichat_source_dir().is_some(),
            local_source_enabled: state.local_source_enabled.load(Ordering::Relaxed),
            pet_visible: state.settings().pet_visible,
            open_at_login: state.login_startup.is_enabled(),
            ..Default::default()
        }
    };
    let mut payload =
        menu_payload(&menu_id, &ctx).ok_or_else(|| format!("Unsupported menu: {menu_id}"))?;
    payload["anchor"] = json!({ "left": left, "bottom": bottom });
    payload["x"] = json!(left);
    payload["y"] = json!(bottom);
    if render_mode.as_deref() == Some("shell") {
        // The desktop owns its popup. Do not ask a remote/older page to draw a
        // second menu. Page commands still use aichat.desktop-menu.v1 below.
        return Ok(payload);
    }
    // Keep the legacy web menu request/response for older injected renderers.
    broadcast_to_main(&app, "menu-message", &payload);
    Ok(json!(true))
}

#[tauri::command]
pub(super) fn desktop_titlebar_action(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    action: String,
    url: Option<String>,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    match action.as_str() {
        "reload" => {
            let _ = window.eval("window.location.reload()");
        }
        "open-external" => {
            let target = url.unwrap_or_else(|| {
                state
                    .entry_url
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_else(|_| ENTRY.to_string())
            });
            open_in_system_browser(&target)?;
        }
        "drag" => {
            let _ = window.start_dragging();
        }
        "minimize" => {
            window.minimize().map_err(|e| e.to_string())?;
        }
        "close" => {
            // Preserve CloseRequested handling: hide the window and show the pet.
            window.close().map_err(|e| e.to_string())?;
        }
        "toggle-maximize" => {
            state.pet_approval_return.lock().unwrap().take();
            if let Ok(is_max) = window.is_maximized() {
                if is_max {
                    let _ = window.unmaximize();
                } else {
                    let _ = window.maximize();
                }
            }
        }
        _ => {}
    }
    Ok(true)
}

pub(super) fn sync_secondary_windows_theme(app: &AppHandle, theme: DesktopTheme) {
    let script = theme.document_theme_script();
    for label in [
        "remote-voice",
        "updates",
        "bumi-control",
        super::bumi::simulator::LABEL,
    ] {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_theme(Some(theme.native()));
            let _ = window.set_background_color(Some(theme.background()));
            let _ = window.eval(&script);
        }
    }
}

#[tauri::command]
pub(super) fn desktop_sync_theme(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    dark: bool,
    _color: Option<String>,
    _symbol_color: Option<String>,
    confirmed: Option<bool>,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    let url = window.url().map_err(|error| error.to_string())?;
    let shell = state.page_connection.lock().unwrap().is_shell(&url);
    let theme = if shell || confirmed == Some(false) {
        state.theme.current()
    } else {
        let theme = DesktopTheme::from_dark(dark);
        let _ = state.theme.remember(theme);
        theme
    };
    let _ = window.set_theme(Some(theme.native()));
    let _ = window.set_background_color(Some(theme.background()));
    sync_secondary_windows_theme(window.app_handle(), theme);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn native_grant_transaction_closes_terminals_only_after_successful_revoke() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = Fixture(
            std::env::temp_dir().join(format!("aichat-rust-revoke-order-{}", uuid::Uuid::new_v4())),
        );
        let folder = root.0.join("workspace");
        fs::create_dir_all(&folder).unwrap();
        let store = root.0.join("folder-grants.json");
        let backup = root.0.join("persisted-grants.json");
        let files = NativeFiles::new(store.clone());
        let grant = files.grant(&folder).unwrap();
        let original = fs::read(&store).unwrap();
        let closes = Cell::new(0);
        let close_terminals = || {
            assert!(files.resolve(&grant.id, "", false, false).is_err());
            assert!(
                NativeFiles::new(store.clone())
                    .resolve(&grant.id, "", false, false)
                    .is_err(),
                "terminal cleanup must follow durable revocation"
            );
            closes.set(closes.get() + 1);
        };

        fs::rename(&store, &backup).unwrap();
        fs::create_dir(&store).unwrap();
        assert!(!revoke_folder_with_cleanup(&files, "unknown-root-id", &close_terminals).unwrap());
        assert!(revoke_folder_with_cleanup(&files, &grant.id, &close_terminals).is_err());
        assert_eq!(closes.get(), 0, "a failed save cannot close terminals");
        assert!(
            revoke_folder_with_cleanup(&files, &grant.id, &close_terminals).is_err(),
            "retry must still attempt the failed save"
        );
        assert_eq!(closes.get(), 0);
        assert_eq!(fs::read(&backup).unwrap(), original);
        fs::remove_dir(&store).unwrap();
        fs::rename(&backup, &store).unwrap();

        assert!(revoke_folder_with_cleanup(&files, &grant.id, &close_terminals).unwrap());
        assert_eq!(closes.get(), 1);
        assert!(!revoke_folder_with_cleanup(&files, &grant.id, &close_terminals).unwrap());
        assert_eq!(
            closes.get(),
            1,
            "duplicate revoke cannot close terminals again"
        );
    }
}
