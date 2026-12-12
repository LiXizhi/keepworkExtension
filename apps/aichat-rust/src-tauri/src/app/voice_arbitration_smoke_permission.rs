//! Exercise the actual WebView2 permission UI with a temporary profile and a virtual microphone.
use super::*;
use webview2_com::Microsoft::Web::WebView2::Win32::*;

const REQUEST_AUDIO: &str = r#"
    window.micResult = 'pending';
    navigator.mediaDevices.getUserMedia({audio:true}).then(stream => {
        stream.getTracks().forEach(track => track.stop());
        window.micResult = 'allowed';
    }, error => window.micResult = error.name);
    true"#;

async fn set_fixture_permission(
    app: &AppHandle,
    state: COREWEBVIEW2_PERMISSION_STATE,
) -> Result<(), String> {
    use webview2_com::SetPermissionStateCompletedHandler;
    use windows::core::{Interface, HSTRING};
    let main = app.get_webview_window("main").ok_or("Missing main")?;
    let origin = HSTRING::from(
        main.url()
            .map_err(|error| error.to_string())?
            .origin()
            .ascii_serialization(),
    );
    let (done, result) = tokio::sync::oneshot::channel();
    main.with_webview(move |webview| {
        let started = (|| unsafe {
            let profile = webview
                .controller()
                .CoreWebView2()?
                .cast::<ICoreWebView2_13>()?
                .Profile()?
                .cast::<ICoreWebView2Profile4>()?;
            profile.SetPermissionState(
                COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
                &origin,
                state,
                &SetPermissionStateCompletedHandler::create(Box::new(move |status| {
                    let _ = done.send(status.map_err(|error| error.to_string()));
                    Ok(())
                })),
            )
        })();
        if let Err(error) = started {
            eprintln!("Cannot set fixture profile permission: {error}");
        }
    })
    .map_err(|error| error.to_string())?;
    tokio::time::timeout(Duration::from_secs(3), result)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?
}

async fn background_editor(app: &AppHandle) -> Result<(), String> {
    present(app, false).await?;
    ui(app, |app, _| {
        let editor = WindowBuilder::new(app, "permission-smoke-editor")
            .title("Isolated microphone foreground fixture")
            .inner_size(320.0, 200.0)
            .visible(true)
            .focused(true)
            .build()
            .map_err(|e| e.to_string())?;
        editor.set_focus().map_err(|e| e.to_string())
    })
    .await?;
    assert_hidden(app, "before requesting audio").await
}

async fn saved_microphone_count(app: &AppHandle) -> Result<u32, String> {
    use webview2_com::GetNonDefaultPermissionSettingsCompletedHandler;
    use windows::core::Interface;
    let (done, result) = tokio::sync::oneshot::channel();
    app.get_webview_window("main")
        .ok_or("Missing main")?
        .with_webview(move |webview| {
            let started = (|| unsafe {
                let profile = webview
                    .controller()
                    .CoreWebView2()?
                    .cast::<ICoreWebView2_13>()?
                    .Profile()?
                    .cast::<ICoreWebView2Profile4>()?;
                profile.GetNonDefaultPermissionSettings(
                    &GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(
                        move |status, settings| {
                            status?;
                            if let Some(settings) = settings {
                                let mut total = 0;
                                settings.Count(&mut total)?;
                                let mut microphone = 0;
                                for index in 0..total {
                                    let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
                                    settings.GetValueAtIndex(index)?.PermissionKind(&mut kind)?;
                                    if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE {
                                        microphone += 1;
                                    }
                                }
                                let _ = done.send(microphone);
                            }
                            Ok(())
                        },
                    )),
                )
            })();
            if let Err(error) = started {
                eprintln!("Cannot read isolated WebView2 profile: {error}");
            }
        })
        .map_err(|error| error.to_string())?;
    tokio::time::timeout(Duration::from_secs(3), result)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

async fn assert_hidden(app: &AppHandle, label: &str) -> Result<(), String> {
    let window = window_state(app).await?;
    if window["visible"] != false || window["focused"] != false {
        return Err(format!(
            "{label}: microphone request unexpectedly presented main: {window}"
        ));
    }
    Ok(())
}

pub(super) async fn exercise(app: &AppHandle) -> Result<(), String> {
    background_editor(app).await?;
    for (state, result, label) in [
        (
            COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
            "allowed",
            "fresh trusted microphone request",
        ),
        (
            COREWEBVIEW2_PERMISSION_STATE_DENY,
            "NotAllowedError",
            "saved microphone denial",
        ),
        (
            COREWEBVIEW2_PERMISSION_STATE_ALLOW,
            "allowed",
            "saved microphone approval",
        ),
    ] {
        set_fixture_permission(app, state).await?;
        evaluate(app, "main", REQUEST_AUDIO).await?;
        wait_value(app, "window.micResult", json!(result), label).await?;
        assert_hidden(app, label).await?;
        if state == COREWEBVIEW2_PERMISSION_STATE_DEFAULT && saved_microphone_count(app).await? != 0
        {
            return Err(
                "The one-shot trusted decision created a persistent microphone grant".into(),
            );
        }
        println!(
            "{}",
            json!({"case":label,"permission":result,"mainHidden":true})
        );
    }
    Ok(())
}

async fn verify_no_grant(
    app: &AppHandle,
    window: &'static str,
    result: &str,
    label: &str,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let current = evaluate(app, window, result).await?;
        if current == "allowed" {
            return Err(format!("{label} silently opened the microphone"));
        }
        if current == "NotAllowedError" || (current == "pending" && Instant::now() >= deadline) {
            println!("{}", json!({"case":label, "permission":current}));
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("{label}: {current}"));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

pub(super) async fn exercise_frame(app: &AppHandle) -> Result<(), String> {
    background_editor(app).await?;
    // This frame has the exact same origin as the trusted top-level fixture.
    // Its microphone request must keep the browser's own permission behavior.
    let script = format!(
        r#"
        const frame = document.createElement('iframe');
        frame.srcdoc = '<title>Embedded tool</title>';
        frame.onload = () => {{
            window.smokeFrame = frame.contentWindow;
            window.smokeFrame.eval({});
        }};
        document.body.append(frame);
        true"#,
        json!(REQUEST_AUDIO)
    );
    evaluate(app, "main", script).await?;
    verify_no_grant(
        app,
        "main",
        "window.smokeFrame?.micResult",
        "embedded frame lacks automatic microphone access",
    )
    .await?;
    assert_hidden(app, "iframe request").await
}

pub(super) async fn exercise_pet(app: &AppHandle) -> Result<(), String> {
    wait_pet_document(app).await?;
    ui(app, |app, core| {
        let pet = app.get_webview_window("pet").ok_or("Missing fixture pet")?;
        core.page_connection.lock().unwrap().shell_url = Some(
            pet.url()
                .map_err(|e| e.to_string())?
                .join("index.html")
                .map_err(|e| e.to_string())?,
        );
        Ok(())
    })
    .await?;
    background_editor(app).await?;
    click_dictation_button(app, "starting real pet microphone capture").await?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.acknowledgements > 0",
        json!(true),
        "leased pet delivers real virtual microphone PCM",
    )
    .await?;
    assert_hidden(app, "leased pet microphone").await?;
    click_dictation_button(app, "stopping real pet microphone capture").await?;
    wait_value(
        app,
        "window.__VOICE_SMOKE__.dictating === false",
        json!(true),
        "pet microphone stopped",
    )
    .await?;
    println!(
        "{}",
        json!({"case":"leased pet starts, delivers PCM and stops","acknowledgements":report(app).await?["acknowledgements"]})
    );
    evaluate(app, "pet", REQUEST_AUDIO).await?;
    verify_no_grant(
        app,
        "pet",
        "window.micResult",
        "pet with no active microphone lease",
    )
    .await
}
