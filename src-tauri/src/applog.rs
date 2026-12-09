//! Plain-text activity log (data folder\sessionscope.log), rotated at 2 MB.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct AppLog {
    path: Arc<PathBuf>,
    lock: Arc<Mutex<()>>,
}

impl AppLog {
    pub fn new(path: PathBuf) -> Self {
        AppLog { path: Arc::new(path), lock: Arc::new(Mutex::new(())) }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    pub fn line(&self, message: impl AsRef<str>) {
        let _guard = self.lock.lock();
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let text = format!("{stamp}  {}\n", message.as_ref());
        #[cfg(debug_assertions)]
        print!("{text}");
        if fs::metadata(&*self.path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
            let _ = fs::rename(&*self.path, self.path.with_extension("log.old"));
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&*self.path) {
            let _ = file.write_all(text.as_bytes());
        }
    }
}
