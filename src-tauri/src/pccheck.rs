//! PC checks: Windows, BIOS and driver settings with a measurable effect on
//! games, read without administrator rights. Each check says what was found,
//! why it matters and where to change it; SessionScope never changes Windows
//! settings itself. Some can be tested per game (see experiments.rs): the
//! state is recorded with every session (`session_state`), so sessions with
//! and without a setting can be compared.

use rusqlite::Connection;
use serde::Serialize;

/// System state recorded per session: names (and values) that before/after
/// and experiments compare.
pub const MEMORY_INTEGRITY: &str = "Memory Integrity";
pub const SMT: &str = "SMT";
pub const FRAME_CAP: &str = "Frame cap (driver)";
pub const RESIZABLE_BAR: &str = "Resizable BAR (driver)";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: String,
    pub title: String,
    /// ok | warn | info
    pub state: String,
    /// What was found.
    pub found: String,
    /// Why it matters, the trade-off and what to do.
    pub detail: String,
    /// A place to change it (see `open_settings`), with the button text.
    pub open: Option<(String, String)>,
    /// An action SessionScope can do itself, with the button text.
    pub action: Option<(String, String)>,
    /// A recorded state name that experiments can compare.
    pub experiment: Option<String>,
}

fn check(id: &str, title: &str, state: &str, found: String, detail: &str) -> Check {
    Check {
        id: id.into(),
        title: title.into(),
        state: state.into(),
        found,
        detail: detail.into(),
        open: None,
        action: None,
        experiment: None,
    }
}

impl Check {
    fn open(mut self, target: &str, label: &str) -> Check {
        self.open = Some((target.into(), label.into()));
        self
    }
    fn action(mut self, id: &str, label: &str) -> Check {
        self.action = Some((id.into(), label.into()));
        self
    }
    fn experiment(mut self, name: &str) -> Check {
        self.experiment = Some(name.into());
        self
    }
}

/// Settings pages `open_target` may open (fixed: never a URI from the page).
pub fn settings_uri(target: &str) -> Option<&'static str> {
    Some(match target {
        "core-isolation" => "windowsdefender://coreisolation",
        "graphics" => "ms-settings:display-advancedgraphics",
        "game-mode" => "ms-settings:gaming-gamemode",
        "captures" => "ms-settings:gaming-gamedvr",
        "power" => "ms-settings:powersleep",
        "storage" => "ms-settings:storagesense",
        _ => return None,
    })
}

// ------------------------------------------------------------------ readers

#[cfg(windows)]
mod read {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    pub fn hklm_u32(path: &str, name: &str) -> Option<u32> {
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(path)
            .ok()?
            .get_value(name)
            .ok()
    }
    pub fn hkcu_u32(path: &str, name: &str) -> Option<u32> {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(path)
            .ok()?
            .get_value(name)
            .ok()
    }
    pub fn hklm_str(path: &str, name: &str) -> Option<String> {
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(path)
            .ok()?
            .get_value(name)
            .ok()
    }
    pub fn hkcu_str(path: &str, name: &str) -> Option<String> {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(path)
            .ok()?
            .get_value(name)
            .ok()
    }

    /// Memory Integrity (HVCI) running: NtQuerySystemInformation's code
    /// integrity options, CODEINTEGRITY_OPTION_HVCI_KMCI_ENABLED.
    pub fn memory_integrity() -> Option<bool> {
        use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
        #[repr(C)]
        struct Info {
            length: u32,
            options: u32,
        }
        let mut info = Info { length: 8, options: 0 };
        let mut ret = 0u32;
        // SystemCodeIntegrityInformation = 103
        let status = unsafe { NtQuerySystemInformation(103, (&mut info as *mut Info).cast(), 8, &mut ret) };
        (status >= 0).then_some(info.options & 0x400 != 0)
    }

    /// (physical cores, any core running two threads).
    pub fn cores() -> Option<(usize, bool)> {
        use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};
        let mut len = 0u32;
        unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        if unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, buf.as_mut_ptr().cast(), &mut len) } == 0 {
            return None;
        }
        let (mut at, mut cores, mut smt) = (0usize, 0usize, false);
        while at + 9 <= len as usize {
            let size = u32::from_le_bytes(buf[at + 4..at + 8].try_into().ok()?) as usize;
            // SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX: Relationship, Size, then
            // PROCESSOR_RELATIONSHIP { Flags (LTP_PC_SMT = 1), ... }
            cores += 1;
            smt |= buf[at + 8] & 1 != 0;
            if size == 0 {
                break;
            }
            at += size;
        }
        Some((cores, smt))
    }

    pub fn cpu_name() -> Option<String> {
        hklm_str(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").map(|s| s.trim().to_string())
    }

    /// Memory modules from SMBIOS (type 17): (DDR generation, rated MT/s,
    /// running MT/s) of the first populated slot.
    pub fn memory() -> Option<(u8, u16, u16)> {
        use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
        let sig = u32::from_be_bytes(*b"RSMB");
        let size = unsafe { GetSystemFirmwareTable(sig, 0, std::ptr::null_mut(), 0) };
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if unsafe { GetSystemFirmwareTable(sig, 0, buf.as_mut_ptr().cast(), size) } != size {
            return None;
        }
        let table = buf.get(8..)?;
        let mut at = 0usize;
        while at + 4 <= table.len() {
            let (kind, len) = (table[at], table[at + 1] as usize);
            if len < 4 || at + len > table.len() {
                break;
            }
            let s = &table[at..at + len];
            if kind == 17 && len > 0x21 {
                let size_field = u16::from_le_bytes([s[0x0C], s[0x0D]]);
                if size_field != 0 && size_field != 0xFFFF {
                    let ddr = match s[0x12] {
                        0x1A => 4,
                        0x22 => 5,
                        _ => 0,
                    };
                    return Some((
                        ddr,
                        u16::from_le_bytes([s[0x15], s[0x16]]),
                        u16::from_le_bytes([s[0x20], s[0x21]]),
                    ));
                }
            }
            if kind == 127 {
                break;
            }
            // Strings follow the formatted area, ending with two zero bytes.
            let mut end = at + len;
            while end + 1 < table.len() && !(table[end] == 0 && table[end + 1] == 0) {
                end += 1;
            }
            at = end + 2;
        }
        None
    }

    /// The NVIDIA GPU's BAR1 size in MB (Resizable BAR on when it is about
    /// the size of the memory), from NVML.
    pub fn bar1_mb() -> Option<u64> {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
        #[repr(C)]
        #[derive(Default)]
        struct Bar1 {
            total: u64,
            free: u64,
            used: u64,
        }
        unsafe {
            let name: Vec<u16> = "nvml.dll\0".encode_utf16().collect();
            let m = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if m.is_null() {
                return None;
            }
            let init: unsafe extern "C" fn() -> i32 =
                std::mem::transmute(GetProcAddress(m, b"nvmlInit_v2\0".as_ptr())?);
            let by_index: unsafe extern "C" fn(u32, *mut *mut std::ffi::c_void) -> i32 =
                std::mem::transmute(GetProcAddress(m, b"nvmlDeviceGetHandleByIndex_v2\0".as_ptr())?);
            let bar1: unsafe extern "C" fn(*mut std::ffi::c_void, *mut Bar1) -> i32 =
                std::mem::transmute(GetProcAddress(m, b"nvmlDeviceGetBAR1MemoryInfo\0".as_ptr())?);
            if init() != 0 {
                return None;
            }
            let mut dev = std::ptr::null_mut();
            let mut info = Bar1::default();
            let ok = by_index(0, &mut dev) == 0 && bar1(dev, &mut info) == 0;
            // nvmlShutdown is left out: telemetry keeps NVML initialised.
            ok.then_some(info.total / (1024 * 1024))
        }
    }

    /// (incurs seek penalty = hard disk, free bytes, total bytes) of a drive.
    pub fn drive(root: &str) -> Option<(Option<bool>, u64, u64)> {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, GetDiskFreeSpaceExW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use windows_sys::Win32::System::IO::DeviceIoControl;
        let root_w: Vec<u16> = format!("{root}\\\0").encode_utf16().collect();
        let (mut free, mut total) = (0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(root_w.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } == 0 {
            return None;
        }
        let device: Vec<u16> = format!("\\\\.\\{root}\0").encode_utf16().collect();
        let h = unsafe {
            CreateFileW(
                device.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        let mut hdd = None;
        if h != INVALID_HANDLE_VALUE {
            // STORAGE_PROPERTY_QUERY { StorageDeviceSeekPenaltyProperty, PropertyStandardQuery }
            let query: [u32; 3] = [7, 0, 0];
            let mut out = [0u8; 12]; // DEVICE_SEEK_PENALTY_DESCRIPTOR
            let mut got = 0u32;
            const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
            let ok = unsafe {
                DeviceIoControl(
                    h,
                    IOCTL_STORAGE_QUERY_PROPERTY,
                    query.as_ptr().cast(),
                    12,
                    out.as_mut_ptr().cast(),
                    12,
                    &mut got,
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 && got >= 9 {
                hdd = Some(out[8] != 0);
            }
            unsafe { CloseHandle(h) };
        }
        Some((hdd, free, total))
    }
}

/// SMT is reported for CPUs that have it (Ryzen 5/7/9): off means the BIOS
/// turned it off.
fn smt_capable(cpu: &str) -> bool {
    let c = cpu.to_lowercase();
    c.contains("ryzen 5") || c.contains("ryzen 7") || c.contains("ryzen 9") || c.contains("threadripper")
}

const POWER_PLANS: &[(&str, &str)] = &[
    ("381b4222-f694-41f0-9685-ff5bb260df2e", "Balanced"),
    ("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", "High performance"),
    ("e9a42b02-d5df-448d-aa00-03f14749eb61", "Ultimate Performance"),
    ("a1841308-3541-4fab-bc81-f71556f20b4a", "Power saver"),
];

/// RAM below this speed is running at its plain JEDEC rate (XMP / EXPO off).
fn jedec_floor(ddr: u8) -> Option<u16> {
    match ddr {
        4 => Some(2400),
        5 => Some(4800),
        _ => None,
    }
}

// ------------------------------------------------------------------ checks

#[cfg(windows)]
pub fn checks(conn: &Connection) -> Vec<Check> {
    let mut out = Vec::new();

    match read::memory_integrity() {
        Some(true) => out.push(
            check("memory-integrity", "Memory Integrity", "info", "On".into(),
                "Memory Integrity (Core isolation) checks Windows' kernel code under a hypervisor and blocks malicious or vulnerable drivers. Microsoft says it can cost performance in some games, mostly when the CPU is the limit. Turning it off is a security trade-off: test it on your CPU-limited games before deciding. Changing it needs a restart.")
                .open("core-isolation", "Open Core isolation")
                .experiment(MEMORY_INTEGRITY),
        ),
        Some(false) => out.push(
            check("memory-integrity", "Memory Integrity", "ok", "Off".into(),
                "Memory Integrity (Core isolation) is off, so it costs games nothing. It protects the Windows kernel from malicious drivers; you can compare sessions with it on and off.")
                .open("core-isolation", "Open Core isolation")
                .experiment(MEMORY_INTEGRITY),
        ),
        None => {}
    }

    let cpu = read::cpu_name().unwrap_or_default();
    if let Some((cores, smt)) = read::cores() {
        if smt_capable(&cpu) {
            out.push(if smt {
                check("smt", "SMT (two threads per core)", "ok", format!("On: {cores} cores, {} threads", cores * 2),
                    "Simultaneous multithreading is on. Some players turn it off for games; whether that helps depends on the game, so compare sessions before changing it.")
                    .experiment(SMT)
            } else {
                check("smt", "SMT (two threads per core)", "info", format!("Off: {cores} cores, {cores} threads"),
                    "Your CPU supports two threads per core but SMT is off in the BIOS. Most games run about the same either way, but games that use many threads, and shader compiling, can be faster with it on. It's set in the BIOS (often called SMT or Hyper-Threading); record a few sessions each way and compare.")
                    .experiment(SMT)
            });
        }
    }

    match read::hklm_u32(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers", "HwSchMode") {
        Some(1) => out.push(
            check("hags", "Hardware-accelerated GPU scheduling", "warn", "Off".into(),
                "DLSS Frame Generation needs hardware-accelerated GPU scheduling, and it can lower latency slightly. Turn it on in Graphics settings (needs a restart).")
                .open("graphics", "Open Graphics settings"),
        ),
        _ => out.push(check("hags", "Hardware-accelerated GPU scheduling", "ok", "On".into(),
            "Needed for DLSS Frame Generation.")),
    }

    if read::hkcu_u32(r"Software\Microsoft\GameBar", "AutoGameModeEnabled") == Some(0) {
        out.push(
            check("game-mode", "Game Mode", "warn", "Off".into(),
                "Game Mode keeps Windows Update from installing drivers or showing restart prompts while you play and gives the game priority. There's no reason to keep it off.")
                .open("game-mode", "Open Game Mode"),
        );
    } else {
        out.push(check(
            "game-mode",
            "Game Mode",
            "ok",
            "On".into(),
            "Windows gives the game priority and holds back updates while you play.",
        ));
    }

    let recording = read::hkcu_u32(
        r"Software\Microsoft\Windows\CurrentVersion\GameDVR",
        "HistoricalCaptureEnabled",
    ) == Some(1)
        && read::hkcu_u32(r"System\GameConfigStore", "GameDVR_Enabled") != Some(0);
    out.push(if recording {
        check("background-recording", "Background recording", "warn", "\"Record what happened\" is on".into(),
            "Xbox Game Bar keeps recording the last minutes of every game, which uses the video encoder, memory and some GPU time all the time. Turn it off unless you use it; NVIDIA's own Instant Replay does the same and is also worth checking.")
            .open("captures", "Open Captures settings")
    } else {
        check("background-recording", "Background recording", "ok", "Off".into(), "Xbox Game Bar isn't recording in the background.")
    });

    let windowed_off = read::hkcu_str(
        r"Software\Microsoft\DirectX\UserGpuPreferences",
        "DirectXUserGlobalSettings",
    )
    .is_some_and(|s| s.contains("SwapEffectUpgradeEnable=0"));
    let copy_games = copy_mode_games(conn);
    out.push(if windowed_off {
        check("windowed-games", "Optimizations for windowed games", "warn", "Off".into(),
            "Older DirectX 10 and 11 games in a window or borderless use a slower way to show frames, with more latency. Windows can switch them to the modern one. Turn it on in Graphics settings.")
            .open("graphics", "Open Graphics settings")
    } else if !copy_games.is_empty() {
        check("windowed-games", "Optimizations for windowed games", "info", format!("On, but {} showed frames the older way", list(&copy_games)),
            "These games showed their frames by copying them (\"Composed: Copy\" in their sessions), which adds latency. Usually that's a game in windowed mode that Windows can't upgrade; full screen or borderless may avoid it.")
            .open("graphics", "Open Graphics settings")
    } else {
        check("windowed-games", "Optimizations for windowed games", "ok", "On".into(), "Windowed and borderless games use Windows' modern way to show frames.")
    });

    let plan = read::hklm_str(
        r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes",
        "ActivePowerScheme",
    )
    .unwrap_or_default();
    let plan_name = POWER_PLANS
        .iter()
        .find(|(g, _)| plan.eq_ignore_ascii_case(g))
        .map(|(_, n)| n.to_string())
        .or_else(|| {
            read::hklm_str(
                &format!(r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes\{plan}"),
                "FriendlyName",
            )
            .filter(|n| !n.starts_with('@'))
        })
        .unwrap_or_else(|| "a custom plan".into());
    out.push(if plan.eq_ignore_ascii_case("a1841308-3541-4fab-bc81-f71556f20b4a") {
        check(
            "power-plan",
            "Power plan",
            "warn",
            "Power saver".into(),
            "Power saver holds the CPU's clock speed down. Use Balanced (or a performance plan) for games.",
        )
        .open("power", "Open Power settings")
    } else {
        check(
            "power-plan",
            "Power plan",
            "ok",
            plan_name,
            "Balanced is fine on modern CPUs; performance plans mostly raise idle power.",
        )
    });

    if let Some(mb) = read::bar1_mb() {
        out.push(if mb >= 2048 {
            check("resizable-bar", "Resizable BAR", "ok", format!("On ({} GB window)", mb / 1024),
                "The CPU can reach all of the graphics card's memory at once. NVIDIA uses it only in the games it lists; you can turn it on for another game on its page and compare.")
        } else {
            check("resizable-bar", "Resizable BAR", "warn", format!("Off ({mb} MB window)"),
                "Resizable BAR is off in the BIOS (often under PCIe settings, with Above 4G Decoding). NVIDIA turns it on in the games where it helps, typically a few percent. It needs the BIOS setting first.")
        });
    }

    if let Ok(drs) = crate::nvdrs::Session::open() {
        let cache_on = drs
            .global_value(crate::nvdrs::SHADER_CACHE)
            .map(|v| v.value != 0)
            .unwrap_or(true);
        let size = drs.global_value(crate::nvdrs::SHADER_CACHE_SIZE).map(|v| v.value);
        let found = match size {
            _ if !cache_on => "Off".to_string(),
            Some(u32::MAX) => "On, unlimited".into(),
            Some(mb) if mb >= 1024 => format!("On, up to {} GB", mb / 1024),
            Some(mb) => format!("On, up to {mb} MB"),
            None => "On, driver default".into(),
        };
        let small = !cache_on || size.is_some_and(|mb| mb < 4096);
        out.push(if small {
            check("shader-cache", "NVIDIA shader cache", "warn", found,
                "Games compile shaders the first time they need them, which stutters. The driver keeps them in its shader cache so it happens once; when the cache is off or small, old shaders are thrown out and the stutters come back. Unlimited lets it keep everything (it uses some disk space).")
                .action("shader-cache-unlimited", "Set to unlimited")
        } else {
            check("shader-cache", "NVIDIA shader cache", "ok", found,
                "Compiled shaders are kept between game launches, so shader-compile stutters happen once.")
        });
    }

    if let Some((ddr, _rated, running)) = read::memory() {
        if let Some(floor) = jedec_floor(ddr) {
            let slow = running > 0 && running <= floor;
            out.push(if slow {
                check("memory-speed", "Memory speed", "warn", format!("DDR{ddr} at {running} MT/s"),
                    "Your memory is running at its plain default speed. Most gaming memory is sold for a faster speed that needs its XMP (Intel) or EXPO (AMD) profile turned on in the BIOS; CPU-limited games gain from it. Check the speed on the memory's label.")
            } else {
                check("memory-speed", "Memory speed", "ok", format!("DDR{ddr} at {running} MT/s"),
                    "Faster than the plain default speed: its XMP or EXPO profile is on.")
            });
        }
    }

    out.extend(drive_checks(conn));
    out
}

#[cfg(not(windows))]
pub fn checks(_conn: &Connection) -> Vec<Check> {
    Vec::new()
}

fn list(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => format!("{} and {}", names[0], names[1]),
        n => format!("{}, {} and {} more", names[0], names[1], n - 2),
    }
}

const RECENT_MS: i64 = 90 * 24 * 3600 * 1000;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Games whose recent sessions showed frames by copying ("Composed: Copy ...").
fn copy_mode_games(conn: &Connection) -> Vec<String> {
    let mut stmt = match conn.prepare(
        "SELECT DISTINCT g.name FROM sessions s JOIN games g ON g.id = s.game_id
         WHERE s.started_at > ?1 AND s.present_mode LIKE '%Copy%' ORDER BY g.name",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    stmt.query_map([now_ms() - RECENT_MS], |r| r.get(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Drives holding games played in the last 90 days: hard disks and nearly
/// full drives.
#[cfg(windows)]
fn drive_checks(conn: &Connection) -> Vec<Check> {
    use std::collections::BTreeMap;
    let mut by_drive: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT g.name, g.install_dir FROM games g
         WHERE g.install_dir IS NOT NULL AND EXISTS (SELECT 1 FROM sessions s WHERE s.game_id = g.id AND s.started_at > ?1)
         ORDER BY g.name",
    ) {
        if let Ok(rows) = stmt.query_map([now_ms() - RECENT_MS], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
            for (name, dir) in rows.flatten() {
                if let Some(root) = dir.get(..2).filter(|r| r.ends_with(':')) {
                    by_drive.entry(root.to_uppercase()).or_default().push(name);
                }
            }
        }
    }
    let mut hdd = Vec::new();
    let mut full = Vec::new();
    for (root, games) in &by_drive {
        if let Some((seek, free, total)) = read::drive(root) {
            if seek == Some(true) {
                hdd.push(format!("{root} ({})", list(games)));
            }
            if total > 0 && free * 10 < total {
                full.push(format!("{root} {} GB free of {} GB", free >> 30, total >> 30));
            }
        }
    }
    if by_drive.is_empty() {
        return Vec::new();
    }
    let drives = by_drive.keys().cloned().collect::<Vec<_>>().join(", ");
    let mut out = Vec::new();
    out.push(if hdd.is_empty() {
        check("game-drives", "Game drives", "ok", format!("SSD ({drives})"),
            "The games you played recently are on solid-state drives.")
    } else {
        check("game-drives", "Game drives", "warn", format!("Hard disk: {}", hdd.join("; ")),
            "Games that stream their world while you play stutter on a hard disk while they wait for data (\"Reading data\" hitches on the session page). Move them to an SSD if you can.")
    });
    if !full.is_empty() {
        out.push(
            check("drive-space", "Free space on game drives", "warn", full.join("; "),
                "SSDs slow down when they are nearly full, and games need room for updates and shader caches. Keep at least 10 % free.")
                .open("storage", "Open Storage settings"),
        );
    }
    out
}

/// Sets the NVIDIA shader cache to unlimited (the shader cache check's action).
pub fn shader_cache_unlimited() -> Result<(), String> {
    crate::gamedriver::set_global(&[
        (crate::nvdrs::SHADER_CACHE, 1),
        (crate::nvdrs::SHADER_CACHE_SIZE, u32::MAX),
    ])
}

// ------------------------------------------------------------------ per session

/// The state recorded with a session: settings that can differ between
/// sessions of a game and that experiments compare.
#[cfg(windows)]
pub fn session_state(exe: &str) -> Vec<(String, String)> {
    let on = |b: bool| if b { "on" } else { "off" }.to_string();
    let mut out = Vec::new();
    if let Some(mi) = read::memory_integrity() {
        out.push((MEMORY_INTEGRITY.to_string(), on(mi)));
    }
    if smt_capable(&read::cpu_name().unwrap_or_default()) {
        if let Some((_, smt)) = read::cores() {
            out.push((SMT.to_string(), on(smt)));
        }
    }
    if let Ok(drs) = crate::nvdrs::Session::open() {
        let cap = drs
            .game_value(exe, crate::nvdrs::FRAME_CAP)
            .map(|v| v.value)
            .unwrap_or(0);
        out.push((
            FRAME_CAP.to_string(),
            if cap == 0 { "off".into() } else { format!("{cap} fps") },
        ));
        let bar = drs
            .game_value(exe, crate::nvdrs::RESIZABLE_BAR)
            .is_some_and(|v| v.value != 0);
        out.push((RESIZABLE_BAR.to_string(), on(bar)));
    }
    out
}

#[cfg(not(windows))]
pub fn session_state(_exe: &str) -> Vec<(String, String)> {
    Vec::new()
}

pub fn save_session_state(conn: &Connection, session_id: i64, state: &[(String, String)]) {
    for (name, value) in state {
        let _ = conn.execute(
            "INSERT OR REPLACE INTO session_system (session_id, name, value) VALUES (?1, ?2, ?3)",
            rusqlite::params![session_id, name, value],
        );
    }
}

/// A session's recorded state as "Name: value" labels.
pub fn session_labels(conn: &Connection, session_id: i64) -> Vec<String> {
    let mut stmt = match conn.prepare("SELECT name, value FROM session_system WHERE session_id = ?1 ORDER BY name") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    stmt.query_map([session_id], |r| {
        Ok(format!("{}: {}", r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn smt_is_judged_only_where_cpus_have_it() {
        assert!(super::smt_capable("AMD Ryzen 7 7800X3D 8-Core Processor"));
        assert!(!super::smt_capable("Intel(R) Core(TM) Ultra 9 285K"));
    }

    #[test]
    fn lists_read_naturally() {
        let n = |v: &[&str]| super::list(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(n(&["A"]), "A");
        assert_eq!(n(&["A", "B"]), "A and B");
        assert_eq!(n(&["A", "B", "C", "D"]), "A, B and 2 more");
    }

    #[cfg(windows)]
    #[test]
    #[ignore] // reads this PC: cargo test pc_checks -- --ignored --nocapture
    fn pc_checks_on_this_pc() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        for c in super::checks(&conn) {
            println!("[{}] {}: {}", c.state, c.title, c.found);
        }
        println!("{:?}", super::session_state("Resonance.exe"));
    }
}
