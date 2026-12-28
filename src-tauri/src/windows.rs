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
                // Keep macOS menu bar host alive when the cockpit window is closed.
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
        .unwrap_or_else(|_| "Alt+Shift+T".to_string());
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

/// Toggle `tray-popover`, positioning it directly beneath the clicked menu bar icon when shown.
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

fn position_popover_window(win: &tauri::WebviewWindow, tray_rect: Option<Rect>) {
    let scale = win.scale_factor().unwrap_or(1.0);
    let win_size = win.outer_size().unwrap_or(tauri::PhysicalSize::new(
        (420.0 * scale) as u32,
        (640.0 * scale) as u32,
    ));
    let win_w = win_size.width as i32;

    if let Some(rect) = tray_rect {
        let (rx, ry) = match rect.position {
            Position::Physical(p) => (p.x, p.y),
            Position::Logical(p) => ((p.x * scale) as i32, (p.y * scale) as i32),
        };
        let (rw, rh) = match rect.size {
            Size::Physical(s) => (s.width as i32, s.height as i32),
            Size::Logical(s) => ((s.width * scale) as i32, (s.height * scale) as i32),
        };

        let mut target_x = rx + (rw / 2) - (win_w / 2);
        let target_y = ry + rh + (4.0 * scale) as i32;

        // Clamp horizontally inside the monitor bounds to avoid off-screen clipping.
        if let Ok(Some(monitor)) = win.current_monitor().or_else(|_| win.primary_monitor()) {
            let mon_pos = monitor.position();
            let mon_size = monitor.size();
            let margin = (8.0 * scale) as i32;
            let min_x = mon_pos.x + margin;
            let max_x = mon_pos.x + mon_size.width as i32 - win_w - margin;
            if max_x >= min_x {
                target_x = target_x.clamp(min_x, max_x);
            }
        }

        let _ = win.set_position(Position::Physical(PhysicalPosition::new(
            target_x, target_y,
        )));
        return;
    }

    // Triggered via global shortcut without a tray click rect: anchor near top-right of primary monitor.
    if let Ok(Some(monitor)) = win.primary_monitor() {
        let mon_pos = monitor.position();
        let mon_size = monitor.size();
        let margin_x = (16.0 * scale) as i32;
        let menu_bar_offset_y = (36.0 * scale) as i32;
        let target_x = mon_pos.x + mon_size.width as i32 - win_w - margin_x;
        let target_y = mon_pos.y + menu_bar_offset_y;
        let _ = win.set_position(Position::Physical(PhysicalPosition::new(
            target_x, target_y,
        )));
    }
}
