//! Update status delivery, update window and installation commands.

use super::events::broadcast_to_main;
use super::host_menu::quit_desktop;
use super::sender::{verify_main_sender, verify_updates_sender};
use super::state::AppCore;
use crate::updates::{DesktopInstallOutcome, UpdatesSnapshot};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_notification::NotificationExt;

pub(super) fn broadcast_update_status(app: &AppHandle, core: &AppCore) {
    #[cfg(target_os = "macos")]
    super::host_menu::refresh_mac_help(app);
    let snap = core.updates.snapshot(&core.mcp_supervisor.snapshot());
    broadcast_to_main(app, "update-status", &json!(snap));
    let _ = app.emit("aichat-desktop:update-status", &snap);
}

async fn publish_update_progress<T>(
    app: &AppHandle,
    core: &AppCore,
    operation: impl std::future::Future<Output = T>,
) -> T {
    let mut interval = tokio::time::interval(std::time::Duration::from_millis(300));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::pin!(operation);
    loop {
        tokio::select! {
            result = &mut operation => {
                // Includes failed operations: their final state must reach the window.
                broadcast_update_status(app, core);
                return result;
            }
            _ = interval.tick() => broadcast_update_status(app, core),
        }
    }
}

pub(super) async fn check_for_updates(
    app: &AppHandle,
    core: &Arc<AppCore>,
) -> (UpdatesSnapshot, bool) {
    let operation = core.updates.check_all(&core.mcp_supervisor, || async {
        broadcast_update_status(app, core);
        if cfg!(debug_assertions) || !cfg!(any(target_os = "macos", windows)) {
            return;
        }
        let app = app.clone();
        let core = Arc::clone(core);
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let is_quitting = || core.quitting.load(Ordering::Relaxed);
            match core.updates.install_automatically(is_quitting) {
                Ok(DesktopInstallOutcome::Launched) if !is_quitting() => {
                    let _ = app
                        .notification()
                        .builder()
                        .title("Keepwork 桌面应用正在更新")
                        .body("安装完成后，应用将自动重新打开。")
                        .show();
                    quit_desktop(&app, &core);
                }
                Err(error) => {
                    eprintln!("自动更新未启动：{error}");
                    let _ = app
                        .notification()
                        .builder()
                        .title("Keepwork 桌面应用更新未完成")
                        .body("打开「检查更新」可查看原因并重试。")
                        .show();
                }
                Ok(_) => {}
            }
            broadcast_update_status(&app, &core);
        })
        .await;
    });
    publish_update_progress(app, core, operation).await
}

pub fn open_updates_window(app: &AppHandle, core: &Arc<AppCore>) {
    let theme = core.theme.current();
    if let Some(existing) = app.get_webview_window("updates") {
        let _ = existing.set_theme(Some(theme.native()));
        let _ = existing.set_background_color(Some(theme.background()));
        let _ = existing.eval(theme.document_theme_script());
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        broadcast_update_status(app, core);
        return;
    }

    if let Ok(win) =
        WebviewWindowBuilder::new(app, "updates", WebviewUrl::App("updates.html".into()))
            .title("检查更新")
            .inner_size(680.0, 660.0)
            .min_inner_size(560.0, 480.0)
            .resizable(true)
            .theme(Some(theme.native()))
            .background_color(theme.background())
            .initialization_script(&theme.document_theme_script())
            .visible(true)
            .build()
    {
        let _ = win.set_focus();
        broadcast_update_status(app, core);
    }
}

#[tauri::command]
pub(super) async fn desktop_check_updates(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<UpdatesSnapshot, String> {
    verify_main_sender(&window, &state)?;
    let (snap, _) = check_for_updates(&app, &state).await;
    Ok(snap)
}

#[tauri::command]
pub(super) async fn desktop_install_update(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<Value, String> {
    verify_main_sender(&window, &state)?;
    if install_desktop_from_ui(&app, &state)? == DesktopInstallOutcome::Launched {
        quit_desktop(&app, &state);
        return Ok(json!({ "ok": true, "restarting": true }));
    }
    Ok(json!(state
        .updates
        .snapshot(&state.mcp_supervisor.snapshot())))
}

fn install_desktop_from_ui(
    app: &AppHandle,
    core: &AppCore,
) -> Result<DesktopInstallOutcome, String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    let result = core.updates.install_desktop_with_confirmation(
        || {
            broadcast_update_status(app, core);
            app.dialog()
                .message("重启并更新桌面应用？应用将退出，自动替换为已下载的新版本并重新打开。")
                .title("更新桌面应用")
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "重启并更新".into(),
                    "取消".into(),
                ))
                .blocking_show()
        },
        |package| core.updates.launch_desktop_installer(package),
    );
    broadcast_update_status(app, core);
    result
}

#[tauri::command]
pub(super) fn updates_window_status(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<UpdatesSnapshot, String> {
    verify_updates_sender(&window, &state)?;
    Ok(state.updates.snapshot(&state.mcp_supervisor.snapshot()))
}

#[tauri::command]
pub(super) async fn updates_window_check(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<UpdatesSnapshot, String> {
    verify_updates_sender(&window, &state)?;
    let (snap, _) = check_for_updates(&app, &state).await;
    Ok(snap)
}

#[tauri::command]
pub(super) async fn updates_window_apply_mcp(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<UpdatesSnapshot, String> {
    verify_updates_sender(&window, &state)?;
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    let confirmed = app
        .dialog()
        .message("更新本地 MCP 服务会中断当前正在执行的 MCP 工具调用并重启服务。是否立即更新？")
        .title("更新 Keepwork MCP 服务")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "立即更新".to_string(),
            "稍后".to_string(),
        ))
        .blocking_show();
    let result = if confirmed {
        publish_update_progress(&app, &state, state.mcp_supervisor.apply_staged_update())
            .await
            .map(|_| ())
    } else {
        Ok(())
    };
    let snap = state.updates.snapshot(&state.mcp_supervisor.snapshot());
    broadcast_update_status(&app, &state);
    result?;
    Ok(snap)
}

#[tauri::command]
pub(super) async fn updates_window_apply_desktop(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
) -> Result<UpdatesSnapshot, String> {
    verify_updates_sender(&window, &state)?;
    if install_desktop_from_ui(&app, &state)? == DesktopInstallOutcome::Launched {
        quit_desktop(&app, &state);
    }
    Ok(state.updates.snapshot(&state.mcp_supervisor.snapshot()))
}
