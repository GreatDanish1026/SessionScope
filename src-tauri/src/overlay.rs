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
use crate::ingame::{self, Figures};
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
    /// Games (ids) drawn by the in-game overlay instead of the window: for
    /// exclusive full screen, where no window shows over the game.
    pub in_game_games: Vec<i64>,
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
            in_game_games: Vec::new(),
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
        self.in_game_games.sort_unstable();
        self.in_game_games.dedup();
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
    /// The followed game's in-game overlay state, for its page: (game id, text).
    pub in_game_status: Mutex<Option<(i64, String)>>,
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
        in_game_status: Mutex::new(None),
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
    let mut in_game: Option<InGame> = None;
    let mut hotkey_checked = Instant::now();
    loop {
        let started = Instant::now();
        let Some(overlay) = app.try_state::<Overlay>() else { break };
        if overlay.stop.load(Ordering::SeqCst) {
            break;
        }
        let settings = overlay.settings();
        if hotkey_checked.elapsed() >= Duration::from_secs(5) {
            hotkey_checked = Instant::now();
            claim_hotkey(&app, &settings.hotkey);
        }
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

        // The in-game overlay (games the user turned it on for) is fed whether or
        // not the overlay is on: the DLL hides itself when told to.
        let drawn_in_game = match &focus {
            Some((game, frames)) if settings.in_game_games.contains(&game.game_id) => {
                let fg = foreground_window();
                let visible = settings.enabled && fg.is_some_and(|(_, pid)| pid == game.pid);
                let (rate, recent) = match frames.lock() {
                    Ok(f) => (f.live_rate(games::now_ms()), f.recent_frames(GRAPH_FRAMES)),
                    Err(_) => (None, Vec::new()),
                };
                // The game's monitor, read while the game is in front (kept otherwise).
                let screen = if visible { fg.and_then(|(hwnd, _)| monitor_scale(&app, hwnd)) } else { None };
                let figures = Figures {
                    visible,
                    fps: rate.map(|r| r.0),
                    frame_ms: rate.map(|r| r.1),
                    frames: recent,
                    ui_scale: 1.0,
                    screen_height: 0,
                };
                tick_in_game(&app, &mut in_game, game, &settings, figures, screen)
            }
            _ => {
                if in_game.take().is_some() {
                    set_status(&app, None);
                }
                false
            }
        };

        match (&focus, settings.enabled && !drawn_in_game) {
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
            (Some(_), false) if drawn_in_game => {
                if let (Some(w), true) = (&window, shown) {
                    hide_native(w);
                }
                shown = false;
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

/// The in-game overlay for the followed game's process.
struct InGame {
    shared: Option<ingame::Shared>,
    pid: u32,
    loaded: bool,
    /// Set once loading is refused or fails: not retried for this process.
    gave_up: bool,
    last_frames: u32,
    frames_changed: Instant,
    failure_logged: bool,
    /// Last known display scale and height of the game's monitor.
    screen: Option<(f64, u32)>,
}

/// A hotkey another program held when SessionScope started (or that was freed
/// since) is taken over once it is free.
fn claim_hotkey(app: &AppHandle, hotkey: &str) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let shortcuts = app.global_shortcut();
    if !shortcuts.is_registered(hotkey) && shortcuts.register(hotkey).is_ok() {
        log_line(app, format!("Overlay hotkey {hotkey} registered"));
    }
}

fn set_status(app: &AppHandle, status: Option<(i64, String)>) {
    if let Some(o) = app.try_state::<Overlay>() {
        if let Ok(mut s) = o.in_game_status.lock() {
            *s = status;
        }
    }
}

fn log_line(app: &AppHandle, line: String) {
    if let Some(state) = app.try_state::<crate::AppState>() {
        state.log.line(line);
    }
}

/// Publishes figures to the game's DLL, loads the DLL once frames flow, and
/// says whether it is drawing (frames advancing in the last 1.5 s).
fn tick_in_game(
    app: &AppHandle,
    slot: &mut Option<InGame>,
    game: &LiveSession,
    settings: &OverlaySettings,
    mut figures: Figures,
    screen: Option<(f64, u32)>,
) -> bool {
    if slot.as_ref().is_none_or(|s| s.pid != game.pid) {
        let data_dir = app.try_state::<crate::AppState>().map(|s| s.data_dir.clone()).unwrap_or_default();
        let shared = match ingame::Shared::create(game.pid, &data_dir) {
            Ok(s) => Some(s),
            Err(e) => {
                log_line(app, format!("    In-game overlay off for {}: {e}", game.name));
                None
            }
        };
        let gave_up = shared.is_none();
        *slot = Some(InGame {
            shared,
            pid: game.pid,
            loaded: false,
            gave_up,
            last_frames: 0,
            frames_changed: Instant::now(),
            failure_logged: false,
            screen: None,
        });
    }
    let Some(state) = slot.as_mut() else { return false };
    if screen.is_some() {
        state.screen = screen;
    }
    if let Some((scale, height)) = state.screen {
        figures.ui_scale = scale;
        figures.screen_height = height;
    }
    let Some(shared) = state.shared.as_ref() else { return false };
    shared.write(game, settings, &figures, games::now_ms());

    if !state.loaded && !state.gave_up && figures.fps.is_some() {
        // Loaded once the game presents frames (its graphics libraries are in by then),
        // never into a game with anti-cheat (its folder, or modules it has loaded).
        let blocked = app
            .try_state::<crate::AppState>()
            .and_then(|s| s.db.lock().ok().and_then(|conn| ingame::blocked_reason(&conn, game.game_id)))
            .or_else(|| ingame::anti_cheat_in_process(game.pid).map(ingame::blocked_text));
        let result = match (blocked, ingame::dll_path(app)) {
            (Some(reason), _) => Err(reason),
            (None, None) => Err(format!("{} is missing from SessionScope's folder", ingame::DLL_FILE)),
            (None, Some(dll)) => ingame::load_into(game.pid, &dll),
        };
        match result {
            Ok(()) => {
                state.loaded = true;
                log_line(app, format!("    In-game overlay loaded into {} (pid {})", game.exe, game.pid));
            }
            Err(e) => {
                state.gave_up = true;
                log_line(app, format!("    In-game overlay not loaded into {}: {e}", game.exe));
                set_status(app, Some((game.game_id, format!("Not loaded: {e}"))));
                return false;
            }
        }
    }

    let status = shared.status();
    if status.state == ingame::DLL_FAILED && !state.failure_logged {
        state.failure_logged = true;
        log_line(app, format!("    In-game overlay could not draw in {} (details: overlay-{}.log)", game.exe, game.pid));
    }
    if status.frames != state.last_frames {
        state.last_frames = status.frames;
        state.frames_changed = Instant::now();
    }
    let drawing = status.state == ingame::DLL_DRAWING && state.frames_changed.elapsed() < Duration::from_millis(1500);
    let text = if drawing {
        format!("Drawing inside the game (DirectX {})", status.api)
    } else if status.state == ingame::DLL_FAILED {
        format!("Could not draw in this game: details in overlay-{}.log in SessionScope's data folder", game.pid)
    } else if !state.loaded {
        "Starts when the game shows its first frames".to_string()
    } else {
        "Loaded: waiting for the game to draw".to_string()
    };
    set_status(app, Some((game.game_id, text)));
    drawing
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

/// Windows' display scale of the monitor showing `hwnd`, and its height (physical px).
fn monitor_scale(app: &AppHandle, hwnd: isize) -> Option<(f64, u32)> {
    let (left, top, _, bottom) = win::monitor_rect(hwnd)?;
    let scale = app
        .available_monitors()
        .ok()?
        .into_iter()
        .find(|m| m.position().x == left && m.position().y == top)
        .map(|m| m.scale_factor())?;
    Some((scale, (bottom - top).max(0) as u32))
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
