//! Notifications: none until the desktop notification back end (step 3).

use std::path::Path;

use tauri::AppHandle;

pub fn register(_app: &AppHandle, _data_dir: &Path) -> Result<(), String> {
    Ok(())
}

pub fn show(_app: &AppHandle, _title: &str, _body: &str, _open_session: Option<i64>) -> Result<(), String> {
    Ok(())
}
