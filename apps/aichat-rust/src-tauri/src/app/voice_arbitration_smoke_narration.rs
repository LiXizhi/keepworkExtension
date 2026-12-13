//! Exercises narration with real Windows input targeted only at isolated fixture windows.
use super::{evaluate, ui, wait_value, AppCore};
use crate::remote_voice::{native_input::NativeInput, WindowsKeyMode};
use std::sync::Arc;
use serde_json::json;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    System::Threading::CREATE_NO_WINDOW,
    UI::{
        Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_RETURN,
        },
        WindowsAndMessaging::{
            FindWindowW, GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindowTextW,
            GetWindowThreadProcessId, GA_ROOT, GUITHREADINFO,
        },
    },
};

fn editor_count(pid: u32) -> Option<u32> {
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut actual = 0;
        let thread = GetWindowThreadProcessId(hwnd, &mut actual);
        if actual != pid {
            return None;
        }
        let mut focus = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(thread, &mut focus) == 0
            || focus.hwndFocus == hwnd
            || focus.hwndFocus.is_null()
            || GetAncestor(focus.hwndFocus, GA_ROOT) != hwnd
        {
            return None;
        }
        let mut text = [0u16; 80];
        let len = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32);
        String::from_utf16_lossy(&text[..len as usize])
            .strip_prefix("Narration fixture Enter ")?
            .parse()
            .ok()
    }
}

fn enter(hwnd: usize) -> Result<(), String> {
    enter_edges(hwnd, &[0, KEYEVENTF_KEYUP])
}

fn enter_edges(hwnd: usize, flags: &[u32]) -> Result<(), String> {
    if !super::super::remote_voice_host::window_owns_keyboard(hwnd as _) {
        return Err("The intended fixture window no longer owns the keyboard".into());
    }
    let keys: Vec<_> = flags.iter().map(|&flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_RETURN,
                wScan: 0x1c,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }).collect();
    let count = keys.len() as u32;
    if unsafe { SendInput(count, keys.as_ptr(), std::mem::size_of::<INPUT>() as i32) } != count {
        return Err("Windows did not accept the fixture Enter make and break".into());
    }
    Ok(())
}

async fn activate(app: &AppHandle, label: &'static str) -> Result<usize, String> {
    ui(app, move |app, _| {
        let window = app
            .get_webview_window(label)
            .ok_or("Missing fixture window")?;
        let hwnd = window.hwnd().map_err(|e| e.to_string())?.0;
        if label == "pet" {
            super::super::pet_focus_windows::remember_foreground(hwnd);
        }
        if !super::super::main_window::activate_remote_window(hwnd) {
            return Err(format!("Could not activate the {label} fixture"));
        }
        app.get_webview(label)
            .ok_or("Missing fixture WebView")?
            .set_focus()
            .map_err(|e| e.to_string())?;
        Ok(hwnd as usize)
    })
    .await
}

async fn occlude_pet_document(app: &AppHandle, hidden: bool) -> Result<(), String> {
    // WebView2 may mark a native-visible pet document hidden behind a maximized main window.
    let script = format!(
        r#"(() => {{
        if ({hidden}) Object.defineProperty(document, 'hidden', {{configurable: true, value: true}});
        else delete document.hidden;
        document.dispatchEvent(new Event('visibilitychange'));
        return document.hidden;
    }})()"#
    );
    if evaluate(app, "pet", script).await? != hidden {
        return Err("The pet document did not enter its fixture visibility state".into());
    }
    Ok(())
}

fn remote_ok(hwnd: usize) -> Result<(), String> {
    // RC003 sends ordinary Return plus a selected device's Raw Input make/break.
    enter(hwnd)?;
    if crate::remote_voice::home_windows::smoke_remote_ok_release().is_some() {
        return Err("A selected remote OK queued a duplicate playback action".into());
    }
    Ok(())
}

async fn wait_editor(pid: u32, expected: u32) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let count = editor_count(pid);
        if count == Some(expected) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Expected {expected} Enter presses in the foreground editor, got {count:?}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn activate_editor(app: &AppHandle, hwnd: usize, pid: u32, count: u32) -> Result<(), String> {
    ui(app, move |_, _| {
        if !super::super::main_window::activate_remote_window(hwnd as _) {
            return Err("External editor did not become foreground again".into());
        }
        Ok(())
    })
    .await?;
    wait_editor(pid, count).await
}

pub(super) async fn wait_caption(app: &AppHandle, expected: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let label = evaluate(
            app,
            "pet",
            r#"(() => {
            const bubble = document.getElementById('bubble');
            if (!document.getElementById('panel').hidden) return 'editor open';
            if (bubble.hidden) return '';
            const lines = [...bubble.children].filter(child => !child.hidden);
            if (lines.length !== 1 || getComputedStyle(lines[0]).whiteSpace !== 'nowrap') return 'invalid line';
            const line = lines[0];
            if (line.id !== (line.textContent === '正在思考…' ? 'thinking' : 'reply')) return 'invalid source';
            return line.textContent || 'empty line';
        })()"#,
        )
        .await?;
        if label == expected {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Expected visible collapsed narration state {expected:?}, got {label}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_for_owner(armed: bool) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while crate::remote_voice::reply_keys_windows::armed() != armed {
        if Instant::now() >= deadline {
            return Err(format!(
                "Narration keyboard claim did not reach armed={armed}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

pub(super) async fn check(app: &AppHandle) -> Result<(), String> {
    let editor = tokio::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            r#"
            Add-Type -AssemblyName System.Windows.Forms
            $form = New-Object Windows.Forms.Form
            $field = New-Object Windows.Forms.TextBox
            $field.Multiline = $true
            $field.Dock = 'Fill'
            $form.Controls.Add($field)
            $script:count = 0
            $form.Text = 'Narration fixture Enter 0'
            $field.Add_KeyDown({ param($sender, $event)
                if ($event.KeyCode -eq [Windows.Forms.Keys]::Enter) {
                    $script:count++
                    $form.Text = "Narration fixture Enter $script:count"
                    $event.SuppressKeyPress = $true
                }
            })
            $form.Add_Shown({ $form.Activate(); $field.Focus() })
            [Windows.Forms.Application]::Run($form)
        "#,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| error.to_string())?;
    let pid = editor.id().ok_or("No external fixture editor process")?;
    // Windows can refuse focus to a newly launched background process. Activate
    // only our own editor and confirm its child has focus before sending keys.
    let title: Vec<u16> = "Narration fixture Enter 0\0".encode_utf16().collect();
    let deadline = Instant::now() + Duration::from_secs(8);
    let editor_hwnd = loop {
        let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
        let mut owner = 0;
        if !hwnd.is_null() {
            unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        }
        if owner == pid {
            break hwnd as usize;
        }
        if Instant::now() >= deadline {
            return Err("External fixture editor did not appear".into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    };
    activate_editor(app, editor_hwnd, pid, 0).await?;
    enter(editor_hwnd)?;
    wait_editor(pid, 1).await?;

    let main = activate(app, "main").await?;
    evaluate(
        app,
        "main",
        "chatInput.value = 'unsent draft'; chatInput.focus(); true",
    )
    .await?;
    occlude_pet_document(app, true).await?;
    evaluate(
        app,
        "main",
        "void window.__VOICE_SMOKE__.startNarration(); true",
    )
    .await?;
    wait_for_owner(true).await?;
    if !crate::remote_voice::home_windows::chat_is_foreground() {
        return Err("The narration host does not recognize its own foreground main HWND".into());
    }
    let voice = app.state::<Arc<AppCore>>().remote_voice.clone();
    let native = NativeInput::new()?;
    voice.set_windows_key_mode(WindowsKeyMode::Hook)?;
    crate::remote_voice::teacher_keys::activate();
    native.start()?;
    enter_edges(main, &[0, 0, KEYEVENTF_KEYUP])?;
    if !crate::remote_voice::reply_keys_windows::armed() {
        return Err(
            "Native claim disappeared while sending Enter to the foreground main HWND".into(),
        );
    }
    wait_value(
        app,
        "window.__VOICE_SMOKE__.narrationAcks",
        json!(1),
        "main Enter paused occluded pet speech",
    )
    .await?;
    remote_ok(main)?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.narrationAcks",
        json!(2),
        "main OK resumed occluded pet speech",
    )
    .await?;

    let pet = activate(app, "pet").await?;
    occlude_pet_document(app, false).await?;
    wait_caption(app, "已回答").await?;
    enter_edges(pet, &[0, 0, KEYEVENTF_KEYUP])?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.narrationAcks",
        json!(3),
        "pet Enter paused speech",
    )
    .await?;
    wait_caption(app, "暂停中").await?;
    remote_ok(pet)?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.narrationAcks",
        json!(4),
        "pet OK resumed speech",
    )
    .await?;
    wait_caption(app, "已回答").await?;

    activate_editor(app, editor_hwnd, pid, 1).await?;
    // Like a slideshow, the foreground editor must neither receive Enter nor
    // lose focus when the global hook controls a background reply.
    enter_edges(editor_hwnd, &[0, 0, KEYEVENTF_KEYUP])?;
    wait_caption(app, "暂停中").await?;
    wait_editor(pid, 1).await?;
    remote_ok(editor_hwnd)?;
    wait_caption(app, "已回答").await?;
    wait_editor(pid, 1).await?;
    crate::remote_voice::teacher_keys::dismiss();
    if crate::remote_voice::native_input::exclusive_keys_active() {
        return Err("TV did not release slideshow keys".into());
    }
    crate::remote_voice::teacher_keys::activate();
    voice.set_windows_key_mode(WindowsKeyMode::Focus)?;
    enter(editor_hwnd)?;
    wait_editor(pid, 2).await?;
    remote_ok(editor_hwnd)?;
    wait_editor(pid, 3).await?;
    if ui(app, |app, _| {
        super::super::pet_host::route_windows_pet_ok(app, false, false)
    })
    .await?
    {
        return Err("A background selected remote OK routed to the pet".into());
    }
    wait_value(
        app,
        "window.__VOICE_SMOKE__.commands.filter(c => ['pause-speech','resume-speech'].includes(c))",
        serde_json::json!([
            "pause-speech",
            "resume-speech",
            "pause-speech",
            "resume-speech",
            "pause-speech",
            "resume-speech"
        ]),
        "one toggle per keyboard or remote press",
    )
    .await?;

    // Bring the pet forward from the editor. Finishing the reply must yield
    // both keyboard focus and classroom key interception to that editor.
    activate(app, "pet").await?;
    occlude_pet_document(app, true).await?;
    evaluate(
        app,
        "main",
        "void window.__VOICE_SMOKE__.finishVoiceReply(); true",
    )
    .await?;
    wait_caption(app, "").await?;
    wait_for_owner(false).await?;
    wait_editor(pid, 3).await?;
    if crate::remote_voice::teacher_keys::is_active() {
        return Err("Speech completion kept classroom keyboard ownership".into());
    }
    activate(app, "main").await?;
    if crate::remote_voice::home_windows::smoke_remote_ok_release().is_none() {
        return Err("Normal remote OK routing did not resume after speech ended".into());
    }

    // A main-chat read-aloud announces a token with no pet speech or reply bubble.
    evaluate(
        app,
        "main",
        "void window.__VOICE_SMOKE__.mainOnlyNarration(true); true",
    )
    .await?;
    wait_for_owner(true).await?;
    crate::remote_voice::teacher_keys::activate();
    if evaluate(app, "pet", "!document.getElementById('bubble').hidden").await? == true {
        return Err("The main-only fixture unexpectedly retained a pet reply bubble".into());
    }
    voice.set_windows_key_mode(WindowsKeyMode::Hook)?;
    enter_edges(main, &[0, 0, KEYEVENTF_KEYUP])?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.mainToggles",
        json!(1),
        "main-only Enter",
    )
    .await?;
    remote_ok(main)?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.mainToggles",
        json!(2),
        "main-only remote OK",
    )
    .await?;
    activate_editor(app, editor_hwnd, pid, 3).await?;
    remote_ok(editor_hwnd)?;
    wait_value(app, "window.__VOICE_SMOKE__.mainToggles", json!(3), "background main-only OK paused").await?;
    enter_edges(editor_hwnd, &[0, 0, KEYEVENTF_KEYUP])?;
    wait_value(app, "window.__VOICE_SMOKE__.mainToggles", json!(4), "background main-only Enter resumed once").await?;
    wait_editor(pid, 3).await?;
    activate(app, "main").await?;
    wait_value(app, "[chatInput.value, window.__VOICE_SMOKE__.narrationInputEnters, window.chatSubmissions, window.__VOICE_SMOKE__.sent]",
        json!(["unsent draft", 0, [], ["发送到主窗口"]]), "narration keys never reached the active composer").await?;
    evaluate(
        app,
        "main",
        "void window.__VOICE_SMOKE__.mainOnlyNarration(false); true",
    )
    .await?;
    wait_for_owner(false).await?;
    native.stop();
    evaluate(app, "main", "chatInput.focus(); true").await?;
    enter(main)?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.narrationInputEnters",
        json!(1),
        "ordinary Enter restored after narration",
    )
    .await?;
    activate_editor(app, editor_hwnd, pid, 3).await?;
    remote_ok(editor_hwnd)?;
    wait_editor(pid, 4).await?;
    if ui(app, |app, _| {
        super::super::pet_host::route_windows_pet_ok(app, false, false)
    })
    .await?
    {
        return Err("A background remote OK claimed an idle AIChat with an unsent draft".into());
    }
    Ok(())
}
