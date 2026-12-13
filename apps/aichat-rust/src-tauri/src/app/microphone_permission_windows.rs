//! One-shot WebView2 decisions for trusted top-level desktop documents.
use super::{main_window, state::AppCore};
use crate::security;
use std::{cell::Cell, rc::Rc, sync::Arc};
use tauri::{AppHandle, Manager, WebviewWindow};
use url::Url;
use webview2_com::{
    take_pwstr, FrameCreatedEventHandler, FramePermissionRequestedEventHandler,
    GetNonDefaultPermissionSettingsCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    PermissionRequestedEventHandler,
};
use windows::core::{Interface, Result, PWSTR};
fn read_uri(read: impl FnOnce(*mut PWSTR) -> Result<()>) -> Option<Url> {
    let mut raw = PWSTR::null();
    let result = read(&mut raw);
    let text = take_pwstr(raw);
    result.ok()?;
    Url::parse(&text).ok()
}

fn trusted_owner(
    label: &str,
    page: &Url,
    request: &Url,
    dev: Option<&str>,
    shell: Option<&Url>,
) -> bool {
    if security::has_credentials(page)
        || security::has_credentials(request)
        || !security::same_origin(page, request)
        || (request.path() != "/" && request.path() != page.path())
    {
        return false;
    }
    match label {
        "main" => [Some(security::ENTRY), dev]
            .into_iter()
            .flatten()
            .any(|entry| {
                Url::parse(entry).is_ok_and(|url| {
                    !security::has_credentials(&url) && security::same_origin_and_path(&url, page)
                })
            }),
        "pet" => {
            page.path() == "/pet.html"
                && security::trusted_internal_page(page.as_str(), "/pet.html")
                && shell.is_some_and(|s| security::same_origin(page, s))
        }
        "bumi-control" | "bumi-classroom" | "remote-voice" => {
            shell.is_some_and(|s| security::same_origin(page, s))
                && (super::bumi::trusted_page(label, page)
                    || super::bumi::simulator::trusted_page(label, page)
                    || super::remote_voice_host::trusted_voice_settings(label, page))
        }
        _ => false,
    }
}

// The asynchronous profile read must release the original event on every exit.
struct Deferral(ICoreWebView2Deferral);
impl Drop for Deferral {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Complete();
        }
    }
}
fn has_saved_decision(
    settings: &ICoreWebView2PermissionSettingCollectionView,
    origin: &Url,
    requested: COREWEBVIEW2_PERMISSION_KIND,
) -> Result<bool> {
    unsafe {
        let mut count = 0;
        settings.Count(&mut count)?;
        for index in 0..count {
            let setting = settings.GetValueAtIndex(index)?;
            let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
            setting.PermissionKind(&mut kind)?;
            if kind != requested {
                continue;
            }
            let mut state = COREWEBVIEW2_PERMISSION_STATE_DEFAULT;
            setting.PermissionState(&mut state)?;
            if state != COREWEBVIEW2_PERMISSION_STATE_DEFAULT
                && read_uri(|uri| setting.PermissionOrigin(uri))
                    .is_some_and(|saved| crate::security::same_origin(&saved, origin))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

// A direct frame receives its own and its descendants' permission events first.
// Leave their decisions with the browser and keep them out of the top-level handler.
unsafe fn watch_frame(frame: ICoreWebView2Frame) -> Result<()> {
    let frame = frame.cast::<ICoreWebView2Frame3>()?;
    let mut token = 0;
    frame.add_PermissionRequested(
        &FramePermissionRequestedEventHandler::create(Box::new(|_, args| {
            if let Some(args) = args {
                args.SetHandled(true)?;
            }
            Ok(())
        })),
        &mut token,
    )
}

fn show_main_prompt(app: &AppHandle, core: &AppCore) {
    if let Some(main) = app.get_webview_window("main") {
        if !main_window::main_window_is_foreground(&main) {
            main_window::show_main_window(app, core);
            if let Ok(hwnd) = main.hwnd() {
                main_window::activate_remote_window(hwnd.0);
            }
        }
    }
}

unsafe fn observe(view: ICoreWebView2, app: AppHandle, label: String) -> Result<()> {
    let mut token = 0;
    let covered = Rc::new(Cell::new(true));
    let children = covered.clone();
    let frame_monitor = view.cast::<ICoreWebView2_4>().and_then(|view| {
        view.add_FrameCreated(
            &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                if args
                    .and_then(|a| a.Frame().ok())
                    .is_none_or(|frame| watch_frame(frame).is_err())
                {
                    children.set(false);
                }
                Ok(())
            })),
            &mut token,
        )
    });
    covered.set(frame_monitor.is_ok());
    let profile = view
        .cast::<ICoreWebView2_13>()
        .and_then(|v| v.Profile())
        .and_then(|profile| profile.cast::<ICoreWebView2Profile4>())
        .ok();
    view.add_PermissionRequested(
        &PermissionRequestedEventHandler::create(Box::new(move |view, args| {
            let (Some(view), Some(args)) = (view, args) else {
                return Ok(());
            };
            let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
            args.PermissionKind(&mut kind)?;
            let mut state = COREWEBVIEW2_PERMISSION_STATE_DEFAULT;
            args.State(&mut state)?;
            if kind == COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION
                || state != COREWEBVIEW2_PERMISSION_STATE_DEFAULT
            {
                return Ok(());
            }
            let Some(origin) = read_uri(|uri| args.Uri(uri)) else {
                return Ok(());
            };
            let Some(page) = read_uri(|uri| view.Source(uri)) else {
                return Ok(());
            };
            let core = app.state::<Arc<AppCore>>();
            let shell = core.page_connection.lock().unwrap().shell_url.clone();
            if !trusted_owner(
                &label,
                &page,
                &origin,
                core.current_dev_url().as_deref(),
                shell.as_ref(),
            ) {
                return Ok(());
            }
            let lease = if label == "pet" && kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE {
                let Some(id) = core.pet_audio.microphone_permission_owner() else {
                    // Hangup can overtake the renderer's microphone request.
                    // Never reopen a prompt for the stale recording or change the profile.
                    if covered.get() {
                        if let Ok(scoped) =
                            args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()
                        {
                            scoped.SetSavesInProfile(false)?;
                            args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                        }
                    }
                    return Ok(());
                };
                Some(id)
            } else {
                None
            };
            // Older runtimes can still ask the user. Never fall back to an origin-wide grant.
            let (Some(profile), Ok(scoped)) = (
                &profile,
                args.cast::<ICoreWebView2PermissionRequestedEventArgs3>(),
            ) else {
                if label == "main" {
                    show_main_prompt(&app, &core);
                }
                return Ok(());
            };
            let app = app.clone();
            let label = label.clone();
            let covered = covered.clone();
            let deferral = Deferral(args.GetDeferral()?);
            profile.GetNonDefaultPermissionSettings(
                &GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(
                    move |status, settings| {
                        let _complete = deferral;
                        let core = app.state::<Arc<AppCore>>();
                        let shell = core.page_connection.lock().unwrap().shell_url.clone();
                        if read_uri(|uri| view.Source(uri)).as_ref() != Some(&page)
                            || !trusted_owner(
                                &label,
                                &page,
                                &origin,
                                core.current_dev_url().as_deref(),
                                shell.as_ref(),
                            )
                        {
                            return Ok(());
                        }
                        let saved = status
                            .ok()
                            .and(settings)
                            .and_then(|list| has_saved_decision(&list, &origin, kind).ok());
                        if saved == Some(true) {
                            return Ok(());
                        }
                        if saved.is_none() || !covered.get() {
                            if label == "main" {
                                show_main_prompt(&app, &core);
                            }
                            return Ok(());
                        }
                        // Keep this decision on this event. Other pages on the same host
                        // and later Windows/browser permission edits retain their own policy.
                        scoped.SetSavesInProfile(false)?;
                        let live = lease.is_none_or(|id| {
                            core.pet_audio.microphone_permission_owner().as_deref() == Some(&id)
                                && app.get_webview_window("pet").is_some_and(|pet| {
                                    super::pet_host::pet_is_active(&pet).unwrap_or(false)
                                })
                        });
                        args.SetState(if live {
                            COREWEBVIEW2_PERMISSION_STATE_ALLOW
                        } else {
                            COREWEBVIEW2_PERMISSION_STATE_DENY
                        })
                    },
                )),
            )
        })),
        &mut token,
    )
}

pub(super) fn install(window: &WebviewWindow) {
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let _ = window.with_webview(move |view| unsafe {
        if let Err(error) = view
            .controller()
            .CoreWebView2()
            .and_then(|view| observe(view, app, label))
        {
            eprintln!("Cannot observe WebView2 permission requests: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn robot_permissions_are_limited_to_the_current_app_shell_and_exact_document() {
        let shell = Url::parse("http://tauri.localhost/").unwrap();
        let allowed = |label, path: &str| {
            let page = shell.join(path).unwrap();
            trusted_owner(label, &page, &shell, None, Some(&shell))
        };
        assert!(allowed("bumi-control", "bumi-control.html"));
        assert!(allowed("bumi-classroom", "bumi-classroom.html"));
        assert!(allowed("remote-voice", "remote-voice.html"));
        assert!(!allowed("bumi-control", "bumi-classroom.html"));
        assert!(!allowed("bumi-control", "bumi-control.html?other"));
        assert!(!allowed("browser", "bumi-control.html"));
        let dev = Url::parse("http://127.0.0.1:1430/").unwrap();
        let page = dev.join("bumi-control.html").unwrap();
        assert_eq!(trusted_owner("bumi-control", &page, &dev, None, Some(&dev)), cfg!(debug_assertions));
        assert!(!trusted_owner("bumi-control", &page, &dev, None, Some(&shell)));
        assert!(!trusted_owner("bumi-control", &page, &shell, None, Some(&dev)));
    }

    #[test]
    fn permission_grant_requires_the_exact_trusted_document_and_its_requesting_origin() {
        let shell = Url::parse("http://127.0.0.1:1430/").unwrap();
        let check = |label, page, request| {
            trusted_owner(
                label,
                &Url::parse(page).unwrap(),
                &Url::parse(request).unwrap(),
                None,
                Some(&shell),
            )
        };
        assert!(check(
            "main",
            "https://keepwork.com/chat?dev=true",
            "https://keepwork.com/"
        ));
        assert!(check(
            "pet",
            "http://127.0.0.1:1430/pet.html",
            shell.as_str()
        ));
        assert!(!check(
            "pet",
            "http://127.0.0.1:1431/pet.html",
            "http://127.0.0.1:1431/"
        ));
        assert!(!check(
            "pet",
            "http://127.0.0.1:1430/tools/pet.html",
            shell.as_str()
        ));
        assert!(!check(
            "main",
            "https://keepwork.com/tools",
            "https://keepwork.com/"
        ));
        assert!(!check(
            "main",
            "https://keepwork.com/chat",
            "https://unrelated.example/"
        ));
        assert!(!check(
            "main",
            "https://keepwork.com/chat",
            "https://user@keepwork.com/"
        ));
        assert!(!check(
            "browser",
            "https://keepwork.com/chat",
            "https://keepwork.com/"
        ));
        assert!(!check(
            "main",
            "http://tauri.localhost/",
            "http://tauri.localhost/"
        ));
        assert!(!check(
            "main",
            "https://keepwork.com/chat",
            "https://keepwork.com/tools"
        ));
        let dev = "http://127.0.0.1:3000/AIChat.html";
        assert!(trusted_owner(
            "main",
            &Url::parse(dev).unwrap(),
            &Url::parse("http://127.0.0.1:3000/").unwrap(),
            Some(dev),
            Some(&shell)
        ));
    }
}
