//! Installed-game discovery across stores.
//!
//! Each scanner returns `ScannedGame`s; `scan_all` runs them in parallel and
//! merges entries that point at the same install folder (Ubisoft and EA often
//! register games that Steam also owns), keeping the higher-priority store.

pub mod ea;
pub mod epic;
pub mod folders;
pub mod gog;
pub mod steam;
pub mod ubisoft;
pub mod xbox;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    Steam,
    Epic,
    Gog,
    Ea,
    Ubisoft,
    Xbox,
    Folder,
}

impl Store {
    pub const ALL: [Store; 7] = [
        Store::Steam,
        Store::Epic,
        Store::Gog,
        Store::Ea,
        Store::Ubisoft,
        Store::Xbox,
        Store::Folder,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Store::Steam => "steam",
            Store::Epic => "epic",
            Store::Gog => "gog",
            Store::Ea => "ea",
            Store::Ubisoft => "ubisoft",
            Store::Xbox => "xbox",
            Store::Folder => "folder",
        }
    }

    /// Lower wins when two stores claim the same folder.
    fn priority(self) -> u8 {
        match self {
            Store::Steam => 0,
            Store::Epic => 1,
            Store::Gog => 2,
            Store::Xbox => 3,
            Store::Ea => 4,
            Store::Ubisoft => 5,
            Store::Folder => 6,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedGame {
    pub store: Store,
    /// Store-specific id (appid, catalog name, product id). Folder games use the folder path.
    pub store_id: String,
    pub name: String,
    pub install_dir: PathBuf,
    /// Executable file names the store says the game launches (may be empty).
    pub exe_hints: Vec<String>,
    /// Tools sold as games that run all the time (wallpaper, upscaler, controller
    /// apps): stored as ignored the first time they are seen; the user can un-ignore.
    pub ignored_by_default: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub games: Vec<ScannedGame>,
    pub counts: Vec<(Store, usize)>,
    pub merged_duplicates: usize,
    pub duration_ms: u64,
}

/// Lower-case, backslash-separated, no trailing separator: the key used to
/// compare install folders and to match process paths.
pub fn normalize_dir(path: &Path) -> String {
    let mut text = path
        .to_string_lossy()
        .replace('/', "\\")
        .trim_start_matches(r"\\?\")
        .to_lowercase();
    while text.ends_with('\\') {
        text.pop();
    }
    text
}

/// The parts of a path written with either separator, empty ones and a
/// `\\?\` prefix left out. Proton hands Linux processes Windows paths
/// (`S:\steamapps\common\Game\Game.exe`), and `std::path` on Linux splits on
/// `/` only.
pub fn path_parts(path: &str) -> Vec<&str> {
    path.split(['\\', '/']).filter(|p| !p.is_empty() && *p != "?").collect()
}

/// The file name of a path written with either separator ("" for none).
pub fn file_name_any(path: &str) -> &str {
    path.rsplit(['\\', '/']).find(|p| !p.is_empty()).unwrap_or("")
}

/// A file name's stem and extension, as `Path::file_stem` / `extension` split it.
pub fn split_ext(file: &str) -> (&str, &str) {
    match file.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, ext),
        _ => (file, ""),
    }
}

/// Strips trademark symbols and stray whitespace from store display names.
pub fn clean_name(name: &str) -> String {
    name.replace(['™', '®', '©'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn scan_all(extra_folders: &[PathBuf]) -> ScanResult {
    let started = Instant::now();
    let found: Vec<ScannedGame> = std::thread::scope(|scope| {
        let handles = [
            scope.spawn(steam::scan),
            scope.spawn(epic::scan),
            scope.spawn(gog::scan),
            scope.spawn(ea::scan),
            scope.spawn(ubisoft::scan),
            scope.spawn(xbox::scan),
            scope.spawn(|| folders::scan(extra_folders)),
        ];
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });

    let total_found = found.len();
    let games = merge_by_folder(found);
    let mut counts: HashMap<Store, usize> = HashMap::new();
    for game in &games {
        *counts.entry(game.store).or_default() += 1;
    }
    ScanResult {
        merged_duplicates: total_found - games.len(),
        counts: Store::ALL
            .iter()
            .map(|store| (*store, counts.get(store).copied().unwrap_or(0)))
            .collect(),
        games,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

/// One game per install folder; the higher-priority store keeps the entry and
/// inherits the other entries' exe hints.
fn merge_by_folder(found: Vec<ScannedGame>) -> Vec<ScannedGame> {
    let mut by_dir: HashMap<String, ScannedGame> = HashMap::new();
    for game in found {
        if game.install_dir.as_os_str().is_empty() {
            continue;
        }
        let key = normalize_dir(&game.install_dir);
        match by_dir.get_mut(&key) {
            None => {
                by_dir.insert(key, game);
            }
            Some(existing) => {
                let mut hints = std::mem::take(&mut existing.exe_hints);
                hints.extend(game.exe_hints.iter().cloned());
                if game.store.priority() < existing.store.priority() {
                    *existing = game;
                }
                hints.sort_by_key(|h| h.to_lowercase());
                hints.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                existing.exe_hints = hints;
            }
        }
    }
    let mut games: Vec<ScannedGame> = by_dir.into_values().collect();
    games.sort_by_key(|g| g.name.to_lowercase());
    games
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(store: Store, dir: &str, exe: &str) -> ScannedGame {
        ScannedGame {
            store,
            store_id: dir.to_string(),
            name: dir.to_string(),
            install_dir: PathBuf::from(dir),
            exe_hints: vec![exe.to_string()],
            ignored_by_default: false,
        }
    }

    #[test]
    fn normalize_dir_is_case_and_separator_insensitive() {
        assert_eq!(
            normalize_dir(Path::new("E:/Non-Steam Games/Assassin's Creed Unity/")),
            r"e:\non-steam games\assassin's creed unity"
        );
        assert_eq!(normalize_dir(Path::new(r"\\?\C:\Games\X\\")), r"c:\games\x");
    }

    #[test]
    fn windows_and_linux_paths_split_on_any_platform() {
        let argv0 = r"S:\steamapps\common\The Sinking City 2\PlayGround\Binaries\Win64\TheSinkingCity2.exe";
        assert_eq!(file_name_any(argv0), "TheSinkingCity2.exe");
        assert_eq!(file_name_any("/home/u/Games/x/x86_64/game.x86_64"), "game.x86_64");
        assert_eq!(file_name_any("Game.exe"), "Game.exe");
        assert_eq!(file_name_any(r"C:\Games\X\"), "X");
        assert_eq!(file_name_any(""), "");
        assert_eq!(path_parts(r"\\?\C:\Games/X\\y.exe"), vec!["C:", "Games", "X", "y.exe"]);
        assert_eq!(split_ext("Game.Win64.exe"), ("Game.Win64", "exe"));
        assert_eq!(split_ext("renodx-farcry4.addon64"), ("renodx-farcry4", "addon64"));
        assert_eq!(split_ext(".hidden"), (".hidden", ""));
        assert_eq!(split_ext("reaper"), ("reaper", ""));
    }

    #[test]
    fn steam_wins_over_ubisoft_for_the_same_folder_and_hints_merge() {
        let merged = merge_by_folder(vec![
            game(Store::Ubisoft, r"E:\SteamLibrary\steamapps\common\Far Cry 4", "FarCry4.exe"),
            game(Store::Steam, r"e:\steamlibrary\steamapps\common\far cry 4\", "farcry4.exe"),
            game(Store::Folder, r"E:\Non-Steam Games\Other", "a.exe"),
        ]);
        assert_eq!(merged.len(), 2);
        let fc4 = merged.iter().find(|g| g.store == Store::Steam).unwrap();
        assert_eq!(fc4.exe_hints.len(), 1);
    }

    #[test]
    fn clean_name_drops_trademarks() {
        assert_eq!(clean_name("Titanfall™  2"), "Titanfall 2");
    }
}
