//! The Linux PC checks and the system state recorded per session (see
//! crate::pccheck). Everything is read without root: sysfs, procfs, udev's
//! copy of the DMI tables and the power profile over D-Bus.
//!
//! Recorded per session (so Compare can set one against another): SMT, and
//! for the game's process whether it runs under GameMode, which Proton it
//! runs on, whether Wine uses NTSync and Wine's display driver.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::pccheck::{check, list, smt_capable, Check, SMT};

pub const GAMEMODE: &str = "GameMode";
pub const NTSYNC: &str = "NTSync";
pub const PROTON: &str = "Proton";
pub const WINE_DISPLAY: &str = "Wine display";

const RECENT_MS: i64 = 90 * 24 * 3600 * 1000;
/// What SteamOS and most gaming distros set; the old default was 65530.
const MAP_COUNT_GAMES: u64 = 1_048_576;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

// ------------------------------------------------------------------ readers

const CPU: &str = "/sys/devices/system/cpu";

/// The CPU's frequency setup, from cpufreq.
#[derive(Debug, Default, PartialEq)]
struct CpuFreq {
    driver: String,
    governors: Vec<String>,
    /// Energy performance preference (amd-pstate-epp, intel_pstate active).
    epps: Vec<String>,
    /// Lowest maximum set below the CPU's own maximum, kHz: (set, CPU's).
    capped: Option<(u64, u64)>,
}

fn cpufreq(root: &Path) -> Option<CpuFreq> {
    let mut f = CpuFreq::default();
    let mut cpus: Vec<PathBuf> = fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix("cpu"))
                .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    cpus.sort();
    for cpu in cpus {
        let freq = cpu.join("cpufreq");
        let Some(governor) = read(freq.join("scaling_governor")) else { continue };
        if f.driver.is_empty() {
            f.driver = read(freq.join("scaling_driver")).unwrap_or_default();
        }
        if !f.governors.contains(&governor) {
            f.governors.push(governor);
        }
        if let Some(epp) = read(freq.join("energy_performance_preference")) {
            if !f.epps.contains(&epp) {
                f.epps.push(epp);
            }
        }
        let max = read(freq.join("scaling_max_freq")).and_then(|v| v.parse::<u64>().ok());
        let top = read(freq.join("cpuinfo_max_freq")).and_then(|v| v.parse::<u64>().ok());
        if let (Some(max), Some(top)) = (max, top) {
            // Under 95 %: a limit someone set, not rounding.
            if max * 100 < top * 95 && f.capped.map_or(true, |(m, _)| max < m) {
                f.capped = Some((max, top));
            }
        }
    }
    (!f.governors.is_empty()).then_some(f)
}

/// The desktop's power profile (power-profiles-daemon, or tuned's stand-in
/// for it): "power-saver", "balanced" or "performance".
fn power_profile() -> Option<String> {
    use ashpd::zbus;
    tauri::async_runtime::block_on(async {
        let conn = zbus::Connection::system().await.ok()?;
        for (service, path) in [
            ("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles"),
            ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
        ] {
            let Ok(proxy) = zbus::Proxy::new(&conn, service, path, service).await else { continue };
            if let Ok(profile) = proxy.get_property::<String>("ActiveProfile").await {
                return Some(profile);
            }
        }
        None
    })
}

/// (physical cores, SMT running, how the kernel controls it).
fn smt(root: &Path) -> Option<(usize, bool, String)> {
    let mut cores = std::collections::HashSet::new();
    for e in fs::read_dir(root).ok()?.flatten() {
        let topo = e.path().join("topology");
        if let (Some(pkg), Some(core)) = (read(topo.join("physical_package_id")), read(topo.join("core_id"))) {
            cores.insert((pkg, core));
        }
    }
    let active = read(root.join("smt/active"))? == "1";
    let control = read(root.join("smt/control")).unwrap_or_default();
    (!cores.is_empty()).then(|| (cores.len(), active, control))
}

/// Feral's GameMode daemon is installed (started on demand over D-Bus).
fn gamemode_installed() -> bool {
    [
        "/usr/bin/gamemoded",
        "/usr/local/bin/gamemoded",
        "/usr/share/dbus-1/services/com.feralinteractive.GameMode.service",
    ]
    .iter()
    .any(|p| Path::new(p).exists())
}

fn ntsync_available() -> bool {
    Path::new("/dev/ntsync").exists()
}

fn sysctl_u64(name: &str) -> Option<u64> {
    read(format!("/proc/sys/{}", name.replace('.', "/")))?.parse().ok()
}

/// The CPU can detect split locks (the kernel's slowdown applies only then).
fn split_lock_detect() -> bool {
    read("/proc/cpuinfo").is_some_and(|c| {
        c.lines()
            .find(|l| l.starts_with("flags"))
            .is_some_and(|l| l.split_whitespace().any(|f| f == "split_lock_detect"))
    })
}

/// Implicit Vulkan layers the loader would load into any program without
/// a variable asking for them: (name, description). Mesa's device selector
/// is left out (it only picks the GPU).
fn always_on_layers() -> Vec<(String, String)> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    if let Some(d) = data_home {
        dirs.push(d.join("vulkan/implicit_layer.d"));
    }
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".config")));
    if let Some(d) = config_home {
        dirs.push(d.join("vulkan/implicit_layer.d"));
    }
    dirs.push("/etc/vulkan/implicit_layer.d".into());
    let data_dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in data_dirs.split(':').filter(|d| !d.is_empty()) {
        // An AppImage puts its own folder first: not the system's layers.
        if std::env::var_os("APPDIR").is_some_and(|a| Path::new(d).starts_with(a)) {
            continue;
        }
        dirs.push(Path::new(d).join("vulkan/implicit_layer.d"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for file in files.into_iter().filter(|f| f.extension().is_some_and(|e| e == "json")) {
            let Some(text) = read(&file) else { continue };
            for (name, desc) in layers_without_variable(&text) {
                if name != "VK_LAYER_MESA_device_select" && seen.insert(name.clone()) {
                    out.push((name, desc));
                }
            }
        }
    }
    out
}

fn layers_without_variable(manifest: &str) -> Vec<(String, String)> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(manifest) else { return Vec::new() };
    let layers: Vec<&serde_json::Value> = match (v.get("layers"), v.get("layer")) {
        (Some(serde_json::Value::Array(a)), _) => a.iter().collect(),
        (_, Some(l)) => vec![l],
        _ => Vec::new(),
    };
    layers
        .into_iter()
        .filter(|l| l.get("enable_environment").is_none())
        .filter_map(|l| {
            let name = l.get("name")?.as_str()?.to_string();
            let desc = l.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string();
            Some((name, desc))
        })
        .collect()
}

/// Memory from udev's copy of the DMI tables (readable without root, unlike
/// the tables): (DDR generation, running MT/s) of the first populated slot.
fn memory(udev_dmi: &str) -> Option<(u8, u16)> {
    let props: BTreeMap<&str, &str> = udev_dmi
        .lines()
        .filter_map(|l| l.strip_prefix("E:")?.split_once('='))
        .collect();
    for n in 0..16 {
        let key = |k: &str| format!("MEMORY_DEVICE_{n}_{k}");
        if props.get(key("PRESENT").as_str()) == Some(&"0") || !props.contains_key(key("SIZE").as_str()) {
            continue;
        }
        let ddr = match props.get(key("TYPE").as_str()).copied() {
            Some("DDR4") => 4,
            Some("DDR5") => 5,
            _ => 0,
        };
        let speed = props
            .get(key("CONFIGURED_SPEED_MTS").as_str())
            .or_else(|| props.get(key("SPEED_MTS").as_str()))
            .and_then(|v| v.parse().ok())?;
        return Some((ddr, speed));
    }
    None
}

/// RAM below this speed is running at its plain JEDEC rate (XMP / EXPO off).
fn jedec_floor(ddr: u8) -> Option<u16> {
    match ddr {
        4 => Some(2400),
        5 => Some(4800),
        _ => None,
    }
}

/// A mount: (mount point, file system, source).
#[derive(Debug, Clone, PartialEq)]
struct Mount {
    point: PathBuf,
    fs: String,
    source: String,
}

fn unescape_mount(s: &str) -> String {
    // Spaces and the like are written as \040 (octal).
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push(((b[i + 1] - b'0') << 6) | ((b[i + 2] - b'0') << 3) | (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_mountinfo(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let (left, right) = line.split_once(" - ")?;
            let point = left.split(' ').nth(4)?;
            let mut r = right.split(' ');
            let fs = r.next()?.to_string();
            let source = unescape_mount(r.next()?);
            Some(Mount { point: PathBuf::from(unescape_mount(point)), fs, source })
        })
        .collect()
}

/// The mount a path is on: the longest mount point it starts with.
fn mount_of<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    mounts
        .iter()
        .filter(|m| path.starts_with(&m.point))
        .max_by_key(|m| m.point.components().count())
}

/// Whether the block device behind a mount spins (None: not a block device).
fn rotational(source: &str) -> Option<bool> {
    let dev = fs::canonicalize(source).ok()?;
    let name = dev.file_name()?.to_str()?.to_string();
    let sys = fs::canonicalize(Path::new("/sys/class/block").join(&name)).ok()?;
    // A partition's queue is its disk's.
    let queue = if sys.join("partition").exists() { sys.parent()?.join("queue") } else { sys.join("queue") };
    Some(read(queue.join("rotational"))? == "1")
}

/// (free bytes, total bytes) of the file system holding a path.
fn space(path: &Path) -> Option<(u64, u64)> {
    let c = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let unit = st.f_frsize as u64;
    Some((st.f_bavail as u64 * unit, st.f_blocks as u64 * unit))
}

fn is_ntfs(fs: &str, source: &str) -> bool {
    fs == "ntfs" || fs == "ntfs3" || (fs == "fuseblk" && source.contains("ntfs"))
}

// ------------------------------------------------------------------ per process

/// The Proton a Wine process runs on: its loader lives in the Proton folder
/// (`.../GE-Proton11-19/files/lib/wine/...`), which has a `version` file
/// ("1797275376 GE-Proton11-19").
fn proton_of(program: &Path) -> Option<String> {
    for dir in program.ancestors().skip(1) {
        if dir.join("proton").is_file() {
            let version = read(dir.join("version"))
                .and_then(|v| v.split_whitespace().nth(1).map(str::to_string))
                .filter(|v| !v.is_empty());
            return version.or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()));
        }
    }
    None
}

/// Wine's display driver from the modules a process has loaded.
fn wine_display(maps: &str) -> Option<&'static str> {
    if maps.contains("/winewayland.so") {
        Some("Wayland")
    } else if maps.contains("/winex11.so") {
        Some("X11")
    } else {
        None
    }
}

fn has_open(pid: u32, target: &str) -> bool {
    fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|fds| {
        fds.flatten()
            .any(|fd| fs::read_link(fd.path()).is_ok_and(|t| t.as_os_str() == target))
    })
}

// ------------------------------------------------------------------ recorded

/// Recent games' newest recorded value of a per-session state:
/// (value, games), values in first-seen order.
fn recorded(conn: &Connection, name: &str) -> Vec<(String, Vec<String>)> {
    let sql = "SELECT g.name, ss.value FROM session_system ss
               JOIN sessions s ON s.id = ss.session_id JOIN games g ON g.id = s.game_id
               WHERE ss.name = ?1 AND s.started_at > ?2 AND s.id = (
                   SELECT MAX(s2.id) FROM sessions s2 JOIN session_system x ON x.session_id = s2.id
                   WHERE x.name = ?1 AND s2.game_id = s.game_id AND s2.started_at > ?2)
               ORDER BY g.name";
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    let Ok(mut stmt) = conn.prepare(sql) else { return out };
    let Ok(rows) = stmt.query_map(rusqlite::params![name, now_ms() - RECENT_MS], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    }) else {
        return out;
    };
    for (game, value) in rows.flatten() {
        match out.iter_mut().find(|(v, _)| *v == value) {
            Some((_, games)) => games.push(game),
            None => out.push((value, vec![game])),
        }
    }
    out
}

fn games_with(rec: &[(String, Vec<String>)], value: &str) -> Vec<String> {
    rec.iter().find(|(v, _)| v == value).map(|(_, g)| g.clone()).unwrap_or_default()
}

// ------------------------------------------------------------------ checks

pub fn checks(conn: &Connection) -> Vec<Check> {
    let mut out = Vec::new();
    out.extend(power_check(cpufreq(Path::new(CPU)), power_profile()));

    let cpu = super::cpu::name().unwrap_or_default();
    if let Some((cores, active, control)) = smt(Path::new(CPU)) {
        if smt_capable(&cpu) {
            out.push(if active {
                check("smt", "SMT (two threads per core)", "ok", format!("On: {cores} cores, {} threads", cores * 2),
                    "Simultaneous multithreading is on. Some players turn it off for games; whether that helps depends on the game, so compare sessions before changing it.")
                    .experiment(SMT)
            } else {
                let where_ = if control == "off" {
                    "The kernel has it switched off (smt/control, or nosmt on the kernel command line)"
                } else {
                    "It's off in the BIOS (often called SMT or Hyper-Threading)"
                };
                check("smt", "SMT (two threads per core)", "info", format!("Off: {cores} cores, {cores} threads"),
                    &format!("Your CPU supports two threads per core but SMT is off. Most games run about the same either way, but games that use many threads, and shader compiling, can be faster with it on. {where_}; record a few sessions each way and compare."))
                    .experiment(SMT)
            });
        }
    }

    let installed = gamemode_installed();
    let gm = recorded(conn, GAMEMODE);
    out.push(if !installed {
        check("gamemode", "GameMode", "ok", "Not installed".into(),
            "Feral's GameMode is optional. Started with gamemoderun %command%, it switches the CPU to its performance setting and raises the game's priority while it runs. With the CPU's own boost (amd-pstate, intel_pstate) and a balanced profile the gain is usually small.")
    } else {
        let on = games_with(&gm, "on");
        let found = if on.is_empty() { "Installed, no recent game used it".to_string() } else { format!("Used by {}", list(&on)) };
        check("gamemode", "GameMode", "ok", found,
            "GameMode switches the CPU to its performance setting and raises the game's priority while it runs; a game uses it when started with gamemoderun %command%. Sessions record whether it was on, so a game's Compare can set them against each other.")
    });

    let ns = recorded(conn, NTSYNC);
    out.push(if ntsync_available() {
        let off = games_with(&ns, "off");
        if off.is_empty() {
            check("ntsync", "NTSync", "ok", "Available".into(),
                "The kernel's ntsync driver gives Wine Windows' synchronisation calls directly, which helps games that use many threads. Proton builds that support it use it on their own.")
        } else {
            check("ntsync", "NTSync", "info", format!("Available, but {} didn't use it", list(&off)),
                "The kernel offers ntsync, but these games' Proton didn't use it, so Wine handles Windows' synchronisation calls itself, which is slower in games that use many threads. Newer GE-Proton builds use it on their own; try a newer Proton in the game's Steam properties and compare sessions.")
        }
    } else {
        check("ntsync", "NTSync", "info", "Not available".into(),
            "The kernel's ntsync driver (Linux 6.14 and later, module ntsync) isn't loaded, so Wine handles Windows' synchronisation calls itself. Newer Proton builds use ntsync when it's there, which helps games that use many threads. Your distribution may have it as a module to load.")
    });

    let pr = recorded(conn, PROTON);
    if !pr.is_empty() {
        let found = pr
            .iter()
            .map(|(v, g)| format!("{v} ({})", list(g)))
            .collect::<Vec<_>>()
            .join("; ");
        out.push(check("proton", "Proton", "ok", found,
            "The Proton each Windows game ran on in its latest session. Every session records it, so a game's Compare can set one Proton version against another."));
    }

    if let Some(n) = sysctl_u64("vm.max_map_count") {
        out.push(if n < MAP_COUNT_GAMES {
            check("max-map-count", "Memory map limit", "warn", format!("vm.max_map_count = {n}"),
                "Some games need more memory mappings than this and crash or fail to load without them; SteamOS and most gaming distributions set 1048576. Set vm.max_map_count = 1048576 in a file in /etc/sysctl.d (needs root).")
        } else {
            check("max-map-count", "Memory map limit", "ok", format!("vm.max_map_count = {n}"),
                "Enough for games that make many memory mappings.")
        });
    }

    if split_lock_detect() {
        if let Some(m) = sysctl_u64("kernel.split_lock_mitigate") {
            out.push(if m != 0 {
                check("split-lock", "Split lock slowdown", "warn", "On".into(),
                    "The kernel pauses a program for a moment each time it makes a split lock, to protect other programs. A few games do it all the time and lose much of their frame rate. Gaming distributions set kernel.split_lock_mitigate = 0 (in /etc/sysctl.d, needs root).")
            } else {
                check("split-lock", "Split lock slowdown", "ok", "Off".into(),
                    "Games that make split locks aren't slowed down by the kernel.")
            });
        }
    }

    let layers = always_on_layers();
    if !layers.is_empty() {
        let names: Vec<String> = layers
            .iter()
            .map(|(n, d)| if d.is_empty() { n.clone() } else { format!("{d} ({n})") })
            .collect();
        out.push(check("vulkan-layers", "Vulkan layers in every game", "info", list(&names),
            "These layers load into every Vulkan program, Proton games included, without a launch option asking for them. A frame generation layer adds frames that SessionScope counts as presents, and a layer that misbehaves can crash games. Most layers wait for a variable (MangoHud for MANGOHUD=1); if you use this one only sometimes, its own settings may offer that, or set its disable variable in a game's launch options."));
    }

    for (name, bar, vram) in super::gpu::bar_windows() {
        let on = bar >= 2048 || (vram > 0 && bar >= vram);
        out.push(if on {
            check("resizable-bar", "Resizable BAR", "ok", format!("On ({} GB window, {name})", bar / 1024),
                "The CPU can reach all of the graphics card's memory at once.")
        } else {
            check("resizable-bar", "Resizable BAR", "warn", format!("Off ({bar} MB window, {name})"),
                "Resizable BAR is off in the BIOS (often under PCIe settings, with Above 4G Decoding). Some games gain a few percent from it.")
        });
    }

    if let Some((ddr, running)) = read("/run/udev/data/+dmi:id").as_deref().and_then(memory) {
        if let Some(floor) = jedec_floor(ddr) {
            out.push(if running > 0 && running <= floor {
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

fn power_check(freq: Option<CpuFreq>, profile: Option<String>) -> Option<Check> {
    let freq = freq?;
    let profile_name = profile.as_deref().map(|p| match p {
        "power-saver" => "Power saver".to_string(),
        "balanced" => "Balanced".to_string(),
        "performance" => "Performance".to_string(),
        other => other.to_string(),
    });
    let mut parts = Vec::new();
    if let Some(p) = &profile_name {
        parts.push(format!("{p} profile"));
    }
    parts.push(freq.driver.clone());
    if freq.epps.is_empty() {
        parts.push(format!("{} governor", freq.governors.join(" / ")));
    } else {
        parts.push(freq.epps.join(" / "));
    }
    let found = parts.join(", ");
    let pstate = freq.driver.ends_with("-epp") || freq.driver == "intel_pstate";
    let saving_epp = freq.epps.iter().any(|e| e == "power" || e == "balance_power");
    // Without a CPU-managed driver, "powersave" pins the lowest clock.
    let slow_governor = !pstate && freq.governors.iter().any(|g| g == "powersave");
    let check_ = if let Some((max, top)) = freq.capped {
        check("power-plan", "CPU power", "warn", format!("{found}; capped at {:.1} of {:.1} GHz", max as f64 / 1e6, top as f64 / 1e6),
            "The CPU's top clock is limited below what it can do, by a tool or a power setting. Games that wait on the CPU lose frames; lift the limit while you play.")
    } else if profile.as_deref() == Some("power-saver") || saving_epp || slow_governor {
        check("power-plan", "CPU power", "warn", found,
            "The CPU is set to save power and holds its clock speed down. Use the Balanced or Performance power profile for games (in the desktop's battery and power settings).")
    } else {
        check("power-plan", "CPU power", "ok", found,
            "The CPU boosts as games need it. The Performance profile keeps clocks higher, which mostly raises idle power.")
    };
    Some(check_)
}

/// Drives holding games played in the last 90 days: hard disks, nearly full
/// drives and NTFS (Windows) drives.
fn drive_checks(conn: &Connection) -> Vec<Check> {
    let Some(mountinfo) = read("/proc/self/mountinfo") else { return Vec::new() };
    let mounts = parse_mountinfo(&mountinfo);
    let mut by_mount: BTreeMap<String, (Mount, Vec<String>)> = BTreeMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT g.name, g.install_dir FROM games g
         WHERE g.install_dir IS NOT NULL AND EXISTS (SELECT 1 FROM sessions s WHERE s.game_id = g.id AND s.started_at > ?1)
         ORDER BY g.name",
    ) {
        if let Ok(rows) = stmt.query_map([now_ms() - RECENT_MS], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
            for (name, dir) in rows.flatten() {
                let dir = fs::canonicalize(&dir).unwrap_or_else(|_| PathBuf::from(&dir));
                if let Some(m) = mount_of(&mounts, &dir) {
                    let key = m.point.display().to_string();
                    by_mount.entry(key).or_insert_with(|| (m.clone(), Vec::new())).1.push(name);
                }
            }
        }
    }
    if by_mount.is_empty() {
        return Vec::new();
    }
    let (mut hdd, mut full, mut ntfs) = (Vec::new(), Vec::new(), Vec::new());
    for (point, (m, games)) in &by_mount {
        if rotational(&m.source) == Some(true) {
            hdd.push(format!("{point} ({})", list(games)));
        }
        if let Some((free, total)) = space(&m.point) {
            if total > 0 && free * 10 < total {
                full.push(format!("{point} {} GB free of {} GB", free >> 30, total >> 30));
            }
        }
        if is_ntfs(&m.fs, &m.source) {
            ntfs.push(format!("{point} ({})", list(games)));
        }
    }
    let drives = by_mount.keys().cloned().collect::<Vec<_>>().join(", ");
    let mut out = Vec::new();
    out.push(if hdd.is_empty() {
        check("game-drives", "Game drives", "ok", format!("SSD ({drives})"),
            "The games you played recently are on solid-state drives.")
    } else {
        check("game-drives", "Game drives", "warn", format!("Hard disk: {}", hdd.join("; ")),
            "Games that stream their world while you play stutter on a hard disk while they wait for data (\"Read burst first\" hitches on the session page can be a sign of it). Move them to an SSD if you can.")
    });
    if !ntfs.is_empty() {
        out.push(check("ntfs-drive", "Games on an NTFS drive", "warn", ntfs.join("; "),
            "These games are on a Windows (NTFS) drive. Proton games on NTFS can fail to start, lose saves or stutter: NTFS doesn't keep Linux permissions and its Linux drivers handle Wine's file access slowly. Valve doesn't support Steam libraries on NTFS; move them to a Linux file system (ext4, btrfs)."));
    }
    if !full.is_empty() {
        out.push(check("drive-space", "Free space on game drives", "warn", full.join("; "),
            "SSDs slow down when they are nearly full, and games need room for updates and shader caches. Keep at least 10 % free."));
    }
    out
}

// ------------------------------------------------------------------ per session

/// The state recorded with a session. With the game's pid: GameMode, Proton,
/// NTSync and Wine's display driver of that process; without (experiments
/// asking what can be tested), only the PC's.
pub fn session_state(_exe: &str, pid: Option<u32>) -> Vec<(String, String)> {
    let on = |b: bool| if b { "on" } else { "off" }.to_string();
    let mut out = Vec::new();
    if smt_capable(&super::cpu::name().unwrap_or_default()) {
        if let Some((_, active, _)) = smt(Path::new(CPU)) {
            out.push((SMT.to_string(), on(active)));
        }
    }
    let Some(pid) = pid else { return out };
    let maps = fs::read_to_string(format!("/proc/{pid}/maps")).unwrap_or_default();
    if gamemode_installed() && !maps.is_empty() {
        out.push((GAMEMODE.to_string(), on(maps.contains("libgamemode"))));
    }
    let proton = fs::read_link(format!("/proc/{pid}/exe")).ok().and_then(|p| proton_of(&p));
    if let Some(proton) = proton {
        out.push((PROTON.to_string(), proton));
        if ntsync_available() {
            out.push((NTSYNC.to_string(), on(has_open(pid, "/dev/ntsync"))));
        }
        if let Some(display) = wine_display(&maps) {
            out.push((WINE_DISPLAY.to_string(), display.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu_tree(govs: &[(&str, Option<&str>, u64, u64)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (i, (gov, epp, max, top)) in govs.iter().enumerate() {
            let f = dir.path().join(format!("cpu{i}/cpufreq"));
            fs::create_dir_all(&f).unwrap();
            fs::write(f.join("scaling_driver"), "amd-pstate-epp\n").unwrap();
            fs::write(f.join("scaling_governor"), format!("{gov}\n")).unwrap();
            if let Some(e) = epp {
                fs::write(f.join("energy_performance_preference"), e).unwrap();
            }
            fs::write(f.join("scaling_max_freq"), max.to_string()).unwrap();
            fs::write(f.join("cpuinfo_max_freq"), top.to_string()).unwrap();
        }
        fs::create_dir_all(dir.path().join("cpufreq")).unwrap(); // not a cpu<N>
        dir
    }

    #[test]
    fn cpu_power_reads_the_epp_driver_as_set() {
        // This PC: amd-pstate-epp, powersave governor (normal for it), balance_performance.
        let t = cpu_tree(&[("powersave", Some("balance_performance"), 5053377, 5053377); 2]);
        let f = cpufreq(t.path()).unwrap();
        assert_eq!(f.epps, ["balance_performance"]);
        let c = power_check(Some(f), Some("balanced".into())).unwrap();
        assert_eq!(c.state, "ok");
        assert_eq!(c.found, "Balanced profile, amd-pstate-epp, balance_performance");

        let saving = cpufreq(cpu_tree(&[("powersave", Some("power"), 5053377, 5053377)]).path());
        assert_eq!(power_check(saving, Some("power-saver".into())).unwrap().state, "warn");

        let capped = cpufreq(cpu_tree(&[("powersave", Some("balance_performance"), 3000000, 5053377)]).path());
        let c = power_check(capped, None).unwrap();
        assert_eq!(c.state, "warn");
        assert!(c.found.ends_with("capped at 3.0 of 5.1 GHz"), "{}", c.found);
    }

    #[test]
    fn memory_from_udev_dmi_skips_empty_slots() {
        let udev = "E:MEMORY_ARRAY_NUM_DEVICES=4\nE:MEMORY_DEVICE_0_PRESENT=0\nE:MEMORY_DEVICE_0_TYPE=Unknown\n\
                    E:MEMORY_DEVICE_1_SIZE=17179869184\nE:MEMORY_DEVICE_1_TYPE=DDR5\nE:MEMORY_DEVICE_1_SPEED_MTS=6000\n\
                    E:MEMORY_DEVICE_1_CONFIGURED_SPEED_MTS=6000\n";
        assert_eq!(memory(udev), Some((5, 6000)));
        assert_eq!(memory("E:MEMORY_DEVICE_0_PRESENT=0\n"), None);
    }

    #[test]
    fn layers_without_a_variable_load_everywhere() {
        let lsfg = r#"{"file_format_version":"1.0.0","layer":{"name":"VK_LAYER_LS_frame_generation","type":"GLOBAL",
            "description":"Lossless Scaling frame generation layer","disable_environment":{"DISABLE_LSFG":"1"}}}"#;
        let mango = r#"{"layer":{"name":"VK_LAYER_MANGOHUD_overlay_x86_64","enable_environment":{"MANGOHUD":"1"}}}"#;
        assert_eq!(
            layers_without_variable(lsfg),
            [("VK_LAYER_LS_frame_generation".to_string(), "Lossless Scaling frame generation layer".to_string())]
        );
        assert!(layers_without_variable(mango).is_empty());
        assert!(layers_without_variable("not json").is_empty());
    }

    #[test]
    fn mounts_find_the_longest_prefix_and_unescape() {
        let info = "29 1 0:26 /root / rw,relatime shared:1 - btrfs /dev/nvme2n1p3 rw\n\
                    31 29 0:26 /home /var/home rw,relatime shared:2 - btrfs /dev/nvme2n1p3 rw\n\
                    90 29 259:5 / /run/media/me/My\\040Games rw - ntfs3 /dev/nvme1n1p2 rw\n";
        let mounts = parse_mountinfo(info);
        assert_eq!(mounts.len(), 3);
        let m = mount_of(&mounts, Path::new("/var/home/me/.local/share/Steam/steamapps/common/Game")).unwrap();
        assert_eq!(m.point, Path::new("/var/home"));
        let m = mount_of(&mounts, Path::new("/run/media/me/My Games/SteamLibrary")).unwrap();
        assert!(is_ntfs(&m.fs, &m.source));
        assert_eq!(m.source, "/dev/nvme1n1p2");
    }

    #[test]
    fn proton_version_and_wine_display() {
        let dir = tempfile::tempdir().unwrap();
        let proton = dir.path().join("Proton-GE Latest");
        fs::create_dir_all(proton.join("files/lib/wine/x86_64-unix")).unwrap();
        fs::write(proton.join("proton"), "#!/usr/bin/env python3\n").unwrap();
        fs::write(proton.join("version"), "1797275376 GE-Proton11-19\n").unwrap();
        let loader = proton.join("files/lib/wine/x86_64-unix/wine64-preloader");
        assert_eq!(proton_of(&loader).as_deref(), Some("GE-Proton11-19"));
        assert_eq!(proton_of(Path::new("/usr/bin/vkcube")), None);
        assert_eq!(wine_display("7f00 r-xp 0 0:1 2 /x/files/lib/wine/x86_64-unix/winewayland.so"), Some("Wayland"));
        assert_eq!(wine_display("/x/lib/wine/x86_64-unix/winex11.so"), Some("X11"));
    }

    #[test]
    #[ignore] // reads this PC: cargo test --lib linux_pc_checks -- --ignored --nocapture (SS_DB=<a copy>, SS_PID=<game pid>)
    fn linux_pc_checks_on_this_pc() {
        let dir = tempfile::tempdir().unwrap();
        let conn = match std::env::var("SS_DB") {
            Ok(db) => crate::db::open(Path::new(&db)).unwrap(),
            Err(_) => crate::db::open(&dir.path().join("t.db")).unwrap(),
        };
        let t = std::time::Instant::now();
        for c in checks(&conn) {
            println!("[{}] {}: {}", c.state, c.title, c.found);
        }
        println!("({} ms)", t.elapsed().as_millis());
        let pid = std::env::var("SS_PID").ok().and_then(|p| p.parse().ok());
        println!("session state: {:?}", session_state("", pid));
    }
}
