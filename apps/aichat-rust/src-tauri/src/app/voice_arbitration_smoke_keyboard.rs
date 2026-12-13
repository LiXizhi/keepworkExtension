//! Windows keyboard focus, editing and remote input smoke fixtures.
use super::*;

/// Send the key only to the named fixture window's focused WebView2 child. Native
/// accelerator handling runs before a renderer can observe DOM key events.
pub(super) async fn post_webview_key(app: &AppHandle, label: &'static str, key: u16) -> Result<(), String> {
    post_fixture_key(app, label, key, None).await
}

async fn post_fixture_key(app: &AppHandle, label: &'static str, key: u16, remote_enter: Option<bool>) -> Result<(), String> {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC_EX},
        WindowsAndMessaging::{
            GetAncestor, GetForegroundWindow, GetGUIThreadInfo, PostMessageW, GA_ROOT, GUITHREADINFO, WM_KEYDOWN,
            WM_KEYUP, WM_CHAR,
        },
    };
    ui(app, move |app, _| {
        let window = app.get_webview_window(label).ok_or("Missing fixture WebView")?;
        let root = window.hwnd().map_err(|e| e.to_string())?.0;
        unsafe {
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if GetForegroundWindow() != root || GetGUIThreadInfo(0, &mut info) == 0
                || info.hwndFocus.is_null()
                || info.hwndFocus == root
                || GetAncestor(info.hwndFocus, GA_ROOT) != root
            {
                return Err(format!("The fixture {label} WebView does not own keyboard focus"));
            }
            if key == '·' as u16 && label == "pet" {
                // A Chinese IME can commit text without an identifiable DOM keydown.
                for _ in 0..3 {
                    if PostMessageW(info.hwndFocus, WM_CHAR, key as usize, 1 | (0x29 << 16)) == 0 {
                        return Err(std::io::Error::last_os_error().to_string());
                    }
                }
                return Ok(());
            }
            let scan = MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC_EX);
            let bits = 1 | ((scan & 0xff) << 16) | if scan >> 8 == 0xe0 { 1 << 24 } else { 0 };
            if let Some(remote) = remote_enter {
                crate::remote_voice::home_windows::smoke_pet_enter_make(remote);
            }
            for (message, flags) in [(WM_KEYDOWN, bits), (WM_KEYUP, bits | 0xc000_0000)] {
                if PostMessageW(info.hwndFocus, message, key as usize, flags as isize) == 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
            }
        }
        Ok(())
    })
    .await
}

fn recorder_single_tap(app: &AppHandle) -> Result<(), String> {
    let voice = app.state::<Arc<AppCore>>().remote_voice.clone();
    let generation = voice.active_generation().ok_or("Missing remote voice generation")?;
    let action = voice.prepare_single_tap(generation).ok_or("Missing pet single-tap action at key down")?;
    action();
    Ok(())
}

pub(super) async fn check_tv_editor(app: &AppHandle) -> Result<(), String> {
    use crate::remote_voice::home_windows::smoke_tv_edge;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_OEM_3, VK_OEM_COMMA};
    let handle = app.clone();
    let voice = app.state::<Arc<AppCore>>().remote_voice.clone();
    voice.set_back_route(move |generation| {
        let pressed = Instant::now();
        let service = handle.state::<Arc<AppCore>>().remote_voice.clone();
        super::super::remote_voice_host::route_back(&handle, pressed, move || service.input_allowed(generation, pressed))
    });
    drop(bind(app, false, "seed-tv-session").await?);
    present(app, false).await?;
    for (existing_dots, echo) in [
        (true, None),
        (false, None),
        (false, Some((VK_OEM_3, "`"))),
        (false, Some((VK_OEM_COMMA, ","))),
        (false, Some(('·' as u16, "···"))),
    ] {
        recorder_single_tap(app)?;
        expect_pet(app, "", "TV starts with empty focused pet").await?;
        if evaluate(app, "pet", "document.hasFocus() && document.activeElement.id === 'draft'").await? != true {
            return Err("TV fixture missing editor focus".into());
        }
        if existing_dots {
            post_webview_key(app, "pet", '·' as u16).await?;
            expect_pet(app, "···", "middle dots already present before TV").await?;
            // This press must work outside the keyboard echo matching interval.
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        if let Some((_, "···")) = echo {
            evaluate(app, "pet", "window.dotCount = 0; document.getElementById('draft').addEventListener('input', e => { if (e.isTrusted && e.data === '·') window.dotCount++; }); true").await?;
        }
        smoke_tv_edge(false)?;
        if let Some((key, text)) = echo {
            // Reproduce Windows delivering TV's keyboard character before release.
            post_webview_key(app, "pet", key).await?;
            if text == "···" {
                let deadline = Instant::now() + Duration::from_millis(850);
                while evaluate(app, "pet", "window.dotCount === 3 && !document.getElementById('draft').value").await? != true {
                    if Instant::now() >= deadline {
                        let seen = evaluate(app, "pet", "({seen:window.dotCount, length:document.getElementById('draft').value.length})").await?;
                        return Err(format!("TV middle dots were not removed during hold: {seen}"));
                    }
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
            } else {
                expect_pet(app, text, "TV character reached WebView2").await?;
            }
        }
        let service = voice.clone();
        tokio::task::spawn_blocking(move || windows_smoke::tv_release(&service)).await.map_err(|e| e.to_string())??;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let state = evaluate(app, "pet", "({hidden:document.getElementById('panel').hidden,empty:!document.getElementById('draft').value})").await?;
            let native = app.state::<Arc<AppCore>>().pet.snapshot();
            if state["hidden"] == true && state["empty"] == true && native["expanded"] == false && native["draft"] == "" {
                break;
            }
            if Instant::now() >= deadline {
                return Err(format!("TV did not collapse empty editor: echo={echo:?} state={state}"));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        println!("{}", json!({"case":"TV collapses focused editor","existingDots":existing_dots,
            "characterDelivered":echo.is_some(),"echo":echo.map(|(_, text)| text)}));
    }
    Ok(())
}

async fn open_pet_with_recorder_tap(app: &AppHandle) -> Result<(), String> {
    recorder_single_tap(app)?;
    expect_pet(app, "Pet focus regression", "opening tap preserves draft").await?;
    let deadline = Instant::now() + Duration::from_secs(4);
    while evaluate(app, "pet", "!document.getElementById('panel').classList.contains('remote-recording') && !document.getElementById('send').disabled").await? != true {
        if Instant::now() >= deadline {
            return Err("Pet draft did not become ready to send after the voice-button tap".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    if evaluate(app, "pet", "document.hasFocus() && document.activeElement === document.getElementById('draft')").await? != true {
        return Err("A voice-button tap opened the pet draft without keyboard focus".into());
    }
    Ok(())
}

async fn check_tap_close_hold(
    app: &AppHandle,
    editor_focused: impl Fn() -> bool,
) -> Result<(), String> {
    recorder_single_tap(app)?;
    let deadline = Instant::now() + Duration::from_secs(4);
    while !editor_focused() {
        if Instant::now() >= deadline {
            return Err("The short tap did not return keyboard focus to the editor".into());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if ui(app, |_, core| Ok(core.pet.snapshot()["expanded"].clone())).await? != false {
        return Err("The short tap returned focus without closing the pet composer".into());
    }
    // WebView2 can acquire native keyboard focus before its document reports focus.
    // Delay only that observation on this reopening; every later check uses real focus.
    evaluate(app, "pet", r#"(() => {
        const realFocus = document.hasFocus.bind(document);
        const trace = window.__tapHold = { delays: 0, presses: [], audio: [] };
        let until;
        document.hasFocus = () => {
            if (!realFocus()) return false;
            until ??= performance.now() + 100;
            if (performance.now() >= until) return true;
            ++trace.delays;
            return false;
        };
        addEventListener('aichat:remote-voice-focus', e => {
            if (e.detail?.press) trace.presses.push(e.detail.press);
        });
        addEventListener('aichat:remote-voice-recording', e => trace.audio.push(e.detail));
        return true;
    })()"#).await?;

    let mut hold = bind(app, true, "first-hold-after-recorder-tap-closed-pet").await?;
    hold.first_audio_feedback()?;
    hold.confirm().await?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let view = evaluate(app, "pet", r#"(() => {
            const indicator = document.getElementById('remote-voice-indicator');
            const {delays, presses, audio} = window.__tapHold;
            return {delays, presses, audio, visible: !document.getElementById('panel').hidden,
                focused: document.hasFocus() && document.activeElement.id === 'draft',
                recording: !indicator.hidden && indicator.dataset.icon === 'record'};
        })()"#).await?;
        if view["visible"] == true && view["focused"] == true && view["recording"] == true
            && view["delays"].as_u64().unwrap_or(0) > 0
            && view["audio"].as_array().is_some_and(|ids| ids.len() == 1)
            && view["presses"] == view["audio"]
        {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!("The first hold after a closing tap did not visibly record with keyboard focus: {view}"));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    deliver(app, &mut hold, " after tap", true, "transcript-from-the-same-reopened-hold").await?;
    drop(hold);
    expect_pet(app, "Pet focus regression after tap", "first hold retained draft and transcript").await?;
    wait_value(app, "window.__VOICE_SMOKE__.sent ?? []", json!([]), "draft mode did not auto-send").await?;
    Ok(())
}

pub(super) async fn check_pet_keyboard_focus(app: &AppHandle, tap_close_hold: bool) -> Result<(), String> {
    use crate::remote_voice::WindowsKeyMode;
    use windows_sys::Win32::{
        System::Threading::CREATE_NO_WINDOW,
        UI::{
            Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_F5, VK_F6, VK_RETURN},
            WindowsAndMessaging::{
                GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindowTextW, GetWindowThreadProcessId,
                GA_ROOT, GUITHREADINFO,
            },
        },
    };

    collapse_pet_composer(app, "collapsed before the external-editor hold").await?;
    let initial_draft = evaluate(app, "pet", "document.getElementById('draft').value").await?;
    // The separate process gives the editor its own input queue, like WPS.
    // Kill only this fixture on exit, including when an assertion fails.
    let mut editor = tokio::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            r#"
            Add-Type -AssemblyName System.Windows.Forms
            $form = New-Object Windows.Forms.Form
            $form.Text = 'Remote voice regression editor'
            $inputBox = New-Object Windows.Forms.TextBox
            $inputBox.Multiline = $true
            $inputBox.Dock = 'Fill'
            $form.Controls.Add($inputBox)
            $inputBox.Add_KeyDown({ param($sender, $e)
                if ($e.KeyCode -eq [Windows.Forms.Keys]::F5) { $form.Text += ' down' }
            })
            $inputBox.Add_KeyUp({ param($sender, $e)
                if ($e.KeyCode -eq [Windows.Forms.Keys]::F5) { $form.Text += ' up' }
                if ($e.KeyCode -eq [Windows.Forms.Keys]::F6) { $form.Text += ' done' }
            })
            $form.Add_Shown({ $form.Activate(); $inputBox.Focus() })
            [Windows.Forms.Application]::Run($form)
        "#,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| error.to_string())?;
    let editor_pid = editor.id().ok_or("Missing external editor process")?;
    let editor_keyboard_target = || unsafe {
        let mut pid = 0;
        let root = GetForegroundWindow();
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetWindowThreadProcessId(root, &mut pid);
        (pid == editor_pid && GetGUIThreadInfo(0, &mut info) != 0
            && !info.hwndFocus.is_null() && info.hwndFocus != root
            && GetAncestor(info.hwndFocus, GA_ROOT) == root)
            .then_some(info.hwndFocus as usize)
    };
    let deadline = Instant::now() + Duration::from_secs(12);
    let original_editor_control = loop {
        if let Some(target) = editor_keyboard_target() {
            break target;
        }
        if editor.try_wait().map_err(|e| e.to_string())?.is_some() || Instant::now() >= deadline {
            return Err("External fixture editor did not become foreground".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    {
        let native = crate::remote_voice::native_input::NativeInput::new()?;
        let mut expected = String::from("Remote voice regression editor");
        for phase in ["idle", "scanning", "ready", "reconnecting", "stopped"] {
            match phase {
                "scanning" => native.enable_remote_buttons()?,
                "ready" => native.start()?,
                "reconnecting" => native.disarm_ptt(),
                "stopped" => native.stop(),
                _ => {}
            }
            if editor_keyboard_target() != Some(original_editor_control) {
                return Err("External editor lost keyboard focus before F5".into());
            }
            // Wait for the editor between edges so Windows cannot coalesce the two key-downs.
            for (flags, edge) in [(0, " down"), (0, " down"), (KEYEVENTF_KEYUP, " up")] {
                let keys = [(VK_F5, flags), (VK_F6, 0), (VK_F6, KEYEVENTF_KEYUP)]
                    .map(|(vk, flags)| INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 { ki: KEYBDINPUT {
                            wVk: vk,
                            wScan: if vk == VK_F5 { 0x3f } else { 0x40 },
                            dwFlags: flags,
                            ..Default::default()
                        } },
                    });
                if unsafe { SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) } != keys.len() as u32 {
                    return Err("Windows did not accept the fixture F5/F6 input".into());
                }
                if matches!(phase, "idle" | "stopped") {
                    expected.push_str(edge);
                }
                expected.push_str(" done");
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    let mut title = [0u16; 160];
                    let root = unsafe { GetAncestor(original_editor_control as _, GA_ROOT) };
                    let len = unsafe { GetWindowTextW(root, title.as_mut_ptr(), title.len() as i32) };
                    let observed = String::from_utf16_lossy(&title[..len as usize]);
                    if observed == expected { break; }
                    if Instant::now() >= deadline {
                        return Err(format!("Unexpected external editor key events during {phase}: expected {expected:?}, saw {observed:?}"));
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
        println!("voice-arbitration-smoke: external F5 blocked during scanning, ready and reconnecting; normal F5 restored on stop");
    }
    let voice = app.state::<Arc<AppCore>>().remote_voice.clone();
    voice.set_windows_key_mode(WindowsKeyMode::Hook)?;
    let mut background = bind(app, true, "long-hold-focuses-pet-from-external-editor").await?;
    background.confirm().await?;
    let before_transcript = evaluate(app, "pet", r#"(() => {
        const panel = document.getElementById('panel'), draft = document.getElementById('draft');
        const bounds = draft.getBoundingClientRect();
        return {
            visible: !panel.hidden && bounds.width > 0 && bounds.height > 0,
            focused: document.hasFocus() && document.activeElement === draft,
            text: draft.value,
        };
    })()"#).await?;
    if before_transcript != json!({"visible":true, "focused":true, "text":initial_draft}) {
        return Err(format!("The held voice key must show the pet draft before recognition delivers text: {before_transcript}"));
    }
    deliver(
        app,
        &mut background,
        "Pet focus regression",
        true,
        "prepare-existing-pet-draft",
    )
    .await?;
    if evaluate(app, "pet", "document.hasFocus() && document.activeElement.id === 'draft'").await? != true {
        return Err("A long recording hold did not focus the pet draft".into());
    }
    drop(background);

    // A bound transcription owns OK in either setting. The checked box only
    // changes what Windows delivers to other applications.
    for mode in [WindowsKeyMode::Hook, WindowsKeyMode::Focus] {
        voice.set_windows_key_mode(mode)?;
        if crate::remote_voice::home_windows::smoke_remote_ok_release() != Some(false) {
            return Err(format!("A remote OK cannot confirm the transcribed draft with {mode:?}"));
        }
    }
    if tap_close_hold {
        return check_tap_close_hold(app, || {
            editor_keyboard_target() == Some(original_editor_control)
        }).await;
    }
    ui(app, |app, _| {
        if !pet_host::dismiss_focused_pet_chat(app) { return Err("Could not return to the fixture editor".into()); }
        Ok(())
    }).await?;
    evaluate(app, "pet", r#"(() => {
        window.recordingEventsDuringTaps = 0;
        for (const type of ['recording','end','no-audio','transcribing']) {
            addEventListener('aichat:remote-voice-' + type, () => ++window.recordingEventsDuringTaps);
        }
        addEventListener('aichat:remote-voice-focus', event => {
            if (event.detail?.press != null) ++window.recordingEventsDuringTaps;
        });
        return true;
    })()"#).await?;
    for (mode, dismiss_with) in [
        (WindowsKeyMode::Hook, "switch-app"),
        (WindowsKeyMode::Hook, "recorder"),
        (WindowsKeyMode::Focus, "recorder"),
        (WindowsKeyMode::Focus, "tv"),
        (WindowsKeyMode::Focus, "ok"),
    ] {
        voice.set_windows_key_mode(mode)?;
        open_pet_with_recorder_tap(app).await?;
        if dismiss_with == "switch-app" {
            // Moving between controls inside this foreground WebView also blurs the textarea.
            evaluate(app, "pet", "document.getElementById('send').focus(); true").await?;
            if evaluate(app, "pet", "!document.getElementById('panel').hidden && document.hasFocus() && document.activeElement.id === 'send'").await? != true {
                return Err("Moving focus inside the pet closed the composer".into());
            }
            evaluate(app, "pet", "const draft = document.getElementById('draft'); draft.focus(); draft.setSelectionRange(1, 5, 'backward'); true").await?;
            // Switch the actual foreground HWND, as when the user clicks back into WPS.
            // No pet dismissal command is sent, and the new window must keep the keyboard.
            ui(app, move |_, _| {
                let editor = unsafe { GetAncestor(original_editor_control as _, GA_ROOT) };
                if !main_window::activate_remote_window(editor) {
                    return Err("Could not activate the external editor fixture".into());
                }
                Ok(())
            }).await?;
        } else if dismiss_with == "recorder" {
            let selection = evaluate(app, "pet", r#"(() => {
                const draft = document.getElementById('draft');
                return [draft.selectionStart, draft.selectionEnd, draft.selectionDirection];
            })()"#).await?;
            if selection != json!([1, 5, "backward"]) {
                return Err(format!("Reopening the pet after switching applications lost the selected text: {selection}"));
            }
            recorder_single_tap(app)?;
        } else if dismiss_with == "tv" {
            clear_pet_with_tv(app).await?;
            if evaluate(app, "pet", "document.hasFocus() && document.activeElement.id === 'draft'").await? != true {
                return Err("First TV press moved focus out of the draft".into());
            }
            ui(app, |app, _| {
                if pet_host::route_remote_back(app)? != PetBackDisposition::Handled {
                    return Err("TV did not reach the focused pet".into());
                }
                Ok(())
            }).await?;
        } else {
            // A manual edit ends voice-draft OK ownership.
            evaluate(app, "pet", "const draft = document.getElementById('draft'); draft.dispatchEvent(new Event('input', {bubbles:true})); true").await?;
            let deadline = Instant::now() + Duration::from_secs(4);
            while crate::remote_voice::home_windows::smoke_remote_ok_release() != Some(true) {
                if Instant::now() >= deadline { return Err("Idle pet did not own short OK dismissal".into()); }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // Observe the decision returned to the real DOM handler. Wait for
            // it before simulating the device's short release and restoring focus.
            post_fixture_key(app, "pet", VK_RETURN, Some(true)).await?;
            let deadline = Instant::now() + Duration::from_secs(4);
            while crate::remote_voice::home_windows::smoke_pet_enter_decision() != Some(false) {
                if Instant::now() >= deadline {
                    return Err("Remote Enter make was not rejected by the pet's native keyboard classifier".into());
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            expect_pet(app, "Pet focus regression", "remote make did not send or dismiss").await?;
            ui(app, |app, _| {
                if !pet_host::route_windows_pet_ok(app, false, true)? {
                    return Err("Focused pet declined the remote OK".into());
                }
                Ok(())
            }).await?;
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let hidden = evaluate(app, "pet", "document.getElementById('panel').hidden").await?;
            if hidden == true && editor_keyboard_target() == Some(original_editor_control) {
                break;
            }
            if Instant::now() >= deadline {
                return Err(format!("{dismiss_with} did not dismiss chat and restore editor keyboard focus: hidden={hidden}"));
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if dismiss_with == "tv" {
            expect_pet_draft(app, "", "second TV collapsed the cleared draft").await?;
            // Seed the independent OK and Enter checks with their original text.
            set_pet_draft(app, "Pet focus regression").await?;
        } else {
            expect_pet_draft(app, "Pet focus regression", "dismissal retained unsent draft").await?;
        }
        wait_value(app, "window.__VOICE_SMOKE__.sent ?? []", json!([]), "dismissal did not send").await?;
    }
    // Repeat from the foreground AIChat WebView after the editor round trip.
    present(app, true).await?;
    evaluate(app, "main", "chatInput.focus(); true").await?;
    voice.set_windows_key_mode(WindowsKeyMode::Hook)?;
    open_pet_with_recorder_tap(app).await?;
    recorder_single_tap(app)?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let hidden = evaluate(app, "pet", "document.getElementById('panel').hidden").await?;
        let focused = main_value(app, "document.hasFocus() && document.activeElement === chatInput").await?;
        if hidden == true && focused == true { break; }
        if Instant::now() >= deadline {
            return Err(format!("Second recorder tap did not restore the main composer: hidden={hidden}, focused={focused}"));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    wait_value(app, "window.__VOICE_SMOKE__.sent ?? []", json!([]), "AIChat tap round trip did not submit").await?;
    open_pet_with_recorder_tap(app).await?;
    if evaluate(app, "pet", "window.recordingEventsDuringTaps").await? != 0 {
        return Err("A short recording-button tap flashed the pet recording UI".into());
    }
    voice.set_windows_key_mode(WindowsKeyMode::Focus)?;
    post_fixture_key(app, "pet", VK_RETURN, Some(false)).await?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.sent",
        json!(["Pet focus regression"]),
        "one Enter submits the pet draft",
    )
    .await?;
    Ok(())
}

pub(super) async fn check_pet_refresh_keys(
    app: &AppHandle,
    tool_view: &str,
    before: Value,
) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_BROWSER_REFRESH, VK_DELETE, VK_F5, VK_SHIFT};
    const EDITOR_STATE: &str = r#"(() => {
        const draft = document.getElementById('draft');
        return {
            page: performance.timeOrigin, text: draft?.value,
            selection: [draft?.selectionStart, draft?.selectionEnd],
            focused: document.activeElement === draft
        };
    })()"#;
    present(app, false).await?;
    // A user may already be editing the pet. Give only the fixture controller
    // native focus before exercising the browser accelerators on its editor.
    ui(app, |app, _| {
        app.get_webview_window("pet")
            .ok_or("Missing pet")?
            .set_focus()
            .map_err(|e| e.to_string())?;
        app.get_webview("pet")
            .ok_or("Missing pet WebView")?
            .set_focus()
            .map_err(|e| e.to_string())
    })
    .await?;
    evaluate(app, "pet", r#"(() => {
        const draft = document.getElementById('draft');
        draft.focus();
        draft.setSelectionRange(1, 4);
        window.fixtureKeyCount = 0;
        addEventListener('keyup', e => { if (e.isTrusted && e.key === 'Shift') window.fixtureKeyCount++; });
    })()"#).await?;
    let initial = evaluate(app, "pet", EDITOR_STATE).await?;
    if initial["text"] != "Hello" || initial["selection"] != json!([1, 4]) || initial["focused"] != true {
        return Err(format!("Initial pet draft/selection unavailable: {initial}"));
    }
    let mut press = bind(app, true, "hidden-iframe-pet-with-manually-focused-draft").await?;
    press.confirm().await?;
    for (index, key) in [VK_F5, VK_BROWSER_REFRESH].into_iter().enumerate() {
        post_webview_key(app, "pet", key).await?;
        post_webview_key(app, "pet", VK_SHIFT).await?;
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let current = evaluate(app, "pet", EDITOR_STATE).await?;
            if current != initial {
                return Err(format!(
                    "Pet editor changed on virtual key {key:#x}: {initial} -> {current}"
                ));
            }
            if evaluate(app, "pet", "window.fixtureKeyCount").await? == index + 1 {
                println!("{}", json!({"case":"pet-refresh-key","key":key,"editor":current}));
                break;
            }
            if Instant::now() >= deadline {
                return Err(format!("The control key did not reach the pet WebView: {current}"));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
    deliver(app, &mut press, "语音", true, "refresh-keys-pet-edit").await?;
    expect_pet(app, "H语音o", "refresh-keys-preserve-pet-selection").await?;
    drop(press);
    post_webview_key(app, "pet", VK_DELETE).await?;
    expect_pet(app, "H语音", "manual editing after remote input").await?;
    wait_value(app, "window.__VOICE_SMOKE__.commands.filter(command => command === 'send').length", json!(0), "voice input remained unsent").await?;
    evaluate(app, "pet", "document.getElementById('send').click(); true").await?;
    wait_value(app, "window.__VOICE_SMOKE__.sent", json!(["H语音"]), "single submitted pet draft").await?;
    wait_value(app, tool_view, before, "original tool document, scroll and input retained").await?;
    Ok(())
}
