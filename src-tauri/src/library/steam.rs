//! Steam: libraryfolders.vdf -> steamapps\appmanifest_*.acf.

use std::fs;
use std::path::PathBuf;

use super::{ScannedGame, Store};

/// Steam tools that install like games: runtimes, Proton, redistributables, SteamVR.
const NON_GAME_APPIDS: &[&str] = &[
    "228980", "250820", "1070560", "1391110", "1628350", "1493710", "2180100", "961940",
    "1054830", "1113280", "1245040", "1420170", "1580130", "1887720", "2348590", "2805730",
];

/// Steam "games" that are really always-on tools: Wallpaper Engine,
/// Lossless Scaling, DSX. Tracked as ignored until the user says otherwise.
const ALWAYS_ON_TOOLS: &[&str] = &["431960", "993090", "1812620"];

fn is_non_game(appid: &str, name: &str) -> bool {
    let lower = name.to_lowercase();
    NON_GAME_APPIDS.contains(&appid)
        || lower.starts_with("proton ")
        || lower.starts_with("steam linux runtime")
        || lower.contains("redistributable")
        || lower == "steamvr"
}

#[cfg(windows)]
pub fn steam_root() -> Option<PathBuf> {
    use winreg::enums::*;
    use winreg::RegKey;

    // HKLM InstallPath keeps the folder's real capitalisation; HKCU SteamPath is lower case.
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for flags in [KEY_READ | KEY_WOW64_32KEY, KEY_READ | KEY_WOW64_64KEY] {
        if let Ok(key) = hklm.open_subkey_with_flags(r"SOFTWARE\Valve\Steam", flags) {
            if let Ok(path) = key.get_value::<String, _>("InstallPath") {
                let path = PathBuf::from(path);
                if path.is_dir() {
                    return Some(path);
                }
            }
        }
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(r"Software\Valve\Steam") {
        if let Ok(path) = key.get_value::<String, _>("SteamPath") {
            let path = PathBuf::from(path.replace('/', "\\"));
            if path.is_dir() {
                return Some(path);
            }
        }
    }
    let fallback = PathBuf::from(r"C:\Program Files (x86)\Steam");
    fallback.is_dir().then_some(fallback)
}

/// Linux: `~/.steam/root` (the link Steam keeps to its install), then the
/// usual places of the native and the Flatpak client. Returned with links
/// resolved (on Bazzite `/home` is a link to `/var/home`), as the kernel
/// reports game processes' paths.
#[cfg(not(windows))]
pub fn steam_root() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    [
        ".steam/root",
        ".local/share/Steam",
        ".steam/steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        ".var/app/com.valvesoftware.Steam/data/Steam",
    ]
    .iter()
    .map(|p| home.join(p))
    .find(|p| p.join("steamapps").is_dir())
    .map(|p| real_path(&p))
}

/// The path with links resolved where it exists (Linux; Windows keeps the
/// path as given, as before).
fn real_path(path: &std::path::Path) -> PathBuf {
    #[cfg(not(windows))]
    if let Ok(real) = fs::canonicalize(path) {
        return real;
    }
    path.to_path_buf()
}

/// Every value of `key` in a text VDF/ACF document (flat search, unescaped).
pub fn vdf_values(contents: &str, key: &str) -> Vec<String> {
    contents
        .lines()
        .filter_map(|line| {
            let mut parts = line.trim().split('"').filter(|p| !p.trim().is_empty());
            let found_key = parts.next()?;
            if !found_key.eq_ignore_ascii_case(key) {
                return None;
            }
            let value = parts.next()?;
            Some(value.replace(r"\\", r"\"))
        })
        .collect()
}

fn vdf_value(contents: &str, key: &str) -> Option<String> {
    vdf_values(contents, key).into_iter().next()
}

pub fn scan() -> Vec<ScannedGame> {
    match steam_root() {
        Some(root) => scan_from(&root),
        None => Vec::new(),
    }
}

/// The games in every library of the Steam installed at `root`.
pub fn scan_from(root: &std::path::Path) -> Vec<ScannedGame> {
    let root = real_path(root);
    let mut libraries = vec![root.clone()];
    if let Ok(contents) = fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
        for path in vdf_values(&contents, "path") {
            let path = real_path(std::path::Path::new(&path));
            if !libraries
                .iter()
                .any(|known| super::normalize_dir(known) == super::normalize_dir(&path))
            {
                libraries.push(path);
            }
        }
    }

    let mut games = Vec::new();
    for library in libraries {
        let steamapps = library.join("steamapps");
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().to_string();
            if !file_name.starts_with("appmanifest_") || !file_name.ends_with(".acf") {
                continue;
            }
            let Ok(contents) = fs::read_to_string(entry.path()) else {
                continue;
            };
            if let Some(game) = parse_manifest(&contents, &steamapps) {
                games.push(game);
            }
        }
    }
    games
}

fn parse_manifest(contents: &str, steamapps: &std::path::Path) -> Option<ScannedGame> {
    let appid = vdf_value(contents, "appid")?;
    let name = vdf_value(contents, "name")?;
    let installdir = vdf_value(contents, "installdir")?;
    if is_non_game(&appid, &name) {
        return None;
    }
    let install_dir = steamapps.join("common").join(installdir);
    if !install_dir.is_dir() {
        return None;
    }
    Some(ScannedGame {
        store: Store::Steam,
        ignored_by_default: ALWAYS_ON_TOOLS.contains(&appid.as_str()),
        store_id: appid,
        name: super::clean_name(&name),
        install_dir,
        exe_hints: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_library_paths_with_escaped_backslashes() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"E:\\\\SteamLibrary\"\n\t}\n}";
        assert_eq!(
            vdf_values(vdf, "path"),
            vec![r"C:\Program Files (x86)\Steam".to_string(), r"E:\SteamLibrary".to_string()]
        );
    }

    #[test]
    fn manifest_fields_and_tool_filter() {
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"228980\"\n\t\"name\"\t\t\"Steamworks Common Redistributables\"\n\t\"installdir\"\t\t\"Steamworks Shared\"\n}";
        assert!(parse_manifest(acf, std::path::Path::new(r"C:\nowhere")).is_none());
        assert_eq!(vdf_value(acf, "installdir").as_deref(), Some("Steamworks Shared"));
        assert!(is_non_game("1493710", "Proton Experimental"));
        assert!(!is_non_game("1817070", "Marvel's Spider-Man Remastered"));
    }

    #[cfg(unix)]
    #[test]
    fn linux_libraries_count_once_with_links_resolved() {
        let tmp = tempfile::tempdir().unwrap();
        let real_home = tmp.path().join("var/home/u");
        let steam = real_home.join(".local/share/Steam");
        let other = tmp.path().join("run/media/u/Games/SteamLibrary");
        fs::create_dir_all(steam.join("steamapps")).unwrap();
        fs::create_dir_all(other.join("steamapps")).unwrap();
        // /home -> /var/home, as on Bazzite and Silverblue.
        std::os::unix::fs::symlink(tmp.path().join("var/home"), tmp.path().join("home")).unwrap();
        let linked = tmp.path().join("home/u/.local/share/Steam");
        let manifest = |dir: &std::path::Path, appid: &str, name: &str, folder: &str| {
            fs::create_dir_all(dir.join("steamapps/common").join(folder)).unwrap();
            let acf = format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"{folder}\"\n}}\n"
            );
            fs::write(dir.join(format!("steamapps/appmanifest_{appid}.acf")), acf).unwrap();
        };
        manifest(&steam, "2713000", "Resonance: A Plague Tale Legacy", "Resonance A Plague Tale Legacy");
        manifest(&steam, "4628710", "Proton 11.0", "Proton 11.0");
        manifest(&steam, "4183110", "Steam Linux Runtime 4.0", "SteamLinuxRuntime_4");
        manifest(&steam, "228980", "Steamworks Common Redistributables", "Steamworks Shared");
        manifest(&other, "2223840", "Other Game", "Other Game");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"2\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"3\"\n\t{{\n\t\t\"path\"\t\t\"/run/media/nobody/Unmounted\"\n\t}}\n}}\n",
            steam.display(),
            linked.display(),
            other.display()
        );
        fs::write(steam.join("steamapps/libraryfolders.vdf"), vdf).unwrap();

        // Found through the link, as `~/.steam/root` would be.
        let mut games = scan_from(&linked);
        games.sort_by(|a, b| a.store_id.cmp(&b.store_id));
        let found: Vec<(&str, &str)> = games.iter().map(|g| (g.store_id.as_str(), g.name.as_str())).collect();
        assert_eq!(found, vec![("2223840", "Other Game"), ("2713000", "Resonance: A Plague Tale Legacy")]);
        let real_steam = fs::canonicalize(&steam).unwrap();
        assert_eq!(games[1].install_dir, real_steam.join("steamapps/common/Resonance A Plague Tale Legacy"));
    }
}
