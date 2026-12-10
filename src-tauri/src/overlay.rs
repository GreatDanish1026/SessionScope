//! In-game performance overlay: SessionScope's own window, needing no other
//! software. It is transparent, always on top, ignores the mouse, never takes
//! focus and stays out of the taskbar and Alt+Tab. It exists only while a
//! game is logged and the overlay is on, and is shown only while that game is
//! the foreground window (alt-tabbed desktops stay clean). Data is pushed to
//! it ten times a second; RTSS output (optional) twice a second.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};

use crate::games;
use crate::monitor::{LiveSession, Monitor};
use crate::rtss;

pub const LABEL: &str = "overlay";
const SETTINGS_KEY: &str = "overlay_settings";
const TICK: Duration = Duration::from_millis(100);
const GRAPH_FRAMES: usize = 180;
const MARGIN: i32 = 16;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct OverlaySettings {
    /// Shown while a game is logged (the hotkey flips this).
    pub enabled: bool,
    pub hotkey: String,
    /// top-left | top-center | top-right | bottom-left | bottom-center |
    /// bottom-right; the center positions always use the one-line layout.
    pub corner: String,
    /// small | medium | large
    pub size: String,
    /// full (card) | compact (one bar)
    pub layout: String,
    /// Backdrop opacity behind the overlay, 0 (fully transparent, default) .. 1.
    pub opacity: f64,
    pub show_graph: bool,
    pub show_lows: bool,
    pub show_gpu: bool,
    pub show_cpu: bool,
    pub show_memory: bool,
    /// Also write a short summary to RTSS's OSD when RTSS runs.
    pub rtss: bool,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        OverlaySettings {
            enabled: true,
            hotkey: "Ctrl+Shift+F10".into(),
            corner: "top-left".into(),
            size: "medium".into(),
            layout: "full".into(),
            opacity: 0.0,
            show_graph: true,
            show_lows: true,
            show_gpu: true,
            show_cpu: true,
            show_memory: true,
            rtss: false,
        }
    }
}

impl OverlaySettings {
    pub fn clean(mut self) -> Self {
        const CORNERS: [&str; 6] = ["top-left", "top-center", "top-right", "bottom-left", "bottom-center", "bottom-right"];
        if !CORNERS.contains(&self.corner.as_str()) {
            self.corner = "top-left".into();
        }
        if !["small", "medium", "large"].contains(&self.size.as_str()) {
            self.size = "medium".into();
        }
        if !["full", "compact"].contains(&self.layout.as_str()) {
            self.layout = "full".into();
        }
        self.opacity = self.opacity.clamp(0.0, 1.0);
        self
    }
}

pub fn load_settings(conn: &Connection) -> OverlaySettings {
    games::get_setting::<OverlaySettings>(conn, SETTINGS_KEY).unwrap_or_default().clean()
}

pub fn save_settings(conn: &Connection, settings: &OverlaySettings) -> Result<(), String> {
    games::set_setting(conn, SETTINGS_KEY, settings)
}

/// Everything the overlay page draws.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayData {
    pub game: LiveSession,
    /// Over the newest second of frames; None while no frames arrive.
    pub fps: Option<f64>,
    pub frame_ms: Option<f64>,
    /// Newest frame times (pacing), oldest first.
    pub frames: Vec<f32>,
    pub settings: OverlaySettings,
}

pub struct Overlay {
    pub settings: Mutex<OverlaySettings>,
    /// Logical size the page reported for its content.
    content: Mutex<(f64, f64)>,
    stop: AtomicBool,
}

impl Overlay {
    pub fn settings(&self) -> OverlaySettings {
        self.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

pub fn init(app: &AppHandle, settings: OverlaySettings) {
    app.manage(Overlay {
        settings: Mutex::new(settings),
        content: Mutex::new((320.0, 220.0)),
        stop: AtomicBool::new(false),
    });
    let app = app.clone();
    let _ = std::thread::Builder::new().name("overlay".into()).spawn(move || run(app));
}

pub fn shutdown(app: &AppHandle) {
    if let Some(o) = app.try_state::<Overlay>() {
        o.stop.store(true, Ordering::SeqCst);
    }
    rtss::write(None);
}

/// The page measured its content: size the window to it and re-place it.
pub fn set_content_size(app: &AppHandle, width: f64, height: f64) {
    if let Some(o) = app.try_state::<Overlay>() {
        if let Ok(mut c) = o.content.lock() {
            *c = (width.clamp(40.0, 2000.0), height.clamp(20.0, 2000.0));
        }
    }
    if let Some(w) = app.get_webview_window(LABEL) {
        place(app, &w, foreground_window());
    }
}

// ---------------------------------------------------------------- loop

fn run(app: AppHandle) {
    let mut last_place = Instant::now() - Duration::from_secs(10);
    let mut last_rtss = Instant::now();
    let mut rtss_active = false;
    let mut shown = false;
    let mut creating = false;
    loop {
        let started = Instant::now();
        let Some(overlay) = app.try_state::<Overlay>() else { break };
        if overlay.stop.load(Ordering::SeqCst) {
            break;
        }
        let settings = overlay.settings();
        let focus = app.try_state::<Monitor>().and_then(|m| m.focus());
        let window = app.get_webview_window(LABEL);

        // RTSS output follows the logged game regardless of foreground.
        if settings.rtss && focus.is_some() {
            if last_rtss.elapsed() >= Duration::from_millis(500) {
                last_rtss = Instant::now();
                if let Some((game, frames)) = &focus {
                    let rate = frames.lock().ok().and_then(|f| f.live_rate(games::now_ms()));
                    let sys = game.system.clone().unwrap_or_default();
                    let text = rtss::format_lines(
                        rate.map(|r| r.0),
                        rate.map(|r| r.1),
                        game.low_1pct_fps,
                        sys.gpu.pct,
                        sys.gpu.temp_c,
                        sys.cpu_pct,
                    );
                    rtss_active = rtss::write(Some(&text));
                }
            }
        } else if rtss_active {
            rtss::write(None);
            rtss_active = false;
        }

        match (&focus, settings.enabled) {
            (Some((game, frames)), true) => {
                let fg = foreground_window();
                let game_in_front = fg.is_some_and(|(_, pid)| pid == game.pid);
                match &window {
                    None if !creating => {
                        creating = true;
                        let handle = app.clone();
                        let _ = app.run_on_main_thread(move || create(&handle));
                    }
                    None => {}
                    Some(w) => {
                        creating = false;
                        if game_in_front {
                            if !shown || last_place.elapsed() >= Duration::from_secs(1) {
                                place(&app, w, fg);
                                last_place = Instant::now();
                            }
                            if !shown {
                                show_passive(w);
                                shown = true;
                            }
                            let (rate, recent) = match frames.lock() {
                                Ok(f) => (f.live_rate(games::now_ms()), f.recent_frames(GRAPH_FRAMES)),
                                Err(_) => (None, Vec::new()),
                            };
                            let data = OverlayData {
                                game: game.clone(),
                                fps: rate.map(|r| r.0),
                                frame_ms: rate.map(|r| r.1),
                                frames: recent,
                                settings: settings.clone(),
                            };
                            let _ = app.emit_to(LABEL, "overlay-data", data);
                        } else if shown {
                            hide_native(w);
                            shown = false;
                        }
                    }
                }
            }
            _ => {
                if let Some(w) = window {
                    let _ = w.destroy();
                }
                shown = false;
                creating = false;
            }
        }

        let spent = started.elapsed();
        if spent < TICK {
            std::thread::sleep(TICK - spent);
        }
    }
}

fn create(app: &AppHandle) {
    if app.get_webview_window(LABEL).is_some() {
        return;
    }
    let built = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("SessionScope overlay")
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .visible(false)
        .inner_size(320.0, 220.0)
        .build();
    match built {
        Ok(w) => {
            let _ = w.set_ignore_cursor_events(true);
            #[cfg(windows)]
            if let Ok(hwnd) = w.hwnd() {
                win::make_passive(hwnd.0 as _);
            }
        }
        Err(e) => eprintln!("Could not create the overlay: {e}"),
    }
}

/// Moves the overlay to its corner of the game's monitor and keeps it topmost.
fn place(app: &AppHandle, w: &tauri::WebviewWindow, fg: Option<(isize, u32)>) {
    let Some(overlay) = app.try_state::<Overlay>() else { return };
    let settings = overlay.settings();
    let (cw, ch) = overlay.content.lock().map(|c| *c).unwrap_or((320.0, 220.0));
    let Some((left, top, right, bottom)) = fg.and_then(|(hwnd, _)| win::monitor_rect(hwnd)) else {
        return;
    };
    let scale = app
        .available_monitors()
        .ok()
        .and_then(|list| {
            list.into_iter()
                .find(|m| m.position().x == left && m.position().y == top)
                .map(|m| m.scale_factor())
        })
        .unwrap_or(1.0);
    let width = (cw * scale).round() as i32;
    let height = (ch * scale).round() as i32;
    let margin = (MARGIN as f64 * scale).round() as i32;
    let x = if settings.corner.ends_with("right") {
        right - width - margin
    } else if settings.corner.ends_with("center") {
        left + (right - left - width) / 2
    } else {
        left + margin
    };
    let y = if settings.corner.starts_with("bottom") { bottom - height - margin } else { top + margin };
    let _ = w.set_size(PhysicalSize::new(width.max(1) as u32, height.max(1) as u32));
    let _ = w.set_position(PhysicalPosition::new(x, y));
    // The window library rewrites extended styles on some changes: re-assert.
    #[cfg(windows)]
    if let Ok(hwnd) = w.hwnd() {
        win::make_passive(hwnd.0 as _);
        win::keep_topmost(hwnd.0 as _);
    }
}

/// Shows the overlay without activating it (the game keeps focus).
fn show_passive(w: &tauri::WebviewWindow) {
    #[cfg(windows)]
    if let Ok(hwnd) = w.hwnd() {
        win::make_passive(hwnd.0 as _);
        win::show_no_activate(hwnd.0 as _);
        win::keep_topmost(hwnd.0 as _);
        return;
    }
    let _ = w.show();
}

fn hide_native(w: &tauri::WebviewWindow) {
    #[cfg(windows)]
    if let Ok(hwnd) = w.hwnd() {
        win::hide(hwnd.0 as _);
        return;
    }
    let _ = w.hide();
}

fn foreground_window() -> Option<(isize, u32)> {
    win::foreground()
}

/// The foreground window's process and whether the window covers its whole
/// monitor (exclusive full screen or borderless).
pub fn foreground_fullscreen() -> Option<(u32, bool)> {
    let (hwnd, pid) = win::foreground()?;
    let monitor = win::monitor_rect(hwnd)?;
    let window = win::window_rect(hwnd)?;
    let covers = window.0 <= monitor.0 && window.1 <= monitor.1 && window.2 >= monitor.2 && window.3 >= monitor.3;
    Some((pid, covers))
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, GWL_EXSTYLE, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE,
        WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_EX_LAYERED,
    };

    /// Never activated by clicks or Windows, hidden from Alt+Tab.
    pub fn make_passive(hwnd: HWND) {
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let want = (style & !(WS_EX_APPWINDOW as isize))
                | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED) as isize;
            if want != style {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
            }
        }
    }

    pub fn show_no_activate(hwnd: HWND) {
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }

    pub fn hide(hwnd: HWND) {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    }

    pub fn keep_topmost(hwnd: HWND) {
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
}

#[cfg(not(windows))]
mod win {
    pub fn foreground() -> Option<(isize, u32)> {
        None
    }
    pub fn monitor_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
        None
    }
    pub fn window_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
        None
    }
}
