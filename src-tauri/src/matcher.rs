//! Decides which game (if any) a process belongs to.
//!
//! 1. Helper processes (crash reporters, anti-cheat services, installers,
//!    browser sub-processes) never count.
//! 2. The process's full path is inside a game's install folder: the deepest
//!    folder wins (a game installed inside another game's folder still matches).
//! 3. No path (the process is protected or elevated): an exe name that
//!    belongs to exactly one known game.
//!
//! Games added by hand match their exact exe path first, and never by folder
//! (an emulator's folder holds tools that are not the game).

use std::collections::HashMap;
use std::path::Path;

use crate::games::IndexEntry;
use crate::library::normalize_dir;

/// Lower-case exe-name fragments of processes that are never the game itself.
const HELPER_PATTERNS: &[&str] = &[
    "crashreport",
    "crashhandler",
    "crashpad",
    "crash_handler",
    "crs-handler", // TLOU Part I's crash reporter, runs beside the game
    "bugsplat",
    "unins0",
    "uninstall",
    "vc_redist",
    "vcredist",
    "dxsetup",
    "dotnetfx",
    "prereq",
    "easyanticheat",
    "beservice",
    "battleye",
    "start_protected_game",
    "eac_launcher",
    "cefsharp",
    "cefprocess",
    "unrealcefsubprocess",
    "qtwebengineprocess",
    "webhelper",
    "steamerrorreporter",
    "unitycrashhandler",
    "renderer_process",
    "updater",
    "installer",
    "setup.exe",
    "presentmon",
];

pub fn is_helper(exe: &str) -> bool {
    let lower = exe.to_lowercase();
    HELPER_PATTERNS.iter().any(|p| lower.contains(p))
}

#[derive(Default)]
pub struct Matcher {
    /// normalized exe path -> (game id, ignored), for games added by hand.
    exact: HashMap<String, (i64, bool)>,
    /// (normalized folder + '\\', game id, ignored), longest first.
    folders: Vec<(String, i64, bool)>,
    /// exe name (lower) -> game id, only for names unique to one game.
    unique_exes: HashMap<String, (i64, bool)>,
    names: HashMap<i64, String>,
}

impl Matcher {
    pub fn new(index: &[IndexEntry]) -> Self {
        let exact = index
            .iter()
            .filter_map(|g| Some((g.exact_exe.clone()?, (g.game_id, g.ignored))))
            .collect();
        let mut folders: Vec<(String, i64, bool)> = index
            .iter()
            .filter(|g| g.exact_exe.is_none())
            .map(|g| {
                (
                    format!("{}\\", normalize_dir(Path::new(&g.install_dir))),
                    g.game_id,
                    g.ignored,
                )
            })
            .filter(|(dir, _, _)| dir.len() > 4) // never a bare drive root
            .collect();
        folders.sort_by_key(|(dir, _, _)| std::cmp::Reverse(dir.len()));

        let mut exe_owners: HashMap<String, Vec<(i64, bool)>> = HashMap::new();
        for g in index {
            for exe in &g.exe_names {
                exe_owners.entry(exe.to_lowercase()).or_default().push((g.game_id, g.ignored));
            }
        }
        let unique_exes = exe_owners
            .into_iter()
            .filter(|(_, owners)| owners.len() == 1)
            .map(|(exe, owners)| (exe, owners[0]))
            .collect();

        Matcher {
            exact,
            folders,
            unique_exes,
            names: index.iter().map(|g| (g.game_id, g.name.clone())).collect(),
        }
    }

    pub fn game_name(&self, game_id: i64) -> Option<&str> {
        self.names.get(&game_id).map(String::as_str)
    }

    /// The game this process belongs to; `None` for non-games, helpers and ignored games.
    pub fn match_process(&self, exe: &str, path: Option<&Path>) -> Option<i64> {
        if is_helper(exe) {
            return None;
        }
        match self.lookup(exe, path) {
            Some((id, false)) => Some(id),
            _ => None,
        }
    }

    /// The process belongs to a game in the library, ignored ones included.
    pub fn is_known(&self, exe: &str, path: Option<&Path>) -> bool {
        self.lookup(exe, path).is_some()
    }

    fn lookup(&self, exe: &str, path: Option<&Path>) -> Option<(i64, bool)> {
        match path {
            Some(path) => {
                let full = normalize_dir(path);
                self.exact.get(&full).copied().or_else(|| {
                    self.folders
                        .iter()
                        .find(|(dir, _, _)| full.starts_with(dir.as_str()))
                        .map(|(_, id, ignored)| (*id, *ignored))
                })
            }
            None => self.unique_exes.get(&exe.to_lowercase()).copied(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: i64, dir: &str, exes: &[&str], ignored: bool) -> IndexEntry {
        IndexEntry {
            game_id: id,
            name: format!("g{id}"),
            install_dir: dir.into(),
            ignored,
            exe_names: exes.iter().map(|s| s.to_string()).collect(),
            exact_exe: None,
        }
    }

    fn matcher() -> Matcher {
        Matcher::new(&[
            entry(1, r"E:\SteamLibrary\steamapps\common\Far Cry 4", &["FarCry4.exe"], false),
            entry(2, r"E:\Non-Steam Games\Titanfall2\", &["Titanfall2.exe"], false),
            entry(3, r"E:\Non-Steam Games\Titanfall2\Mods\Northstar", &[], false),
            entry(4, r"C:\Games\Ignored", &["ignored.exe"], true),
            entry(5, r"C:\", &[], false),
        ])
    }

    #[test]
    fn path_inside_install_folder_matches() {
        let m = matcher();
        let p = Path::new(r"e:\steamlibrary\steamapps\common\far cry 4\bin\FarCry4.exe");
        assert_eq!(m.match_process("FarCry4.exe", Some(p)), Some(1));
    }

    #[test]
    fn deepest_folder_wins_and_prefix_is_whole_folder() {
        let m = matcher();
        let nested = Path::new(r"E:\Non-Steam Games\Titanfall2\Mods\Northstar\NorthstarLauncher.exe");
        assert_eq!(m.match_process("NorthstarLauncher.exe", Some(nested)), Some(3));
        // "Titanfall2 Tools" must not match "Titanfall2".
        let sibling = Path::new(r"E:\Non-Steam Games\Titanfall2 Tools\x.exe");
        assert_eq!(m.match_process("x.exe", Some(sibling)), None);
    }

    #[test]
    fn helpers_ignored_games_and_drive_roots_never_match() {
        let m = matcher();
        let crash = Path::new(r"E:\SteamLibrary\steamapps\common\Far Cry 4\CrashReportClient.exe");
        assert_eq!(m.match_process("CrashReportClient.exe", Some(crash)), None);
        let crs = Path::new(r"E:\SteamLibrary\steamapps\common\Far Cry 4\crs-handler.exe");
        assert_eq!(m.match_process("crs-handler.exe", Some(crs)), None);
        assert_eq!(m.match_process("ignored.exe", Some(Path::new(r"C:\Games\Ignored\ignored.exe"))), None);
        assert_eq!(m.match_process("notepad.exe", Some(Path::new(r"C:\Windows\notepad.exe"))), None);
    }

    #[test]
    fn games_added_by_hand_match_their_exe_only() {
        let mut manual = entry(9, r"D:\Emulators\citron", &["citron.exe"], false);
        manual.exact_exe = Some(r"d:\emulators\citron\citron.exe".into());
        let m = Matcher::new(&[manual, entry(1, r"E:\Games\Far Cry 4", &[], false)]);
        assert_eq!(m.match_process("citron.exe", Some(Path::new(r"D:\Emulators\citron\citron.exe"))), Some(9));
        // Other tools in the emulator's folder are not the game.
        assert_eq!(m.match_process("citron-cmd.exe", Some(Path::new(r"D:\Emulators\citron\citron-cmd.exe"))), None);
        // An exact exe inside a store game's folder wins over that folder.
        let mut inside = entry(7, r"E:\Games\Far Cry 4\Tools", &[], false);
        inside.exact_exe = Some(r"e:\games\far cry 4\tools\editor.exe".into());
        let m = Matcher::new(&[inside, entry(1, r"E:\Games\Far Cry 4", &[], false)]);
        assert_eq!(m.match_process("editor.exe", Some(Path::new(r"E:\Games\Far Cry 4\Tools\editor.exe"))), Some(7));
        assert_eq!(m.match_process("other.exe", Some(Path::new(r"E:\Games\Far Cry 4\Tools\other.exe"))), Some(1));
    }

    #[test]
    fn exe_name_fallback_when_path_is_unavailable() {
        let m = matcher();
        assert_eq!(m.match_process("titanfall2.exe", None), Some(2));
        assert_eq!(m.match_process("unknown.exe", None), None);
    }
}
