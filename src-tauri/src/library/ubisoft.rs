//! Ubisoft Connect: HKLM\SOFTWARE\Ubisoft\Launcher\Installs\<id>\InstallDir.
//! Names come from the "Uplay Install <id>" uninstall entry, else the folder name.

use std::path::PathBuf;

use super::{ScannedGame, Store};

#[cfg(windows)]
pub fn scan() -> Vec<ScannedGame> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let Ok(root) = hklm.open_subkey_with_flags(
        r"SOFTWARE\Ubisoft\Launcher\Installs",
        KEY_READ | KEY_WOW64_32KEY,
    ) else {
        return Vec::new();
    };

    root.enum_keys()
        .flatten()
        .filter_map(|id| {
            let key = root.open_subkey(&id).ok()?;
            let dir: String = key.get_value("InstallDir").ok()?;
            let dir = PathBuf::from(dir.replace('/', "\\"));
            if !dir.is_dir() {
                return None;
            }
            let name = display_name(&hklm, &id).unwrap_or_else(|| {
                dir.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| format!("Ubisoft game {id}"))
            });
            Some(ScannedGame {
                store: Store::Ubisoft,
                store_id: id,
                name: super::clean_name(&name),
                install_dir: dir,
                exe_hints: Vec::new(),
                ignored_by_default: false,
            })
        })
        .collect()
}

#[cfg(not(windows))]
pub fn scan() -> Vec<ScannedGame> {
    Vec::new()
}

#[cfg(windows)]
fn display_name(hklm: &winreg::RegKey, id: &str) -> Option<String> {
    use winreg::enums::*;
    let path = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Uplay Install {id}");
    for flags in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        if let Ok(key) = hklm.open_subkey_with_flags(&path, KEY_READ | flags) {
            if let Ok(name) = key.get_value::<String, _>("DisplayName") {
                if !name.trim().is_empty() {
                    return Some(name);
                }
            }
        }
    }
    None
}
