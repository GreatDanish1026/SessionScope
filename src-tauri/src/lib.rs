mod applog;
mod capture;
mod db;
mod framestats;
mod games;
mod library;
mod matcher;
mod monitor;
mod presentmon;
mod procs;
mod system;
mod telemetry;
mod tracker;

use std::path::PathBuf;
use std::sync::Mutex;

use rusqlite::Connection;
use serde::Serialize;
use tauri::Manager;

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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app.path().app_local_data_dir()?;
            let db_path = data_dir.join(db::DB_FILE);
            let conn = db::open(&db_path)?;
            let log = applog::AppLog::new(data_dir.join("sessionscope.log"));
            log.line(format!(
                "SessionScope {} started{}",
                app.package_info().version,
                if system::is_elevated() { " (elevated)" } else { "" }
            ));
            let monitor = Monitor::start(app.handle().clone(), db_path.clone(), log.clone());
            app.manage(monitor);
            app.manage(AppState { db: Mutex::new(conn), db_path, data_dir, log });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_status,
            get_live_sessions,
            get_scan_info,
            rescan_library,
            list_games,
            recent_sessions,
            set_game_ignored,
            get_library_folders,
            set_library_folders,
        ])
        .build(tauri::generate_context!())
        .expect("error while building SessionScope");

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(monitor) = handle.try_state::<Monitor>() {
                monitor.shutdown();
            }
        }
    });
}
