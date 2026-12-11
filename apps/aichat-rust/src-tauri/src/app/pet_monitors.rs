use crate::pet::WorkArea;
use tauri::AppHandle;

fn logical_work_area(monitor: &tauri::Monitor) -> Option<WorkArea> {
    let scale = monitor.scale_factor();
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    // Monitor geometry is already in one logical point space. Convert with each
    // display's own scale so mixed-DPI layouts stay in that shared space.
    let pos = monitor.position().to_logical::<f64>(scale);
    let size = monitor.size().to_logical::<f64>(scale);
    let width = size.width.round();
    let height = size.height.round();
    if !pos.x.is_finite() || !pos.y.is_finite() || width < 32.0 || height < 32.0 {
        return None;
    }
    Some(WorkArea {
        x: pos.x.round() as i32,
        y: pos.y.round() as i32,
        width: width as i32,
        height: height as i32,
    })
}

pub(super) fn logical_monitors(app: &AppHandle) -> Vec<WorkArea> {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .filter_map(logical_work_area)
        .collect()
}

pub(super) fn logical_cursor(app: &AppHandle) -> Option<(i32, i32)> {
    // Tao scales the flipped cursor by the primary display, then we divide by
    // that same scale to get the shared point space used by monitor positions.
    let scale = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| monitor.scale_factor())
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .unwrap_or(1.0);
    let cursor = app.cursor_position().ok()?;
    let logical = cursor.to_logical::<f64>(scale);
    if !logical.x.is_finite() || !logical.y.is_finite() {
        return None;
    }
    Some((logical.x.round() as i32, logical.y.round() as i32))
}

pub(super) fn initial_pet_work_area(app: &AppHandle, pet: &crate::pet::PetController) -> WorkArea {
    let monitors = logical_monitors(app);
    let prefs = pet.preferences();
    if let (Some(x), Some(y)) = (prefs.monitor_x, prefs.monitor_y) {
        if let Some(monitor) = monitors
            .into_iter()
            .find(|area| (area.x - x).abs() <= 4 && (area.y - y).abs() <= 4)
        {
            return monitor;
        }
    }
    app.primary_monitor()
        .ok()
        .flatten()
        .as_ref()
        .and_then(logical_work_area)
        .unwrap_or_default()
}
