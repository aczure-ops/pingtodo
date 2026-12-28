//! Dual-window lifecycle (`tray-popover` & `main-cockpit`), global shortcut registration,
//! click-outside auto-hide (respecting Pin), and visibility-aware watcher throttling.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use tauri::{AppHandle, Manager, PhysicalPosition, Position, Rect, Size, WindowEvent};

use crate::AppState;

/// Window label for the 420×640 menu bar popover.
pub const POPOVER_LABEL: &str = "tray-popover";

/// Window label for the 1280×820 full desktop cockpit.
pub const COCKPIT_LABEL: &str = "main-cockpit";

/// Wire window blur/close/focus listeners and register the configured global shortcut.
pub fn setup_windows_and_shortcuts(app: &AppHandle, state: &Arc<AppState>) {
    if let Some(popover) = app.get_webview_window(POPOVER_LABEL) {
        let app_handle = app.clone();
        let state_clone = Arc::clone(state);
        popover.on_window_event(move |event| match event {
            WindowEvent::Focused(false) => {
                if !state_clone.popover_pinned.load(Ordering::Relaxed) {
                    if let Some(win) = app_handle.get_webview_window(POPOVER_LABEL) {
                        let _ = win.hide();
                    }
                }
                sync_watcher_visibility(&app_handle, &state_clone);
            }
            WindowEvent::Focused(true) => {
                sync_watcher_visibility(&app_handle, &state_clone);
            }
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if let Some(win) = app_handle.get_webview_window(POPOVER_LABEL) {
                    let _ = win.hide();
                }
                sync_watcher_visibility(&app_handle, &state_clone);
            }
            _ => {}
        });
    }

    if let Some(cockpit) = app.get_webview_window(COCKPIT_LABEL) {
        let app_handle = app.clone();
        let state_clone = Arc::clone(state);
        cockpit.on_window_event(move |event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                // Keep tray host alive when the cockpit window is closed (close-to-tray).
                api.prevent_close();
                if let Some(win) = app_handle.get_webview_window(COCKPIT_LABEL) {
                    let _ = win.hide();
                }
                sync_watcher_visibility(&app_handle, &state_clone);
            }
            WindowEvent::Focused(_) => {
                sync_watcher_visibility(&app_handle, &state_clone);
            }
            _ => {}
        });
    }

    let shortcut_str = state
        .config
        .read()
        .map(|c| c.global_shortcut.clone())
        .unwrap_or_else(|_| default_platform_shortcut().to_string());
    let _ = register_global_shortcut(app, &shortcut_str);

    // Start in hidden energy-saving mode until the user opens either window.
    sync_watcher_visibility(app, state);
}

/// Register a global shortcut that toggles `tray-popover`.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn register_global_shortcut(app: &AppHandle, shortcut: &str) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

    let trimmed = shortcut.trim();
    if trimmed.is_empty() {
        return Ok(());
    }

    app.global_shortcut()
        .on_shortcut(trimmed, |app_handle, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                toggle_popover_near_tray(app_handle, None);
            }
        })
        .map_err(|e| format!("failed to register global shortcut '{trimmed}': {e}"))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn register_global_shortcut(_app: &AppHandle, _shortcut: &str) -> Result<(), String> {
    Ok(())
}

/// Hot-reload the global shortcut when updated from Settings.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn reload_global_shortcut(
    app: &AppHandle,
    old_shortcut: &str,
    new_shortcut: &str,
) -> Result<(), String> {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;

    if old_shortcut.trim() == new_shortcut.trim() {
        return Ok(());
    }
    if !old_shortcut.trim().is_empty() {
        let _ = app.global_shortcut().unregister(old_shortcut.trim());
    }
    register_global_shortcut(app, new_shortcut)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn reload_global_shortcut(
    _app: &AppHandle,
    _old_shortcut: &str,
    _new_shortcut: &str,
) -> Result<(), String> {
    Ok(())
}

/// Toggle `tray-popover`, positioning it cleanly below a top menu bar icon (macOS)
/// or above a bottom taskbar tray icon (Windows).
pub fn toggle_popover_near_tray(app: &AppHandle, tray_rect: Option<Rect>) {
    let Some(win) = app.get_webview_window(POPOVER_LABEL) else {
        return;
    };

    let visible = win.is_visible().unwrap_or(false);
    if visible {
        let _ = win.hide();
        if let Some(state) = app.try_state::<Arc<AppState>>() {
            sync_watcher_visibility(app, state.inner());
        }
        return;
    }

    position_popover_window(&win, tray_rect);
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();

    if let Some(state) = app.try_state::<Arc<AppState>>() {
        sync_watcher_visibility(app, state.inner());
    }
}

/// Focus or open the main 1280×820 desktop cockpit window (hiding the small tray popover first).
pub fn show_cockpit_window(app: &AppHandle) {
    if let Some(popover) = app.get_webview_window(POPOVER_LABEL) {
        let _ = popover.hide();
    }
    let Some(win) = app.get_webview_window(COCKPIT_LABEL) else {
        return;
    };
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();

    if let Some(state) = app.try_state::<Arc<AppState>>() {
        sync_watcher_visibility(app, state.inner());
    }
}

/// Synchronize `SidecarWatcher` debounce cadence with UI visibility:
/// - Either `tray-popover` or `main-cockpit` visible -> `set_ui_visible(true)` (350ms)
/// - Both windows hidden -> `set_ui_visible(false)` (2000ms energy-saving)
pub fn sync_watcher_visibility(app: &AppHandle, state: &AppState) {
    let popover_visible = app
        .get_webview_window(POPOVER_LABEL)
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    let cockpit_visible = app
        .get_webview_window(COCKPIT_LABEL)
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);

    let any_visible = popover_visible || cockpit_visible;
    if let Ok(guard) = state.watcher.lock() {
        if let Some(watcher) = guard.as_ref() {
            watcher.set_ui_visible(any_visible);
        }
    }
}

fn default_platform_shortcut() -> &'static str {
    if cfg!(target_os = "windows") {
        "Ctrl+Shift+T"
    } else {
        "Alt+Shift+T"
    }
}

/// Pure, cross-platform popover placement calculator (physical pixels).
///
/// - When `tray_rect` is present:
///   - If the tray icon sits in the bottom half of its monitor (e.g. Windows taskbar),
///     places the popover cleanly ABOVE the tray icon.
///   - Otherwise (e.g. macOS top menu bar), places the popover cleanly BELOW the tray icon.
/// - When `tray_rect` is absent (triggered via global shortcut):
///   - Anchors near bottom-right above the taskbar when `default_bottom_anchor` is `true` (Windows),
///     or top-right below the menu bar when `false` (macOS).
/// - Always clamps `(x, y)` inside monitor bounds with a safe edge margin.
fn compute_popover_position(
    tray_rect: Option<(i32, i32, i32, i32)>,
    win_w: i32,
    win_h: i32,
    mon_rect: (i32, i32, i32, i32),
    scale: f64,
    default_bottom_anchor: bool,
) -> (i32, i32) {
    let (mon_x, mon_y, mon_w, mon_h) = mon_rect;
    let margin = (8.0 * scale) as i32;
    let min_x = mon_x + margin;
    let max_x = mon_x + mon_w - win_w - margin;
    let min_y = mon_y + margin;
    let max_y = mon_y + mon_h - win_h - margin;

    let clamp_x = |x: i32| {
        if max_x >= min_x {
            x.clamp(min_x, max_x)
        } else {
            min_x
        }
    };
    let clamp_y = |y: i32| {
        if max_y >= min_y {
            y.clamp(min_y, max_y)
        } else {
            min_y
        }
    };

    if let Some((rx, ry, rw, rh)) = tray_rect {
        let tray_center_y = ry + (rh / 2);
        let mon_mid_y = mon_y + (mon_h / 2);
        let raw_x = rx + (rw / 2) - (win_w / 2);
        let raw_y = if tray_center_y >= mon_mid_y {
            // Bottom taskbar (Windows default): place popover ABOVE tray icon.
            let gap = (6.0 * scale) as i32;
            ry - win_h - gap
        } else {
            // Top menu bar (macOS default): place popover BELOW tray icon.
            let gap = (4.0 * scale) as i32;
            ry + rh + gap
        };
        return (clamp_x(raw_x), clamp_y(raw_y));
    }

    let margin_x = (16.0 * scale) as i32;
    let raw_x = mon_x + mon_w - win_w - margin_x;
    let raw_y = if default_bottom_anchor {
        let taskbar_offset_y = (56.0 * scale) as i32;
        mon_y + mon_h - win_h - taskbar_offset_y
    } else {
        let menu_bar_offset_y = (36.0 * scale) as i32;
        mon_y + menu_bar_offset_y
    };
    (clamp_x(raw_x), clamp_y(raw_y))
}

fn find_monitor_for_point(win: &tauri::WebviewWindow, px: i32, py: i32) -> Option<tauri::Monitor> {
    if let Ok(monitors) = win.available_monitors() {
        for mon in monitors {
            let pos = mon.position();
            let size = mon.size();
            let in_x = px >= pos.x && px < pos.x + size.width as i32;
            let in_y = py >= pos.y && py < pos.y + size.height as i32;
            if in_x && in_y {
                return Some(mon);
            }
        }
    }
    win.current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten())
}

fn position_popover_window(win: &tauri::WebviewWindow, tray_rect: Option<Rect>) {
    let fallback_scale = win.scale_factor().unwrap_or(1.0);
    let parsed_tray = tray_rect.map(|rect| {
        let (rx, ry) = match rect.position {
            Position::Physical(p) => (p.x, p.y),
            Position::Logical(p) => ((p.x * fallback_scale) as i32, (p.y * fallback_scale) as i32),
        };
        let (rw, rh) = match rect.size {
            Size::Physical(s) => (s.width as i32, s.height as i32),
            Size::Logical(s) => (
                (s.width * fallback_scale) as i32,
                (s.height * fallback_scale) as i32,
            ),
        };
        (rx, ry, rw, rh)
    });

    let monitor = match parsed_tray {
        Some((rx, ry, rw, rh)) => find_monitor_for_point(win, rx + rw / 2, ry + rh / 2),
        None => win
            .primary_monitor()
            .ok()
            .flatten()
            .or_else(|| win.current_monitor().ok().flatten()),
    };

    let Some(monitor) = monitor else {
        return;
    };

    let scale = monitor.scale_factor();
    let win_size = win.outer_size().unwrap_or(tauri::PhysicalSize::new(
        (420.0 * scale) as u32,
        (640.0 * scale) as u32,
    ));
    let win_w = if win_size.width > 0 {
        win_size.width as i32
    } else {
        (420.0 * scale) as i32
    };
    let win_h = if win_size.height > 0 {
        win_size.height as i32
    } else {
        (640.0 * scale) as i32
    };

    let mon_pos = monitor.position();
    let mon_size = monitor.size();
    let mon_rect = (
        mon_pos.x,
        mon_pos.y,
        mon_size.width as i32,
        mon_size.height as i32,
    );

    let (target_x, target_y) = compute_popover_position(
        parsed_tray,
        win_w,
        win_h,
        mon_rect,
        scale,
        cfg!(target_os = "windows"),
    );

    let _ = win.set_position(Position::Physical(PhysicalPosition::new(
        target_x, target_y,
    )));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_popover_below_top_menu_bar_tray_icon() {
        let (x, y) = compute_popover_position(
            Some((1200, 0, 40, 32)),
            420,
            640,
            (0, 0, 1512, 982),
            1.0,
            false,
        );
        assert_eq!(x, 1010);
        assert_eq!(y, 36);
    }

    #[test]
    fn places_popover_above_windows_bottom_taskbar_tray_icon() {
        let (x, y) = compute_popover_position(
            Some((1760, 1044, 24, 30)),
            420,
            640,
            (0, 0, 1920, 1080),
            1.0,
            true,
        );
        // Clamped right margin: 1920 - 420 - 8 = 1492
        assert_eq!(x, 1492);
        // Above tray icon: 1044 - 640 - 6 = 398
        assert_eq!(y, 398);
    }

    #[test]
    fn shortcut_fallback_anchors_bottom_right_on_windows_and_top_right_on_macos() {
        let (wx, wy) = compute_popover_position(None, 420, 640, (0, 0, 1920, 1080), 1.0, true);
        assert_eq!(wx, 1484);
        assert_eq!(wy, 384);

        let (mx, my) = compute_popover_position(None, 420, 640, (0, 0, 1512, 982), 1.0, false);
        assert_eq!(mx, 1076);
        assert_eq!(my, 36);
    }
}
