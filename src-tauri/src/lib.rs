mod db;
mod presentmon;
mod system;

use std::path::PathBuf;
use std::sync::Mutex;

use rusqlite::Connection;
use serde::Serialize;
use tauri::Manager;

pub struct AppState {
    db: Mutex<Connection>,
    db_path: PathBuf,
    data_dir: PathBuf,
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
    elevated: bool,
    database: Result<DatabaseStatus, String>,
    present_mon: presentmon::ProviderStatus,
}

#[tauri::command]
fn get_app_status(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> AppStatus {
    let database = state
        .db
        .lock()
        .map_err(|_| "The database lock is poisoned.".to_string())
        .and_then(|conn| db::schema_version(&conn))
        .map(|schema_version| DatabaseStatus {
            path: state.db_path.display().to_string(),
            schema_version,
            latest_version: db::latest_version(),
        });
    AppStatus {
        version: app.package_info().version.to_string(),
        data_dir: state.data_dir.display().to_string(),
        elevated: system::is_elevated(),
        database,
        present_mon: presentmon::status(&app),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app.path().app_local_data_dir()?;
            let db_path = data_dir.join(db::DB_FILE);
            let conn = db::open(&db_path)?;
            app.manage(AppState {
                db: Mutex::new(conn),
                db_path,
                data_dir,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![get_app_status])
        .run(tauri::generate_context!())
        .expect("error while running SessionScope");
}
