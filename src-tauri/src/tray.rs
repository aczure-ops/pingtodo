//! Cross-platform system tray icon (macOS menu bar / Windows system tray),
//! 4-state health capsule, and minimal context menu.

use std::sync::Arc;

use sidecar_core::{BrandConfig, TrayPillState, TrayState};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::AppHandle;

use crate::{windows, AppState};

/// Stable tray icon identifier registered with Tauri.
pub const TRAY_ID: &str = "pingtodo-tray";

const MENU_OPEN_COCKPIT: &str = "tray_open_cockpit";
const MENU_RESCAN: &str = "tray_rescan";
const MENU_TOGGLE_DEMO: &str = "tray_toggle_demo";
const MENU_QUIT: &str = "tray_quit";

/// Maximum half-width display columns for macOS notch-friendly menu bar labels.
const MAX_NOTCH_COLUMNS: usize = 18;

/// Create and register the system tray icon and minimal right-click menu.
pub fn setup_tray(app: &AppHandle, state: &Arc<AppState>) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(app, MENU_OPEN_COCKPIT, "展开主控制台", true, None::<&str>)?;
    let rescan_item = MenuItem::with_id(app, MENU_RESCAN, "立即重扫 Worktree", true, None::<&str>)?;
    let demo_item = MenuItem::with_id(app, MENU_TOGGLE_DEMO, "切换演示沙盒", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(
        app,
        MENU_QUIT,
        format!("退出 {}", BrandConfig::APP_DISPLAY_NAME),
        true,
        None::<&str>,
    )?;

    let menu = Menu::with_items(app, &[&open_item, &rescan_item, &demo_item, &quit_item])?;

    let initial_icon = build_status_icon(TrayState::Healthy);
    let icon_only = state
        .config
        .read()
        .map(|c| c.tray_icon_only)
        .unwrap_or(false);

    let state_for_menu = Arc::clone(state);
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .icon(initial_icon)
        .tooltip(format!("{} — 初始化中...", BrandConfig::APP_DISPLAY_NAME))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app_handle, event| match event.id().as_ref() {
            MENU_OPEN_COCKPIT => {
                windows::show_cockpit_window(app_handle);
            }
            MENU_RESCAN => {
                let app_clone = app_handle.clone();
                let state_clone = Arc::clone(&state_for_menu);
                tauri::async_runtime::spawn(async move {
                    let _ = state_clone.full_rescan_worktrees(&app_clone).await;
                });
            }
            MENU_TOGGLE_DEMO => {
                let app_clone = app_handle.clone();
                let state_clone = Arc::clone(&state_for_menu);
                tauri::async_runtime::spawn(async move {
                    let _ = state_clone.toggle_demo_mode(&app_clone).await;
                });
            }
            MENU_QUIT => {
                state_for_menu.shutdown_cleanup();
                app_handle.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                windows::toggle_popover_near_tray(tray.app_handle(), Some(rect));
            }
        });

    if !icon_only {
        builder = builder.title("就绪");
    }

    let _tray = builder.build(app)?;
    Ok(())
}

/// Update the tray icon, compact notch-safe capsule label (macOS), and tooltip.
pub fn update_tray_pill(app: &AppHandle, pill: &TrayPillState, icon_only: bool) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };

    let _ = tray.set_icon(Some(build_status_icon(pill.state)));
    let _ = tray.set_tooltip(Some(&pill.tooltip));

    if icon_only {
        let _ = tray.set_title(Some(""));
    } else {
        let compact = truncate_half_width(&pill.label, MAX_NOTCH_COLUMNS);
        let _ = tray.set_title(Some(&compact));
    }
}

/// Render a crisp 18×18 RGBA status pill indicator icon for the 4 tray states.
pub fn build_status_icon(state: TrayState) -> Image<'static> {
    const SIZE: usize = 18;
    let (r, g, b) = match state {
        TrayState::Critical => (239u8, 68u8, 68u8), // Red-500
        TrayState::Warning => (245u8, 158u8, 11u8), // Amber-500
        TrayState::Doing => (59u8, 130u8, 246u8),   // Blue-500
        TrayState::Healthy => (16u8, 185u8, 129u8), // Emerald-500
    };

    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let center = (SIZE as f32 - 1.0) / 2.0;
    let outer_r = 6.5f32;
    let ring_r = 7.6f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = (y * SIZE + x) * 4;

            if dist <= outer_r {
                let alpha = if dist > outer_r - 1.0 {
                    ((outer_r - dist).clamp(0.0, 1.0) * 255.0) as u8
                } else {
                    255
                };
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = alpha;
            } else if dist <= ring_r {
                // Subtle translucent outer halo for readability on both light & dark menu bars.
                let alpha = ((ring_r - dist).clamp(0.0, 1.0) * 90.0) as u8;
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = alpha;
            }
        }
    }

    Image::new_owned(rgba, SIZE as u32, SIZE as u32)
}

/// Truncate a string to fit within `max_cols` half-width display columns (CJK = 2, ASCII = 1).
pub fn truncate_half_width(input: &str, max_cols: usize) -> String {
    let mut out = String::new();
    let mut cols = 0usize;
    for ch in input.chars() {
        let w = if ch.is_ascii() { 1 } else { 2 };
        if cols + w > max_cols {
            break;
        }
        out.push(ch);
        cols += w;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_half_width_respects_notch_budget() {
        assert_eq!(
            truncate_half_width("2红·1脏 | P0 1/2", 18),
            "2红·1脏 | P0 1/2"
        );
        let truncated = truncate_half_width("99红·99脏 | P0 10/10 额外溢出", 18);
        let cols: usize = truncated
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum();
        assert!(cols <= 18);
    }

    #[test]
    fn status_icons_have_expected_dimensions() {
        let img = build_status_icon(TrayState::Critical);
        assert_eq!(img.width(), 18);
        assert_eq!(img.height(), 18);
    }
}
