//! Windows of other apps: Wayland tells an app nothing about them, so there
//! is no foreground window here. The in-game overlay on Linux is drawn by the
//! Vulkan layer instead (step 4).

use tauri::WebviewWindow;

/// No overlay window: Wayland does not let one float over a game (and GTK
/// panics making an unrealised window click-through).
pub const OVERLAY_WINDOW: bool = false;

/// The in-game overlay is drawn by the Vulkan layer, for every game that runs
/// with it (the launch option is the per-game choice). Wayland doesn't say
/// which window is in front, so the overlay shows whenever it is on.
pub const IN_GAME_ALWAYS: bool = true;

pub fn foreground() -> Option<(isize, u32)> {
    None
}
pub fn monitor_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    None
}
pub fn window_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    None
}

pub fn set_passive(_w: &WebviewWindow) {}

pub fn reassert_passive(_w: &WebviewWindow) {}

pub fn show_passive(_w: &WebviewWindow) -> bool {
    false
}

pub fn hide_native(_w: &WebviewWindow) -> bool {
    false
}
