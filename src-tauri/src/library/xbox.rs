//! Xbox app / Game Pass (GDK titles).
//!
//! Each drive the Xbox app installs to has a hidden `.GamingRoot` file:
//! "RGBX", a u32 folder count, then null-terminated UTF-16 folder names
//! relative to the drive root (for example "XboxGames"). Every game folder in
//! there has `Content\MicrosoftGame.config` with its name and executables.

use std::fs;
use std::path::{Path, PathBuf};

use super::{ScannedGame, Store};

pub fn scan() -> Vec<ScannedGame> {
    let mut games = Vec::new();
    for letter in b'A'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", letter as char));
        let Ok(bytes) = fs::read(root.join(".GamingRoot")) else {
            continue;
        };
        for folder in parse_gaming_root(&bytes) {
            let Ok(entries) = fs::read_dir(root.join(folder)) else {
                continue;
            };
            for entry in entries.flatten() {
                let dir = entry.path();
                if let Some(game) = read_game(&dir) {
                    games.push(game);
                }
            }
        }
    }
    games
}

/// Folder names listed in a .GamingRoot file.
pub fn parse_gaming_root(bytes: &[u8]) -> Vec<String> {
    if bytes.len() < 8 || &bytes[0..4] != b"RGBX" {
        return Vec::new();
    }
    let count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let units: Vec<u16> = bytes[8..]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    units
        .split(|u| *u == 0)
        .filter(|s| !s.is_empty())
        .take(count)
        .map(String::from_utf16_lossy)
        .collect()
}

fn read_game(dir: &Path) -> Option<ScannedGame> {
    let config = [dir.join("Content").join("MicrosoftGame.config"), dir.join("MicrosoftGame.config")]
        .into_iter()
        .find(|p| p.is_file())?;
    let xml = fs::read_to_string(config).ok()?;
    let parsed = parse_config(&xml);
    let folder = dir.file_name()?.to_string_lossy().to_string();
    Some(ScannedGame {
        store: Store::Xbox,
        store_id: parsed.identity.unwrap_or_else(|| folder.clone()),
        name: super::clean_name(&parsed.display_name.unwrap_or(folder)),
        install_dir: dir.to_path_buf(),
        exe_hints: parsed.executables,
        ignored_by_default: false,
    })
}

#[derive(Debug, Default, PartialEq)]
pub struct GameConfig {
    pub identity: Option<String>,
    pub display_name: Option<String>,
    pub executables: Vec<String>,
}

/// Attribute `attr` of every `<tag ...>` element (tiny scanner; the file is simple XML).
fn attribute_values(xml: &str, tag: &str, attr: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let needle = format!("{attr}=\"");
    let mut values = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let element_end = after.find('>').unwrap_or(after.len());
        let element = &after[..element_end];
        // `<Executables>` also starts with `<Executable`: require a separator.
        if element.starts_with(|c: char| c.is_whitespace() || c == '/') {
            if let Some(pos) = element.find(&needle) {
                let value = &element[pos + needle.len()..];
                if let Some(end) = value.find('"') {
                    values.push(value[..end].to_string());
                }
            }
        }
        rest = &after[element_end..];
    }
    values
}

pub fn parse_config(xml: &str) -> GameConfig {
    let display_name = attribute_values(xml, "ShellVisuals", "DefaultDisplayName")
        .into_iter()
        .next()
        .filter(|n| !n.starts_with("ms-resource:"));
    let executables = attribute_values(xml, "Executable", "Name")
        .into_iter()
        .filter_map(|name| {
            Path::new(&name.replace('/', "\\"))
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
        .collect();
    GameConfig {
        identity: attribute_values(xml, "Identity", "Name").into_iter().next(),
        display_name,
        executables,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaming_root_from_this_pc() {
        // E:\.GamingRoot as found on the development machine.
        let bytes = [
            0x52, 0x47, 0x42, 0x58, 0x01, 0x00, 0x00, 0x00, 0x58, 0x00, 0x62, 0x00, 0x6f, 0x00,
            0x78, 0x00, 0x47, 0x00, 0x61, 0x00, 0x6d, 0x00, 0x65, 0x00, 0x73, 0x00, 0x00, 0x00,
        ];
        assert_eq!(parse_gaming_root(&bytes), vec!["XboxGames".to_string()]);
        assert!(parse_gaming_root(b"nope").is_empty());
    }

    #[test]
    fn config_name_identity_and_exes() {
        let xml = r#"<?xml version="1.0"?>
<Game configVersion="1">
  <Identity Name="Microsoft.Avowed" Publisher="CN=X" Version="1.0.0.0"/>
  <ShellVisuals DefaultDisplayName="Avowed" PublisherDisplayName="Xbox Game Studios"/>
  <ExecutableList>
    <Executable Name="Avowed.exe" Id="Game" TargetDeviceFamily="PC"/>
    <Executable Name="Binaries\Win64\Avowed-Win64-Shipping.exe" Id="Shipping"/>
  </ExecutableList>
</Game>"#;
        let cfg = parse_config(xml);
        assert_eq!(cfg.identity.as_deref(), Some("Microsoft.Avowed"));
        assert_eq!(cfg.display_name.as_deref(), Some("Avowed"));
        assert_eq!(cfg.executables, vec!["Avowed.exe", "Avowed-Win64-Shipping.exe"]);
    }
}
