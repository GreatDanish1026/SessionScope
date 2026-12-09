//! Locating and verifying the bundled PresentMon console app (Intel, MIT).
//! Capture itself arrives in Stage 2.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::Manager;

pub const PROVIDER_FILE: &str = "PresentMon-2.5.1-x64.exe";
pub const PROVIDER_VERSION: &str = "2.5.1";
pub const PROVIDER_SHA256: &str =
    "9bec3083069f58f911e6a512f4806db51a27bd096103087bc1d05ef54c80a191";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub version: &'static str,
    pub path: Option<String>,
    pub verified: bool,
    pub error: Option<String>,
}

fn candidates(app: &tauri::AppHandle) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Ok(resources) = app.path().resource_dir() {
        list.push(resources.join("resources").join("tools").join(PROVIDER_FILE));
        list.push(resources.join("tools").join(PROVIDER_FILE));
    }
    // Development builds run from target\debug; fall back to the source tree.
    list.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("tools")
            .join(PROVIDER_FILE),
    );
    list
}

pub fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Path of the bundled PresentMon, only if it passes the integrity check.
pub fn verified_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let path = candidates(app)
        .into_iter()
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| "The bundled PresentMon is missing.".to_string())?;
    if file_sha256(&path)? != PROVIDER_SHA256 {
        return Err("The bundled PresentMon failed its integrity check.".to_string());
    }
    Ok(path)
}

pub fn status(app: &tauri::AppHandle) -> ProviderStatus {
    match verified_path(app) {
        Ok(path) => ProviderStatus {
            version: PROVIDER_VERSION,
            // Resource paths come back in \\?\ form; show the plain path.
            path: Some(path.display().to_string().trim_start_matches(r"\\?\").to_string()),
            verified: true,
            error: None,
        },
        Err(error) => ProviderStatus {
            version: PROVIDER_VERSION,
            path: None,
            verified: false,
            error: Some(error),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_presentmon_matches_pinned_hash() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("tools")
            .join(PROVIDER_FILE);
        assert_eq!(file_sha256(&path).unwrap(), PROVIDER_SHA256);
    }
}
