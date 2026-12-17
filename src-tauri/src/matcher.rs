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
//!
//! On Linux a process may also carry the `SteamAppId` it was started with.
//! That is checked first: Proton games run as Wine processes whose image is
//! Wine's loader and whose argv[0] is a Windows path (`S:\steamapps\...`),
//! so neither their path nor their image name says which game they are.
//! Everything Steam starts for the game inherits the id, so only a process
//! that looks like the game counts: a Windows exe that is not part of Wine or
//! Proton, or a native program inside the game's folder. Exe names may be
//! full paths in either style; only their file name is used.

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

/// Lower-case names of the Wine and Proton processes that run beside a
/// Proton game, with its `SteamAppId`.
const WINE_PROCESSES: &[&str] = &[
    "steam.exe", // Proton's stand-in for the Steam client
    "services.exe",
    "lsass.exe",
    "winedevice.exe",
    "plugplay.exe",
    "svchost.exe",
    "explorer.exe",
    "rpcss.exe",
    "tabtip.exe",
    "xalia.exe",
    "conhost.exe",
    "start.exe",
    "rundll32.exe",
    "regsvr32.exe",
    "reg.exe",
    "cmd.exe",
    "wineboot.exe",
    "winemenubuilder.exe",
    "msiexec.exe",
    "iexplore.exe",
    "mscorsvw.exe",
    "ngen.exe",
    "nvngx_update.exe",
];

/// Normalized folders of Wine's own programs: the prefix's Windows folder
/// and the Wine inside a Proton build (`files/lib/wine`, `files/share/wine`).
fn in_wine_system_folder(normalized: &str) -> bool {
    [r"\drive_c\windows\", r"\files\lib\wine\", r"\files\share\wine\"]
        .iter()
        .any(|folder| normalized.contains(folder))
}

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
    /// Steam app id -> (game id, ignored, normalized folder + '\\').
    steam: HashMap<String, (i64, bool, String)>,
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

        let steam = index
            .iter()
            .filter_map(|g| {
                let folder = format!("{}\\", normalize_dir(Path::new(&g.install_dir)));
                Some((g.steam_app_id.clone()?, (g.game_id, g.ignored, folder)))
            })
            .collect();

        Matcher {
            exact,
            folders,
            unique_exes,
            steam,
            names: index.iter().map(|g| (g.game_id, g.name.clone())).collect(),
        }
    }

    pub fn game_name(&self, game_id: i64) -> Option<&str> {
        self.names.get(&game_id).map(String::as_str)
    }

    /// `match_launched` without a Steam app id (as on Windows).
    #[cfg(test)]
    pub fn match_process(&self, exe: &str, path: Option<&Path>) -> Option<i64> {
        self.match_launched(exe, path, None)
    }

    /// The game this process belongs to; `None` for non-games, helpers and
    /// ignored games. `steam_app_id`: the `SteamAppId` it was started with
    /// (Linux; None on Windows). `path` is where the process's program really
    /// is, if known: for a Wine process its exe, not Wine's loader.
    pub fn match_launched(&self, exe: &str, path: Option<&Path>, steam_app_id: Option<&str>) -> Option<i64> {
        let exe = crate::library::file_name_any(exe);
        if is_helper(exe) {
            return None;
        }
        match self.lookup(exe, path, steam_app_id) {
            Some((id, false)) => Some(id),
            _ => None,
        }
    }

    /// The process belongs to a game in the library, ignored ones included.
    pub fn is_known(&self, exe: &str, path: Option<&Path>) -> bool {
        self.lookup(crate::library::file_name_any(exe), path, None).is_some()
    }

    fn lookup(&self, exe: &str, path: Option<&Path>, steam_app_id: Option<&str>) -> Option<(i64, bool)> {
        if let Some((id, ignored, folder)) = steam_app_id.and_then(|app| self.steam.get(app)) {
            let lower = exe.to_lowercase();
            let full = path.map(normalize_dir);
            let in_folder = full.as_deref().is_some_and(|p| p.starts_with(folder.as_str()));
            let windows_exe = lower.ends_with(".exe")
                && !WINE_PROCESSES.contains(&lower.as_str())
                && !full.as_deref().is_some_and(in_wine_system_folder);
            return (in_folder || windows_exe).then_some((*id, *ignored));
        }
        match path {
            Some(path) => {
                let full = normalize_dir(path);
                let folder = || {
                    self.folders
                        .iter()
                        .find(|(dir, _, _)| full.starts_with(dir.as_str()))
                        .map(|(_, id, ignored)| (*id, *ignored))
                };
                match self.exact.get(&full).copied() {
                    // A hidden game added by hand doesn't take the exe from a
                    // library game whose folder holds it (a duplicate the user
                    // hid when the store found the game too).
                    Some((_, true)) => folder().filter(|(_, ignored)| !ignored).or(Some(self.exact[&full])),
                    Some(hit) => Some(hit),
                    None => folder(),
                }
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
            steam_app_id: None,
        }
    }

    fn steam(id: i64, app: &str, dir: &str, exes: &[&str]) -> IndexEntry {
        IndexEntry { steam_app_id: Some(app.into()), ..entry(id, dir, exes, false) }
    }

    /// A Linux library: two Steam games and a Heroic game.
    fn linux_matcher() -> Matcher {
        Matcher::new(&[
            steam(1, "2825860", "/home/u/.local/share/Steam/steamapps/common/The Sinking City 2", &[]),
            steam(2, "2713000", "/run/media/u/Games/SteamLibrary/steamapps/common/Resonance", &[]),
            steam(3, "570", "/home/u/.local/share/Steam/steamapps/common/dota 2 beta", &[]),
            entry(4, "/home/u/Games/Heroic/Hades", &["Hades.exe"], false),
        ])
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
    fn hidden_game_added_by_hand_leaves_the_exe_to_the_library_game() {
        // The Last Caretaker: tracked by hand as "Voyage" from the prompt
        // just before Steam's game was found, then hidden as a duplicate.
        let exe = r"e:\steamlibrary\steamapps\common\voyage\voyage\binaries\win64\voyagesteam-win64-shipping.exe";
        let mut manual = entry(56, r"E:\SteamLibrary\steamapps\common\Voyage\Voyage\Binaries\Win64", &[], true);
        manual.exact_exe = Some(exe.into());
        let steam_game = entry(57, r"E:\SteamLibrary\steamapps\common\Voyage", &["Voyage.exe"], false);
        let m = Matcher::new(&[manual.clone(), steam_game.clone()]);
        assert_eq!(m.match_process("VoyageSteam-Win64-Shipping.exe", Some(Path::new(exe))), Some(57));
        // Hidden with no library game around it: still left out.
        let m = Matcher::new(&[manual.clone()]);
        assert_eq!(m.match_process("VoyageSteam-Win64-Shipping.exe", Some(Path::new(exe))), None);
        // Hidden library game too: left out.
        let m = Matcher::new(&[manual, IndexEntry { ignored: true, ..steam_game }]);
        assert_eq!(m.match_process("VoyageSteam-Win64-Shipping.exe", Some(Path::new(exe))), None);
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

    #[test]
    fn proton_games_match_by_steam_app_id() {
        let m = linux_matcher();
        // What the layer saw: argv0 is a Windows path, the image is Wine's loader.
        let argv0 = r"S:\steamapps\common\The Sinking City 2\PlayGround\Binaries\Win64\TheSinkingCity2.exe";
        // The path, when found, is argv0 through the prefix's drive links.
        let real = "/home/u/.local/share/Steam/steamapps/common/The Sinking City 2/PlayGround/Binaries/Win64/x.exe";
        assert_eq!(m.match_launched(argv0, None, Some("2825860")), Some(1));
        assert_eq!(m.match_launched(argv0, Some(Path::new(real)), Some("2825860")), Some(1));
        assert_eq!(m.match_launched("TheSinkingCity2.exe", None, Some("2825860")), Some(1));
        // The id wins over a name another game also uses.
        assert_eq!(m.match_launched(r"C:\x\Hades.exe", None, Some("2713000")), Some(2));
        // Steam's own helpers have no SteamAppId: matched as before, by name.
        assert_eq!(m.match_launched(r"Z:\home\u\Games\Heroic\Hades\Hades.exe", None, None), Some(4));
        assert_eq!(m.match_launched("Hades.exe", None, Some("0")), Some(4));
    }

    #[test]
    fn wine_and_proton_processes_with_the_app_id_are_not_the_game() {
        let m = linux_matcher();
        for argv0 in [
            r"C:\windows\system32\xalia.exe",
            r"C:\Program Files (x86)\Steam\steam.exe",
            r"C:\windows\system32\services.exe",
            r"C:\windows\system32\winedevice.exe",
            r"C:\windows\system32\explorer.exe",
            "nvngx_update.exe",
            r"S:\steamapps\common\The Sinking City 2\CrashReportClient.exe",
            "wineserver",
            "/home/u/.local/share/Steam/ubuntu12_32/reaper",
            "pressure-vessel-wrap",
            "python3",
            "",
        ] {
            assert_eq!(m.match_launched(argv0, None, Some("2825860")), None, "{argv0}");
        }
        // Seen with Resonance: Wine's programs, known by where they are.
        let pfx = "/home/u/.local/share/Steam/steamapps/compatdata/2825860/pfx/drive_c/windows/system32";
        let proton = "/home/u/.local/share/Steam/compatibilitytools.d/Proton-GE Latest/files";
        for path in [
            format!("{pfx}/lsass.exe"),
            format!("{pfx}/someservice.exe"),
            format!("{proton}/share/wine/../xalia/xalia.exe"),
            format!("{proton}/lib/wine/x86_64-windows/winecfg.exe"),
        ] {
            let exe = crate::library::file_name_any(&path);
            assert_eq!(m.match_launched(exe, Some(Path::new(&path)), Some("2825860")), None, "{path}");
        }
        // A launcher installed in the prefix (outside Windows' folder) still counts.
        let launcher = "/home/u/.local/share/Steam/steamapps/compatdata/2825860/pfx/drive_c/Program Files/L/l.exe";
        assert_eq!(m.match_launched("l.exe", Some(Path::new(launcher)), Some("2825860")), Some(1));
    }

    #[test]
    fn native_steam_games_match_inside_their_folder() {
        let m = linux_matcher();
        let dir = "/home/u/.local/share/Steam/steamapps/common/dota 2 beta";
        let game = format!("{dir}/game/bin/linuxsteamrt64/dota2");
        assert_eq!(m.match_launched(&game, Some(Path::new(&game)), Some("570")), Some(3));
        // Native helpers started for the game live outside its folder.
        let reaper = "/home/u/.local/share/Steam/ubuntu12_32/reaper";
        assert_eq!(m.match_launched(reaper, Some(Path::new(reaper)), Some("570")), None);
        // The folder still matches without the id.
        assert_eq!(m.match_launched(&game, Some(Path::new(&game)), None), Some(3));
    }
}
