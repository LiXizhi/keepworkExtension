use super::{local_page, simulator_menu, Control};
use crate::app::main_window::run_on_window_thread;
use crate::app::state::AppCore;
#[cfg(any(target_os = "macos", windows))]
use crate::remote_voice::buttons::directions::{close_bumi_simulator, open_bumi_simulator};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tokio::sync::{oneshot, watch};
use url::Url;

pub(in crate::app) const LABEL: &str = "bumi-classroom";
const PAGE: &str = "bumi-classroom.html";
const FRAME: &str = "/bumi-simulator.html";
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

pub(super) struct Session {
    pub(super) id: u64,
    pub(super) lifetime: watch::Sender<()>,
    program: watch::Sender<()>,
    program_step: u64,
}

pub(in crate::app) fn trusted_page(label: &str, url: &Url) -> bool {
    label == LABEL && url.path() == "/bumi-classroom.html" && local_page(url)
}

// Both local Bumi windows may open this one catalog world. Neither supplies
// a URL, a script, or a general-purpose AIChat command.
#[tauri::command]
pub(in crate::app) async fn bumi_open_paracraft(window: WebviewWindow) -> Result<(), String> {
    if !window.url().is_ok_and(|url| {
        trusted_page(window.label(), &url) || super::trusted_page(window.label(), &url)
    }) {
        return Err("请从小布米设置或虚拟教室打开仿真。".into());
    }
    let app = window.app_handle();
    super::super::membership::require(app)?;
    let core = app.state::<Arc<AppCore>>();
    let main = app.get_webview_window("main").ok_or("请先打开 AIChat。")?;
    super::super::launch::trusted_main_document_origin(&main, &core)?;
    let page = serde_json::json!(main.url().map_err(|_| "无法确认 AIChat 页面。")?.as_str());
    let script = format!(
        r#"(() => {{
            if (window !== window.top || location.href !== {page} ||
                typeof window.AIChatHostCommands?.openUserTool !== 'function') return false;
            window.AIChatHostCommands.openUserTool({{
                tool: 'paracraft', pid: '5380789', mode: 'web', name: '小布米 · 虚拟仿真'
            }}).catch(() => window.alert('无法打开小布米虚拟仿真，请检查 AIChat 是否已启用 Paracraft 工具。'));
            return true;
        }})()"#
    );
    let (reply, result) = oneshot::channel();
    let reply = std::sync::Mutex::new(Some(reply));
    main.eval_with_callback(script, move |value| {
        if let Some(reply) = reply.lock().unwrap().take() {
            let _ = reply.send(value == "true");
        }
    })
    .map_err(|_| "无法连接 AIChat 主窗口。")?;
    match tokio::time::timeout(std::time::Duration::from_secs(3), result).await {
        Ok(Ok(true)) => {
            super::super::show_main_window(app, &core);
            Ok(())
        }
        Ok(Ok(false)) => Err("AIChat 工具尚未就绪，请刷新主窗口后重试。".into()),
        _ => Err("AIChat 未响应，请在主窗口检查仿真页面是否已打开。".into()),
    }
}

pub(in crate::app) async fn open(app: &AppHandle) -> Result<(), String> {
    let handle = app.clone();
    let (done, result) = oneshot::channel();
    run_on_window_thread(app, move || {
        let result = super::super::membership::require(&handle)
            .and_then(|()| open_on_window_thread(&handle).map_err(|error| error.to_string()));
        let _ = done.send(result);
    })
    .map_err(|error| error.to_string())?;
    result.await.map_err(|error| error.to_string())?
}

fn open_on_window_thread(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(LABEL) {
        window.unminimize()?;
        return show_and_focus(&window);
    }

    let control = app.state::<Arc<Control>>().inner().clone();
    let core = app.state::<Arc<AppCore>>();
    let theme = core.theme.current();
    let (sender, lifetime) = watch::channel(());
    let id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
    let navigation_control = control.clone();
    let navigation_lifetime = lifetime.clone();
    let navigation_app = app.clone();
    let title_bar_margin = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };
    let init = format!(
        "const setupClassroom = () => {{
            {}
            document.documentElement.dataset.remoteSupported = '{}';
            document.documentElement.dataset.programSupported = document.documentElement.dataset.remoteSupported;
        }};
        if (document.documentElement) setupClassroom();
        else document.addEventListener('DOMContentLoaded', setupClassroom, {{ once: true }});",
        theme.document_theme_script(),
        cfg!(any(target_os = "macos", windows))
    );
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(PAGE.into()))
        .title("虚拟教室")
        .inner_size(1100.0, 760.0)
        .min_inner_size(450.0, 440.0)
        .prevent_overflow_with_margin(tauri::LogicalSize::new(0.0, title_bar_margin))
        .theme(Some(theme.native()))
        .background_color(theme.background())
        .initialization_script(init)
        .visible(false)
        .on_navigation(move |url| {
            if trusted_page(LABEL, url) {
                navigation_control
                    .robot_camera
                    .lock()
                    .unwrap()
                    .stop_calibration();
                pause_input(
                    &navigation_app,
                    &navigation_control,
                    id,
                    &navigation_lifetime,
                );
                return true;
            }
            url.path() == FRAME && local_page(url)
        })
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .build()?;

    #[cfg(windows)]
    super::super::microphone_permission_windows::install(&window);
    *control.simulator.lock().unwrap() = Some(Session {
        id,
        lifetime: sender,
        program: watch::channel(()).0,
        program_step: 0,
    });
    core.pet.start_bumi_simulator(id);
    let app = app.clone();
    window.on_window_event(move |event| {
        let mut session = control.simulator.lock().unwrap();
        if !session.as_ref().is_some_and(|session| session.id == id) {
            return;
        }
        match event {
            #[cfg(any(target_os = "macos", windows))]
            WindowEvent::Focused(true) => open_bumi_simulator(lifetime.clone(), id),
            WindowEvent::Focused(false) => {
                drop(session);
                pause_input(&app, &control, id, &lifetime);
                #[cfg(any(target_os = "macos", windows))]
                close_bumi_simulator(&lifetime, Some(id));
            }
            WindowEvent::Destroyed => {
                session.take();
                control.robot_camera.lock().unwrap().stop_calibration();
                drop(session);
                pause_input(&app, &control, id, &lifetime);
                #[cfg(any(target_os = "macos", windows))]
                close_bumi_simulator(&lifetime, Some(id));
                let core = app.state::<Arc<AppCore>>();
                core.pet.stop_bumi_simulator(id);
            }
            _ => {}
        }
    });
    let presentation = show_and_focus(&window);
    if presentation.is_err() {
        let _ = window.destroy();
    }
    presentation
}

fn show_and_focus(window: &WebviewWindow) -> tauri::Result<()> {
    window.show()?;
    window.set_focus()?;
    // A WebView created in a hidden macOS window can lack keyboard focus.
    window.as_ref().set_focus()
}

fn pause_input(app: &AppHandle, control: &Control, id: u64, lifetime: &watch::Receiver<()>) {
    if let Some(session) = control
        .simulator
        .lock()
        .unwrap()
        .as_ref()
        .filter(|s| s.id == id)
    {
        session.program.send_replace(());
    }
    #[cfg(any(target_os = "macos", windows))]
    control.remote.lock().unwrap().revoke_window(lifetime);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (control, lifetime);

    if app.state::<Arc<AppCore>>().pet.owns_bumi_simulator(id) {
        simulator_menu::dismiss(app);
    }
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) enum ProgramMotion {
    Forward,
    Backward,
    TurnLeft,
    TurnRight,
}

#[tauri::command]
pub(in crate::app) async fn bumi_simulator_program(
    window: WebviewWindow,
    step: u64,
    motion: Option<ProgramMotion>,
    epoch: Option<u64>,
) -> Result<(), String> {
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err("只能在虚拟教室运行积木。".into());
    }
    let control = window.state::<Arc<Control>>();
    let Some(motion) = motion else {
        if let Some(session) = control.simulator.lock().unwrap().as_mut() {
            if step >= session.program_step {
                session.program_step = step;
                session.program.send_replace(());
            }
        }
        return Ok(());
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (motion, epoch);
        Err(super::UNSUPPORTED.into())
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        use super::bluetooth::RemoteWrite;
        use crate::remote_voice::buttons::directions::Motion;
        use std::time::Instant;

        super::super::membership::require(window.app_handle())?;
        // Subscribe before checking focus so a concurrent blur revokes the step.
        let mut cancelled = {
            let mut sessions = control.simulator.lock().unwrap();
            let session = sessions
                .as_mut()
                .filter(|s| step > s.program_step)
                .ok_or("积木已停止。")?;
            session.program_step = step;
            session.program.subscribe()
        };
        if !window.is_focused().unwrap_or(false) || !window.is_visible().unwrap_or(false) {
            return Err("请在前台教室运行积木。".into());
        }
        let mut bluetooth = control
            .bluetooth
            .try_lock()
            .map_err(|_| "机器人正在处理其他操作。")?;
        let link = {
            let twin = control.twin.lock().unwrap();
            let source = twin
                .as_ref()
                .filter(|s| {
                    s.link.is_live()
                        && Some(s.drive.lock().unwrap().sample(Instant::now()).epoch) == epoch
                })
                .ok_or("真机连接已变化，请重新运行。")?;
            source.link.clone()
        };
        if super::classroom::active(&control) || !matches!(cancelled.has_changed(), Ok(false)) {
            return Err("请先结束当前课堂任务，再运行积木。".into());
        }
        let direction = match motion {
            ProgramMotion::Forward => Motion::Forward,
            ProgramMotion::Backward => Motion::Backward,
            ProgramMotion::TurnLeft => Motion::TurnLeft,
            ProgramMotion::TurnRight => Motion::TurnRight,
        };
        let clock = super::classroom::PulseClock::for_program();
        let movement = async {
            while let Some((axis, refreshing)) = clock.next_program_frame().await? {
                let write = bluetooth.write_remote_motion(
                    window.app_handle(), &link.window, &link, step, direction, axis, refreshing,
                ).await?;
                if let RemoteWrite::Blocked(reason) = write {
                    return Err(reason.into());
                }
            }
            Ok(())
        };
        let result = tokio::select! {
            biased;
            _ = cancelled.changed() => Err("积木已停止。".into()),
            result = clock.run(movement) => result,
        };
        let stopped = bluetooth
            .stop_remote_with_monitor(&link.window, step, Some(window.app_handle()))
            .await;
        match stopped {
            Ok(false) if result.is_err() => result,
            Ok(true) => result,
            _ => Err("真机停止状态未确认，请现场检查机器人。".into()),
        }
    }
}

#[tauri::command]
pub(in crate::app) async fn bumi_simulator_close(window: WebviewWindow) -> Result<(), String> {
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err("只能在虚拟教室窗口关闭教室。".into());
    }
    window.close().map_err(|error| error.to_string())
}

#[tauri::command]
pub(in crate::app) async fn bumi_simulator_twin(
    window: WebviewWindow,
) -> Result<TwinSnapshot, String> {
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err("只能在虚拟教室窗口读取机器人状态。".into());
    }
    super::super::membership::require(window.app_handle())?;
    #[cfg(any(target_os = "macos", windows))]
    {
        let control = window.state::<Arc<Control>>();
        let mut snapshot = super::twin::snapshot(control.twin.lock().unwrap().as_ref())?;
        // Voice connectivity and direction capture are independent. Do not scan
        // for devices, start a listener or expose the device list on this poll.
        snapshot.remote_phase = Some(window.state::<Arc<AppCore>>().remote_voice.toolbar_phase());
        Ok(snapshot)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    Err(super::UNSUPPORTED.into())
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct TwinSnapshot {
    pub(super) connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) remote_phase: Option<&'static str>,
    pub(super) device_name: Option<String>,
    pub(super) battery: Option<u8>,
    pub(super) status: Option<i8>,
    #[cfg(any(target_os = "macos", windows))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) command_pose: Option<super::command_pose::CommandPose>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) telemetry_error: Option<&'static str>,
}

#[tauri::command]
pub(in crate::app) async fn bumi_simulator_locate(
    window: WebviewWindow,
    image_data_url: String,
) -> Result<super::vision::Inspection, String> {
    let foreground = || {
        window
            .url()
            .is_ok_and(|url| trusted_page(window.label(), &url))
            && window.is_focused().unwrap_or(false)
            && window.is_visible().unwrap_or(false)
    };
    if !foreground() {
        return Err("请在前台的虚拟教室同步机器人。".into());
    }
    super::super::membership::require(window.app_handle())?;
    let control = window.state::<Arc<Control>>();
    let lifetime = control
        .simulator
        .lock()
        .unwrap()
        .as_ref()
        .map(|session| session.lifetime.subscribe())
        .ok_or("虚拟教室已关闭。")?;
    let marks =
        super::vision::locate_classroom_robot(window.app_handle(), &image_data_url, lifetime)
            .await?;
    if !foreground() {
        return Err("教室已失去焦点，请重新同步。".into());
    }
    super::super::membership::require(window.app_handle())?;
    Ok(marks)
}

#[tauri::command]
pub(in crate::app) async fn bumi_simulator_screenshot(
    window: WebviewWindow,
) -> Result<tauri::ipc::Response, String> {
    let trusted = || {
        window
            .url()
            .is_ok_and(|url| trusted_page(window.label(), &url))
    };
    if !trusted() || !window.is_focused().unwrap_or(false) || !window.is_visible().unwrap_or(false)
    {
        return Err("只能在前台的虚拟教室截取电视画面。".into());
    }
    super::super::membership::require(window.app_handle())?;
    let control = window.state::<Arc<Control>>();
    let session_id = || {
        control
            .simulator
            .lock()
            .unwrap()
            .as_ref()
            .map(|session| session.id)
    };
    let id = session_id().ok_or("虚拟教室已关闭。")?;
    let jpeg = tauri::async_runtime::spawn_blocking(crate::app::screenshot::capture_primary_jpeg)
        .await
        .map_err(|_| "无法截取主屏幕。")??;
    if session_id() != Some(id) || !trusted() {
        return Err("原截图页面已关闭或重新加载。".into());
    }
    super::super::membership::require(window.app_handle())?;
    Ok(tauri::ipc::Response::new(jpeg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_classroom_shell_can_invoke_simulator_commands() {
        for origin in ["tauri://localhost", "http://tauri.localhost"] {
            let document = Url::parse(&format!("{origin}/{PAGE}")).unwrap();
            assert!(trusted_page(LABEL, &document));
            assert!(!trusted_page("bumi-control", &document));
            for path in [
                FRAME,
                "/bumi-control.html",
                "/bumi-classroom.html?query",
                "/bumi-classroom.html#fragment",
            ] {
                assert!(!trusted_page(
                    LABEL,
                    &Url::parse(&format!("{origin}{path}")).unwrap()
                ));
            }
        }
        for origin in [
            "https://keepwork.com",
            "http://localhost:1430",
            "http://127.0.0.1:1431",
        ] {
            let document = Url::parse(&format!("{origin}/{PAGE}")).unwrap();
            assert!(!trusted_page(LABEL, &document));
        }
        let dev = Url::parse("http://127.0.0.1:1430/bumi-classroom.html").unwrap();
        assert_eq!(trusted_page(LABEL, &dev), cfg!(debug_assertions));
    }
}
