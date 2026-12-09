//! EA app / Origin: HKLM\SOFTWARE\Origin Games\<content id>.
//!
//! The EA app often leaves "Install Dir" empty there; the folder is then found
//! through the game's Windows uninstall entry (matched by display name), or
//! under Respawn's own key for Titanfall 2. One entry per title: EA registers
//! many offer ids for the same game (The Sims 4 has a dozen).

use std::path::PathBuf;

use super::{ScannedGame, Store};

/// Letters and digits only, lower case: "Titanfall™ 2" == "titanfall2".
pub fn match_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(windows)]
pub fn scan() -> Vec<ScannedGame> {
    use std::collections::HashMap;
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let uninstall = uninstall_locations(&hklm);
    let mut by_title: HashMap<String, ScannedGame> = HashMap::new();

    for flags in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        let Ok(root) = hklm.open_subkey_with_flags(r"SOFTWARE\Origin Games", KEY_READ | flags) else {
            continue;
        };
        for content_id in root.enum_keys().flatten() {
            let Ok(key) = root.open_subkey_with_flags(&content_id, KEY_READ | flags) else {
                continue;
            };
            let Some(name) = string_value(&key, &["DisplayName", "Display Name", "Title"]) else {
                continue; // component/offer registrations without a name
            };
            let title = match_key(&name);
            let dir = string_value(&key, &["Install Dir", "InstallDir", "InstallLocation"])
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .or_else(|| uninstall.get(&title).cloned())
                .or_else(|| (title == "titanfall2").then(|| respawn_titanfall2(&hklm)).flatten());
            let Some(dir) = dir else {
                continue; // not installed, or folder unknown: cannot be detected
            };
            by_title.entry(title).or_insert(ScannedGame {
                store: Store::Ea,
                store_id: content_id,
                name: super::clean_name(&name),
                install_dir: dir,
                exe_hints: Vec::new(),
                ignored_by_default: false,
            });
        }
    }
    by_title.into_values().collect()
}

#[cfg(not(windows))]
pub fn scan() -> Vec<ScannedGame> {
    Vec::new()
}

#[cfg(windows)]
fn string_value(key: &winreg::RegKey, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        key.get_value::<String, _>(name)
            .ok()
            .map(|v| v.trim().trim_matches('"').trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

/// Display-name key -> install folder, from every uninstall entry with a folder.
#[cfg(windows)]
fn uninstall_locations(hklm: &winreg::RegKey) -> std::collections::HashMap<String, PathBuf> {
    use winreg::enums::*;

    let mut map = std::collections::HashMap::new();
    for flags in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let Ok(root) = hklm.open_subkey_with_flags(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            KEY_READ | flags,
        ) else {
            continue;
        };
        for sub in root.enum_keys().flatten() {
            let Ok(key) = root.open_subkey_with_flags(&sub, KEY_READ | flags) else {
                continue;
            };
            let (Some(name), Some(dir)) = (
                string_value(&key, &["DisplayName"]),
                string_value(&key, &["InstallLocation"]),
            ) else {
                continue;
            };
            let dir = PathBuf::from(dir);
            if dir.is_dir() {
                map.entry(match_key(&name)).or_insert(dir);
            }
        }
    }
    map
}

#[cfg(windows)]
fn respawn_titanfall2(hklm: &winreg::RegKey) -> Option<PathBuf> {
    use winreg::enums::*;
    for path in [r"SOFTWARE\Respawn\Titanfall2", r"SOFTWARE\Respawn\Titanfall 2"] {
        for flags in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            if let Ok(key) = hklm.open_subkey_with_flags(path, KEY_READ | flags) {
                if let Some(dir) = string_value(&key, &["Install Dir", "InstallDir"]) {
                    let dir = PathBuf::from(dir);
                    if dir.is_dir() {
                        return Some(dir);
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_key_ignores_symbols_and_case() {
        assert_eq!(match_key("Titanfall™ 2"), "titanfall2");
        assert_eq!(match_key("The Sims™ 4"), match_key("THE SIMS 4"));
    }
}
