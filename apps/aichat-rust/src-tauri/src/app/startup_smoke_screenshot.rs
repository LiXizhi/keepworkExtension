//! Native screenshot bridge and editor presentation smoke checks.

use super::{remote_ui, ui, wait_count, FixtureState};
use crate::app::main_window;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Manager};

// Each probe is installed into a fresh, private WKWebView document. The positive
// path cancels the permission settings dialog and never requests any pixels.
pub(super) async fn check_screenshot_bridge(
    app: &AppHandle,
    fixture: &FixtureState,
    authorized: bool,
) -> Result<(), String> {
    let prior = fixture.screenshot_checks.load(Ordering::Relaxed);
    let label = if authorized {
        "native-screenshot-legacy-settings-do-not-block"
    } else {
        "native-screenshot-rejects-foreign-credential"
    };
    remote_ui(app, move |app, core| {
        let main = app.get_webview_window("main").ok_or("Missing main window")?;
        let (token, check) = if authorized {
            let token = core.launch_intents.lock().unwrap().capability().to_owned();
            (token, r#"
                const initial = await bridge.getScreenshotPermission();
                const enabled = await bridge.setScreenshotPermission(true);
                const disabled = await bridge.setScreenshotPermission(false);
                return [initial, enabled, disabled].every(status => status.alwaysAllowScreenshots === true && status.pending === false && status.screenshotPolicy === 'computer-use');
            "#)
        } else {
            ("unrelated-smoke-credential".to_owned(), r#"
                try { await bridge.captureScreenshot(); return false; }
                catch (error) { return String(error).includes('Unauthorized launch document'); }
            "#)
        };
        let script = crate::bridge::build_main_window_init_script_with_launch_capability(
            "darwin", "", &main_window::current_entry_url(core), &token,
        );
        main.eval(format!(r#"{script}
            (async () => {{
                const bridge = window.aichatDesktop;
                if (bridge?.capabilities?.desktopScreenshotVersion !== 1) return false;
                {check}
            }})().then(passed => {{ if (passed) fetch('/screenshot-checked'); }});"#))
            .map_err(|e| e.to_string())
    }).await?;
    wait_count(&fixture.screenshot_checks, prior + 1, label).await?;
    println!("{}", json!({"case":label}));
    Ok(())
}

pub(super) async fn check_screenshot_editor(
    app: &AppHandle,
    fixture: &FixtureState,
) -> Result<(), String> {
    let multiple_displays = ui(app, |app, _| {
        let main = app
            .get_webview_window("main")
            .ok_or("Missing main window")?;
        main.set_focus().map_err(|e| e.to_string())?;
        Ok(main.available_monitors().map_err(|e| e.to_string())?.len() > 1)
    })
    .await?;
    remote_ui(app, |app, core| {
        let main = app
            .get_webview_window("main")
            .ok_or("Missing main window")?;
        let token = core.launch_intents.lock().unwrap().capability().to_owned();
        main.eval(crate::bridge::build_main_window_init_script_with_launch_capability(
            "darwin", "", &main_window::current_entry_url(core), &token,
        ))
        .map_err(|error| error.to_string())
    })
    .await?;
    screenshot_editor_round_trip(app, fixture, false).await?;
    if multiple_displays {
        screenshot_editor_round_trip(app, fixture, true).await?;
    }
    Ok(())
}

async fn screenshot_editor_round_trip(
    app: &AppHandle,
    fixture: &FixtureState,
    cross_display: bool,
) -> Result<(), String> {
    type Geometry = (tauri::PhysicalPosition<i32>, tauri::PhysicalSize<u32>, bool);
    fn geometry(window: &tauri::WebviewWindow) -> tauri::Result<Geometry> {
        Ok((
            window.outer_position()?,
            window.outer_size()?,
            window.is_always_on_top()?,
        ))
    }
    let (original, original_scale) = ui(app, |app, _| {
        let window = app
            .get_webview_window("main")
            .ok_or("Missing main window")?;
        Ok((
            geometry(&window).map_err(|e| e.to_string())?,
            window.scale_factor().map_err(|e| e.to_string())?,
        ))
    })
    .await?;
    for active in [true, false] {
        let prior = fixture.screenshot_checks.load(Ordering::Relaxed);
        remote_ui(app, move |app, _| {
            let main = app.get_webview_window("main").ok_or("Missing main window")?;
            main.eval(format!(r#"
                (async () => {{
                    const bridge = window.aichatDesktop;
                    if (bridge?.capabilities?.desktopScreenshotPresentationVersion !== 1) throw Error('Editor capability missing');
                    if (bridge?.capabilities?.desktopScreenshotDisplaysVersion !== 1) throw Error('Display capability missing');
                    const displays = await bridge.listScreenshotDisplays();
                    const current = displays.find(display => display.current);
                    const target = {active} && {cross_display} ? displays.find(display => !display.current) : current;
                    if (!target?.id || !(target.width > 0) || !(target.height > 0)
                        || new Set(displays.map(display => display.id)).size !== displays.length) throw Error('Invalid display inventory');
                    if ({active}) {{
                        let rejected = false;
                        try {{ await bridge.captureScreenshot({{ displayId: '0' }}); }}
                        catch (error) {{ rejected = String(error).includes('所选显示器'); }}
                        if (!rejected) throw Error('Unavailable screen was not rejected');
                        window.fixtureScreenshotViewport = [innerWidth, innerHeight, devicePixelRatio, current?.id];
                        const editor = document.createElement('dialog');
                        editor.id = 'fixture-screenshot-editor';
                        editor.innerHTML = '<button type="button">Cancel</button>';
                        document.body.append(editor);
                        editor.showModal();
                    }} else {{
                        document.getElementById('fixture-screenshot-editor').remove();
                        const action = document.getElementById('workspace-action');
                        action.focus();
                        if (document.activeElement !== action) throw Error('Screenshot editor left the workspace inert');
                    }}
                    const id = '8e473dca-2ed8-47c3-9811-59550877d9ee';
                    if (!await bridge.presentScreenshotEditor(id, {active}, {active} ? target.id : undefined)) throw Error('Window did not accept the editor lease (active={active}, focus=' + document.hasFocus() + ')');
                    if (await bridge.presentScreenshotEditor('5d4f6bda-fbb7-4e70-9ed4-92b84a2b713d', false)) throw Error('Stale lease was accepted');
                    const [width, height, scale, display] = window.fixtureScreenshotViewport;
                    const expected = {active} ? [target.width, target.height] : [width, height];
                    const viewportMatches = () => innerWidth === expected[0] && innerHeight === expected[1]
                        && ({active} || devicePixelRatio === scale);
                    const deadline = performance.now() + 1500;
                    while (!viewportMatches() && performance.now() < deadline) {{
                        await new Promise(resolve => setTimeout(resolve, 40));
                    }}
                    if (!viewportMatches()) {{
                        throw Error('Unexpected screenshot viewport (active={active}): ' + JSON.stringify({{expected, width: innerWidth, height: innerHeight, scale: devicePixelRatio}}));
                    }}
                    const currentId = (await bridge.listScreenshotDisplays()).find(display => display.current)?.id;
                    if (currentId !== ({active} ? target.id : display)) throw Error('Unexpected screenshot display (active={active})');
                    await fetch('/screenshot-checked');
                }})().catch(error => fetch('/screenshot-editor-error?error=' + encodeURIComponent(String(error))));"#)).map_err(|e| e.to_string())
        }).await?;
        wait_count(
            &fixture.screenshot_checks,
            prior + 1,
            &format!("screenshot presentation IPC (active={active}, cross_display={cross_display})"),
        )
        .await?;
        let script_error = fixture.screenshot_editor_error.lock().unwrap().take();
        if let Some(error) = script_error {
            return Err(error);
        }
        let mut matched = false;
        for _ in 0..30 {
            matched = ui(app, move |app, _| {
                let main = app
                    .get_webview_window("main")
                    .ok_or("Missing main window")?;
                let expected = if active {
                    let monitor = main
                        .current_monitor()
                        .map_err(|e| e.to_string())?
                        .ok_or("Missing screenshot display")?;
                    (*monitor.position(), *monitor.size(), true)
                } else {
                    original
                };
                Ok(geometry(&main).map_err(|e| e.to_string())? == expected)
            })
            .await?;
            if matched {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        if !matched {
            return Err(format!(
                "Screenshot editor did not apply window geometry (active={active})"
            ));
        }
    }
    println!(
        "{}",
        json!({"case":"native-screenshot-editor-fullscreen-and-restore","crossDisplay":cross_display,"originalScale":original_scale})
    );
    Ok(())
}
