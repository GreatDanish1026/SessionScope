//! Epic Games Launcher: ProgramData\Epic\EpicGamesLauncher\Data\Manifests\*.item (JSON).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{ScannedGame, Store};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ItemManifest {
    display_name: Option<String>,
    install_location: Option<String>,
    app_name: Option<String>,
    main_game_app_name: Option<String>,
    launch_executable: Option<String>,
    app_categories: Option<Vec<String>>,
    #[serde(rename = "bIsIncompleteInstall")]
    is_incomplete_install: Option<bool>,
}

fn manifest_dir() -> PathBuf {
    let program_data = std::env::var("PROGRAMDATA").unwrap_or_else(|_| r"C:\ProgramData".into());
    PathBuf::from(program_data)
        .join("Epic")
        .join("EpicGamesLauncher")
        .join("Data")
        .join("Manifests")
}

pub fn scan() -> Vec<ScannedGame> {
    let Ok(entries) = fs::read_dir(manifest_dir()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item")))
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .filter_map(|json| parse_item(&json, true))
        .collect()
}

fn parse_item(json: &str, require_dir: bool) -> Option<ScannedGame> {
    let item: ItemManifest = serde_json::from_str(json).ok()?;
    let app_name = item.app_name?;
    let install_location = item.install_location?;
    if item.is_incomplete_install == Some(true) {
        return None;
    }
    // DLC manifests point at their base game.
    if item
        .main_game_app_name
        .as_deref()
        .is_some_and(|main| !main.is_empty() && main != app_name)
    {
        return None;
    }
    let categories = item.app_categories.unwrap_or_default();
    if categories.iter().any(|c| c == "engines" || c == "plugins")
        || app_name.starts_with("UE_")
    {
        return None;
    }
    let name = item.display_name.unwrap_or_else(|| app_name.clone());
    if require_dir && !Path::new(&install_location).is_dir() {
        return None;
    }
    let exe_hints = item
        .launch_executable
        .and_then(|exe| {
            Path::new(&exe.replace('/', "\\"))
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
        .into_iter()
        .collect();
    Some(ScannedGame {
        store: Store::Epic,
        store_id: app_name,
        name: super::clean_name(&name),
        install_dir: PathBuf::from(install_location),
        exe_hints,
        ignored_by_default: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_game_and_skips_dlc_and_engines() {
        let game = r#"{"DisplayName":"Alan Wake 2","InstallLocation":"D:\\Epic\\AlanWake2","AppName":"Dodo","MainGameAppName":"Dodo","LaunchExecutable":"AlanWake2.exe","AppCategories":["public","games","applications"]}"#;
        let parsed = parse_item(game, false).unwrap();
        assert_eq!(parsed.store_id, "Dodo");
        assert_eq!(parsed.exe_hints, vec!["AlanWake2.exe".to_string()]);

        let dlc = r#"{"DisplayName":"Expansion","InstallLocation":"D:\\Epic\\AlanWake2","AppName":"DodoDLC","MainGameAppName":"Dodo"}"#;
        assert!(parse_item(dlc, false).is_none());

        let engine = r#"{"DisplayName":"Unreal Engine 5.4","InstallLocation":"C:\\UE","AppName":"UE_5.4","AppCategories":["engines"]}"#;
        assert!(parse_item(engine, false).is_none());
    }
}
