//! GOG: GOG Galaxy's database (read-only, immutable) plus the GOG.com registry
//! keys that offline installers write. Names and exes come from the
//! goggame-<id>.info file in each install folder.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{ScannedGame, Store};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GogInfo {
    name: Option<String>,
    #[serde(default)]
    play_tasks: Vec<PlayTask>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayTask {
    #[serde(default)]
    is_primary: bool,
    #[serde(rename = "type")]
    kind: Option<String>,
    path: Option<String>,
}

fn galaxy_db() -> PathBuf {
    let program_data = std::env::var("PROGRAMDATA").unwrap_or_else(|_| r"C:\ProgramData".into());
    PathBuf::from(program_data)
        .join("GOG.com")
        .join("Galaxy")
        .join("storage")
        .join("galaxy-2.0.db")
}

pub fn scan() -> Vec<ScannedGame> {
    let mut installs: Vec<(String, PathBuf, Option<String>)> = galaxy_installs();
    installs.extend(registry_installs());
    installs
        .into_iter()
        .filter(|(_, dir, _)| dir.is_dir())
        .map(|(id, dir, fallback_name)| {
            let info = read_info(&dir, &id);
            let name = info
                .as_ref()
                .and_then(|i| i.name.clone())
                .or(fallback_name)
                .unwrap_or_else(|| folder_name(&dir));
            ScannedGame {
                store: Store::Gog,
                store_id: id,
                name: super::clean_name(&name),
                exe_hints: info.map(primary_exes).unwrap_or_default(),
                ignored_by_default: false,
                install_dir: dir,
            }
        })
        .collect()
}

fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// (product id, install path, title from Galaxy) for each Galaxy install.
fn galaxy_installs() -> Vec<(String, PathBuf, Option<String>)> {
    use rusqlite::{Connection, OpenFlags};

    let path = galaxy_db();
    if !path.is_file() {
        return Vec::new();
    }
    // immutable=1: never take locks or touch Galaxy's WAL while it runs.
    let uri = format!(
        "file:{}?immutable=1",
        path.to_string_lossy().replace('\\', "/")
    );
    let Ok(conn) = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    ) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT p.productId, p.installationPath, d.title
         FROM InstalledBaseProducts p
         LEFT JOIN LimitedDetails d ON d.productId = p.productId",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?.to_string(),
            PathBuf::from(row.get::<_, String>(1)?),
            row.get::<_, Option<String>>(2).unwrap_or(None),
        ))
    });
    match rows {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(windows)]
fn registry_installs() -> Vec<(String, PathBuf, Option<String>)> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let Ok(root) = hklm.open_subkey_with_flags(r"SOFTWARE\GOG.com\Games", KEY_READ | KEY_WOW64_32KEY)
    else {
        return Vec::new();
    };
    root.enum_keys()
        .flatten()
        .filter_map(|id| {
            let key = root.open_subkey(&id).ok()?;
            let path: String = key.get_value("path").ok()?;
            let name: Option<String> = key.get_value("gameName").ok();
            Some((id, PathBuf::from(path), name))
        })
        .collect()
}

#[cfg(not(windows))]
fn registry_installs() -> Vec<(String, PathBuf, Option<String>)> {
    Vec::new()
}

fn read_info(dir: &Path, id: &str) -> Option<GogInfo> {
    let json = fs::read_to_string(dir.join(format!("goggame-{id}.info"))).ok()?;
    parse_info(&json)
}

fn parse_info(json: &str) -> Option<GogInfo> {
    serde_json::from_str(json).ok()
}

fn primary_exes(info: GogInfo) -> Vec<String> {
    info.play_tasks
        .into_iter()
        .filter(|t| t.is_primary && t.kind.as_deref() == Some("FileTask"))
        .filter_map(|t| t.path)
        .filter_map(|p| {
            Path::new(&p.replace('/', "\\"))
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
        .filter(|n| n.to_lowercase().ends_with(".exe"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_gives_name_and_primary_exe() {
        let json = r#"{"gameId":"2056019722","name":"House Party","playTasks":[
            {"isPrimary":true,"type":"FileTask","path":"HouseParty.exe","name":"House Party"},
            {"type":"URLTask","link":"https://example.invalid"}]}"#;
        let info = parse_info(json).unwrap();
        assert_eq!(info.name.as_deref(), Some("House Party"));
        assert_eq!(primary_exes(info), vec!["HouseParty.exe".to_string()]);
    }
}
