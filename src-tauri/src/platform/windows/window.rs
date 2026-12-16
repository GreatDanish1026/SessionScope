//! Window handles (HWND): the overlay window's styles, and the foreground
//! window and its monitor.

use tauri::WebviewWindow;

/// The overlay is a click-through window over the game.
pub const OVERLAY_WINDOW: bool = true;

/// The in-game overlay (the DLL) is only for games the user turns it on for,
/// and shows while the game is in front.
pub const IN_GAME_ALWAYS: bool = false;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, GWL_EXSTYLE, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_EX_LAYERED,
};

/// Never activated by clicks or Windows, hidden from Alt+Tab.
fn make_passive(hwnd: HWND) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = (style & !(WS_EX_APPWINDOW as isize))
            | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED) as isize;
        if want != style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        }
    }
}

fn show_no_activate(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

fn hide(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
}

fn keep_topmost(hwnd: HWND) {
    unsafe {
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

pub fn foreground() -> Option<(isize, u32)> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        Some((hwnd as isize, pid))
    }
}

pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        if windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as HWND, &mut r) == 0 {
            return None;
        }
        Some((r.left, r.top, r.right, r.bottom))
    }
}

/// Full monitor rectangle (physical px) of the monitor showing `hwnd`.
pub fn monitor_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let monitor = MonitorFromWindow(hwnd as HWND, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let RECT { left, top, right, bottom } = info.rcMonitor;
        Some((left, top, right, bottom))
    }
}

/// The overlay window: passive from the start (see make_passive).
pub fn set_passive(w: &WebviewWindow) {
    if let Ok(hwnd) = w.hwnd() {
        make_passive(hwnd.0 as _);
    }
}

/// Re-asserts passive and topmost after a move or resize.
pub fn reassert_passive(w: &WebviewWindow) {
    if let Ok(hwnd) = w.hwnd() {
        make_passive(hwnd.0 as _);
        keep_topmost(hwnd.0 as _);
    }
}

/// Shows the window without activating it; false if it has no handle (the
/// caller then shows it the usual way).
pub fn show_passive(w: &WebviewWindow) -> bool {
    if let Ok(hwnd) = w.hwnd() {
        make_passive(hwnd.0 as _);
        show_no_activate(hwnd.0 as _);
        keep_topmost(hwnd.0 as _);
        return true;
    }
    false
}

/// Hides the window directly; false if it has no handle.
pub fn hide_native(w: &WebviewWindow) -> bool {
    if let Ok(hwnd) = w.hwnd() {
        hide(hwnd.0 as _);
        return true;
    }
    false
}
