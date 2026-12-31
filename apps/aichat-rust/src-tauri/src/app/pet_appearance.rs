//! Pet appearance changes from preferences and Bumi connection state.

use super::{broadcast_to_main, AppCore};
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(any(target_os = "macos", windows))]
pub(in crate::app) fn track_bumi_pet(
    app: &AppHandle,
    link: &crate::remote_voice::buttons::directions::BumiLink,
) {
    let pet = Arc::clone(&app.state::<Arc<AppCore>>().pet);
    pet.attach_bumi(link);
    refresh_bumi_pet(app);
    let app = app.clone();
    let link = link.clone();
    tauri::async_runtime::spawn(async move {
        if pet.wait_for_bumi_disconnect(&link).await {
            refresh_bumi_pet(&app);
        }
    });
}

#[cfg(any(target_os = "macos", windows))]
fn refresh_bumi_pet(app: &AppHandle) {
    // Resolve the latest appearance at delivery time, including rapid reconnects.
    let handle = app.clone();
    let _ = crate::app::main_window::run_on_window_thread(app, move || {
        let core = handle.state::<Arc<AppCore>>();
        broadcast_pet_appearance(&handle, &core.pet.snapshot());
    });
}

pub(super) fn set_pet_appearance(app: &AppHandle, appearance: &str) {
    let core = app.state::<Arc<AppCore>>();
    broadcast_pet_appearance(app, &core.pet.set_appearance(appearance));
}

fn broadcast_pet_appearance(app: &AppHandle, snapshot: &Value) {
    let _ = app.emit("aichat-desktop:pet-state", snapshot);
    broadcast_to_main(
        app,
        "pet-appearance",
        &snapshot["preferences"]["appearance"],
    );
}
