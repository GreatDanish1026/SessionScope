mod analysis;
mod applog;
mod art;
mod candidates;
mod compare;
mod capture;
mod db;
mod export;
mod framestats;
mod gpu;
mod idle;
mod ingame;
mod games;
mod library;
mod matcher;
mod monitor;
mod notify;
mod overlay;
mod presentmon;
mod procs;
mod retention;
mod rtss;
pub mod sensors;
mod shell;
mod system;
mod telemetry;
mod tracker;
mod version;
mod whats_new;
mod setup;
mod dxvk;
mod experiments;
pub mod gamedriver;
mod nvdrs;
mod pccheck;
mod platform;

use std::path::PathBuf;
use std::sync::Mutex;

use rusqlite::Connection;
use serde::Serialize;
use tauri::{Emitter, Manager};

use monitor::{LiveSession, Monitor, ScanInfo};

pub struct AppState {
    db: Mutex<Connection>,
    db_path: PathBuf,
    data_dir: PathBuf,
    log: applog::AppLog,
}

type CmdResult<T> = Result<T, String>;

fn with_db<T>(state: &AppState, f: impl FnOnce(&Connection) -> CmdResult<T>) -> CmdResult<T> {
    let conn = state.db.lock().map_err(|_| "The database lock is poisoned.".to_string())?;
    f(&conn)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DatabaseStatus {
    path: String,
    schema_version: i64,
    latest_version: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppStatus {
    version: String,
    data_dir: String,
    log_path: String,
    elevated: bool,
    database: Result<DatabaseStatus, String>,
    present_mon: presentmon::ProviderStatus,
}

#[tauri::command]
fn get_app_status(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> AppStatus {
    let database = with_db(&state, db::schema_version).map(|schema_version| DatabaseStatus {
        path: state.db_path.display().to_string(),
        schema_version,
        latest_version: db::latest_version(),
    });
    AppStatus {
        version: app.package_info().version.to_string(),
        data_dir: state.data_dir.display().to_string(),
        log_path: state.log.path().display().to_string(),
        elevated: system::is_elevated(),
        database,
        present_mon: presentmon::status(&app),
    }
}

#[tauri::command]
fn get_live_sessions(monitor: tauri::State<'_, Monitor>) -> Vec<LiveSession> {
    monitor.live()
}

#[tauri::command]
fn get_scan_info(monitor: tauri::State<'_, Monitor>) -> Option<ScanInfo> {
    monitor.scan_info()
}

#[tauri::command]
fn rescan_library(monitor: tauri::State<'_, Monitor>) {
    monitor.request_rescan();
}

#[tauri::command]
fn list_games(state: tauri::State<'_, AppState>) -> CmdResult<Vec<games::GameRow>> {
    with_db(&state, games::list_games)
}

#[tauri::command]
fn recent_sessions(state: tauri::State<'_, AppState>, limit: Option<i64>) -> CmdResult<Vec<games::SessionRow>> {
    with_db(&state, |conn| games::recent_sessions(conn, limit.unwrap_or(20).clamp(1, 500)))
}

#[tauri::command]
fn guess_game_name(path: String) -> String {
    games::guess_game_name(std::path::Path::new(&path))
}

/// Adds a game by its exe (emulators, games no store knows). Returns its id.
#[tauri::command]
fn add_game(state: tauri::State<'_, AppState>, monitor: tauri::State<'_, Monitor>, path: String, name: String) -> CmdResult<i64> {
    let id = with_db(&state, |conn| games::add_manual_game(conn, std::path::Path::new(&path), &name))?;
    state.log.line(format!("Game added by hand: {} ({path})", name.trim()));
    monitor.request_rescan();
    Ok(id)
}

#[tauri::command]
fn rename_game(state: tauri::State<'_, AppState>, monitor: tauri::State<'_, Monitor>, game_id: i64, name: String) -> CmdResult<()> {
    with_db(&state, |conn| games::rename_manual_game(conn, game_id, &name))?;
    monitor.request_rescan();
    Ok(())
}

#[tauri::command]
fn get_track_prompt(monitor: tauri::State<'_, Monitor>) -> Option<candidates::Candidate> {
    monitor.track_prompt()
}

/// Answers "Track this as a game?": track (with a name), not a game (never
/// asked again), or neither (`track` None: asked again next time it qualifies
/// after a restart).
#[tauri::command]
fn answer_track_prompt(
    state: tauri::State<'_, AppState>,
    monitor: tauri::State<'_, Monitor>,
    track: Option<bool>,
    name: Option<String>,
) -> CmdResult<Option<i64>> {
    let Some(prompt) = monitor.track_prompt() else { return Ok(None) };
    let path = std::path::PathBuf::from(&prompt.path);
    let result = match track {
        Some(true) => {
            let name = name.unwrap_or(prompt.name.clone());
            let id = with_db(&state, |conn| games::add_manual_game(conn, &path, &name))?;
            state.log.line(format!("Tracking {} as a game: {}", prompt.exe, name.trim()));
            monitor.request_rescan();
            Some(id)
        }
        Some(false) => {
            with_db(&state, |conn| games::mark_not_a_game(conn, &path))?;
            state.log.line(format!("{} marked as not a game", prompt.exe));
            None
        }
        None => None,
    };
    monitor.clear_track_prompt();
    Ok(result)
}

#[tauri::command]
fn set_game_ignored(
    state: tauri::State<'_, AppState>,
    monitor: tauri::State<'_, Monitor>,
    game_id: i64,
    ignored: bool,
) -> CmdResult<()> {
    with_db(&state, |conn| games::set_game_ignored(conn, game_id, ignored))?;
    monitor.request_rescan();
    Ok(())
}

#[tauri::command]
fn get_library_folders(state: tauri::State<'_, AppState>) -> CmdResult<Vec<String>> {
    with_db(&state, |conn| {
        Ok(games::library_folders(conn)
            .into_iter()
            .map(|p| p.display().to_string())
            .collect())
    })
}

#[tauri::command]
fn set_library_folders(
    state: tauri::State<'_, AppState>,
    monitor: tauri::State<'_, Monitor>,
    folders: Vec<String>,
) -> CmdResult<()> {
    let mut clean: Vec<String> = Vec::new();
    for folder in folders {
        let folder = folder.trim().to_string();
        if folder.is_empty() {
            continue;
        }
        if !std::path::Path::new(&folder).is_dir() {
            return Err(format!("Not a folder: {folder}"));
        }
        let key = library::normalize_dir(std::path::Path::new(&folder));
        if !clean.iter().any(|c| library::normalize_dir(std::path::Path::new(c)) == key) {
            clean.push(folder);
        }
    }
    with_db(&state, |conn| games::set_setting(conn, games::LIBRARY_FOLDERS, &clean))?;
    state.log.line(format!("Library folders set: {}", clean.join("; ")));
    monitor.request_rescan();
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    close_to_tray: bool,
    minimize_to_tray: bool,
    autostart: shell::autostart::State,
    paused: bool,
    /// elevated | perf-log-users | none
    capture_rights: &'static str,
    /// Joined Performance Log Users; active after the next sign-in.
    capture_group_pending: bool,
    fetch_art: bool,
    setup_done: bool,
    keep_sessions_days: Option<u32>,
    keep_timelines_days: Option<u32>,
    notify_session_end: bool,
}

fn settings_view(app: &tauri::AppHandle) -> SettingsView {
    let settings = app.state::<shell::Shell>().settings();
    let rights = system::capture_rights();
    SettingsView {
        close_to_tray: settings.close_to_tray,
        minimize_to_tray: settings.minimize_to_tray,
        autostart: shell::autostart::state(),
        paused: app.state::<Monitor>().paused(),
        capture_rights: rights,
        capture_group_pending: settings.capture_group_requested && rights == "none",
        fetch_art: settings.fetch_art,
        setup_done: settings.setup_done,
        keep_sessions_days: settings.keep_sessions_days,
        keep_timelines_days: settings.keep_timelines_days,
        notify_session_end: settings.notify_session_end,
    }
}

#[tauri::command]
fn get_settings(app: tauri::AppHandle) -> SettingsView {
    settings_view(&app)
}

#[tauri::command]
fn set_tray_options(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    close_to_tray: bool,
    minimize_to_tray: bool,
) -> CmdResult<SettingsView> {
    let shell = app.state::<shell::Shell>();
    let mut settings = shell.settings();
    settings.close_to_tray = close_to_tray;
    settings.minimize_to_tray = minimize_to_tray;
    with_db(&state, |conn| shell::save_settings(conn, &settings))?;
    if let Ok(mut s) = shell.settings.lock() {
        *s = settings;
    }
    Ok(settings_view(&app))
}

#[tauri::command]
fn set_autostart(app: tauri::AppHandle, state: tauri::State<'_, AppState>, enabled: bool, minimized: bool) -> CmdResult<SettingsView> {
    shell::autostart::set(enabled, minimized)?;
    shell::sync_autostart_item(&app);
    state.log.line(if enabled {
        format!("{} on{}", platform::autostart::LABEL, if minimized { " (in the tray)" } else { "" })
    } else {
        format!("{} off", platform::autostart::LABEL)
    });
    Ok(settings_view(&app))
}

#[tauri::command]
fn set_paused(app: tauri::AppHandle, paused: bool) -> SettingsView {
    shell::set_paused(&app, paused);
    settings_view(&app)
}

/// One UAC prompt; blocks until the prompt is answered.
#[tauri::command]
async fn join_perf_log_users(app: tauri::AppHandle) -> CmdResult<SettingsView> {
    tauri::async_runtime::spawn_blocking(system::join_perf_log_users)
        .await
        .map_err(|e| e.to_string())??;
    let state = app.state::<AppState>();
    state.log.line("Joined Performance Log Users (active after the next sign-in)");
    let shell = app.state::<shell::Shell>();
    let mut settings = shell.settings();
    settings.capture_group_requested = true;
    with_db(&state, |conn| shell::save_settings(conn, &settings))?;
    if let Ok(mut s) = shell.settings.lock() {
        *s = settings;
    }
    Ok(settings_view(&app))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OverlayView {
    settings: overlay::OverlaySettings,
    rtss_running: bool,
    /// Names of the games drawn by the in-game overlay.
    in_game_names: Vec<String>,
    /// The desktop binds the hotkey (Linux: the shortcut portal); Settings shows
    /// `hotkey_bound` and opens the desktop's settings instead of editing it.
    hotkey_desktop: bool,
    hotkey_bound: Option<String>,
}

fn overlay_view(app: &tauri::AppHandle) -> OverlayView {
    let settings = app.state::<overlay::Overlay>().settings();
    let in_game_names = app
        .try_state::<AppState>()
        .and_then(|state| {
            let conn = state.db.lock().ok()?;
            Some(
                settings
                    .in_game_games
                    .iter()
                    .filter_map(|id| conn.query_row("SELECT name FROM games WHERE id = ?1", [id], |r| r.get(0)).ok())
                    .collect(),
            )
        })
        .unwrap_or_default();
    OverlayView {
        settings,
        rtss_running: rtss::running(),
        in_game_names,
        hotkey_desktop: platform::hotkey::DESKTOP_OWNED,
        hotkey_bound: platform::hotkey::bound(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InGameView {
    on: bool,
    /// Why it can't be turned on (anti-cheat), if so.
    blocked: Option<String>,
    /// While the game runs: what the in-game overlay is doing.
    status: Option<String>,
}

fn in_game_view(app: &tauri::AppHandle, state: &AppState, game_id: i64) -> CmdResult<InGameView> {
    let overlay = app.state::<overlay::Overlay>();
    let on = overlay.settings().in_game_games.contains(&game_id);
    let blocked = with_db(state, |conn| Ok(ingame::blocked_reason(conn, game_id)))?;
    let status = overlay
        .in_game_status
        .lock()
        .ok()
        .and_then(|s| s.as_ref().filter(|(id, _)| *id == game_id).map(|(_, text)| text.clone()));
    Ok(InGameView { on, blocked, status })
}

#[tauri::command]
fn get_in_game_overlay(app: tauri::AppHandle, state: tauri::State<'_, AppState>, game_id: i64) -> CmdResult<InGameView> {
    in_game_view(&app, &state, game_id)
}

/// Turns the in-game overlay on or off for one game (refused for anti-cheat games).
#[tauri::command]
fn set_in_game_overlay(app: tauri::AppHandle, state: tauri::State<'_, AppState>, game_id: i64, on: bool) -> CmdResult<InGameView> {
    if on {
        if let Some(reason) = with_db(&state, |conn| Ok(ingame::blocked_reason(conn, game_id)))? {
            return Err(reason);
        }
    }
    let overlay = app.state::<overlay::Overlay>();
    let mut settings = overlay.settings();
    settings.in_game_games.retain(|id| *id != game_id);
    if on {
        settings.in_game_games.push(game_id);
    }
    let settings = settings.clean();
    with_db(&state, |conn| overlay::save_settings(conn, &settings))?;
    if let Ok(mut s) = overlay.settings.lock() {
        *s = settings;
    }
    state.log.line(format!("In-game overlay {} for game {game_id}", if on { "on" } else { "off" }));
    in_game_view(&app, &state, game_id)
}

#[tauri::command]
fn get_session_detail(state: tauri::State<'_, AppState>, session_id: i64) -> CmdResult<analysis::SessionDetail> {
    with_db(&state, |conn| analysis::session_detail(conn, session_id))
}

#[tauri::command]
fn list_sessions(state: tauri::State<'_, AppState>, game_id: Option<i64>, limit: Option<i64>) -> CmdResult<Vec<games::SessionRow>> {
    with_db(&state, |conn| games::list_sessions(conn, game_id, limit.unwrap_or(500)))
}

#[tauri::command]
fn set_session_notes(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    session_id: i64,
    notes: String,
    tags: Vec<String>,
) -> CmdResult<()> {
    with_db(&state, |conn| analysis::set_notes(conn, session_id, &notes, &tags))?;
    let _ = app.emit("sessions-changed", ());
    Ok(())
}

#[tauri::command]
fn delete_session(app: tauri::AppHandle, state: tauri::State<'_, AppState>, session_id: i64) -> CmdResult<()> {
    with_db(&state, |conn| {
        retention::delete_session(conn, session_id)?;
        retention::compact_if_worth_it(conn);
        Ok(())
    })?;
    state.log.line(format!("Session {session_id} deleted"));
    let _ = app.emit("sessions-changed", ());
    Ok(())
}

#[tauri::command]
fn delete_game_history(app: tauri::AppHandle, state: tauri::State<'_, AppState>, game_id: i64) -> CmdResult<usize> {
    let n = with_db(&state, |conn| {
        let n = retention::delete_game_history(conn, game_id)?;
        retention::compact(conn);
        Ok(n)
    })?;
    state.log.line(format!("Game {game_id}: {n} sessions deleted"));
    let _ = app.emit("sessions-changed", ());
    Ok(n)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DataInfo {
    database_bytes: i64,
    sessions: i64,
    oldest_session: Option<i64>,
    data_dir: String,
    /// Hours of play with per-second timelines (most of the file).
    timeline_hours: f64,
}

#[tauri::command]
fn get_data_info(state: tauri::State<'_, AppState>) -> CmdResult<DataInfo> {
    let data_dir = state.data_dir.display().to_string();
    with_db(&state, |conn| {
        let (sessions, oldest_session) = retention::session_count_and_oldest(conn);
        Ok(DataInfo {
            database_bytes: retention::database_bytes(conn),
            sessions,
            oldest_session,
            data_dir,
            timeline_hours: retention::timeline_hours(conn),
        })
    })
}

/// Saves the retention limits and applies them right away.
#[tauri::command]
fn set_retention(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    keep_sessions_days: Option<u32>,
    keep_timelines_days: Option<u32>,
) -> CmdResult<SettingsView> {
    let shell = app.state::<shell::Shell>();
    let mut settings = shell.settings();
    settings.keep_sessions_days = keep_sessions_days;
    settings.keep_timelines_days = keep_timelines_days;
    with_db(&state, |conn| shell::save_settings(conn, &settings))?;
    if let Ok(mut s) = shell.settings.lock() {
        *s = settings;
    }
    state.log.line(format!("Retention: sessions {keep_sessions_days:?} days, timelines {keep_timelines_days:?} days"));
    run_retention(&app);
    Ok(settings_view(&app))
}

/// Applies the retention limits now; compacts the database when it removed
/// anything.
fn run_retention(app: &tauri::AppHandle) {
    let settings = app.state::<shell::Shell>().settings();
    if settings.keep_sessions_days.is_none() && settings.keep_timelines_days.is_none() {
        return;
    }
    let state = app.state::<AppState>();
    let result = with_db(&state, |conn| {
        let done = retention::apply(conn, settings.keep_sessions_days, settings.keep_timelines_days, games::now_ms())?;
        if done.sessions + done.timelines > 0 {
            retention::compact(conn);
        }
        Ok(done)
    });
    match result {
        Ok(done) if done.sessions + done.timelines > 0 => {
            state.log.line(format!(
                "Retention removed {} old sessions and {} old timelines",
                done.sessions, done.timelines
            ));
            let _ = app.emit("sessions-changed", ());
        }
        Ok(_) => {}
        Err(e) => state.log.line(format!("Retention failed: {e}")),
    }
}

#[tauri::command]
fn set_notify_session_end(app: tauri::AppHandle, state: tauri::State<'_, AppState>, enabled: bool) -> CmdResult<SettingsView> {
    let shell = app.state::<shell::Shell>();
    let mut settings = shell.settings();
    settings.notify_session_end = enabled;
    with_db(&state, |conn| shell::save_settings(conn, &settings))?;
    if let Ok(mut s) = shell.settings.lock() {
        *s = settings;
    }
    Ok(settings_view(&app))
}

/// Shows what a session-end notification looks like (Settings button).
#[tauri::command]
fn test_notification(app: tauri::AppHandle) -> CmdResult<()> {
    let (title, body) = shell::session_end_text("Your game", 83 * 60_000, Some(97.4), Some(61.2), Some(4)).unwrap_or_default();
    notify::show(&app, &title, &body, None)
}

/// CPU temperature: what is set up and what the helper reports.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CpuTempStatus {
    /// amd | intel | other
    cpu: &'static str,
    pawnio_installed: bool,
    set_up: bool,
    /// The helper in Program Files is older than this app (setup again).
    outdated: bool,
    /// Windows: a helper to set up (and remove). Linux reads hwmon as is.
    needs_setup: bool,
    /// ok | waiting | pawnio-missing | module-missing | unsupported | driver-error
    helper: &'static str,
    temp_c: Option<f64>,
}

fn exe_dir() -> CmdResult<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .ok_or_else(|| "Could not find SessionScope's folder".to_string())
}

#[tauri::command]
async fn get_gpu_sources() -> Vec<telemetry::GpuSource> {
    tauri::async_runtime::spawn_blocking(telemetry::describe_gpus).await.unwrap_or_default()
}

#[tauri::command]
fn get_cpu_temp_status() -> CpuTempStatus {
    use sensors::{Cpu, HelperStatus};
    // Linux reads the kernel's sensors directly: nothing to install.
    let installed = if cfg!(windows) { sensors::installed_version() } else { Some(sensors::PROTOCOL.to_string()) };
    let reading = sensors::Reader::new().read();
    CpuTempStatus {
        cpu: match sensors::detect_cpu() {
            Cpu::AmdZen { .. } => "amd",
            Cpu::Intel => "intel",
            Cpu::Other => "other",
        },
        pawnio_installed: !cfg!(windows) || sensors::pawnio_installed(),
        set_up: installed.is_some(),
        outdated: installed.as_deref().is_some_and(|v| v != sensors::PROTOCOL.to_string()),
        needs_setup: cfg!(windows),
        helper: match reading.as_ref().map(|r| r.status) {
            None => "waiting",
            Some(HelperStatus::Ok) => "ok",
            Some(HelperStatus::PawnIoMissing) => "pawnio-missing",
            Some(HelperStatus::ModuleMissing) => "module-missing",
            Some(HelperStatus::UnsupportedCpu) => "unsupported",
            Some(HelperStatus::DriverError) => "driver-error",
        },
        temp_c: reading.and_then(|r| r.cpu_c),
    }
}

/// One Windows (UAC) prompt: copies the helper into Program Files and
/// registers its task, then starts it.
#[tauri::command]
async fn setup_cpu_temp(state: tauri::State<'_, AppState>) -> CmdResult<()> {
    let dir = exe_dir()?;
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) => format!("{d}\\{u}"),
        (_, Ok(u)) => u,
        _ => return Err("Could not tell who is signed in".into()),
    };
    let args = format!(
        "--sensors-install --source \"{}\" --user \"{}\"",
        dir.display(),
        user,
    );
    let result = tauri::async_runtime::spawn_blocking(move || {
        sensors::run_elevated(&dir, &args)?;
        sensors::start_helper()
    })
    .await
    .map_err(|e| e.to_string())?;
    match &result {
        Ok(()) => state.log.line("CPU temperature helper set up"),
        Err(e) => state.log.line(format!("CPU temperature setup failed: {e}")),
    }
    result
}

/// One Windows (UAC) prompt: removes the task and the Program Files copy.
#[tauri::command]
async fn remove_cpu_temp(state: tauri::State<'_, AppState>) -> CmdResult<()> {
    let dir = exe_dir()?;
    let result = tauri::async_runtime::spawn_blocking(move || sensors::run_elevated(&dir, "--sensors-uninstall"))
        .await
        .map_err(|e| e.to_string())?;
    if result.is_ok() {
        state.log.line("CPU temperature helper removed");
    }
    result
}

/// A session a clicked notification asked to open before the window loaded.
#[tauri::command]
fn take_pending_open() -> Option<i64> {
    notify::take_pending_open()
}

#[tauri::command]
fn export_session(state: tauri::State<'_, AppState>, session_id: i64, path: String) -> CmdResult<usize> {
    let path = PathBuf::from(path);
    let n = with_db(&state, |conn| export::session(conn, session_id, &path))?;
    state.log.line(format!("Session {session_id} exported to {}", path.display()));
    Ok(n)
}

#[tauri::command]
fn export_sessions(state: tauri::State<'_, AppState>, path: String) -> CmdResult<usize> {
    let path = PathBuf::from(path);
    let n = with_db(&state, |conn| export::all_sessions(conn, &path))?;
    state.log.line(format!("{n} sessions exported to {}", path.display()));
    Ok(n)
}

const REPO_URL: &str = "https://github.com/GreatDanish1026/SessionScope";

/// Opens one of a fixed set of places (never a path or URL from the page).
#[cfg(target_os = "linux")]
#[tauri::command]
async fn open_target(state: tauri::State<'_, AppState>, target: String) -> CmdResult<()> {
    use platform::open::{open, Place};
    let place = match target.as_str() {
        "data" => Place::Folder(state.data_dir.clone()),
        "log" => Place::File(state.log.path().clone()),
        "repo" => Place::Url(REPO_URL.to_string()),
        "releases" => Place::Url(format!("{REPO_URL}/releases")),
        "issues" => Place::Url(format!("{REPO_URL}/issues")),
        "license" => Place::Url(format!("{REPO_URL}/blob/main/LICENSE")),
        other => return Err(format!("Unknown place: {other}")),
    };
    open(place).await
}

/// Opens one of a fixed set of places (never a path or URL from the page).
#[cfg(windows)]
#[tauri::command]
fn open_target(state: tauri::State<'_, AppState>, target: String) -> CmdResult<()> {
    let arg = match target.as_str() {
        "data" => state.data_dir.display().to_string(),
        "log" => format!("/select,{}", state.log.path().display()),
        "repo" => REPO_URL.to_string(),
        "releases" => format!("{REPO_URL}/releases"),
        "issues" => format!("{REPO_URL}/issues"),
        "license" => format!("{REPO_URL}/blob/main/LICENSE"),
        other => match pccheck::settings_uri(other) {
            Some(uri) => uri.to_string(),
            None => return Err(format!("Unknown place: {other}")),
        },
    };
    std::process::Command::new(sensors::windows_dir().join("explorer.exe"))
        .arg(arg)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open it: {e}"))
}

#[tauri::command]
fn all_session_tags(state: tauri::State<'_, AppState>) -> CmdResult<Vec<String>> {
    with_db(&state, |conn| Ok(analysis::all_tags(conn)))
}

#[tauri::command]
fn get_game_detail(state: tauri::State<'_, AppState>, game_id: i64) -> CmdResult<games::GameDetail> {
    with_db(&state, |conn| games::game_detail(conn, game_id))
}

/// Groups a game's sessions can be compared by (tags, versions, builds, drivers).
#[tauri::command]
fn get_compare_options(state: tauri::State<'_, AppState>, game_id: i64) -> CmdResult<Vec<compare::GroupOption>> {
    with_db(&state, |conn| compare::group_options(conn, game_id))
}

/// Two groups of a game's sessions side by side.
#[tauri::command]
fn compare_groups(
    state: tauri::State<'_, AppState>,
    game_id: i64,
    a: compare::GroupKey,
    b: compare::GroupKey,
) -> CmdResult<compare::Comparison> {
    with_db(&state, |conn| compare::compare(conn, game_id, &a, &b))
}

/// PC checks: Windows, BIOS and driver settings that affect games.
#[tauri::command]
async fn get_pc_checks(app: tauri::AppHandle) -> CmdResult<Vec<pccheck::Check>> {
    // NVAPI and SMBIOS reads take a moment: off the main thread.
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        with_db(&state, |conn| Ok(pccheck::checks(conn)))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A PC check's own action (only fixed ones; see pccheck.rs).
/// Runs `f` off the main thread: driver writes can wait for a Windows
/// permission prompt, and the window must keep drawing meanwhile.
async fn off_main<T: Send + 'static>(
    app: tauri::AppHandle,
    f: impl FnOnce(&AppState) -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        f(&state)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn run_pc_check_action(app: tauri::AppHandle, action: String) -> CmdResult<()> {
    off_main(app, move |state| run_pc_check_action_now(state, action)).await
}

fn run_pc_check_action_now(state: &AppState, action: String) -> CmdResult<()> {
    let result = match action.as_str() {
        "shader-cache-unlimited" => pccheck::shader_cache_unlimited(),
        other => Err(format!("Unknown action: {other}")),
    };
    state.log.line(format!("PC check action {action}: {}", result.as_ref().map(|_| "done".to_string()).unwrap_or_else(|e| e.clone())));
    result
}

#[tauri::command]
async fn get_game_driver_settings(app: tauri::AppHandle, game_id: i64) -> CmdResult<gamedriver::DriverSettings> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        with_db(&state, |conn| Ok(gamedriver::settings(conn, game_id)))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Sets one of a game's NVIDIA driver settings: `choice` 0 = Default,
/// i = the setting's i-th option; the frame cap takes `number`.
#[tauri::command]
async fn set_game_driver_setting(
    app: tauri::AppHandle,
    game_id: i64,
    setting: String,
    choice: usize,
    number: Option<u32>,
) -> CmdResult<()> {
    off_main(app, move |state| {
        let target = with_db(state, |conn| gamedriver::target(conn, game_id))?;
        let result = gamedriver::set_control(&target, &setting, choice, number);
        state.log.line(format!(
            "Driver setting {setting} = choice {choice}{} for game {game_id}: {}",
            number.map(|v| format!(" ({v})")).unwrap_or_default(),
            result.as_ref().map(|_| "saved".to_string()).unwrap_or_else(|e| e.clone())
        ));
        result
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GameExperiments {
    offers: Vec<experiments::Offer>,
    experiments: Vec<experiments::Experiment>,
}

#[tauri::command]
async fn get_experiments(app: tauri::AppHandle, game_id: i64) -> CmdResult<GameExperiments> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        dxvk::warm(with_db(&state, |conn| Ok(dxvk::to_read(conn, game_id)))?);
        with_db(&state, |conn| Ok(GameExperiments { offers: experiments::offers(conn, game_id), experiments: experiments::list(conn, game_id) }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn start_experiment(app: tauri::AppHandle, game_id: i64, name: String, trial: Option<String>) -> CmdResult<i64> {
    off_main(app, move |state| {
        if name == dxvk::DXVK {
            dxvk::warm(with_db(state, |conn| Ok(dxvk::to_read(conn, game_id)))?);
        }
        let result = with_db(state, |conn| experiments::start(conn, game_id, &name, trial.clone()));
        state.log.line(format!(
            "Experiment {name} ({}) for game {game_id}: {}",
            trial.unwrap_or_default(),
            result.as_ref().map(|id| format!("started, id {id}")).unwrap_or_else(|e| e.clone())
        ));
        result
    })
    .await
}

#[tauri::command]
async fn finish_experiment(app: tauri::AppHandle, id: i64, keep: bool) -> CmdResult<()> {
    off_main(app, move |state| {
        let result = with_db(state, |conn| experiments::finish(conn, id, keep));
        state.log.line(format!("Experiment {id} {}: {:?}", if keep { "kept" } else { "undone" }, result));
        result
    })
    .await
}

#[tauri::command]
fn delete_experiment(state: tauri::State<'_, AppState>, id: i64) -> CmdResult<()> {
    with_db(&state, |conn| experiments::delete(conn, id))
}

/// This version's notes when they have not been shown since the update.
#[tauri::command]
fn get_whats_new(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> CmdResult<Option<whats_new::WhatsNew>> {
    let version = app.package_info().version.to_string();
    let setup_done = app.state::<shell::Shell>().settings().setup_done;
    with_db(&state, |conn| Ok(whats_new::pending(conn, &version, setup_done)))
}

/// This version's notes, on request (Settings -> About).
#[tauri::command]
fn get_release_notes(app: tauri::AppHandle) -> Option<whats_new::WhatsNew> {
    whats_new::notes(&app.package_info().version.to_string())
}

#[tauri::command]
fn dismiss_whats_new(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> CmdResult<()> {
    let version = app.package_info().version.to_string();
    with_db(&state, |conn| {
        whats_new::mark_seen(conn, &version);
        Ok(())
    })
}

/// The first-run setup page is done; it does not show again.
#[tauri::command]
fn finish_setup(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> CmdResult<SettingsView> {
    let shell = app.state::<shell::Shell>();
    let mut settings = shell.settings();
    settings.setup_done = true;
    let version = app.package_info().version.to_string();
    with_db(&state, |conn| {
        whats_new::mark_seen(conn, &version);
        shell::save_settings(conn, &settings)
    })?;
    if let Ok(mut s) = shell.settings.lock() {
        *s = settings;
    }
    state.log.line("First-run setup finished");
    Ok(settings_view(&app))
}

/// Cover art downloads on/off; turning them on looks again for missing art.
#[tauri::command]
fn set_fetch_art(app: tauri::AppHandle, state: tauri::State<'_, AppState>, enabled: bool) -> CmdResult<SettingsView> {
    let shell = app.state::<shell::Shell>();
    let mut settings = shell.settings();
    settings.fetch_art = enabled;
    with_db(&state, |conn| shell::save_settings(conn, &settings))?;
    if let Ok(mut s) = shell.settings.lock() {
        *s = settings;
    }
    if enabled {
        art::refresh(&app, true);
    }
    Ok(settings_view(&app))
}

#[tauri::command]
fn get_overlay_settings(app: tauri::AppHandle) -> OverlayView {
    overlay_view(&app)
}

/// Saves overlay settings; a changed hotkey is registered first and an
/// unusable one (bad text, taken by another app) is refused.
#[tauri::command]
fn set_overlay_settings(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    settings: overlay::OverlaySettings,
) -> CmdResult<OverlayView> {
    let settings = settings.clean();
    let current = app.state::<overlay::Overlay>().settings();
    if settings.hotkey != current.hotkey {
        platform::hotkey::change(&app, &current.hotkey, &settings.hotkey)
            .map_err(|e| format!("Cannot use {} as the overlay hotkey: {e}", settings.hotkey))?;
    }
    with_db(&state, |conn| overlay::save_settings(conn, &settings))?;
    if let Ok(mut s) = app.state::<overlay::Overlay>().settings.lock() {
        *s = settings;
    }
    Ok(overlay_view(&app))
}

/// Opens the desktop's settings for the overlay hotkey (where the desktop binds it).
#[tauri::command]
fn configure_overlay_hotkey(app: tauri::AppHandle) -> CmdResult<()> {
    platform::hotkey::configure(&app).map_err(Into::into)
}

#[tauri::command]
fn overlay_content_size(app: tauri::AppHandle, width: f64, height: f64) {
    overlay::set_content_size(&app, width, height);
}

/// Hotkey: overlay on/off (saved, so it survives a restart).
fn toggle_overlay(app: &tauri::AppHandle) {
    let overlay = app.state::<overlay::Overlay>();
    let mut settings = overlay.settings();
    settings.enabled = !settings.enabled;
    if let Some(state) = app.try_state::<AppState>() {
        let _ = with_db(&state, |conn| overlay::save_settings(conn, &settings));
        state.log.line(format!("Overlay {}", if settings.enabled { "on" } else { "off" }));
    }
    if let Ok(mut s) = overlay.settings.lock() {
        *s = settings;
    }
    let _ = app.emit("overlay-settings-changed", ());
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();
    // First: a second launch hands over to the running copy. A debug build on
    // its own data folder (SESSIONSCOPE_DATA_DIR) runs beside the installed
    // copy for tests; release builds always hand over.
    if !(cfg!(debug_assertions) && std::env::var_os("SESSIONSCOPE_DATA_DIR").is_some()) {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !args.iter().any(|a| a == shell::MINIMIZED_ARG) {
                shell::show_main(app);
            }
        }));
    }
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        toggle_overlay(app);
                    }
                })
                .build(),
        )
        .on_window_event(shell::on_window_event)
        .setup(|app| {
            // SESSIONSCOPE_DATA_DIR points at another data folder (tests, portable use).
            let data_dir = match std::env::var_os("SESSIONSCOPE_DATA_DIR") {
                Some(dir) => std::path::PathBuf::from(dir),
                None => app.path().app_local_data_dir()?,
            };
            let db_path = data_dir.join(db::DB_FILE);
            let conn = db::open(&db_path)?;
            let log = applog::AppLog::new(data_dir.join("sessionscope.log"));
            games::seed_session_floor(&conn, &[data_dir.join("sessionscope.log"), data_dir.join("sessionscope.log.old")]);
            games::events_from_log(&conn, &[data_dir.join("sessionscope.log"), data_dir.join("sessionscope.log.old")]);
            ingame::prune_logs(&data_dir, 20, std::time::Duration::from_secs(14 * 24 * 3600));
            log.line(format!(
                "SessionScope {} started{}",
                app.package_info().version,
                if system::is_elevated() { " (elevated)" } else { "" }
            ));
            let settings = shell::load_settings(&conn);
            let overlay_settings = overlay::load_settings(&conn);
            // Before the monitor: it checks for the layer when it starts.
            #[cfg(target_os = "linux")]
            {
                match platform::install::layer(app.handle()) {
                    Ok(what) => log.line(format!("Vulkan layer: {what}")),
                    Err(e) => log.line(format!("Vulkan layer not installed: {e}")),
                }
                match platform::install::desktop_entry() {
                    Ok(Some(what)) => log.line(format!("Desktop entry: {what}")),
                    Ok(None) => {}
                    Err(e) => log.line(format!("Desktop entry not written: {e}")),
                }
            }
            let monitor = Monitor::start(app.handle().clone(), db_path.clone(), log.clone());
            app.manage(monitor);

            // Keep the startup entry pointing at this exe if SessionScope
            // moved (the registered exe is gone). Another copy that still
            // exists, such as a test build, never takes the entry over.
            let autostart = shell::autostart::state();
            if autostart.enabled
                && autostart.other_exe_missing
                && !cfg!(debug_assertions)
                && shell::autostart::set(true, autostart.minimized).is_ok()
            {
                log.line(format!("{} updated to this copy of SessionScope", platform::autostart::LABEL));
            }
            log.line(format!("Frame capture rights: {}", system::capture_rights()));
            if let Err(e) = notify::register(app.handle(), &data_dir) {
                log.line(e);
            }
            sensors::hold_app_mutex();
            #[cfg(windows)]
            match sensors::installed_version() {
                None => log.line("CPU temperature: not set up"),
                Some(v) => match sensors::start_helper() {
                    Ok(()) => log.line(format!("CPU temperature: helper {v} started")),
                    Err(e) => log.line(format!("CPU temperature: {e}")),
                },
            }
            #[cfg(target_os = "linux")]
            log.line(match crate::platform::sensors::source() {
                Some(source) => format!("CPU temperature: {source}"),
                None => "CPU temperature: no CPU sensor in hwmon".into(),
            });
            app.manage(AppState { db: Mutex::new(conn), db_path, data_dir, log });

            shell::create_tray(app.handle(), settings)?;
            if let Err(e) = platform::hotkey::start(app.handle(), &overlay_settings.hotkey) {
                let state = app.state::<AppState>();
                state.log.line(format!("Overlay hotkey {} unavailable: {e}", overlay_settings.hotkey));
            }
            overlay::init(app.handle(), overlay_settings);
            {
                let state = app.state::<AppState>();
                dxvk::init(app.handle());
                art::init(app.handle(), state.db_path.clone(), state.data_dir.clone(), state.log.clone());
            }
            {
                // Data retention: a minute after start, then every six hours.
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    loop {
                        run_retention(&handle);
                        std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
                    }
                });
            }
            if !std::env::args().any(|a| a == shell::MINIMIZED_ARG) {
                shell::show_main(app.handle());
            }
            let _ = app.emit("settings-changed", ());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_status,
            get_live_sessions,
            get_scan_info,
            rescan_library,
            list_games,
            recent_sessions,
            guess_game_name,
            add_game,
            rename_game,
            get_track_prompt,
            answer_track_prompt,
            set_game_ignored,
            get_library_folders,
            set_library_folders,
            get_settings,
            set_tray_options,
            set_autostart,
            set_paused,
            join_perf_log_users,
            get_overlay_settings,
            set_overlay_settings,
            get_in_game_overlay,
            set_in_game_overlay,
            overlay_content_size,
            configure_overlay_hotkey,
            get_game_detail,
            get_compare_options,
            get_whats_new,
            get_release_notes,
            dismiss_whats_new,
            compare_groups,
            get_pc_checks,
            run_pc_check_action,
            get_game_driver_settings,
            set_game_driver_setting,
            get_experiments,
            start_experiment,
            finish_experiment,
            delete_experiment,
            get_session_detail,
            list_sessions,
            set_session_notes,
            all_session_tags,
            set_fetch_art,
            finish_setup,
            delete_session,
            delete_game_history,
            get_data_info,
            set_retention,
            set_notify_session_end,
            test_notification,
            take_pending_open,
            get_cpu_temp_status,
            get_gpu_sources,
            setup_cpu_temp,
            remove_cpu_temp,
            export_session,
            export_sessions,
            open_target,
        ])
        .build(tauri::generate_context!())
        .expect("error while building SessionScope");

    app.run(|handle, event| match event {
        // Last window closed (code None): stay in the tray when asked to.
        tauri::RunEvent::ExitRequested { code: None, api, .. } if shell::keep_running(handle) => {
            api.prevent_exit();
        }
        tauri::RunEvent::Exit => {
            overlay::shutdown(handle);
            if let Some(monitor) = handle.try_state::<Monitor>() {
                monitor.shutdown();
            }
        }
        _ => {}
    });
}
