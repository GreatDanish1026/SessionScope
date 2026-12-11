//! The game's setup: upscalers, frame generation and mods it has loaded,
//! read from the DLLs in its process (name + version resource). Stored per
//! session, so before/after can compare "DLSS 310.4" with "DLSS 310.2" or
//! "with ReShade" with "without" without the player tagging anything.
//!
//! - By file name: NVIDIA DLSS / Frame Generation / Ray Reconstruction
//!   (nvngx_dlss*.dll, wherever it loads from: a driver override counts),
//!   Intel XeSS, AMD FidelityFX / FSR, UE4SS, ReShade add-ons (*.addon*) and
//!   ASI mods (*.asi).
//! - By product name or description, for DLLs outside Windows' folder:
//!   ReShade (usually renamed dxgi.dll / d3d11.dll ...), REFramework,
//!   OptiScaler, Special K, DXVK.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::version::{file_info, FileInfo};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    pub version: Option<String>,
}

impl Item {
    pub fn label(&self) -> String {
        match &self.version {
            Some(v) => format!("{} {v}", self.name),
            None => self.name.clone(),
        }
    }
}

/// "310.4.0.0" -> "310.4.0"; "6.6.2" stays; leading/trailing noise trimmed.
fn short_version(v: &str) -> Option<String> {
    let v = v.trim().replace(", ", ".").replace(',', ".");
    let core: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let mut parts: Vec<&str> = core.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || parts.iter().all(|p| p.chars().all(|c| c == '0')) {
        return None;
    }
    while parts.len() > 3 && parts.last() == Some(&"0") {
        parts.pop();
    }
    Some(parts.join("."))
}

fn file_version(info: &FileInfo) -> Option<String> {
    [&info.fixed_file_version, &info.file_version, &info.product_version]
        .into_iter()
        .flatten()
        .find_map(|v| short_version(v))
}

fn product_version(info: &FileInfo) -> Option<String> {
    [&info.product_version, &info.file_version, &info.fixed_product_version]
        .into_iter()
        .flatten()
        .find_map(|v| short_version(v))
}

/// What a loaded module is, if it is part of the game's setup.
/// `outside_windows`: the DLL is not under the Windows folder.
pub fn classify(path: &Path, info: Option<&FileInfo>, outside_windows: bool) -> Option<Item> {
    let file = path.file_name()?.to_string_lossy().to_lowercase();
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let item = |name: &str, version: Option<String>| Some(Item { name: name.to_string(), version });
    let fv = || info.and_then(file_version);
    let pv = || info.and_then(product_version);

    match file.as_str() {
        "nvngx_dlss.dll" => return item("DLSS", fv()),
        "nvngx_dlssg.dll" => return item("DLSS Frame Generation", fv()),
        "nvngx_dlssd.dll" => return item("DLSS Ray Reconstruction", fv()),
        "libxess.dll" => return item("XeSS", fv()),
        "libxess_fg.dll" => return item("XeSS Frame Generation", fv()),
        "amd_fidelityfx_upscaler_dx12.dll" => return item("FSR upscaler", fv()),
        "amd_fidelityfx_framegeneration_dx12.dll" => return item("FSR Frame Generation", fv()),
        "amd_fidelityfx_dx12.dll" | "amd_fidelityfx_vk.dll" => return item("FidelityFX", fv()),
        "ue4ss.dll" => return item("UE4SS", pv()),
        _ => {}
    }
    if file.starts_with("ffx_fsr2_api") {
        return item("FSR 2", None);
    }
    if file.starts_with("ffx_fsr3") || file.starts_with("ffx_frameinterpolation") {
        return item("FSR 3", None);
    }
    let is_reshade = info.is_some_and(|i| i.product_name.as_deref().is_some_and(|p| p.to_lowercase().contains("reshade")));
    if ext.starts_with("addon") {
        if let Some(game) = stem.strip_prefix("renodx-") {
            return item(&format!("RenoDX {game}"), pv());
        }
        return item(&format!("ReShade add-on {stem}"), pv());
    }
    if ext == "asi" && !is_reshade {
        return item(&format!("ASI mod {stem}"), pv());
    }
    if !outside_windows {
        return None;
    }
    let info = info?;
    let text = format!(
        "{} {}",
        info.product_name.as_deref().unwrap_or(""),
        info.description.as_deref().unwrap_or("")
    )
    .to_lowercase();
    for (needle, name) in [
        ("reshade", "ReShade"),
        ("reframework", "REFramework"),
        ("optiscaler", "OptiScaler"),
        ("special k", "Special K"),
        ("specialk", "Special K"),
        ("dxvk", "DXVK"),
    ] {
        if text.contains(needle) {
            return item(name, pv());
        }
    }
    None
}

/// Reads a game process's modules; remembers what each DLL is.
#[derive(Default)]
pub struct Scanner {
    known: HashMap<PathBuf, Option<Item>>,
    windows_dir: Option<String>,
}

impl Scanner {
    /// Drops what was learned about DLL files (no game running).
    pub fn forget(&mut self) {
        self.known.clear();
    }

    /// The setup items among `pid`'s loaded modules; None when the process
    /// cannot be read (e.g. protected by anti-cheat).
    pub fn scan(&mut self, pid: u32) -> Option<Vec<Item>> {
        if self.windows_dir.is_none() {
            self.windows_dir = std::env::var("SystemRoot").ok().map(|d| d.to_lowercase());
        }
        let windows_dir = self.windows_dir.clone().unwrap_or_else(|| r"c:\windows".into());
        let mut out = Vec::new();
        for path in modules(pid)? {
            let entry = self.known.entry(path.clone()).or_insert_with(|| {
                let lower = path.to_string_lossy().to_lowercase();
                let outside = !lower.starts_with(&windows_dir);
                // Windows' own DLLs (most of a game's modules) count only by
                // file name: their version resources are read only on a match.
                if outside || classify(&path, None, false).is_some() {
                    classify(&path, file_info(&path).as_ref(), outside)
                } else {
                    None
                }
            });
            if let Some(item) = entry {
                out.push(item.clone());
            }
        }
        out.sort();
        out.dedup();
        Some(out)
    }
}

#[cfg(windows)]
fn modules(pid: u32) -> Option<Vec<PathBuf>> {
    use windows_sys::Win32::Foundation::{CloseHandle, HMODULE};
    use windows_sys::Win32::System::ProcessStatus::{EnumProcessModulesEx, GetModuleFileNameExW, LIST_MODULES_ALL};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ};

    unsafe {
        let process = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut handles: Vec<HMODULE> = vec![std::ptr::null_mut(); 1024];
        let mut needed = 0u32;
        let mut ok = false;
        for _ in 0..3 {
            let bytes = (handles.len() * std::mem::size_of::<HMODULE>()) as u32;
            if EnumProcessModulesEx(process, handles.as_mut_ptr(), bytes, &mut needed, LIST_MODULES_ALL) == 0 {
                break;
            }
            let count = needed as usize / std::mem::size_of::<HMODULE>();
            if count <= handles.len() {
                handles.truncate(count);
                ok = true;
                break;
            }
            handles = vec![std::ptr::null_mut(); count + 64];
        }
        let mut out = Vec::new();
        if ok {
            let mut buf = vec![0u16; 1024];
            for module in handles {
                let len = GetModuleFileNameExW(process, module, buf.as_mut_ptr(), buf.len() as u32) as usize;
                if len > 0 {
                    out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
                }
            }
        }
        CloseHandle(process);
        ok.then_some(out)
    }
}

#[cfg(not(windows))]
fn modules(_pid: u32) -> Option<Vec<PathBuf>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(product: &str, desc: &str, version: &str) -> FileInfo {
        FileInfo {
            product_name: Some(product.into()),
            description: Some(desc.into()),
            product_version: Some(version.into()),
            file_version: Some(version.into()),
            fixed_file_version: Some(format!("{version}.0")),
            fixed_product_version: Some(format!("{version}.0")),
        }
    }

    #[test]
    fn recognises_upscalers_and_mods() {
        let game = Path::new(r"E:\Games\G");
        let dlss = FileInfo { fixed_file_version: Some("310.4.0.0".into()), ..Default::default() };
        assert_eq!(classify(&game.join("nvngx_dlss.dll"), Some(&dlss), true).unwrap().label(), "DLSS 310.4.0");
        // A driver override loads DLSS from NVIDIA's folder: still DLSS.
        let ngx = Path::new(r"C:\ProgramData\NVIDIA\NGX\models\dlss\versions\20316928\files\160_E658700.bin\nvngx_dlssg.dll");
        assert_eq!(classify(ngx, Some(&dlss), true).unwrap().name, "DLSS Frame Generation");
        // ReShade renamed to dxgi.dll next to the game, and its add-ons.
        let reshade = info("ReShade", "crosire's ReShade post-processing injector for DXGI", "6.6.2.2120");
        assert_eq!(classify(&game.join("dxgi.dll"), Some(&reshade), true).unwrap().label(), "ReShade 6.6.2.2120");
        assert_eq!(classify(&game.join("renodx-farcry4.addon64"), None, true).unwrap().label(), "RenoDX farcry4");
        assert_eq!(classify(&game.join("DyingLightDLSS.addon64"), None, true).unwrap().label(), "ReShade add-on DyingLightDLSS");
        assert_eq!(classify(&game.join("ReShade.asi"), Some(&reshade), true).unwrap().name, "ReShade");
        assert_eq!(classify(&game.join("ResonanceTweaks.asi"), None, true).unwrap().name, "ASI mod ResonanceTweaks");
        let reframework = info("REFramework", "REFramework", "1.5.9.1");
        assert_eq!(classify(&game.join("dinput8.dll"), Some(&reframework), true).unwrap().name, "REFramework");
        // Windows' own dxgi.dll is not a mod, and unknown DLLs are left out.
        let windows = info("Microsoft® Windows® Operating System", "DirectX Graphics Infrastructure", "10.0.26100.1");
        assert_eq!(classify(Path::new(r"C:\Windows\System32\dxgi.dll"), Some(&windows), false), None);
        assert_eq!(classify(&game.join("fmod.dll"), Some(&info("FMOD", "FMOD Studio", "2.2.0")), true), None);
        // XeSS and FSR.
        assert_eq!(classify(&game.join("libxess.dll"), Some(&info("XeSS", "", "1.3.1")), true).unwrap().label(), "XeSS 1.3.1");
        assert_eq!(classify(&game.join("amd_fidelityfx_upscaler_dx12.dll"), Some(&info("", "", "3.1.4")), true).unwrap().label(), "FSR upscaler 3.1.4");
    }

    #[test]
    fn shortens_versions() {
        assert_eq!(short_version("310.4.0.0").as_deref(), Some("310.4.0"));
        assert_eq!(short_version("6.6.2.2120").as_deref(), Some("6.6.2.2120"));
        assert_eq!(short_version("3, 1, 2, 0").as_deref(), Some("3.1.2"));
        assert_eq!(short_version("1.5.9.1 (abc)").as_deref(), Some("1.5.9.1"));
        assert_eq!(short_version("0.0.0.0"), None);
        assert_eq!(short_version("v2"), None);
    }

    /// SS_GAME_DIRS=dir;dir cargo test --lib real_setup_files -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_setup_files() {
        let dirs = std::env::var("SS_GAME_DIRS").unwrap_or_default();
        for dir in dirs.split(';').filter(|d| !d.is_empty()) {
            println!("{dir}");
            let mut stack = vec![PathBuf::from(dir)];
            while let Some(d) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&d) else { continue };
                for e in entries.flatten() {
                    let path = e.path();
                    if path.is_dir() {
                        stack.push(path);
                        continue;
                    }
                    let ext = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if ext == "dll" || ext == "asi" || ext.starts_with("addon") {
                        if let Some(item) = classify(&path, file_info(&path).as_ref(), true) {
                            println!("  {} -> {}", path.file_name().unwrap().to_string_lossy(), item.label());
                        }
                    }
                }
            }
        }
    }

    /// SS_PID=<pid> cargo test --lib real_process_setup -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_process_setup() {
        let pid: u32 = std::env::var("SS_PID").unwrap().parse().unwrap();
        println!("pid {pid}: {:?}", Scanner::default().scan(pid));
    }

    #[test]
    fn scans_this_process() {
        // Our own test process loads no setup DLLs; a missing one can't be read.
        let mut s = Scanner::default();
        assert_eq!(s.scan(std::process::id()), Some(Vec::new()));
        assert_eq!(s.scan(0), None);
    }
}
