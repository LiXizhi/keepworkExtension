//! Check the native Help menu against the shared menu model and its live updates.

use crate::app::{commands, host_menu, state::AppCore};
use serde_json::json;
use std::sync::Arc;
use tauri::AppHandle;

pub(super) fn check_native_help(app: &AppHandle, core: &Arc<AppCore>) -> Result<(), String> {
    for language in ["en", "zh-CN"] {
        host_menu::setup_mac_native_menu(app, core, language).map_err(|e| e.to_string())?;
        let menu = app.menu().ok_or("Missing application menu")?;
        let headings = menu.items().map_err(|e| e.to_string())?;
        let help = headings
            .last()
            .and_then(|item| item.as_submenu())
            .ok_or("Missing Help menu")?;
        let actual = help.items().map_err(|e| e.to_string())?;
        let context = commands::help_context(core);
        let payload = crate::menu::menu_payload("help", &context).unwrap();
        let expected = payload["items"].as_array().unwrap();
        if actual.len() != expected.len() {
            return Err("Native Help row count differs from Windows".into());
        }
        let label = if language == "en" { "labelEn" } else { "label" };
        for (index, (row, item)) in actual.iter().zip(expected).enumerate() {
            if item["type"] == "separator" && row.as_predefined_menuitem().is_some() {
                continue;
            }
            let native = row.as_menuitem().ok_or("Unexpected Help row type")?;
            if item["id"] != native.id().as_ref()
                || item[label] != native.text().map_err(|e| e.to_string())?
                || item["enabled"] != native.is_enabled().map_err(|e| e.to_string())?
            {
                return Err(format!(
                    "Native Help differs from Windows at {language} row {index}"
                ));
            }
        }
        // Exercise a live refresh without navigating the fixture's main window.
        let next = format!("{}#help-test", context.entry_url);
        *core.entry_url.lock().unwrap() = next.clone();
        host_menu::refresh_mac_help(app);
        let entry = help.get("menu-info:entry");
        *core.entry_url.lock().unwrap() = context.entry_url;
        host_menu::refresh_mac_help(app);
        let entry = entry
            .as_ref()
            .and_then(|row| row.as_menuitem())
            .ok_or("Missing entry URL")?;
        if entry.text().map_err(|e| e.to_string())? != next {
            return Err("Native Help retained a stale server URL".into());
        }
    }
    println!("{}", json!({"case":"native-help-parity"}));
    Ok(())
}
