//! In-game overlay: for games whose full-screen mode hides every other window
//! (true exclusive full screen), SessionScope loads its own small DLL into the
//! game, which draws the overlay inside the game's frames. Only for games the
//! user turns it on for, only 64-bit games, never games with anti-cheat.
//!
//! SessionScope and the DLL share one block of memory per game process
//! (`Local\SessionScopeOverlay-<pid>`): settings and figures one way, the
//! DLL's state the other. Layout: overlay-hook/src/shared.h.

use std::path::{Path, PathBuf};
use std::sync::atomic::{fence, AtomicU32, Ordering};

use crate::monitor::LiveSession;
use crate::overlay::OverlaySettings;
use crate::platform::ingame::{wide, Mapping};
pub use crate::platform::ingame::{anti_cheat_in_process, can_load, load_into};

pub const DLL_FILE: &str = "SessionScopeOverlay.dll";
const MAGIC: u32 = 0x564F_5353;
const VERSION: u32 = 1;
pub const FRAMES: usize = 180;
const VALUES: usize = 13;

/// DLL states (written by the DLL): 1 loaded, 2 hooked, 3 drawing, 4 failed.
pub const DLL_DRAWING: u32 = 3;
pub const DLL_FAILED: u32 = 4;

#[repr(C)]
pub struct Block {
    magic: u32,
    version: u32,
    seq: AtomicU32,
    flags: u32,
    updated_ms: u64,
    corner: u8,
    size: u8,
    layout: u8,
    show: u8,
    opacity: f32,
    ui_scale: f32,
    screen_height: u32,
    values: [f32; VALUES],
    frame_count: u32,
    frames: [f32; FRAMES],
    name: [u8; 128],
    gpu_limit: [u8; 32],
    log_dir: [u16; 260],
    dll_state: AtomicU32,
    dll_frames: AtomicU32,
    dll_api: u32,
    dll_format: u32,
}

const _: () = assert!(std::mem::size_of::<Block>() == 1512);

/// One frame of figures for the DLL (the same ones the window overlay shows).
#[derive(Debug, Clone, Default)]
pub struct Figures {
    pub visible: bool,
    pub fps: Option<f64>,
    pub frame_ms: Option<f64>,
    pub frames: Vec<f32>,
    /// Windows' display scale of the game's monitor (3.0 at 300%) and that
    /// monitor's height in pixels: the DLL sizes the overlay like the window
    /// overlay, whatever resolution the game renders at.
    pub ui_scale: f64,
    pub screen_height: u32,
}

/// What the DLL reports.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DllStatus {
    pub state: u32,
    pub frames: u32,
    pub api: u32,
    pub format: u32,
}

fn opt(v: Option<f64>) -> f32 {
    v.map(|v| v as f32).unwrap_or(f32::NAN)
}

fn copy_utf8(dst: &mut [u8], s: &str) {
    dst.fill(0);
    let mut n = s.len().min(dst.len() - 1);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    dst[..n].copy_from_slice(&s.as_bytes()[..n]);
}

fn corner_index(corner: &str) -> u8 {
    match corner {
        "top-center" => 1,
        "top-right" => 2,
        "bottom-left" => 3,
        "bottom-center" => 4,
        "bottom-right" => 5,
        _ => 0,
    }
}

impl Block {
    /// Fills everything SessionScope owns (not the DLL's fields).
    fn fill(&mut self, game: &LiveSession, settings: &OverlaySettings, figures: &Figures, now_ms: i64) {
        self.flags = u32::from(figures.visible);
        self.updated_ms = now_ms.max(0) as u64;
        self.corner = corner_index(&settings.corner);
        self.size = match settings.size.as_str() {
            "small" => 0,
            "large" => 2,
            _ => 1,
        };
        self.layout = u8::from(settings.layout == "compact");
        self.show = u8::from(settings.show_graph)
            | u8::from(settings.show_lows) << 1
            | u8::from(settings.show_gpu) << 2
            | u8::from(settings.show_cpu) << 3
            | u8::from(settings.show_memory) << 4;
        self.opacity = settings.opacity.clamp(0.0, 1.0) as f32;
        self.ui_scale = figures.ui_scale as f32;
        self.screen_height = figures.screen_height;
        let sys = game.system.clone().unwrap_or_default();
        self.values = [
            opt(figures.fps),
            opt(figures.frame_ms),
            opt(game.low_1pct_fps),
            opt(sys.gpu.pct),
            opt(sys.gpu.temp_c),
            opt(sys.gpu.power_w),
            opt(sys.cpu_pct),
            opt(sys.cpu_temp_c),
            opt(sys.cpu_max_core_pct),
            opt(sys.gpu.vram_used_mb),
            opt(sys.gpu.vram_total_mb),
            opt(sys.ram_used_mb),
            opt(sys.ram_total_mb),
        ];
        let skip = figures.frames.len().saturating_sub(FRAMES);
        let frames = &figures.frames[skip..];
        self.frames = [0.0; FRAMES];
        self.frames[..frames.len()].copy_from_slice(frames);
        self.frame_count = frames.len() as u32;
        copy_utf8(&mut self.name, &game.name);
        copy_utf8(&mut self.gpu_limit, game.gpu_limit.as_deref().unwrap_or(""));
    }
}

/// The shared block for one game process. Created before the DLL is loaded;
/// unmapped when the game is no longer followed (the DLL keeps its own view).
pub struct Shared {
    block: *mut Block,
    /// Unmapped when dropped (see platform::ingame).
    _mapping: Mapping,
}

// The block is only written from the overlay thread; the raw pointer is what
// keeps the type from being Send by default.
unsafe impl Send for Shared {}

impl Shared {
    pub fn create(pid: u32, log_dir: &Path) -> Result<Shared, String> {
        let mapping = Mapping::create(pid, std::mem::size_of::<Block>())?;
        let block = mapping.ptr() as *mut Block;
        // SAFETY: the mapping is at least one Block long and lives as long as `self`.
        unsafe {
            // A fresh mapping is zeroed; one left by an earlier SessionScope for this pid keeps the DLL's fields.
            let b = &mut *block;
            b.magic = MAGIC;
            b.version = VERSION;
            let dir: Vec<u16> = wide(log_dir.as_os_str());
            let n = dir.len().min(259);
            b.log_dir = [0; 260];
            b.log_dir[..n].copy_from_slice(&dir[..n]);
        }
        Ok(Shared { _mapping: mapping, block })
    }

    /// Publishes settings and figures (sequence lock: odd while writing).
    pub fn write(&self, game: &LiveSession, settings: &OverlaySettings, figures: &Figures, now_ms: i64) {
        // SAFETY: the view is mapped for this object's lifetime; only this thread writes these fields.
        let block = unsafe { &mut *self.block };
        let seq = block.seq.load(Ordering::Relaxed);
        block.seq.store(seq.wrapping_add(1) | 1, Ordering::Relaxed);
        fence(Ordering::Release);
        block.fill(game, settings, figures, now_ms);
        fence(Ordering::Release);
        block.seq.store((seq.wrapping_add(2)) & !1, Ordering::Release);
    }

    pub fn status(&self) -> DllStatus {
        // SAFETY: as above; the DLL's fields are read only.
        let block = unsafe { &*self.block };
        DllStatus {
            state: block.dll_state.load(Ordering::Acquire),
            frames: block.dll_frames.load(Ordering::Acquire),
            api: unsafe { std::ptr::read_volatile(&block.dll_api) },
            format: unsafe { std::ptr::read_volatile(&block.dll_format) },
        }
    }
}

/// Anti-cheat systems, by the file and folder names they install and the
/// modules they load into games. Loading anything into these games can get the
/// player banned, so the in-game overlay is never offered or loaded for them.
const ANTI_CHEAT: &[(&str, &str)] = &[
    ("easyanticheat", "Easy Anti-Cheat"),
    ("battleye", "BattlEye"),
    ("beservice", "BattlEye"),
    ("beclient", "BattlEye"),
    ("eaanticheat", "EA anti-cheat"),
    ("eaac", "EA anti-cheat"),
    ("vgk", "Riot Vanguard"),
    ("vanguard", "Riot Vanguard"),
    ("gameguard", "nProtect GameGuard"),
    ("gamemon", "nProtect GameGuard"),
    ("xigncode", "XIGNCODE3"),
    ("x3.xem", "XIGNCODE3"),
    ("pnkbstr", "PunkBuster"),
    ("pbsvc", "PunkBuster"),
    ("mhyprot", "miHoYo anti-cheat"),
    ("faceit", "FACEIT"),
    ("anticheatexpert", "Anti-Cheat Expert"),
    ("ace-base", "Anti-Cheat Expert"),
    ("equ8", "EQU8"),
    ("nexon game security", "Nexon Game Security"),
    ("anticheat", "anti-cheat"),
];

pub(crate) fn anti_cheat_name(file_name: &str) -> Option<&'static str> {
    let lower = file_name.to_lowercase();
    ANTI_CHEAT.iter().find(|(key, _)| {
        if key.len() <= 4 {
            // Short keys (vgk, eaac) only as a whole name stem: "vgk.sys", "EAAC" folder.
            lower.split(['.', '_', '-', ' ']).next() == Some(key)
        } else {
            lower.contains(key)
        }
    }).map(|(_, name)| *name)
}

/// The anti-cheat installed with a game: names in its folder and the folders
/// below it, two levels down, level by level (anti-cheat folders sit near the
/// top: a huge asset folder must not use up the scan before they are seen).
pub fn anti_cheat_in_dir(dir: &Path) -> Option<&'static str> {
    let mut level = vec![dir.to_path_buf()];
    let mut budget = 20_000u32;
    for depth in 0..3 {
        let mut next = Vec::new();
        for d in &level {
            let Ok(entries) = std::fs::read_dir(d) else { continue };
            for entry in entries.flatten() {
                if budget == 0 {
                    return None;
                }
                budget -= 1;
                if let Some(found) = anti_cheat_name(&entry.file_name().to_string_lossy()) {
                    return Some(found);
                }
                if depth < 2 && entry.file_type().is_ok_and(|t| t.is_dir()) {
                    next.push(entry.path());
                }
            }
        }
        level = next;
    }
    None
}

/// Why the in-game overlay can't be used for a game (anti-cheat in its folder), if so.
pub fn blocked_reason(conn: &rusqlite::Connection, game_id: i64) -> Option<String> {
    let dir: Option<String> = conn
        .query_row("SELECT install_dir FROM games WHERE id = ?1", [game_id], |r| r.get(0))
        .ok()
        .flatten();
    let found = anti_cheat_in_dir(Path::new(&dir?))?;
    Some(blocked_text(found))
}

pub fn blocked_text(anti_cheat: &str) -> String {
    format!("This game uses {anti_cheat}: loading anything into it can get your account banned, so the in-game overlay stays off.")
}

/// Where the bundled DLL is (installed app, then the development tree).
/// The overlay module writes `overlay-<pid>.log` per game launch: at start, logs older than
/// `max_age` go, and only the newest `keep` stay.
pub fn prune_logs(dir: &Path, keep: usize, max_age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.starts_with("overlay-") && name.ends_with(".log") && name[8..name.len() - 4].chars().all(|c| c.is_ascii_digit())
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    let now = std::time::SystemTime::now();
    for (i, (modified, path)) in logs.iter().enumerate() {
        let old = now.duration_since(*modified).map(|age| age > max_age).unwrap_or(false);
        if i >= keep || old {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Puts the overlay into the game: on Windows loads the DLL, on Linux checks
/// that the Vulkan layer is in the game (it reads the shared block itself).
pub fn load(app: &tauri::AppHandle, pid: u32) -> Result<(), String> {
    match dll_path(app) {
        Some(dll) => load_into(pid, &dll),
        None if !cfg!(windows) => load_into(pid, Path::new("")),
        None => Err(format!("{DLL_FILE} is missing from SessionScope's folder")),
    }
}

pub fn dll_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    use tauri::Manager;
    let mut list = Vec::new();
    if let Ok(resources) = app.path().resource_dir() {
        list.push(resources.join("resources").join("tools").join(DLL_FILE));
        list.push(resources.join("tools").join(DLL_FILE));
    }
    #[cfg(debug_assertions)]
    list.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources").join("tools").join(DLL_FILE));
    list.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    #[test]
    fn old_overlay_logs_are_pruned() {
        let dir = std::env::temp_dir().join(format!("ss-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..5 {
            std::fs::write(dir.join(format!("overlay-{}.log", 100 + i)), "x").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::write(dir.join("sessionscope.log"), "x").unwrap();
        std::fs::write(dir.join("overlay-notes.log"), "x").unwrap();
        super::prune_logs(&dir, 3, std::time::Duration::from_secs(3600));
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, ["overlay-102.log", "overlay-103.log", "overlay-104.log", "overlay-notes.log", "sessionscope.log"]);
        super::prune_logs(&dir, 3, std::time::Duration::ZERO);
        let left = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".log")).count();
        assert_eq!(left, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn utf8_copy_never_splits_a_character() {
        let mut buf = [0u8; 5]; // 4 bytes of text: "Pok" + half of "é" would not fit
        copy_utf8(&mut buf, "Pokémon™ Legends");
        let end = buf.iter().position(|&b| b == 0).unwrap();
        assert_eq!(std::str::from_utf8(&buf[..end]).unwrap(), "Pok");
    }

    #[test]
    fn anti_cheat_is_found_by_its_files() {
        assert_eq!(anti_cheat_name("EasyAntiCheat_EOS_Setup.exe"), Some("Easy Anti-Cheat"));
        assert_eq!(anti_cheat_name("BEClient_x64.dll"), Some("BattlEye"));
        assert_eq!(anti_cheat_name("vgk.sys"), Some("Riot Vanguard"));
        assert_eq!(anti_cheat_name("EAAC"), Some("EA anti-cheat"));
        // Ordinary game files are not anti-cheat.
        for name in ["re3.exe", "vgkeyboard.dll", "eaaccess.txt", "Engine", "dlss", "sl.reflex.dll", "Content"] {
            assert_eq!(anti_cheat_name(name), None, "{name}");
        }
        let dir = std::env::temp_dir().join(format!("ss-ac-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Game").join("Binaries")).unwrap();
        std::fs::write(dir.join("Game").join("Binaries").join("game.exe"), b"").unwrap();
        assert_eq!(anti_cheat_in_dir(&dir), None);
        std::fs::create_dir_all(dir.join("EasyAntiCheat")).unwrap();
        assert_eq!(anti_cheat_in_dir(&dir), Some("Easy Anti-Cheat"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn corners_match_the_dll() {
        assert_eq!(corner_index("top-left"), 0);
        assert_eq!(corner_index("bottom-center"), 4);
        assert_eq!(corner_index("nonsense"), 0);
    }

    #[test]
    fn shared_block_round_trips_figures() {
        let dir = std::env::temp_dir();
        // On Linux a block is for a live process (blocks of gone ones are swept): this one.
        let pid = if cfg!(target_os = "linux") { std::process::id() } else { 4_000_000_001 };
        let shared = Shared::create(pid, &dir).unwrap();
        let game = LiveSession { name: "Resident Evil 3".into(), low_1pct_fps: Some(41.0), ..Default::default() };
        let figures = Figures { visible: true, fps: Some(157.0), frame_ms: Some(6.4), frames: vec![6.4; 200], ui_scale: 3.0, screen_height: 2160 };
        shared.write(&game, &OverlaySettings::default(), &figures, 1_000);
        let block = unsafe { &*shared.block };
        assert_eq!(block.seq.load(Ordering::Relaxed) % 2, 0);
        assert_eq!(block.flags, 1);
        assert_eq!(block.frame_count, FRAMES as u32);
        assert_eq!(block.values[0], 157.0);
        assert_eq!(block.values[2], 41.0);
        assert!(block.values[3].is_nan());
        assert_eq!(&block.name[..15], b"Resident Evil 3");
        assert_eq!(shared.status(), DllStatus::default());
        #[cfg(target_os = "linux")]
        {
            // A block a killed SessionScope left for a process that is gone goes with the next one made.
            let stale = std::path::Path::new("/dev/shm/sessionscope-overlay-4000000002");
            std::fs::write(stale, [0u8; 16]).unwrap();
            drop(Shared::create(4_000_000_003, &dir).unwrap());
            assert!(!stale.exists());
            let file = std::path::PathBuf::from(format!("/dev/shm/sessionscope-overlay-{pid}"));
            assert_eq!(std::fs::metadata(&file).unwrap().len(), 1512);
            drop(shared);
            assert!(!file.exists(), "the block goes when SessionScope stops following the game");
        }
    }

    /// Live check with the Linux layer: start a Vulkan program with the layer
    /// (`DISABLE_LSFG=1 SESSIONSCOPE_LAYER=1 vkcube`), then
    /// `cargo test live_overlay_block -- --ignored --nocapture` (SS_EXE: its
    /// exe name, default vkcube; SS_SECS: how long, default 25). Writes changing
    /// figures as the app does; the layer logs what it reads every 10 s to
    /// ~/.local/state/sessionscope/layer.log.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn live_overlay_block() {
        use crate::telemetry::SystemReading;
        let exe = std::env::var("SS_EXE").unwrap_or_else(|_| "vkcube".into());
        let secs: u64 = std::env::var("SS_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(25);
        let pid = std::fs::read_dir("/dev/shm")
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_prefix("sessionscope-")?.parse::<u32>().ok())
            .find(|pid| {
                std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == exe)
            })
            .unwrap_or_else(|| panic!("no {exe} with the layer's frame block in /dev/shm"));
        println!("{exe}: pid {pid}");
        load_into(pid, std::path::Path::new("")).unwrap();
        let shared = Shared::create(pid, &std::env::temp_dir()).unwrap();
        let start = std::time::Instant::now();
        let mut last = DllStatus::default();
        let mut drawn_while_hidden = 0;
        let mut last_visible = None;
        while start.elapsed().as_secs() < secs {
            let t = start.elapsed().as_secs_f64();
            let mut sys = SystemReading { cpu_pct: Some(20.0 + t), cpu_max_core_pct: Some(55.0), cpu_temp_c: Some(61.5), ram_used_mb: Some(9300.0), ram_total_mb: Some(30_900.0), ..Default::default() };
            sys.gpu.pct = Some(98.0);
            sys.gpu.temp_c = Some(63.0);
            sys.gpu.power_w = Some(309.0);
            sys.gpu.vram_used_mb = Some(7941.0);
            sys.gpu.vram_total_mb = Some(16_303.0);
            let game = LiveSession { name: format!("{exe} (live test)"), low_1pct_fps: Some(150.0), gpu_limit: Some("power limited".into()), system: Some(sys), ..Default::default() };
            let frames: Vec<f32> = (0..200).map(|i| 6.0 + (i % 10) as f32 * 0.1).collect();
            let figures = Figures { visible: (t as u64 / 10) % 2 == 0, fps: Some(160.0 + t), frame_ms: Some(1000.0 / (160.0 + t)), frames, ui_scale: 1.0, screen_height: 0 };
            shared.write(&game, &OverlaySettings::default(), &figures, crate::games::now_ms());
            let status = shared.status();
            if (status.state, status.api) != (last.state, last.api) || last_visible != Some(figures.visible) {
                println!("{:5.1} s: overlay {}, layer state {} api {}, {} frames drawn", t, if figures.visible { "shown" } else { "hidden" }, status.state, status.api, status.frames);
            }
            // Hidden since the last check too: the layer draws nothing (a frame or two in flight may still count).
            if last_visible == Some(false) && !figures.visible && status.frames > last.frames {
                drawn_while_hidden += status.frames - last.frames;
            }
            last = status;
            last_visible = Some(figures.visible);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        println!("{:5.1} s: {} frames drawn, {} of them while hidden", start.elapsed().as_secs_f64(), last.frames, drawn_while_hidden);
        assert!(last.state == 1 || last.state == 3, "the layer opened the block (1) or draws (3), state {}", last.state);
        assert_eq!(last.api, 1, "Vulkan");
        assert!(drawn_while_hidden <= 2, "the layer stopped drawing while hidden");
    }
}
