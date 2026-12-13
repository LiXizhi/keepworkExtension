//! Saved pet preferences and the appearance of a connected physical robot.

use super::{clamp_pet_position, PetController, WorkArea};
use crate::files::atomic_json_write;
#[cfg(any(target_os = "macos", windows))]
use crate::remote_voice::buttons::directions::BumiLink;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

pub const ALLOWED_SCALES: &[f64] = &[0.5, 1.0, 1.5, 2.0, 3.0, 4.0];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PetPreferences {
    pub appearance: String,
    pub scale: f64,
    pub left: Option<i32>,
    pub top: Option<i32>,
    /// Top-left of the monitor that owned `left`/`top`, in shared logical points.
    /// Absent prefs keep the primary monitor.
    #[serde(default)]
    pub monitor_x: Option<i32>,
    #[serde(default)]
    pub monitor_y: Option<i32>,
}

impl Default for PetPreferences {
    fn default() -> Self {
        Self {
            appearance: "follow".to_string(),
            scale: 1.0,
            left: None,
            top: None,
            monitor_x: None,
            monitor_y: None,
        }
    }
}

pub fn normalize_scale(raw: f64) -> f64 {
    for &s in ALLOWED_SCALES {
        if (raw - s).abs() < 0.01 {
            return s;
        }
    }
    1.0
}

fn normalize_appearance(appearance: &str) -> &str {
    match appearance {
        "dragon" => appearance,
        _ => "follow",
    }
}

pub fn compute_pet_pixels(scale: f64, work_area: WorkArea) -> i32 {
    pet_pixels_for("follow", scale, work_area)
}

pub(super) fn pet_pixels_for(appearance: &str, scale: f64, work_area: WorkArea) -> i32 {
    let base = if appearance == "bumi" { 224.0 } else { 112.0 };
    let raw = (base * normalize_scale(scale)).round() as i32;
    let max_w = (work_area.width - 16).max(32);
    let max_h = (work_area.height - 300).max(32);
    raw.clamp(32, max_w.min(max_h))
}

impl PetController {
    pub(super) fn load_prefs(path: &Path) -> PetPreferences {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PetPreferences>(&raw).ok())
            .map(|mut prefs| {
                prefs.scale = normalize_scale(prefs.scale);
                // Older connections overwrote the previous choice, even with
                // persistentBumi=true. Follow the account pet in those profiles.
                prefs.appearance = normalize_appearance(&prefs.appearance).to_owned();
                prefs
            })
            .unwrap_or_default()
    }

    pub(super) fn save_prefs(&self, prefs: &PetPreferences) {
        let _ = atomic_json_write(&self.prefs_path, prefs);
    }

    pub fn preferences(&self) -> PetPreferences {
        self.prefs
            .lock()
            .map(|prefs| prefs.clone())
            .unwrap_or_default()
    }

    pub(super) fn effective_appearance<'a>(&self, saved: &'a str) -> &'a str {
        #[cfg(any(target_os = "macos", windows))]
        if self.bumi_link.lock().unwrap().as_ref().is_some_and(BumiLink::is_live) {
            return "bumi";
        }
        saved
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn attach_bumi(&self, link: &BumiLink) {
        *self.bumi_link.lock().unwrap() = Some(link.clone());
        self.clear_hit_regions();
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) async fn wait_for_bumi_disconnect(&self, link: &BumiLink) -> bool {
        let mut disconnected = link.disconnected.clone();
        let mut window = link.window.clone();
        while link.is_live() {
            tokio::select! {
                _ = disconnected.changed() => break,
                _ = window.changed() => {},
                // A transport failure can set only the shared loss flag.
                _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {},
            }
        }
        let mut current = self.bumi_link.lock().unwrap();
        // A delayed disconnect must never undo a newer Bluetooth or Wi-Fi link.
        if !current.as_ref().is_some_and(|active| {
            active.disconnected.same_channel(&link.disconnected)
        }) {
            return false;
        }
        *current = None;
        drop(current);
        self.clear_hit_regions();
        true
    }

    pub(super) fn display_preferences(&self) -> PetPreferences {
        let mut prefs = self.preferences();
        let appearance = self.effective_appearance(&prefs.appearance);
        if appearance != prefs.appearance {
            prefs.appearance = appearance.to_owned();
        }
        prefs
    }

    pub fn displayed_appearance(&self) -> String {
        self.display_preferences().appearance
    }

    pub fn set_scale(&self, scale: f64) -> Value {
        self.clear_hit_regions();
        if let Ok(mut prefs) = self.prefs.lock() {
            prefs.scale = normalize_scale(scale);
            let area = self.work_area();
            let px = pet_pixels_for(
                self.effective_appearance(&prefs.appearance),
                prefs.scale,
                area,
            );
            let (l, t) = clamp_pet_position(prefs.left, prefs.top, px, area);
            prefs.left = Some(l);
            prefs.top = Some(t);
            self.save_prefs(&prefs);
        }
        self.snapshot()
    }

    pub fn set_appearance(&self, appearance: &str) -> Value {
        if appearance == "bumi" {
            return self.snapshot();
        }
        self.clear_hit_regions();
        if let Ok(mut prefs) = self.prefs.lock() {
            prefs.appearance = normalize_appearance(appearance).to_owned();
            self.save_prefs(&prefs);
        }
        self.snapshot()
    }

    // The simulator owns classroom menu events only.
    pub fn start_bumi_simulator(&self, session_id: u64) {
        *self.bumi_simulator.lock().unwrap() = Some(session_id);
    }

    pub fn owns_bumi_simulator(&self, session_id: u64) -> bool {
        *self.bumi_simulator.lock().unwrap() == Some(session_id)
    }

    pub fn stop_bumi_simulator(&self, session_id: u64) {
        let mut active = self.bumi_simulator.lock().unwrap();
        if *active == Some(session_id) {
            *active = None;
        }
    }
}
