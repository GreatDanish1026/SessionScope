//! App shell: settings, Start with Windows, tray icon and the main window's
//! life cycle. When SessionScope goes to the tray its window is destroyed (no
//! WebView memory while you play) and rebuilt from the config on Open.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WebviewWindowBuilder, Wry};

use crate::games;
use crate::monitor::Monitor;

pub const MINIMIZED_ARG: &str = "--minimized";
const SETTINGS_KEY: &str = "app_settings";
const TRAY_ID: &str = "main";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    /// The close button sends SessionScope to the tray instead of quitting.
    pub close_to_tray: bool,
    /// Minimizing sends SessionScope to the tray.
    pub minimize_to_tray: bool,
    /// Asked to join Performance Log Users; waiting for the next sign-in.
    pub capture_group_requested: bool,
    /// Download missing cover art from Steam's store (names / app ids only).
    pub fetch_art: bool,
    /// The first-run setup page was finished (or skipped).
    pub setup_done: bool,
    /// Delete whole sessions older than this many days (None: keep).
    pub keep_sessions_days: Option<u32>,
    /// Drop per-second timelines older than this many days, keeping the
    /// session summary (None: keep).
    pub keep_timelines_days: Option<u32>,
    /// A Windows notification with the numbers when a session ends.
    pub notify_session_end: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            close_to_tray: true,
            minimize_to_tray: false,
            capture_group_requested: false,
            fetch_art: true,
            setup_done: false,
            keep_sessions_days: None,
            keep_timelines_days: None,
            notify_session_end: true,
        }
    }
}

pub fn load_settings(conn: &Connection) -> AppSettings {
    let mut settings: AppSettings = games::get_setting(conn, SETTINGS_KEY).unwrap_or_default();
    // Installs from before the setup page already have sessions: no setup.
    if !settings.setup_done
        && conn.query_row("SELECT EXISTS(SELECT 1 FROM sessions)", [], |r| r.get::<_, bool>(0)).unwrap_or(false)
    {
        settings.setup_done = true;
        let _ = save_settings(conn, &settings);
    }
    settings
}

pub fn save_settings(conn: &Connection, settings: &AppSettings) -> Result<(), String> {
    games::set_setting(conn, SETTINGS_KEY, settings)
}

fn short_duration(ms: i64) -> String {
    let m = (ms + 30_000) / 60_000;
    if m >= 60 {
        format!("{} h {} m", m / 60, m % 60)
    } else {
        format!("{} m", m.max(1))
    }
}

/// Text of the session-end notification, or None for sessions too short to
/// be worth one (launchers, crashes at start).
pub fn session_end_text(
    game: &str,
    duration_ms: i64,
    avg_fps: Option<f64>,
    low_1pct: Option<f64>,
    stutters: Option<i64>,
) -> Option<(String, String)> {
    if duration_ms < 60_000 {
        return None;
    }
    let title = format!("{game} · {}", short_duration(duration_ms));
    let body = match avg_fps {
        Some(avg) => {
            let stutters = stutters.unwrap_or(0);
            format!(
                "{avg:.0} fps average · 1% low {} · {stutters} stutter{}",
                low_1pct.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into()),
                if stutters == 1 { "" } else { "s" }
            )
        }
        None => "Play time logged. No frame data this time.".into(),
    };
    Some((title, body))
}

/// Shows the session-end notification if it is turned on.
pub fn notify_session_end(app: &AppHandle, conn: &Connection, session_id: i64) {
    let Some(shell) = app.try_state::<Shell>() else { return };
    if !shell.settings().notify_session_end {
        return;
    }
    let row = conn.query_row(
        "SELECT g.name, COALESCE(s.ended_at, s.started_at) - s.started_at, s.avg_fps, s.low_1pct_fps, s.stutter_count
         FROM sessions s JOIN games g ON g.id = s.game_id WHERE s.id = ?1",
        [session_id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    );
    if let Ok((game, duration, avg, low, stutters)) = row {
        if let Some((title, body)) = session_end_text(&game, duration, avg, low, stutters) {
            let _ = crate::notify::show(app, &title, &body, Some(session_id));
        }
    }
}

/// Shell state shared by the tray, window events and commands.
pub struct Shell {
    pub settings: Mutex<AppSettings>,
    /// The window is being sent to the tray: keep the app alive.
    to_tray: AtomicBool,
    pause_item: CheckMenuItem<Wry>,
    autostart_item: CheckMenuItem<Wry>,
}

impl Shell {
    pub fn settings(&self) -> AppSettings {
        self.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

// ---------------------------------------------------------------- Start with Windows

/// Start with Windows uses the per-user Run key: no admin, no UAC. Frame
/// capture without admin comes from Performance Log Users membership.
pub mod autostart {
    #[cfg(windows)]
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "SessionScope";

    #[derive(Debug, Clone, serde::Serialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    pub struct State {
        pub enabled: bool,
        /// Starts in the tray (registered with --minimized).
        pub minimized: bool,
        /// Registered for another copy of SessionScope (moved or other build).
        pub other_exe: bool,
        /// That other copy's exe is gone (SessionScope moved): the entry can
        /// follow this copy. A copy that still exists keeps the entry.
        pub other_exe_missing: bool,
    }

    /// The exe path in a Run value: `"C:\path\app.exe" --minimized`.
    pub(crate) fn registered_exe(value: &str) -> Option<&str> {
        let v = value.trim();
        match v.strip_prefix('"') {
            Some(rest) => rest.split('"').next(),
            None => v.split_whitespace().next(),
        }
        .filter(|p| !p.is_empty())
    }

    fn command(minimized: bool) -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| format!("Could not find SessionScope's exe: {e}"))?;
        let mut cmd = format!("\"{}\"", exe.display());
        if minimized {
            cmd.push(' ');
            cmd.push_str(super::MINIMIZED_ARG);
        }
        Ok(cmd)
    }

    #[cfg(windows)]
    pub fn state() -> State {
        let value: Option<String> = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(RUN_KEY)
            .and_then(|k| k.get_value(VALUE))
            .ok();
        match value {
            None => State { enabled: false, minimized: true, other_exe: false, other_exe_missing: false },
            Some(v) => {
                let exe = std::env::current_exe().map(|p| p.display().to_string().to_lowercase()).unwrap_or_default();
                let other_exe = !v.to_lowercase().contains(&exe);
                State {
                    enabled: true,
                    minimized: v.contains(super::MINIMIZED_ARG),
                    other_exe,
                    other_exe_missing: other_exe && registered_exe(&v).is_some_and(|p| !std::path::Path::new(p).exists()),
                }
            }
        }
    }

    #[cfg(windows)]
    pub fn set(enabled: bool, minimized: bool) -> Result<(), String> {
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(RUN_KEY)
            .map_err(|e| format!("Could not open the Windows startup list: {e}"))?;
        if enabled {
            key.set_value(VALUE, &command(minimized)?)
                .map_err(|e| format!("Could not add SessionScope to startup: {e}"))
        } else {
            match key.delete_value(VALUE) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("Could not remove SessionScope from startup: {e}")),
            }
        }
    }

    #[cfg(not(windows))]
    pub fn state() -> State {
        State { enabled: false, minimized: true, other_exe: false, other_exe_missing: false }
    }

    #[cfg(not(windows))]
    pub fn set(_enabled: bool, _minimized: bool) -> Result<(), String> {
        Err("Windows only.".into())
    }
}

// ---------------------------------------------------------------- window

/// Opens (or rebuilds) the main window and brings it to the front.
pub fn show_main(app: &AppHandle) {
    if let Some(shell) = app.try_state::<Shell>() {
        shell.to_tray.store(false, Ordering::SeqCst);
    }
    let window = match app.get_webview_window("main") {
        Some(w) => w,
        None => {
            let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main").cloned() else {
                return;
            };
            match WebviewWindowBuilder::from_config(app, &config).and_then(|b| b.build()) {
                Ok(w) => w,
                Err(e) => {
                    eprintln!("Could not open the window: {e}");
                    return;
                }
            }
        }
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

/// Sends the app to the tray: the window (and its WebView) is destroyed.
pub fn hide_to_tray(app: &AppHandle) {
    if let Some(shell) = app.try_state::<Shell>() {
        shell.to_tray.store(true, Ordering::SeqCst);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.destroy();
    }
}

/// Window events: minimize-to-tray (close-to-tray is decided at exit time).
pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if window.label() != "main" {
        return;
    }
    if let tauri::WindowEvent::Destroyed = event {
        let app = window.app_handle();
        if !keep_running(app) {
            app.exit(0);
        }
        return;
    }
    if let tauri::WindowEvent::Resized(_) = event {
        let app = window.app_handle();
        let minimize_to_tray = app.try_state::<Shell>().map(|s| s.settings().minimize_to_tray).unwrap_or(false);
        if minimize_to_tray && window.is_minimized().unwrap_or(false) {
            let app = app.clone();
            // Destroy outside the event callback.
            std::thread::spawn(move || {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || hide_to_tray(&handle));
            });
        }
    }
}

/// The last window closed: stay in the tray or quit.
pub fn keep_running(app: &AppHandle) -> bool {
    app.try_state::<Shell>()
        .map(|s| s.to_tray.load(Ordering::SeqCst) || s.settings().close_to_tray)
        .unwrap_or(false)
}

// ---------------------------------------------------------------- tray

pub fn create_tray(app: &AppHandle, settings: AppSettings) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open SessionScope", true, None::<&str>)?;
    let pause = CheckMenuItem::with_id(app, "pause", "Pause tracking", true, false, None::<&str>)?;
    let autostart_item = CheckMenuItem::with_id(
        app,
        "autostart",
        "Start with Windows",
        true,
        autostart::state().enabled,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit SessionScope", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &PredefinedMenuItem::separator(app)?,
            &pause,
            &autostart_item,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("SessionScope: watching for games")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "pause" => {
                let paused = app.try_state::<Monitor>().map(|m| !m.paused()).unwrap_or(false);
                set_paused(app, paused);
            }
            "autostart" => {
                let state = autostart::state();
                let result = autostart::set(!state.enabled, state.minimized);
                sync_autostart_item(app);
                if let Err(e) = result {
                    eprintln!("{e}");
                }
                let _ = app.emit("settings-changed", ());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;

    app.manage(Shell {
        settings: Mutex::new(settings),
        to_tray: AtomicBool::new(false),
        pause_item: pause,
        autostart_item,
    });
    Ok(())
}

pub fn set_paused(app: &AppHandle, paused: bool) {
    if let Some(monitor) = app.try_state::<Monitor>() {
        monitor.set_paused(paused);
    }
    if let Some(shell) = app.try_state::<Shell>() {
        let _ = shell.pause_item.set_checked(paused);
    }
    set_tooltip(
        app,
        if paused { "SessionScope: tracking paused" } else { "SessionScope: watching for games" },
    );
    let _ = app.emit("paused-changed", paused);
}

pub fn sync_autostart_item(app: &AppHandle) {
    if let Some(shell) = app.try_state::<Shell>() {
        let _ = shell.autostart_item.set_checked(autostart::state().enabled);
    }
}

pub fn set_tooltip(app: &AppHandle, text: &str) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_values_give_their_exe() {
        use autostart::registered_exe;
        assert_eq!(
            registered_exe(r#""C:\Users\a\AppData\Local\SessionScope\sessionscope.exe" --minimized"#),
            Some(r"C:\Users\a\AppData\Local\SessionScope\sessionscope.exe")
        );
        assert_eq!(registered_exe(r"C:\Tools\sessionscope.exe --minimized"), Some(r"C:\Tools\sessionscope.exe"));
        assert_eq!(registered_exe("  "), None);
    }

    #[test]
    fn session_end_text_skips_short_sessions_and_reads_well() {
        assert_eq!(session_end_text("A", 59_000, Some(60.0), Some(40.0), Some(2)), None);
        let (title, body) = session_end_text("Game", 83 * 60_000, Some(97.4), Some(61.2), Some(1)).unwrap();
        assert_eq!(title, "Game · 1 h 23 m");
        assert_eq!(body, "97 fps average · 1% low 61 · 1 stutter");
        let (_, body) = session_end_text("Game", 5 * 60_000, None, None, None).unwrap();
        assert!(body.contains("No frame data"));
    }
}
