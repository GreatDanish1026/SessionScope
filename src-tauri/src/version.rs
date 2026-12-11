//! The game's own version for each session, so a change in performance can be
//! traced to a game update (the GPU driver version is stored as well).
//!
//! - Exe version: the version resource's ProductVersion, else FileVersion,
//!   else the fixed version numbers. Strings that are only the engine's
//!   version (Unreal's "++UE4+Release-4.27", Unity's "6000.3.19f1") or an
//!   empty default are left out.
//! - Steam build: `buildid` in the game's appmanifest_<appid>.acf, which
//!   changes with every update even when the exe version does not.

use std::path::Path;

/// Cleans a version string; None for blanks, defaults and engine versions.
fn clean(raw: &str) -> Option<String> {
    let v = raw.trim().trim_matches('\0').replace(", ", ".").replace(',', ".");
    let v = v.trim();
    let lower = v.to_lowercase();
    if v.is_empty() || lower.contains("++ue") || lower.contains("release-") || lower.contains("unreal") {
        return None;
    }
    if v.chars().all(|c| c == '0' || c == '.') || v == "1.0.0.0" || v == "1.0" {
        return None;
    }
    // Unity players carry the engine's version ("6000.3.19f1", "2019.4.40.1"):
    // a year-like first number is the engine, not the game.
    if v.split('.').next().and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| (2017..=2099).contains(&n) || n >= 6000) {
        return None;
    }
    Some(v.chars().take(40).collect())
}

/// `"buildid"		"12345678"` from a Steam app manifest.
fn manifest_build(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split('"').filter(|p| !p.trim().is_empty());
        (parts.next()? == "buildid").then(|| parts.next().map(str::to_string)).flatten()
    })
    .filter(|b| b.chars().all(|c| c.is_ascii_digit()) && b != "0")
}

/// Steam build id of an installed Steam game: install_dir is
/// `<library>\steamapps\common\<game>`, the manifest is in `steamapps`.
pub fn steam_build(install_dir: &Path, appid: &str) -> Option<String> {
    if appid.is_empty() || !appid.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let steamapps = install_dir.parent()?.parent()?;
    let text = std::fs::read_to_string(steamapps.join(format!("appmanifest_{appid}.acf"))).ok()?;
    manifest_build(&text)
}

/// Strings and numbers of a file's version resource.
#[derive(Debug, Default, Clone)]
pub struct FileInfo {
    pub product_name: Option<String>,
    pub description: Option<String>,
    pub product_version: Option<String>,
    pub file_version: Option<String>,
    /// The fixed file version numbers, "a.b.c.d".
    pub fixed_file_version: Option<String>,
    /// The fixed product version numbers, "a.b.c.d".
    pub fixed_product_version: Option<String>,
}

#[cfg(windows)]
pub fn file_info(path: &Path) -> Option<FileInfo> {
    use std::ffi::c_void;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};

    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let file = wide(&path.to_string_lossy());
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(file.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(file.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let query = |sub: &str| -> Option<(*const c_void, u32)> {
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let mut len = 0u32;
            (VerQueryValueW(data.as_ptr().cast(), wide(sub).as_ptr(), &mut ptr, &mut len) != 0 && !ptr.is_null() && len > 0)
                .then_some((ptr as *const c_void, len))
        };
        let read_string = |sub: &str| -> Option<String> {
            let (ptr, len) = query(sub)?;
            let chars = std::slice::from_raw_parts(ptr as *const u16, len as usize);
            let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
            let text = String::from_utf16_lossy(&chars[..end]).trim().to_string();
            (!text.is_empty()).then_some(text)
        };
        // Language/code page pairs; the common US English ones as a fallback.
        let mut tables: Vec<String> = Vec::new();
        if let Some((ptr, len)) = query(r"\VarFileInfo\Translation") {
            let pairs = std::slice::from_raw_parts(ptr as *const u16, len as usize / 2);
            for pair in pairs.chunks(2).filter(|p| p.len() == 2) {
                tables.push(format!("{:04x}{:04x}", pair[0], pair[1]));
            }
        }
        tables.extend(["040904b0".to_string(), "040904e4".to_string(), "000004b0".to_string()]);
        let field = |key: &str| tables.iter().find_map(|t| read_string(&format!(r"\StringFileInfo\{t}\{key}")));
        let mut info = FileInfo {
            product_name: field("ProductName"),
            description: field("FileDescription"),
            product_version: field("ProductVersion"),
            file_version: field("FileVersion"),
            ..Default::default()
        };
        if let Some((ptr, _)) = query(r"\") {
            let fixed = &*(ptr as *const VS_FIXEDFILEINFO);
            let four = |ms: u32, ls: u32| format!("{}.{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF);
            info.fixed_file_version = Some(four(fixed.dwFileVersionMS, fixed.dwFileVersionLS));
            info.fixed_product_version = Some(four(fixed.dwProductVersionMS, fixed.dwProductVersionLS));
        }
        Some(info)
    }
}

#[cfg(not(windows))]
pub fn file_info(_path: &Path) -> Option<FileInfo> {
    None
}

/// The game's own version: ProductVersion, else FileVersion, else the fixed
/// product numbers (engine versions and defaults left out).
#[cfg(windows)]
pub fn exe_version(path: &Path) -> Option<String> {
    let info = file_info(path)?;
    [info.product_version, info.file_version, info.fixed_product_version]
        .into_iter()
        .flatten()
        .find_map(|v| clean(&v))
}

#[cfg(not(windows))]
pub fn exe_version(_path: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_version_strings() {
        assert_eq!(clean(" 1.1.5.0 ").as_deref(), Some("1.1.5.0"));
        assert_eq!(clean("2, 0, 3, 1").as_deref(), Some("2.0.3.1"));
        assert_eq!(clean("++UE4+Release-4.27-CL-0"), None);
        assert_eq!(clean("6000.3.19f1 (7689f4515d75)"), None);
        assert_eq!(clean("2019.4.40.1"), None);
        assert_eq!(clean("1.0.0.69").as_deref(), Some("1.0.0.69"));
        assert_eq!(clean("0.0.0.0"), None);
        assert_eq!(clean("1.0.0.0"), None);
        assert_eq!(clean(""), None);
    }

    #[test]
    fn reads_steam_build_ids() {
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"1888930\"\n\t\"buildid\"\t\t\"16382211\"\n\t\"LastOwner\"\t\t\"1\"\n}";
        assert_eq!(manifest_build(acf).as_deref(), Some("16382211"));
        assert_eq!(manifest_build("\"buildid\"\t\t\"0\""), None);
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("steamapps").join("common").join("Game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(dir.path().join("steamapps").join("appmanifest_42.acf"), acf).unwrap();
        assert_eq!(steam_build(&game, "42").as_deref(), Some("16382211"));
        assert_eq!(steam_build(&game, "43"), None);
        assert_eq!(steam_build(&game, "../x"), None);
    }

    #[test]
    fn reads_this_exes_version_resource() {
        // Windows' own notepad has a version resource.
        let notepad = Path::new(r"C:\Windows\System32\notepad.exe");
        if notepad.exists() {
            let v = exe_version(notepad);
            eprintln!("notepad: {v:?}");
            assert!(v.is_some_and(|v| v.chars().next().is_some_and(|c| c.is_ascii_digit())));
        }
    }
}

#[cfg(test)]
mod real_games {
    /// Prints the version of real installed games: SS_GAMES="exe|install_dir|appid;..."
    #[test]
    #[ignore]
    fn real_game_versions() {
        for item in std::env::var("SS_GAMES").unwrap_or_default().split(';').filter(|s| !s.is_empty()) {
            let mut p = item.split('|');
            let (exe, dir, appid) = (p.next().unwrap(), p.next().unwrap_or(""), p.next().unwrap_or(""));
            eprintln!("{exe}: exe {:?}, steam {:?}", super::exe_version(std::path::Path::new(exe)), super::steam_build(std::path::Path::new(dir), appid));
        }
    }
}

#[cfg(test)]
mod real_db {
    /// Migrates a copy of a real database: SS_DB=<copy>.
    #[test]
    #[ignore]
    fn migrates_a_real_database_copy() {
        let path = std::path::PathBuf::from(std::env::var("SS_DB").unwrap());
        let conn = crate::db::open(&path).unwrap();
        let v = crate::db::schema_version(&conn).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM sessions WHERE game_version IS NULL", [], |r| r.get(0)).unwrap();
        let newest: i64 = conn.query_row("SELECT MAX(id) FROM sessions", [], |r| r.get(0)).unwrap();
        let detail = crate::analysis::session_detail(&conn, newest).unwrap().session;
        eprintln!(
            "schema {v}, sessions without version {n}, session {newest} {} {:?}, setup {:?}",
            detail.game_name, detail.game_version, detail.setup
        );
    }
}
