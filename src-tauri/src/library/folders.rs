//! User-added library folders: every subfolder is one game, named after the folder.
//! Store-registered games in the same folders win the merge in `scan_all`.

use std::fs;
use std::path::PathBuf;

use super::{ScannedGame, Store};

pub fn scan(folders: &[PathBuf]) -> Vec<ScannedGame> {
    let mut games = Vec::new();
    for folder in folders {
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name.starts_with('$') {
                continue;
            }
            games.push(ScannedGame {
                store: Store::Folder,
                store_id: super::normalize_dir(&dir),
                name,
                install_dir: dir,
                exe_hints: Vec::new(),
                ignored_by_default: false,
            });
        }
    }
    games
}
