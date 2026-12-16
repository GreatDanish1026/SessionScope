//! Windows of other apps: Wayland tells an app nothing about them, so there
//! is no foreground window here. The in-game overlay on Linux is drawn by the
//! Vulkan layer instead (step 4).

use tauri::WebviewWindow;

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
