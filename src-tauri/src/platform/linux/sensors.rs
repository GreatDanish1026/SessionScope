//! CPU temperature: stand-ins until hwmon (k10temp / coretemp, no root and
//! no helper; step 3). The Windows paths are what the callers got before the
//! platform split.

use std::path::{Path, PathBuf};

use crate::sensors::Reading;

pub fn program_files() -> PathBuf {
    PathBuf::from(r"C:\Program Files")
}

pub fn windows_dir() -> PathBuf {
    PathBuf::from(r"C:\Windows")
}

pub fn system_tool(name: &str) -> PathBuf {
    PathBuf::from(r"C:\Windows\System32").join(name)
}

pub struct Reader;

impl Reader {
    pub fn new() -> Self {
        Reader
    }
    pub fn read(&mut self) -> Option<Reading> {
        None
    }
}

pub fn hold_app_mutex() {}

pub fn run_elevated(_source_dir: &Path, _args: &str) -> Result<(), String> {
    Err("Windows only".into())
}

/// The helper is Windows only.
pub fn helper_main() -> i32 {
    1
}
