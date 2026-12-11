//! Real Windows WebView2 checks for the shared remote/pet microphone owner.
//! The fixture has no BLE, HID, physical microphone or cloud ASR connection.

use super::{
    main_window, pet_audio_host,
    pet_host::{self, PetBackDisposition},
    state::AppCore,
};
use crate::{
    files::NativeFiles,
    launch_intents::LaunchIntents,
    login_startup::LoginStartup,
    page_connection::PageConnection,
    permissions::MediaGrants,
    pet::PetController,
    remote_voice::windows_smoke::{self, AcknowledgementGate},
    runtime::{RuntimeConfig, RuntimeSupervisor},
    terminal::TerminalSessionManager,
    theme::ThemePreference,
    updates::UpdateManager,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{
    webview::PageLoadEvent, AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowBuilder,
    WindowEvent,
};

#[path = "voice_arbitration_smoke_narration.rs"]
mod narration_keys;

struct Fixture {
    origin: String,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Fixture {
    fn new() -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut request = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(length) => {
                            request.extend_from_slice(&chunk[..length]);
                            if request.windows(4).any(|window| window == b"\r\n\r\n")
                                || request.len() >= 16384
                            {
                                break;
                            }
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            break;
                        }
                        Err(_) => break,
                    }
                }
                let Some(path) = String::from_utf8_lossy(&request)
                    .split_whitespace()
                    .nth(1)
                    .map(str::to_owned)
                else {
                    eprintln!(
                        "voice-arbitration-smoke: ignored empty fixture connection ({} bytes)",
                        request.len()
                    );
                    continue;
                };
                let (code, mime, body) = match path.as_str() {
                    "/AIChat.html" => (
                        200,
                        "text/html",
                        include_str!("voice_arbitration_smoke_page.html"),
                    ),
                    "/favicon.ico" => (204, "text/plain", ""),
                    _ => (404, "text/plain", "Unexpected fixture request"),
                };
                if code != 200 && code != 204 {
                    eprintln!("voice-arbitration-smoke: fixture request failed: {path}");
                }
                let response = format!("HTTP/1.1 {code} Fixture\r\nContent-Type: {mime}; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Ok(Self {
            origin: format!("http://127.0.0.1:{port}"),
            stop,
            worker: Some(worker),
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(&self.origin);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
struct Profile(PathBuf);
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn core(profile: &Path, fixture: &Fixture) -> Result<Arc<AppCore>, String> {
    fs::create_dir_all(profile.join("remote-voice")).map_err(|e| e.to_string())?;
    let settings = profile.join("settings.json");
    fs::write(&settings, r#"{"petVisible":true,"openAtLogin":false}"#)
        .map_err(|e| e.to_string())?;
    fs::write(
        profile.join("remote-voice/config.json"),
        r#"{"autoStart":false}"#,
    )
    .map_err(|e| e.to_string())?;
    let supervisor = |id: &str| {
        Arc::new(RuntimeSupervisor::new(RuntimeConfig {
            id: id.into(),
            products: vec!["keepwork-mcp-runtime".into()],
            port: 1,
            health_path: "/never-start".into(),
            updates_enabled: false,
            bundled_dir: profile.join("empty"),
            store_dir: profile.join(id),
            feed_url: String::new(),
        }))
    };
    Ok(Arc::new(AppCore {
        profile_dir: profile.to_path_buf(),
        settings_path: settings.clone(),
        theme: ThemePreference::new(profile.join("theme.json")),
        mcp_home: profile.join("mcp-home"),
        files: NativeFiles::new(profile.join("folder-grants.json")),
        terminals: TerminalSessionManager::new(profile.join("terminals")),
        media_grants: MediaGrants::new(profile.join("media-grants.json")),
        login_startup: LoginStartup::new(
            settings.clone(),
            profile.join("LaunchAgents"),
            std::env::current_exe().map_err(|e| e.to_string())?,
            false,
        ),
        mcp_supervisor: supervisor("mcp"),
        local_model_supervisor: supervisor("local-model"),
        updates: Arc::new(UpdateManager::new(
            "0.0.0".into(),
            profile.join("updates.json"),
            profile.join("updates"),
            format!("{}/never-update", fixture.origin),
            None,
        )),
        pet: Arc::new(PetController::new(profile.join("pet.json"))),
        pet_visibility: Default::default(),
        pet_camera_view: Mutex::new(None),
        pet_approval_return: Mutex::new(None),
        pet_audio: Default::default(),
        remote_voice: Arc::new(crate::remote_voice::RemoteVoice::new(profile)),
        membership: Default::default(),
        remote_demo: Default::default(),
        pet_menu: Default::default(),
        dev_server: Mutex::new(None),
        entry_url: Mutex::new(format!("{}/AIChat.html", fixture.origin)),
        local_source_enabled: Default::default(),
        zoom: Mutex::new(1.0),
        signed_in: true.into(),
        quitting: false.into(),
        pet_hide_handoff: false.into(),
        replacing_instance: false.into(),
        channels: Mutex::new(Vec::new()),
        lock: Mutex::new(None),
        page_connection: Mutex::new(PageConnection::default()),
        launch_intents: Mutex::new(LaunchIntents::new(settings)),
    }))
}

async fn ui<T, F>(app: &AppHandle, action: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&AppHandle, &Arc<AppCore>) -> Result<T, String> + Send + 'static,
{
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let core = handle.state::<Arc<AppCore>>();
        let _ = send.send(action(&handle, core.inner()));
    })
    .map_err(|e| e.to_string())?;
    receive.await.map_err(|e| e.to_string())?
}

async fn evaluate(
    app: &AppHandle,
    label: &'static str,
    script: impl Into<String>,
) -> Result<Value, String> {
    let source = script.into();
    // WebView2 serializes undefined as an empty callback result. Keep that
    // distinct from a JavaScript exception and preserve every expression value.
    let script = format!(
        "(()=>{{try{{return JSON.stringify({{value:eval({})}})}}catch(error){{return JSON.stringify({{error:String(error),stack:String(error?.stack)}})}}}})()",
        json!(source)
    );
    let window = app
        .get_webview_window(label)
        .ok_or("Missing fixture WebView")?;
    let (send, receive) = tokio::sync::oneshot::channel();
    let send = Mutex::new(Some(send));
    window
        .eval_with_callback(script, move |result| {
            if let Some(send) = send.lock().unwrap().take() {
                let _ = send.send(result);
            }
        })
        .map_err(|e| e.to_string())?;
    let result = tokio::time::timeout(Duration::from_secs(3), receive)
        .await
        .map_err(|_| format!("WebView evaluation timed out: {label}"))?
        .map_err(|e| e.to_string())?;
    // WebView2 versions may unwrap the callback's JSON string or return the
    // evaluated value directly. Accept both, including booleans and null.
    let mut result: Value = serde_json::from_str(&result)
        .map_err(|e| format!("Invalid WebView response {label}: {e}: {result}; script={source}"))?;
    if let Value::String(serialized) = result {
        result = serde_json::from_str(&serialized).map_err(|e| {
            format!("Invalid WebView payload {label}: {e}: {serialized}; script={source}")
        })?;
    }
    if result.get("error").is_some() {
        return Err(format!(
            "WebView evaluation failed {label}: {result}; script={source}"
        ));
    }
    Ok(result
        .get_mut("value")
        .map(Value::take)
        .unwrap_or(Value::Null))
}

async fn main_value(app: &AppHandle, expression: &str) -> Result<Value, String> {
    evaluate(app, "main", expression.to_owned()).await
}
async fn media(app: &AppHandle) -> Result<Value, String> {
    evaluate(app, "pet", "window.__VOICE_SMOKE_MEDIA__").await
}
async fn report(app: &AppHandle) -> Result<Value, String> {
    main_value(app, "window.__VOICE_SMOKE__").await
}
async fn wait_host_pet_dictating(
    app: &AppHandle,
    expected: bool,
    label: &str,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let actual = ui(app, move |_, core| {
            Ok(core.pet.snapshot()["dictating"].clone())
        })
        .await?;
        if actual == expected {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{label}: expected host dictating={expected}, got {actual}; report={}; media={}",
                report(app).await?,
                media(app).await?
            ));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}
async fn wait_value(
    app: &AppHandle,
    expression: &str,
    expected: Value,
    label: &str,
) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let actual = main_value(app, expression).await?;
        if actual == expected {
            return Ok(actual);
        }
        if Instant::now() >= deadline {
            let pet = evaluate(
                app,
                "pet",
                "({url:location.href,ready:document.readyState,visible:document.visibilityState,error:document.getElementById('error')?.textContent,media:window.__VOICE_SMOKE_MEDIA__,draft:document.getElementById('draft')?.value})",
            )
            .await
            .unwrap_or_else(|error| json!({"error":error}));
            let document = evaluate(
                app,
                "main",
                "({url:location.href,ready:document.readyState,title:document.title,body:document.body?.innerText.slice(0,240),scripts:[...document.scripts].map(script=>script.src||script.textContent.slice(0,80)),ipc:typeof window.__TAURI_INTERNALS__?.invoke,report:window.__VOICE_SMOKE__})",
            )
            .await
            .unwrap_or_else(|error| json!({"error":error}));
            return Err(format!(
                "{label}: expected {expected}, got {actual}; document={document}; pet={pet}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}
async fn wait_media(app: &AppHandle, expected: Value, label: &str) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let actual = media(app).await?;
        let matches = expected
            .as_object()
            .is_some_and(|fields| fields.iter().all(|(key, value)| actual[key] == *value));
        if matches {
            return Ok(actual);
        }
        if Instant::now() >= deadline {
            let diagnostics = ui(app, |app, _| {
                let pet = app.get_webview_window("pet").ok_or("Missing pet")?;
                Ok(json!({"url":pet.url().map(|url| url.to_string()).map_err(|error| error.to_string())}))
            })
            .await
            .unwrap_or_else(|error| json!({"error":error}));
            let location = evaluate(
                app,
                "pet",
                "({url:location.href,ready:document.readyState,title:document.title,init:window.__VOICE_SMOKE_INIT__,scripts:[...document.scripts].map(script=>script.src||script.textContent.slice(0,80)),body:document.body?.innerText.slice(0,200)})",
            )
            .await
            .unwrap_or_else(|error| json!({"error":error}));
            return Err(format!(
                "{label}: expected {expected}, got {actual}; pet={diagnostics}; document={location}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}
async fn wait_pet_document(app: &AppHandle) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let document = evaluate(
            app,
            "pet",
            r#"(() => ({
                url: location.href,
                documentReady: document.readyState,
                title: document.title,
                ready: document.readyState === 'complete' && location.pathname === '/pet.html' &&
                    ['pet', 'panel', 'collapse', 'draft', 'dictation']
                        .every(id => document.getElementById(id)),
                error: document.getElementById('error')?.textContent || '',
                init: window.__VOICE_SMOKE_INIT__,
                media: window.__VOICE_SMOKE_MEDIA__,
                body: document.body?.innerText.slice(0, 200),
            }))()"#,
        )
        .await?;
        if document["ready"] == true {
            return Ok(document);
        }
        if Instant::now() >= deadline {
            let snapshot = ui(app, |_, core| Ok(core.pet.snapshot())).await?;
            return Err(format!(
                "production pet document unavailable: {document}; snapshot={snapshot}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn window_state(app: &AppHandle) -> Result<Value, String> {
    ui(app, |app, core| {
        let owner = core.remote_voice.main_window_voice_state();
        let main = app.get_webview_window("main").ok_or("Missing main")?;
        let pet = app.get_webview_window("pet").ok_or("Missing pet")?;
        Ok(
            json!({ "visible":main_window::main_window_voice_visible(app),
            "focused":main_window::main_window_is_foreground(&main),
            "minimized":main.is_minimized().map_err(|e| e.to_string())?,
            "petVisible":pet.is_visible().map_err(|e| e.to_string())?,
            "petFocused":pet.is_focused().map_err(|e| e.to_string())?,
            "owner":{"visible":owner.visible,"foreground":owner.foreground,"revision":owner.revision} }),
        )
    })
    .await
}
async fn wait_window(app: &AppHandle, visible: bool, label: &str) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let state = window_state(app).await?;
        if state["visible"] == visible && state["petVisible"] == true {
            println!("{}", json!({"case":label,"window":state}));
            return Ok(state);
        }
        if Instant::now() >= deadline {
            return Err(format!("{label}: {state}"));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}
async fn present(app: &AppHandle, visible: bool) -> Result<Value, String> {
    ui(app, move |app, core| {
        if visible {
            main_window::show_main_window(app, core);
        } else {
            main_window::hide_main_window(app, core);
        }
        Ok(())
    })
    .await?;
    wait_window(
        app,
        visible,
        if visible {
            "main-visible-pet-still-visible"
        } else {
            "main-hidden-pet-visible"
        },
    )
    .await
}
async fn collapse_pet_composer(app: &AppHandle, label: &str) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let panel = evaluate(
            app,
            "pet",
            r#"(() => {
                const panel = document.getElementById('panel');
                if (panel?.hidden === false) document.getElementById('collapse').click();
                return panel?.hidden ?? null;
            })()"#,
        )
        .await?;
        let snapshot = ui(app, |app, core| {
            let pet = app.get_webview_window("pet").ok_or("Missing pet")?;
            Ok(json!({
                "snapshot":core.pet.snapshot(),
                "visible":pet.is_visible().map_err(|error| error.to_string())?,
                "minimized":pet.is_minimized().map_err(|error| error.to_string())?,
                "temporary":core.pet_visibility.temporarily_hidden(),
            }))
        })
        .await?;
        if panel == true
            && snapshot["visible"] == true
            && snapshot["minimized"] == false
            && snapshot["temporary"] == false
            && snapshot["snapshot"]["expanded"] == false
            && snapshot["snapshot"]["context"].is_string()
        {
            return Ok(snapshot["snapshot"].clone());
        }
        if Instant::now() >= deadline {
            return Err(format!("{label}: panel={panel}, snapshot={snapshot}"));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn wait_temporary_pet_visibility(
    app: &AppHandle,
    hidden: bool,
    label: &str,
) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = ui(app, |app, core| {
            let pet = app.get_webview_window("pet").ok_or("Missing pet")?;
            let main = app.get_webview_window("main").ok_or("Missing main")?;
            Ok(json!({
                "visible": pet.is_visible().map_err(|error| error.to_string())?,
                "temporary": core.pet_visibility.temporarily_hidden(),
                "petFocused": pet.is_focused().unwrap_or(false),
                "mainVisible": main.is_visible().unwrap_or(false),
                "mainFocused": main.is_focused().unwrap_or(false),
                "handoff": core.pet_hide_handoff.load(Ordering::Relaxed),
            }))
        })
        .await?;
        if state["visible"] == !hidden && state["temporary"] == hidden {
            return Ok(state);
        }
        if Instant::now() >= deadline {
            return Err(format!("{label}: {state}"));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn check_temporary_pet_back(app: &AppHandle) -> Result<(), String> {
    let snapshot = collapse_pet_composer(app, "collapse before temporary Back").await?;
    let context = snapshot["context"].clone();
    ui(app, move |app, core| {
        let pet = app.get_webview_window("pet").ok_or("Missing pet")?;
        pet_host::temporarily_hide_pet(app, core, &context, false).map_err(|error| {
            format!(
                "first temporary Back: {error}; visible={:?}, minimized={:?}, snapshot={}",
                pet.is_visible(),
                pet.is_minimized(),
                core.pet.snapshot()
            )
        })?;
        pet_host::sync_pet_visibility(app, core);
        if pet.is_visible().map_err(|e| e.to_string())? {
            return Err("Presentation synchronization restored a temporary hide".into());
        }
        let first = Instant::now();
        if pet_host::route_remote_back(app, first)? != PetBackDisposition::PendingDouble
            || pet_host::route_remote_back(
                app,
                first + super::state::PetVisibility::DOUBLE_BACK + Duration::from_millis(1),
            )? != PetBackDisposition::PendingDouble
        {
            return Err("A hidden pet did not consume its expired single Back".into());
        }
        Ok(())
    })
    .await?;
    tokio::time::sleep(super::state::PetVisibility::DOUBLE_BACK + Duration::from_millis(50)).await;
    wait_temporary_pet_visibility(app, true, "pet remains hidden after expired Back").await?;
    // Let the real hidden-state pair expire after the synthetic stale timestamp.
    tokio::time::sleep(super::state::PetVisibility::DOUBLE_BACK + Duration::from_millis(50)).await;
    let second = Instant::now();
    ui(app, move |app, core| {
        if pet_host::route_remote_back(app, second)? != PetBackDisposition::PendingDouble
            || pet_host::route_remote_back(app, second + Duration::from_millis(100))?
                != PetBackDisposition::Handled
        {
            return Err("Double Back did not reveal the temporarily hidden pet".into());
        }
        pet_host::sync_pet_visibility(app, core);
        Ok(())
    })
    .await?;
    tokio::time::sleep(super::state::PetVisibility::DOUBLE_BACK + Duration::from_millis(50)).await;
    println!(
        "{}",
        json!({"case":"temporary-pet-double-back-reveal","window":wait_temporary_pet_visibility(app, false, "pet restored after double Back").await?})
    );
    // A user return to the visible chat explicitly ends a temporary hide.
    // Start the next pair from that settled, visible state.
    present(app, true).await?;
    wait_temporary_pet_visibility(app, false, "return to chat reveals the pet").await?;
    present(app, false).await?;
    wait_temporary_pet_visibility(app, false, "hiding chat keeps the revealed pet").await?;
    collapse_pet_composer(app, "collapse after double Back reveal").await?;

    let third = Instant::now();
    ui(app, move |app, _| {
        if pet_host::route_remote_back(app, third)? != PetBackDisposition::PendingDouble
            || pet_host::route_remote_back(app, third + Duration::from_millis(100))?
                != PetBackDisposition::Handled
        {
            return Err("Double Back did not temporarily hide the revealed pet".into());
        }
        Ok(())
    })
    .await?;
    tokio::time::sleep(super::state::PetVisibility::DOUBLE_BACK + Duration::from_millis(50)).await;
    wait_temporary_pet_visibility(app, true, "second temporary Back settled").await?;
    ui(app, |app, core| {
        pet_host::hide_pet_window(app, core);
        let disabled = Instant::now();
        if pet_host::route_remote_back(app, disabled)? != PetBackDisposition::Unhandled
            || pet_host::route_remote_back(app, disabled + Duration::from_millis(100))?
                != PetBackDisposition::Unhandled
            || app
                .get_webview_window("pet")
                .ok_or("Missing pet")?
                .is_visible()
                .map_err(|e| e.to_string())?
            || core.settings().pet_visible
        {
            return Err("Double Back overrode the saved pet visibility preference".into());
        }
        core.update_settings(|settings| settings.pet_visible = true);
        pet_host::ensure_pet_window(app, core, true);
        Ok(())
    })
    .await?;
    wait_temporary_pet_visibility(app, false, "pet restored after enabling preference").await?;
    println!(
        "{}",
        json!({"case":"temporary-pet-hide-sync-and-double-back"})
    );
    Ok(())
}

async fn bind(app: &AppHandle, pet: bool, label: &str) -> Result<windows_smoke::Press, String> {
    // Match the BLE entry point, which binds the press off the window thread.
    let voice = app.state::<Arc<AppCore>>().remote_voice.clone();
    let press = tokio::task::spawn_blocking(move || windows_smoke::bind(&voice))
        .await
        .map_err(|error| error.to_string())??;
    if press.is_pet() != pet {
        return Err(format!(
            "{label}: wrong owner (pet={}, expected {pet}); window={}",
            press.is_pet(),
            window_state(app).await?
        ));
    }
    println!(
        "{}",
        json!({"case":label,"owner":if pet { "pet" } else { "main" }})
    );
    Ok(press)
}
async fn deliver(
    app: &AppHandle,
    press: &mut windows_smoke::Press,
    text: &str,
    expected: bool,
    label: &str,
) -> Result<(), String> {
    let actual = press.deliver(text).await?;
    println!(
        "{}",
        json!({"case":label,"owner":if press.is_pet() { "pet" } else { "main" },"accepted":actual})
    );
    if actual != expected {
        let voice = ui(app, |_, core| Ok(core.remote_voice.snapshot())).await?;
        return Err(format!(
            "{label}: delivery={actual}, expected={expected}; window={}; voice={voice:?}; report={}",
            window_state(app).await?,
            report(app).await?
        ));
    }
    Ok(())
}
async fn expect_main(app: &AppHandle, expected: &str, label: &str) -> Result<(), String> {
    wait_value(app, "chatInput.value", json!(expected), label).await?;
    wait_value(
        app,
        "document.activeElement === chatInput",
        json!(true),
        "main composer focus",
    )
    .await?;
    Ok(())
}
async fn expect_pet_draft(app: &AppHandle, expected: &str, label: &str) -> Result<(), String> {
    let actual = evaluate(app, "pet", "document.getElementById('draft').value").await?;
    if actual != expected {
        return Err(format!("{label}: {actual}"));
    }
    Ok(())
}
async fn expect_pet(app: &AppHandle, expected: &str, label: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let actual = evaluate(app, "pet", "({draft:document.getElementById('draft').value,panel:document.getElementById('panel').hidden})").await?;
        // The focus acknowledgement is checked at press start; the background
        // WebView can relinquish DOM focus while dictation still owns its draft.
        if actual["draft"] == expected && actual["panel"] == false {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("{label}: {actual}"));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}
async fn open_pet_composer(app: &AppHandle) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let result = evaluate(
            app,
            "pet",
            r#"(() => {
            try {
                const panel = document.getElementById('panel');
                const button = document.getElementById('dictation');
                if (panel && panel.hidden) {
                    const pet = document.getElementById('pet');
                    if (pet) pet.click();
                }
                return {opened:Boolean(panel && !panel.hidden && button && !button.disabled),
                    panelHidden:panel ? panel.hidden : null, disabled:button ? button.disabled : null,
                    error:document.getElementById('error')?.textContent || ''};
            } catch (error) {
                return {opened:false, scriptError:String(error), stack:String(error?.stack || '')};
            }
        })()"#,
        )
        .await?;
        if result["opened"] == true {
            println!("{}", json!({"case":"real-pet-click-opens-composer"}));
            return Ok(());
        }
        if result["scriptError"].is_string() {
            return Err(format!("Pet composer evaluation failed: {result}"));
        }
        if Instant::now() >= deadline {
            let snapshot = ui(app, |_, core| Ok(core.pet.snapshot())).await?;
            let document = evaluate(app, "pet", "({url:location.href,ready:document.readyState,html:document.body?.innerHTML.slice(0,800),init:window.__VOICE_SMOKE_INIT__})").await?;
            return Err(format!(
                "pet composer unavailable: {result}; document={document}; snapshot={snapshot}; media={}; report={}",
                media(app).await?,
                report(app).await?
            ));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn click_dictation_button(app: &AppHandle, label: &str) -> Result<(), String> {
    open_pet_composer(app).await?;
    let result = evaluate(
        app,
        "pet",
        r#"(() => {
        const button = document.getElementById('dictation');
        if (!button || button.disabled) return {clicked:false, disabled:button?.disabled,
            error:document.getElementById('error')?.textContent};
        button.click();
        return {clicked:true};
    })()"#,
    )
    .await?;
    if result["clicked"] == true {
        return Ok(());
    }
    let snapshot = ui(app, |_, core| Ok(core.pet.snapshot())).await?;
    Err(format!(
        "{label}: pet dictation click unavailable: {result}; snapshot={snapshot}; media={}; report={}",
        media(app).await?,
        report(app).await?
    ))
}

async fn wait_pet_draft(app: &AppHandle, expected: &str, label: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let actual = evaluate(
            app,
            "pet",
            "({draft:document.getElementById('draft').value,dictating:document.getElementById('dictation').classList.contains('alternate-action'),disabled:document.getElementById('dictation').disabled})",
        )
        .await?;
        if actual["draft"] == expected {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("{label}: expected {expected:?}, got {actual}"));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn pump_pet_audio(app: &AppHandle, expected: u64) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        evaluate(app, "pet", "window.__VOICE_SMOKE_PUMP__(); true").await?;
        if report(app).await?["acknowledgements"].as_u64() == Some(expected) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "pet audio PCM and ACK: expected {expected}; report={}; media={}",
                report(app).await?,
                media(app).await?
            ));
        }
        // Model the microphone's repeated callbacks. The first callback may
        // precede the renderer's active acknowledgement by one event-loop turn.
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn click_dictation(app: &AppHandle, capture: u64) -> Result<(), String> {
    open_pet_composer(app).await?;
    let baseline = report(app).await?["acknowledgements"].as_u64().unwrap_or(0);
    let draft = evaluate(app, "pet", "document.getElementById('draft').value").await?;
    if draft.as_str().unwrap_or_default().is_empty() {
        evaluate(
            app,
            "pet",
            r#"(() => {
            const draft = document.getElementById('draft');
            draft.value = '保留的原草稿';
            draft.dispatchEvent(new Event('input', {bubbles:true}));
            return true;
        })()"#,
        )
        .await?;
    }
    click_dictation_button(app, "start negotiated dictation").await?;
    wait_value(
        app,
        &format!("window.__VOICE_SMOKE__.commands.filter(command => command === 'dictation').length >= {capture}"),
        json!(true),
        "dictation command",
    )
    .await?;
    wait_media(
        app,
        json!({"requests":capture,"created":capture}),
        "negotiated pet capture",
    )
    .await?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.acknowledgements",
        json!(baseline),
        "capture ready before audio",
    )
    .await?;
    pump_pet_audio(app, baseline + 1).await?;
    wait_pet_draft(
        app,
        "主窗口可见时的桌宠语音识别",
        "recognized text reaches pet",
    )
    .await?;
    println!(
        "{}",
        json!({"case":"ordinary-pet-audio","media":media(app).await?,"main":report(app).await?})
    );
    Ok(())
}

async fn exercise_pet_dictation(app: &AppHandle) -> Result<(), String> {
    present(app, true).await?;
    click_dictation(app, 1).await?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.dictating === true",
        json!(true),
        "visible main pet dictation active",
    )
    .await?;
    println!(
        "{}",
        json!({"case":"visible-main-pet-click-starts-capture","media":media(app).await?})
    );
    present(app, false).await?;
    present(app, true).await?;
    let before = report(app).await?;
    let audio_before = before["audio"].as_u64().unwrap_or(0);
    let acknowledgements = before["acknowledgements"].as_u64().unwrap_or(0);
    pump_pet_audio(app, acknowledgements + 1).await?;
    if report(app).await?["audio"].as_u64().unwrap_or(0) <= audio_before {
        return Err("Showing main stopped PCM delivery".into());
    }
    if media(app).await?["requests"] != 1 {
        return Err("Main presentation replaced the active pet microphone".into());
    }
    click_dictation_button(app, "stop negotiated dictation").await?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.dictating === false",
        json!(false),
        "second pet click stops recognition",
    )
    .await?;
    let stopped = wait_media(
        app,
        json!({"stopped":1,"closed":1}),
        "second pet click releases capture",
    )
    .await?;
    if stopped["created"] != 1 || stopped["requests"] != 1 {
        return Err(format!("Unexpected media lifetime: {stopped}"));
    }
    wait_pet_draft(
        app,
        "主窗口可见时的桌宠语音识别",
        "stop preserves transcript",
    )
    .await?;
    let before = report(app).await?["audio"].as_u64().unwrap_or(0);
    evaluate(app, "pet", "window.__VOICE_SMOKE_PUMP__(); true").await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    if report(app).await?["audio"].as_u64().unwrap_or(0) != before {
        return Err("Stopped pet still delivered PCM".into());
    }
    present(app, false).await?;
    click_dictation(app, 2).await?;
    ui(app, |app, core| {
        let snapshot = core.pet.snapshot();
        if snapshot["expanded"] != true {
            return Err("Pet composer closed before the hide cleanup check".into());
        }
        let context = snapshot["context"].clone();
        pet_host::temporarily_hide_pet(app, core, &context, true)
    })
    .await?;
    let stopped = wait_media(
        app,
        json!({"stopped":2,"closed":2}),
        "hiding pet releases capture",
    )
    .await?;
    if stopped["requests"] != 2 {
        return Err(format!("Unexpected retry capture lifetime: {stopped}"));
    }
    wait_host_pet_dictating(app, false, "pet hide ends recognition").await?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.stopPublishes?.at(-1)?.state === 'acknowledged' && window.__VOICE_SMOKE__.dictating === false",
        json!(true),
        "pet hide state publication acknowledged",
    )
    .await?;
    let before = report(app).await?["audio"].as_u64().unwrap_or(0);
    evaluate(app, "pet", "window.__VOICE_SMOKE_PUMP__(); true").await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    if report(app).await?["audio"].as_u64().unwrap_or(0) != before {
        return Err("Hidden pet still delivered PCM".into());
    }
    let transcript = report(app).await?["transcript"]
        .as_str()
        .ok_or("Missing recognized text before pet reveal")?
        .to_owned();
    ui(app, |app, core| {
        core.pet_visibility.present();
        pet_host::ensure_pet_window_on_ui(
            app,
            core,
            pet_host::PetPresentation::NonActivating,
            None,
        );
        Ok(())
    })
    .await?;
    wait_window(app, false, "pet-restored-after-hidden-capture-cleanup").await?;
    open_pet_composer(app).await?;
    wait_pet_draft(
        app,
        &transcript,
        "pet DOM keeps transcript after hidden cleanup",
    )
    .await?;
    let inactive = evaluate(
        app,
        "pet",
        "document.getElementById('dictation').classList.contains('alternate-action') === false",
    )
    .await?;
    if inactive != true {
        return Err("Pet dictation button remained active after hidden cleanup".into());
    }
    if report(app).await?["hide"].as_u64().unwrap_or(0) < 1 {
        return Err("Pet hide did not stop legacy page media".into());
    }
    println!(
        "{}",
        json!({"case":"pet-dictation-visible-main-transcript-stop-and-hide"})
    );
    Ok(())
}

type MainAcknowledgementGate = Arc<Mutex<Option<Arc<AcknowledgementGate>>>>;

/// Send the key only to the named fixture window's focused WebView2 child. Native
/// accelerator handling runs before a renderer can observe DOM key events.
async fn post_webview_key(app: &AppHandle, label: &'static str, key: u16) -> Result<(), String> {
    post_fixture_key(app, label, key, None).await
}

async fn post_fixture_key(app: &AppHandle, label: &'static str, key: u16, remote_enter: Option<bool>) -> Result<(), String> {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC_EX},
        WindowsAndMessaging::{
            GetAncestor, GetForegroundWindow, GetGUIThreadInfo, PostMessageW, GA_ROOT, GUITHREADINFO, WM_KEYDOWN,
            WM_KEYUP,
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
        return Err("Focus mode acknowledged a pet draft without keyboard focus".into());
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

async fn check_pet_keyboard_focus(app: &AppHandle, tap_close_hold: bool) -> Result<(), String> {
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

    voice.set_windows_key_mode(WindowsKeyMode::Focus)?;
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
    for dismiss_with in ["switch-app", "recorder", "ok"] {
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
        } else {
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
        expect_pet_draft(app, "Pet focus regression", "dismissal retained unsent draft").await?;
        wait_value(app, "window.__VOICE_SMOKE__.sent ?? []", json!([]), "dismissal did not send").await?;
    }
    // Repeat from the foreground AIChat WebView after the editor round trip.
    present(app, true).await?;
    evaluate(app, "main", "chatInput.focus(); true").await?;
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

async fn check_pet_refresh_keys(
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

async fn exercise_remote_pet(app: &AppHandle) -> Result<(), String> {
    let mut press = bind(app, true, "hidden-main-pet-owner").await?;
    press.confirm().await?;
    if evaluate(app, "pet", "document.hasFocus() && document.activeElement.id === 'draft'").await? != true {
        return Err("The pet editor did not take keyboard focus on hold".into());
    }
    deliver(
        app,
        &mut press,
        "桌宠隐藏窗口输入",
        true,
        "hidden-pet-edit-ack",
    )
    .await?;
    expect_pet(app, "桌宠隐藏窗口输入", "hidden-pet-dom-value").await?;
    deliver(
        app,
        &mut press,
        "；同次按键",
        true,
        "same-press-pet-repeat",
    )
    .await?;
    expect_pet(
        app,
        "桌宠隐藏窗口输入；同次按键",
        "same-press-pet-repeat-value",
    )
    .await?;
    drop(press);
    if media(app).await?["requests"] != 0 {
        return Err("Synthetic remote press unexpectedly opened pet media".into());
    }
    Ok(())
}

async fn exercise(
    app: AppHandle,
    main_acknowledgement: MainAcknowledgementGate,
    pet_only: bool,
    pet_visibility_only: bool,
) -> Result<(), String> {
    wait_value(
        &app,
        "window.__VOICE_SMOKE__?.ready === true",
        json!(true),
        "main ready",
    )
    .await?;
    let entry = ui(&app, |app, core| {
        let entry = main_window::current_entry_url(core);
        let generation = core
            .page_connection
            .lock()
            .unwrap()
            .begin(&entry, false)
            .ok_or("Missing entry attempt")?;
        let url = entry.parse().map_err(|e: url::ParseError| e.to_string())?;
        if !core
            .page_connection
            .lock()
            .unwrap()
            .document_ready(generation, &url)
        {
            return Err("Cannot mark trusted fixture ready".into());
        }
        core.update_settings(|settings| settings.pet_visible = true);
        main_window::show_main_window(app, core);
        pet_host::ensure_pet_window_on_ui(
            app,
            core,
            pet_host::PetPresentation::NonActivating,
            Some(core.profile_dir.join("pet-webview")),
        );
        Ok(entry)
    })
    .await?;
    present(&app, true).await?;
    for (visible, label) in [
        (false, "home-to-pet"),
        (true, "home-to-main"),
        (false, "home-to-pet-repeat"),
        (true, "home-to-main-repeat"),
    ] {
        ui(&app, |app, _| {
            main_window::toggle_remote_home(app);
            Ok(())
        })
        .await?;
        wait_window(&app, visible, label).await?;
    }
    evaluate(
        &app,
        "pet",
        format!("{}\ntrue", include_str!("voice_arbitration_smoke_pet.js")),
    )
    .await?;
    ui(&app, move |app, _| {
        app.get_webview_window("main")
            .ok_or("Missing main")?
            .navigate(entry.parse().map_err(|e: url::ParseError| e.to_string())?)
            .map_err(|e| e.to_string())
    })
    .await?;
    wait_value(
        &app,
        "window.__VOICE_SMOKE__?.ready === true",
        json!(true),
        "trusted main ready",
    )
    .await?;
    wait_pet_document(&app).await?;
    wait_media(
        &app,
        json!({"requests":0,"errors":[]}),
        "real bundled pet ready",
    )
    .await?;
    let tap_close_hold = std::env::args().any(|arg| arg == "--tap-close-hold");
    if tap_close_hold || std::env::args().any(|arg| arg == "--pet-keyboard-focus") {
        check_pet_keyboard_focus(&app, tap_close_hold).await?;
        println!("voice-arbitration-smoke: OK (external editor to pet WebView2 keyboard focus)");
        return Ok(());
    }
    let exercise_narration_keys = std::env::args().any(|arg| arg == "--narration-keys");
    let present_voice_reply = exercise_narration_keys || std::env::args().any(|arg| arg == "--main-pet-reply");
    if present_voice_reply || std::env::args().any(|arg| arg == "--hold-auto-send") {
        collapse_pet_composer(&app, "collapsed before the main composer hold").await?;
        present(&app, true).await?;
        evaluate(&app, "main", r#"(() => {
            window.chatSubmissions = [];
            const button = document.createElement('button');
            button.id = 'chatSendBtn';
            button.type = 'button';
            button.textContent = '发送';
            button.onclick = () => window.chatSubmissions.push(chatInput.value);
            chatInput.after(button);
            chatInput.focus();
            return true;
        })()"#).await?;
        let mut main = bind(&app, false, "hold-in-active-main").await?;
        main.confirm().await?;
        let held_panel = evaluate(&app, "pet", r#"(() => {
            const panel = document.getElementById('panel'), draft = document.getElementById('draft');
            const bounds = draft.getBoundingClientRect();
            return !panel.hidden && bounds.width > 0 && bounds.height > 0 && !document.hasFocus();
        })()"#).await?;
        if held_panel != true {
            return Err("The held voice key must show the pet input before a main-window transcript, while leaving keyboard focus in AIChat".into());
        }
        expect_main(&app, "", "foreground-main-keeps-empty-focused-draft-during-hold").await?;
        deliver(&app, &mut main, "手动发送", true, "main-draft-by-default").await?;
        drop(main);
        expect_main(&app, "手动发送", "manual-main-draft").await?;
        wait_value(&app, "window.chatSubmissions", json!([]), "default-keeps-draft").await?;
        evaluate(&app, "main", "chatInput.value = ''; chatInput.focus(); true").await?;

        if present_voice_reply {
            let script = crate::bridge::build_main_window_init_script("win32", "");
            app.get_webview_window("main").ok_or("Missing main window")?.eval(script)
                .map_err(|error| error.to_string())?;
            evaluate(&app, "main", "window.__VOICE_SMOKE__.enableVoicePresentation(); true").await?;
            let deadline = Instant::now() + Duration::from_secs(4);
            while app.state::<Arc<AppCore>>().pet.snapshot()["petReplyPresentationVersion"] != 1 {
                if Instant::now() >= deadline { return Err("Main page did not negotiate pet presentation".into()); }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            if app.state::<Arc<AppCore>>().pet.snapshot()["messages"][0]["text"] != "😀�" {
                return Err("A clipped emoji prevented the pet from receiving the conversation preview".into());
            }
        }
        app.state::<Arc<AppCore>>().remote_voice.set_auto_send_after_hold(true)?;
        let mut main = bind(&app, false, "auto-send-active-main").await?;
        main.confirm().await?;
        deliver(&app, &mut main, "发送到主窗口", false, "auto-send-main").await?;
        drop(main);
        if present_voice_reply {
            wait_value(&app, "window.__VOICE_SMOKE__.sent", json!(["发送到主窗口"]), "pet-sent-main-draft-once").await?;
            wait_value(&app, "window.chatSubmissions", json!([]), "main-click-not-replayed").await?;
            wait_value(&app, "document.hasFocus() && document.activeElement === chatInput", json!(true), "main-kept-focus").await?;
            let deadline = Instant::now() + Duration::from_secs(4);
            while evaluate(&app, "pet", "document.getElementById('handoff-prompt').textContent").await? != "你：发送到主窗口" {
                if Instant::now() >= deadline { return Err("Missing spoken prompt during thinking".into()); }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            if exercise_narration_keys {
                narration_keys::check(&app).await?;
                println!("voice-arbitration-smoke: OK (foreground AIChat and pet narration keys, external editor passthrough)");
                return Ok(());
            }
            evaluate(&app, "main", "window.__VOICE_SMOKE__.finishVoiceReply(); true").await?;
            let deadline = Instant::now() + Duration::from_secs(4);
            while evaluate(&app, "pet", "document.getElementById('thinking').hidden && document.getElementById('reply').textContent.includes('已回答')").await? != true {
                if Instant::now() >= deadline { return Err("The pet did not finish the spoken turn".into()); }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            println!("voice-arbitration-smoke: OK (foreground voice hold shows the question and settled pet reply)");
            return Ok(());
        }
        wait_value(&app, "window.chatSubmissions", json!(["发送到主窗口"]), "main-sent-once").await?;

        present(&app, false).await?;
        let mut pet = bind(&app, true, "auto-send-focused-pet").await?;
        pet.confirm().await?;
        deliver(&app, &mut pet, "发送到桌宠", true, "auto-send-pet").await?;
        drop(pet);
        wait_value(&app, "window.__VOICE_SMOKE__.sent", json!(["发送到桌宠"]), "pet-sent-once").await?;
        println!("voice-arbitration-smoke: OK (hold keeps draft by default and auto-sends to its bound editor)");
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--iframe-pet-input") {
        present(&app, true).await?;
        evaluate(&app, "main", "window.__VOICE_SMOKE__.openTool(); true").await?;
        wait_value(&app, "window.__VOICE_SMOKE__.toolReady", json!(true), "iframe published").await?;
        let tool_view = "window.__VOICE_SMOKE__?.toolView?.()";
        let before = main_value(&app, tool_view).await?;
        if before["mounted"] != true
            || !before["scrollY"].as_f64().is_some_and(|offset| offset > 0.0)
            || before["answer"] != "Unsaved worksheet answer"
        {
            return Err(format!("Iframe fixture is not ready: {before}"));
        }
        evaluate(&app, "pet", "window.focusBeforeRemote = document.activeElement; true").await?;
        let mut press = bind(&app, true, "foreground-iframe-pet-owner").await?;
        press.confirm().await?;
        if evaluate(&app, "pet", "document.activeElement === window.focusBeforeRemote").await? != true {
            return Err("Background microphone press moved the pet's DOM focus".into());
        }
        wait_value(
            &app, tool_view, before.clone(), "iframe and main documents during microphone focus",
        ).await?;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_BROWSER_REFRESH, VK_F5, VK_SHIFT};
        for (index, key) in [VK_F5, VK_BROWSER_REFRESH].into_iter().enumerate() {
            post_webview_key(&app, "main", key).await?;
            post_webview_key(&app, "main", VK_SHIFT).await?;
            wait_value(&app, "window.__VOICE_SMOKE__?.toolShiftKeys", json!(index + 1), "trusted key reached the same iframe").await?;
            wait_value(&app, tool_view, before.clone(), "foreground iframe retained after refresh key").await?;
        }
        deliver(&app, &mut press, "Hello", true, "iframe-pet-edit").await?;
        expect_pet(&app, "Hello", "iframe-pet-panel-and-draft").await?;
        wait_value(&app, "chatInput.value", json!(""), "iframe shared editor untouched").await?;
        let after = wait_value(
            &app, tool_view, before, "iframe and main documents after dictation",
        ).await?;
        println!("{}", json!({"case":"iframe-state-after-pet-focus","view":after}));
        drop(press);
        check_pet_refresh_keys(&app, tool_view, after).await?;
        println!("voice-arbitration-smoke: OK (iframe and pet drafts retained across WebView2 refresh keys)");
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--remote-pet-only") {
        present(&app, false).await?;
        exercise_remote_pet(&app).await?;
        let mut press = bind(&app, true, "pet-owner-before-main-restore").await?;
        press.confirm().await?;
        present(&app, true).await?;
        deliver(&app, &mut press, "迟到的结果", false, "discard-stale-pet-result").await?;
        expect_pet_draft(&app, "桌宠隐藏窗口输入；同次按键", "stale-result-keeps-pet-draft").await?;
        println!("voice-arbitration-smoke: OK (real WebView2 remote pet editor)");
        return Ok(());
    }
    if pet_visibility_only {
        check_webview_double_back(&app).await?;
        println!(
            "voice-arbitration-smoke: OK (real Windows WebView2 pet visibility and double Back)"
        );
        return Ok(());
    }
    if pet_only {
        exercise_pet_dictation(&app).await?;
    } else {
        ui(&app, |app, _| {
            let focus = WindowBuilder::new(app, "voice-smoke-focus")
                .title("Voice smoke separate focus window")
                .inner_size(320.0, 200.0)
                .visible(true)
                .focused(true)
                .build()
                .map_err(|e| e.to_string())?;
            focus.set_focus().map_err(|e| e.to_string())
        })
        .await?;
        tokio::time::sleep(Duration::from_millis(250)).await;
        let state = window_state(&app).await?;
        if state["focused"] != false
            || state["visible"] != true
            || state["owner"]["foreground"] != false
        {
            return Err(format!("Expected visible background main window: {state}"));
        }
        let mut press = bind(&app, true, "visible-background-main-routes-to-pet").await?;
        press.confirm().await?;
        deliver(&app, &mut press, "Pet mode transcript", true, "background-pet-delivery").await?;
        expect_pet(&app, "Pet mode transcript", "background-pet-composer").await?;
        wait_value(&app, "chatInput.value", json!(""), "background-main-draft").await?;
        let after_pet = window_state(&app).await?;
        if after_pet["focused"] != false || after_pet["visible"] != true {
            return Err(format!(
                "Pet voice delivery unexpectedly activated the background main window: {after_pet}"
            ));
        }
        drop(press);
        let _ = evaluate(&app, "pet", "(() => { const draft = document.getElementById('draft'); draft.value = ''; draft.dispatchEvent(new Event('input', {bubbles:true})); })()").await?;
        present(&app, true).await?;
        let fg_state = window_state(&app).await?;
        if fg_state["focused"] != true || fg_state["owner"]["foreground"] != true {
            return Err(format!("Expected foreground main window after returning: {fg_state}"));
        }
        let mut press = bind(&app, false, "return-to-foreground-main").await?;
        press.confirm().await?;
        deliver(
            &app,
            &mut press,
            "主窗口显示😀",
            true,
            "visible-main-insert-and-readonly-ack",
        )
        .await?;
        expect_main(&app, "主窗口显示😀", "visible-main-dom-value").await?;
        drop(press);
        let mut press = bind(&app, false, "repeat-main-press").await?;
        press.confirm().await?;
        deliver(&app, &mut press, "；第二次", true, "repeat-main-delivery").await?;
        expect_main(&app, "主窗口显示😀；第二次", "repeat-main-preserved").await?;
        drop(press);
        let mut press = bind(&app, false, "focus-change-invalidates-main-owner").await?;
        press.confirm().await?;
        ui(&app, |app, _| {
            app.get_window("voice-smoke-focus")
                .ok_or("Missing focus window")?
                .set_focus()
                .map_err(|e| e.to_string())
        })
        .await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        deliver(
            &app,
            &mut press,
            "；焦点仍归主窗口",
            false,
            "focus-change-cannot-deliver-elsewhere",
        )
        .await?;
        if main_value(&app, "chatInput.value").await? != "主窗口显示😀；第二次" {
            return Err("Focus-only change unexpectedly edited the main composer".into());
        }
        drop(press);
        present(&app, true).await?;
        let mut press = bind(&app, false, "main-ack-waiting").await?;
        press.confirm().await?;
        let (gate, acknowledged) = AcknowledgementGate::new();
        *main_acknowledgement.lock().unwrap() = Some(gate.clone());
        let mut press = press;
        let pending =
            tauri::async_runtime::spawn(async move { press.deliver("；ACK期间隐藏").await });
        tokio::time::timeout(Duration::from_secs(3), acknowledged)
            .await
            .map_err(|_| "Main production ACK did not arrive".to_string())?
            .map_err(|e| e.to_string())?;
        wait_value(
            &app,
            "chatInput.value",
            json!("主窗口显示😀；第二次；ACK期间隐藏"),
            "main DOM edit before cancelled ACK",
        )
        .await?;
        present(&app, false).await?;
        if tokio::time::timeout(Duration::from_secs(3), pending)
            .await
            .map_err(|_| "Main ACK cancellation timed out".to_string())?
            .map_err(|e| e.to_string())??
        {
            return Err("Main delivery outlived a presentation change".into());
        }
        expect_pet_draft(&app, "", "late-main-edit-not-moved-to-pet").await?;
        gate.release();
        main_acknowledgement.lock().unwrap().take();
        present(&app, true).await?;
        main_value(&app, "chatInput.value = '主窗口显示😀；第二次'").await?;
        present(&app, false).await?;
        let mut press = bind(&app, true, "pet-ack-waiting").await?;
        press.confirm().await?;
        let (gate, acknowledged) = AcknowledgementGate::new();
        press.hold_pet_acknowledgement(gate.clone())?;
        let mut press = press;
        let pending =
            tauri::async_runtime::spawn(async move { press.deliver("桌宠ACK期间显示").await });
        tokio::time::timeout(Duration::from_secs(3), acknowledged)
            .await
            .map_err(|_| "Pet production ACK did not arrive".to_string())?
            .map_err(|e| e.to_string())?;
        expect_pet_draft(&app, "桌宠ACK期间显示", "pet DOM edit before cancelled ACK").await?;
        present(&app, true).await?;
        if tokio::time::timeout(Duration::from_secs(3), pending)
            .await
            .map_err(|_| "Pet ACK cancellation timed out".to_string())?
            .map_err(|e| e.to_string())??
        {
            return Err("Pet delivery outlived a presentation change".into());
        }
        expect_pet_draft(&app, "桌宠ACK期间显示", "late-pet-edit-not-moved-to-main").await?;
        expect_main(
            &app,
            "主窗口显示😀；第二次",
            "late-pet-edit-not-inserted-into-main",
        )
        .await?;
        gate.release();
        let mut press = bind(&app, false, "fresh-main-after-ack-race").await?;
        press.confirm().await?;
        deliver(
            &app,
            &mut press,
            "；已取消ACK竞态",
            true,
            "fresh-main-after-ack-race-delivery",
        )
        .await?;
        expect_main(
            &app,
            "主窗口显示😀；第二次；已取消ACK竞态",
            "fresh-main-after-ack-race-value",
        )
        .await?;
        drop(press);

        present(&app, false).await?;
        check_temporary_pet_back(&app).await?;
        exercise_remote_pet(&app).await?;

        let mut press = bind(&app, true, "hidden-to-visible-stale-owner").await?;
        press.confirm().await?;
        present(&app, true).await?;
        deliver(
            &app,
            &mut press,
            "隐藏旧结果",
            false,
            "late-pet-result-rejected",
        )
        .await?;
        expect_pet(
            &app,
            "桌宠隐藏窗口输入；同次按键",
            "late-pet-result-not-inserted",
        )
        .await?;
        drop(press);
        let mut press = bind(&app, false, "visible-to-hidden-stale-owner").await?;
        press.confirm().await?;
        present(&app, false).await?;
        deliver(
            &app,
            &mut press,
            "主窗口旧结果",
            false,
            "late-main-result-rejected",
        )
        .await?;
        if main_value(&app, "chatInput.value").await? != "主窗口显示😀；第二次；已取消ACK竞态"
        {
            return Err("Late main result changed the main draft".into());
        }
        drop(press);
        if report(&app).await?["hide"].as_u64().unwrap_or(0) < 1 {
            return Err("Hide did not stop legacy page media".into());
        }

        ui(&app, |app, _| {
            app.get_webview_window("main")
                .ok_or("Missing main")?
                .minimize()
                .map_err(|e| e.to_string())
        })
        .await?;
        wait_window(&app, false, "native-minimize-assigns-pet").await?;
        let mut press = bind(&app, true, "minimized-main-pet-owner").await?;
        press.confirm().await?;
        deliver(&app, &mut press, "；最小化", true, "minimized-pet-delivery").await?;
        expect_pet(
            &app,
            "桌宠隐藏窗口输入；同次按键；最小化",
            "minimized-pet-value",
        )
        .await?;
        drop(press);
        present(&app, true).await?;
        let mut press = bind(&app, false, "restored-main-owner").await?;
        press.confirm().await?;
        deliver(&app, &mut press, "；已恢复", true, "restored-main-delivery").await?;
        expect_main(
            &app,
            "主窗口显示😀；第二次；已取消ACK竞态；已恢复",
            "restored-main-value",
        )
        .await?;
        drop(press);

        for round in 0..3 {
            present(&app, false).await?;
            let mut press = bind(&app, true, "switch-round-pet").await?;
            press.confirm().await?;
            deliver(
                &app,
                &mut press,
                &format!("；切换{round}"),
                true,
                "switch-round-pet-delivery",
            )
            .await?;
            drop(press);
            present(&app, true).await?;
            let mut press = bind(&app, false, "switch-round-main").await?;
            press.confirm().await?;
            deliver(
                &app,
                &mut press,
                &format!("；切换{round}"),
                true,
                "switch-round-main-delivery",
            )
            .await?;
            drop(press);
        }
        expect_main(
            &app,
            "主窗口显示😀；第二次；已取消ACK竞态；已恢复；切换0；切换1；切换2",
            "repeated-switch-main",
        )
        .await?;
        expect_pet(
            &app,
            "桌宠隐藏窗口输入；同次按键；最小化；切换0；切换1；切换2",
            "repeated-switch-pet",
        )
        .await?;

        exercise_pet_dictation(&app).await?;
    }
    if report(&app).await?["errors"] != json!([]) {
        return Err(format!("Fixture page errors: {}", report(&app).await?));
    }
    if media(&app).await?["errors"] != json!([]) {
        return Err(format!("Fixture pet errors: {}", media(&app).await?));
    }
    check_webview_double_back(&app).await?;
    println!("voice-arbitration-smoke: OK (real Windows WebView2 main/pet DOM, negotiated audio lifecycle)");
    Ok(())
}

async fn check_webview_double_back(app: &AppHandle) -> Result<(), String> {
    check_temporary_pet_back(app).await?;
    present(app, false).await?;
    let (context, pet_visible) = ui(app, |app, core| {
        let pet = app.get_webview_window("pet").ok_or("Missing pet")?;
        pet.eval(
            "window.__VOICE_SMOKE_BACKS__ = 0; window.addEventListener('aichat:remote-back', () => window.__VOICE_SMOKE_BACKS__++);",
        )
        .map_err(|e| e.to_string())?;
        pet_host::ensure_pet_window_on_ui(
            app,
            core,
            pet_host::PetPresentation::NonActivating,
            None,
        );
        Ok((
            core.pet.snapshot()["context"].clone(),
            core.settings().pet_visible,
        ))
    })
    .await?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = evaluate(
            app,
            "pet",
            r#"(() => {
                const panel = document.getElementById('panel');
                if (panel && panel.hidden === false) document.getElementById('collapse').click();
                return {panel:panel?.hidden ?? null, backs:window.__VOICE_SMOKE_BACKS__,
                    url:location.href, ready:document.readyState, title:document.title,
                    body:document.body?.innerText.slice(0, 120), init:window.__VOICE_SMOKE_INIT__};
            })()"#,
        )
        .await?;
        if state["panel"] == true && state["backs"] == 0 {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Double Back fixture could not collapse the pet: {state}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    open_pet_composer(app).await?;
    let draft = "双击返回保留的桌宠草稿";
    evaluate(
        app,
        "pet",
        format!(
            "(() => {{const draft = document.getElementById('draft'); draft.value = {}; draft.dispatchEvent(new Event('input', {{bubbles:true}})); return draft.value; }})()",
            json!(draft)
        ),
    )
    .await?;
    let first = Instant::now();
    ui(app, move |app, _| {
        let handle = app.clone();
        // Deliver the second physical timestamp before the first renderer IPC.
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let callback_handle = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                let _ = pet_host::route_remote_back(
                    &callback_handle,
                    first + Duration::from_millis(100),
                );
            });
        });
        pet_host::route_remote_back(app, first)?;
        Ok(())
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    expect_pet_draft(app, "", "single-back-cleared-pet-draft").await?;
    if evaluate(app, "pet", "document.getElementById('panel').hidden").await? != true {
        return Err("Double Back while editing did not collapse the empty composer".into());
    }
    let visible = ui(app, |app, core| {
        Ok(json!({
            "visible": app.get_webview_window("pet").ok_or("Missing pet")?
                .is_visible().map_err(|e| e.to_string())?,
            "expanded": core.pet.snapshot()["expanded"].as_bool(),
        }))
    })
    .await?;
    if visible["visible"] != true || visible["expanded"] != false {
        return Err(format!(
            "Double Back while editing changed window visibility before the panel was ready: {visible}"
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let collapsed = ui(app, |_, core| {
            Ok(core.pet.snapshot()["expanded"].as_bool() == Some(false))
        })
        .await?;
        if collapsed {
            break;
        }
        if Instant::now() >= deadline {
            return Err("Double Back fixture did not publish its collapsed panel".into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let backs = evaluate(app, "pet", "window.__VOICE_SMOKE_BACKS__").await?;
    if backs != 2 {
        return Err(format!(
            "The two editing Backs did not reach the renderer: {backs}"
        ));
    }
    let main_draft = main_value(app, "chatInput.value").await?;

    let hidden = ui(app, |app, core| {
        let first = Instant::now();
        if pet_host::route_remote_back(app, first)? != PetBackDisposition::PendingDouble {
            return Err("The first collapsed Back escaped the pet".into());
        }
        if pet_host::route_remote_back(app, first + Duration::from_millis(100))?
            != PetBackDisposition::Handled
        {
            return Err("The second collapsed Back escaped the pet".into());
        }
        Ok(json!({
            "visible": app.get_webview_window("pet").ok_or("Missing pet")?
                .is_visible().map_err(|e| e.to_string())?,
            "temporary": core.pet_visibility.temporarily_hidden(),
            "enabled": core.settings().pet_visible,
            "context": core.pet.snapshot()["context"].clone(),
        }))
    })
    .await?;
    if hidden["visible"] != false || hidden["temporary"] != true {
        return Err(format!(
            "Double Back did not hide the collapsed pet: {hidden}"
        ));
    }
    if hidden["enabled"] != pet_visible || hidden["context"] != context {
        return Err(format!(
            "Double Back changed the pet preference or context: {hidden}"
        ));
    }
    expect_pet_draft(app, "", "double-back-keeps-cleared-pet-draft").await?;
    let backs = evaluate(app, "pet", "window.__VOICE_SMOKE_BACKS__").await?;
    if backs != 2 {
        return Err(format!("A collapsed Back reached the renderer: {backs}"));
    }
    if main_value(app, "chatInput.value").await? != main_draft {
        return Err("A collapsed Back unexpectedly cleared the main composer".into());
    }

    tokio::time::sleep(Duration::from_millis(150)).await;
    let first = Instant::now();
    let revealed = ui(app, move |app, core| {
        if pet_host::route_remote_back(app, first)? != PetBackDisposition::PendingDouble {
            return Err("The first hidden Back escaped to another editor".into());
        }
        if pet_host::route_remote_back(app, first + Duration::from_millis(100))?
            != PetBackDisposition::Handled
        {
            return Err("The second hidden Back escaped to another editor".into());
        }
        let main = app.get_webview_window("main").ok_or("Missing main")?;
        Ok(json!({
            "visible": app.get_webview_window("pet").ok_or("Missing pet")?
                .is_visible().map_err(|e| e.to_string())?,
            "mainVisible": main.is_visible().map_err(|e| e.to_string())?,
            "temporary": core.pet_visibility.temporarily_hidden(),
            "enabled": core.settings().pet_visible,
            "context": core.pet.snapshot()["context"].clone(),
        }))
    })
    .await?;
    if revealed["visible"] != true || revealed["temporary"] != false {
        return Err(format!("Double Back did not reveal the pet: {revealed}"));
    }
    if revealed["mainVisible"] != false
        || revealed["enabled"] != pet_visible
        || revealed["context"] != context
    {
        return Err(format!(
            "Double Back changed unrelated desktop state: {revealed}"
        ));
    }
    expect_pet_draft(app, "", "double-back-reveal-keeps-cleared-pet-draft").await?;
    let backs = evaluate(app, "pet", "window.__VOICE_SMOKE_BACKS__").await?;
    if backs != 2 {
        return Err(format!(
            "The reveal Backs must not reach the hidden renderer: {backs}"
        ));
    }
    println!(
        "{}",
        json!({"case":"real-webview-double-back-hide-and-reveal","draft":draft,"state":revealed})
    );
    Ok(())
}

pub fn run_voice_arbitration_smoke(
    profile: PathBuf,
    pet_only: bool,
    pet_visibility_only: bool,
) -> i32 {
    let result = (|| -> Result<i32, String> {
        let _profile = Profile(profile.clone());
        fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
        let fixture = Fixture::new()?;
        let core = core(&profile, &fixture)?;
        let exit = Arc::new(std::sync::atomic::AtomicI32::new(1));
        let setup_core = Arc::clone(&core);
        let exit_setup = Arc::clone(&exit);
        let main_acknowledgement: MainAcknowledgementGate = Arc::new(Mutex::new(None));
        let delivery_acknowledgement = Arc::clone(&main_acknowledgement);
        let mut context = tauri::generate_context!();
        let config = context.config_mut();
        config.build.dev_url = None;
        config.build.frontend_dist = Some(tauri::utils::config::FrontendDist::Directory(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../dist"),
        ));
        // The main fixture is an explicit External WebView. Keep App URLs on
        // the bundled frontend so the real pet page and origin checks run.
        config.app.security.csp = None;
        let app = tauri::Builder::default()
            .manage(core)
            .setup(move |app| {
                let handle = app.handle().clone();
                let entry: url::Url = setup_core
                    .entry_url
                    .lock()
                    .unwrap()
                    .parse()
                    .map_err(|e: url::ParseError| e.to_string())?;
                let pet_app = handle.clone();
                let tap_app = handle.clone();
                setup_core.remote_voice.set_single_tap(move || pet_host::prepare_pet_single_tap(&tap_app));
                setup_core
                    .remote_voice
                    .set_recording_focus(move || pet_host::focus_pet_for_remote_voice(&pet_app));
                let composer_app = handle.clone();
                setup_core.remote_voice.set_composer_focus(move |revision, hold_started| {
                    super::remote_voice_host::prepare_main_composer(&composer_app, revision, hold_started)
                });
                let delivery_app = handle.clone();
                setup_core
                    .remote_voice
                    .set_composer_delivery(move |generation, revision, text, auto_send| {
                        let delivery = super::remote_voice_host::deliver_main_composer(
                            &delivery_app,
                            generation,
                            revision,
                            text,
                            auto_send,
                        );
                        let gate = delivery_acknowledgement.lock().unwrap().clone();
                        match (delivery, gate) {
                            (Ok(Some(acknowledgement)), Some(gate)) => {
                                Ok(Some(gate.hold(acknowledgement)))
                            }
                            (delivery, _) => delivery,
                        }
                    });
                let page_core = Arc::clone(&setup_core);
                let main =
                    WebviewWindowBuilder::new(&handle, "main", WebviewUrl::External(entry.clone()))
                        .title("Isolated Windows voice arbitration")
                        .inner_size(900.0, 700.0)
                        .visible(false)
                        .focused(false)
                        .incognito(true)
                        .data_directory(profile.join("main-webview"))
                        .background_throttling(
                            tauri::utils::config::BackgroundThrottlingPolicy::Disabled,
                        )
                        .initialization_script(main_window::HOME_TEXT_GUARD)
                        .on_page_load(move |window, payload| {
                            if payload.event() == PageLoadEvent::Started {
                                main_window::handle_main_page_load(
                                    payload.event(),
                                    &page_core.terminals,
                                    &page_core.pet,
                                );
                                if let Some(identity) = page_core.pet_audio.reset_page() {
                                    pet_audio_host::notify_pet_audio_stopped(
                                        window.app_handle(),
                                        identity,
                                        "fixture navigation",
                                        false,
                                    );
                                }
                            }
                        })
                        .build()
                        .map_err(|e| e.to_string())?;
                super::startup::install_remote_accelerator_guard(&main);
                main_window::observe_main_minimize(&main)?;
                let close_app = handle.clone();
                let close_core = Arc::clone(&setup_core);
                main.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        main_window::hide_main_window(&close_app, &close_core);
                    }
                });
                let test_app = handle.clone();
                let test_acknowledgement = Arc::clone(&main_acknowledgement);
                tauri::async_runtime::spawn(async move {
                    let code = match exercise(
                        test_app.clone(),
                        test_acknowledgement,
                        pet_only,
                        pet_visibility_only,
                    )
                    .await
                    {
                        Ok(()) => 0,
                        Err(error) => {
                            eprintln!("voice-arbitration-smoke: FAILED: {error}");
                            1
                        }
                    };
                    exit_setup.store(code, std::sync::atomic::Ordering::Relaxed);
                    test_app.exit(code);
                });
                Ok(())
            })
            .invoke_handler(tauri::generate_handler![
                pet_host::desktop_publish_pet_state,
                pet_host::desktop_remote_voice_handoff,
                pet_host::desktop_pet_result,
                pet_audio_host::desktop_pet_audio,
                pet_audio_host::desktop_pet_audio_event,
                pet_host::desktop_pet_action,
            ])
            .build(context)
            .map_err(|e| e.to_string())?;
        let returned = app.run_return(|_, _| {});
        let code = exit.load(std::sync::atomic::Ordering::Relaxed);
        Ok(if code == 0 { returned } else { code })
    })();
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("voice-arbitration-smoke: FAILED: {error}");
            1
        }
    }
}
