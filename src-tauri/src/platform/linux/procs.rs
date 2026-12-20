//! Linux processes from /proc: a cheap list each tick (argv[0] or the
//! program's name), paths, Steam app ids and counters only for processes we
//! have not seen before or that belong to a game.
//!
//! Proton games are Wine processes: their program (`/proc/<pid>/exe`) is
//! Wine's loader, their argv[0] the Windows path of the game's exe
//! (`S:\steamapps\common\Game\Game.exe`), and their environment holds the
//! `SteamAppId`. Games in Steam's container (pressure-vessel) keep their host
//! pid, so they are in our /proc like any other process.

use crate::procs::ProcEntry;
use std::fs;
use std::path::{Path, PathBuf};

fn proc_file(pid: u32, name: &str) -> PathBuf {
    PathBuf::from(format!("/proc/{pid}/{name}"))
}

/// argv[0], if the process has one (kernel threads have none).
fn argv0(pid: u32) -> Option<String> {
    let cmdline = fs::read(proc_file(pid, "cmdline")).ok()?;
    let first = cmdline.split(|b| *b == 0).next()?;
    (!first.is_empty()).then(|| String::from_utf8_lossy(first).into_owned())
}

/// A Windows program run by Wine: argv[0] is its Windows path or exe name.
fn windows_exe(argv0: &str) -> bool {
    argv0.to_ascii_lowercase().ends_with(".exe")
}

/// The name a process goes by: a Wine process's exe (from argv[0]), else
/// the file name of its program, else its (15-character) comm.
fn exe_name(pid: u32) -> Option<String> {
    if let Some(argv0) = argv0(pid).filter(|a| windows_exe(a)) {
        return Some(crate::library::file_name_any(&argv0).to_string());
    }
    if let Ok(target) = fs::read_link(proc_file(pid, "exe")) {
        if let Some(name) = target.file_name() {
            return Some(name.to_string_lossy().trim_end_matches(" (deleted)").to_string());
        }
    }
    let comm = fs::read_to_string(proc_file(pid, "comm")).ok()?;
    Some(comm.trim_end().to_string())
}

pub fn snapshot() -> Vec<ProcEntry> {
    let mut list = Vec::with_capacity(600);
    let Ok(entries) = fs::read_dir("/proc") else { return list };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        // Gone between listing and reading: skip it.
        if let Some(exe) = exe_name(pid) {
            list.push(ProcEntry { pid, exe });
        }
    }
    list
}

/// The variables a process was started with (readable for our own user's
/// processes, those in Steam's container included).
fn environ(pid: u32) -> Vec<(String, String)> {
    let Ok(bytes) = fs::read(proc_file(pid, "environ")) else { return Vec::new() };
    bytes
        .split(|b| *b == 0)
        .filter_map(|kv| {
            let kv = String::from_utf8_lossy(kv);
            let (k, v) = kv.split_once('=')?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

fn env_var(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// The Steam app id the process was started with; Steam sets it for a game
/// and everything started under it. "0" (non-Steam shortcuts) counts as none.
pub fn steam_app_id(pid: u32) -> Option<String> {
    env_var(&environ(pid), "SteamAppId").filter(|id| !id.is_empty() && id != "0")
}

/// Whether the process was started with SessionScope's Vulkan layer switched
/// on (`SESSIONSCOPE_LAYER=1`, without `DISABLE_SESSIONSCOPE_LAYER=1`), as the
/// layer's manifest asks. None when its environment can't be read.
pub fn vulkan_layer_enabled(pid: u32) -> Option<bool> {
    let env = environ(pid);
    if env.is_empty() {
        return None;
    }
    let on = env_var(&env, "SESSIONSCOPE_LAYER").as_deref() == Some("1");
    let off = env_var(&env, "DISABLE_SESSIONSCOPE_LAYER").as_deref() == Some("1");
    Some(on && !off)
}

/// Where the process's program is: for a Wine process its Windows exe,
/// found through the prefix's drive links (None if that fails: Wine's
/// loader would say nothing about the game); for others `/proc/<pid>/exe`.
pub fn image_path(pid: u32) -> Option<PathBuf> {
    match argv0(pid) {
        Some(argv0) if windows_exe(&argv0) => {
            let env = environ(pid);
            let prefix = env_var(&env, "WINEPREFIX")
                .map(PathBuf::from)
                .or_else(|| env_var(&env, "HOME").map(|h| Path::new(&h).join(".wine")))?;
            wine_to_unix(&prefix, &argv0)
        }
        _ => fs::read_link(proc_file(pid, "exe")).ok(),
    }
}

/// `S:\steamapps\common\Game\Game.exe` -> the file it is, through
/// `<prefix>/dosdevices/s:`. Windows names ignore case, so a part that is not
/// found as written is looked up without case.
pub fn wine_to_unix(prefix: &Path, windows_path: &str) -> Option<PathBuf> {
    let parts = crate::library::path_parts(windows_path);
    let (drive, rest) = parts.split_first()?;
    if drive.len() != 2 || !drive.ends_with(':') {
        return None; // relative or UNC: nothing to anchor it to
    }
    let mut path = fs::canonicalize(prefix.join("dosdevices").join(drive.to_ascii_lowercase())).ok()?;
    for part in rest {
        let exact = path.join(part);
        path = if exact.exists() {
            exact
        } else {
            fs::read_dir(&path)
                .ok()?
                .flatten()
                .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?
                .path()
        };
    }
    path.is_file().then_some(path)
}

/// Resident memory (VmRSS), the counterpart of Windows' working set.
pub fn working_set(pid: u32) -> Option<u64> {
    let status = fs::read_to_string(proc_file(pid, "status")).ok()?;
    parse_vm_rss(&status)
}

fn parse_vm_rss(status: &str) -> Option<u64> {
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// Kernel + user CPU time in 100 ns units (as on Windows).
pub fn cpu_time(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(proc_file(pid, "stat")).ok()?;
    parse_cpu_ticks(&stat).map(|ticks| ticks * TICK_100NS)
}

/// /proc counts CPU time in clock ticks of 1/100 s (USER_HZ, fixed by the
/// kernel's ABI on every architecture we build for).
const TICK_100NS: u64 = 100_000;

/// utime + stime from /proc/<pid>/stat. The name in parentheses may hold
/// spaces and parentheses itself, so the fields count from the last ')'.
fn parse_cpu_ticks(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // Fields 14 and 15 of stat; `rest` starts at field 3.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime + stime)
}

/// Bytes the process has read (files from disk or the cache, pipes,
/// sockets) since it started: `rchar`, like Windows' ReadTransferCount.
pub fn read_bytes(pid: u32) -> Option<u64> {
    let io = fs::read_to_string(proc_file(pid, "io")).ok()?;
    io.lines().find_map(|l| l.strip_prefix("rchar:")).and_then(|v| v.trim().parse().ok())
}

/// The files mapped into a process: its program, libraries and, for a Wine
/// process, the Windows DLLs it loaded. None if it cannot be read.
pub fn modules(pid: u32) -> Option<Vec<PathBuf>> {
    let maps = fs::read_to_string(proc_file(pid, "maps")).ok()?;
    Some(parse_maps(&maps))
}

fn parse_maps(maps: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in maps.lines() {
        // address perms offset dev inode path (the path may hold spaces).
        let Some(path) = line.splitn(6, char::is_whitespace).nth(5).map(str::trim_start) else { continue };
        if !path.starts_with('/') || path.ends_with(" (deleted)") || path.starts_with("/dev/") {
            continue;
        }
        let path = PathBuf::from(path);
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// Child processes have no console window to hide.
pub fn no_console_window(_cmd: &mut std::process::Command) {}

/// No share modes on Linux.
pub fn share_read_only(_options: &mut std::fs::OpenOptions) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_files() {
        let stat = "4242 (Game (x) 2.exe) S 1 2 3 4 5 6 7 8 9 10 1500 250 0 0 20 0 30 0 100 0";
        assert_eq!(parse_cpu_ticks(stat), Some(1750));
        assert_eq!(parse_vm_rss("Name:\tx\nVmRSS:\t  204800 kB\nVmSwap:\t0 kB\n"), Some(204800 * 1024));
        let maps = "\
7f0000000000-7f0000001000 r--p 00000000 00:2a 123  /home/u/Games/My Game/nvngx_dlss.dll
7f0000001000-7f0000002000 r-xp 00001000 00:2a 123  /home/u/Games/My Game/nvngx_dlss.dll
7f0000002000-7f0000003000 rw-p 00000000 00:00 0
7f0000003000-7f0000004000 rw-s 00000000 00:05 9    /dev/shm/sessionscope-4242
7f0000004000-7f0000005000 r--p 00000000 00:2a 77   /usr/lib64/libc.so.6
7f0000005000-7f0000006000 r--p 00000000 00:2a 78   /tmp/old.so (deleted)
7ffd00000000-7ffd00001000 rw-p 00000000 00:00 0    [stack]";
        assert_eq!(
            parse_maps(maps),
            vec![PathBuf::from("/home/u/Games/My Game/nvngx_dlss.dll"), PathBuf::from("/usr/lib64/libc.so.6")]
        );
    }

    #[test]
    fn wine_paths_resolve_through_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("SteamLibrary");
        let exe = library.join("steamapps/common/Some Game/Binaries/Win64/Game.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"MZ").unwrap();
        let prefix = dir.path().join("pfx");
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        fs::create_dir_all(prefix.join("drive_c/windows")).unwrap();
        std::os::unix::fs::symlink(&library, prefix.join("dosdevices/s:")).unwrap();
        std::os::unix::fs::symlink("../drive_c", prefix.join("dosdevices/c:")).unwrap();

        let want = fs::canonicalize(&exe).unwrap();
        let found = wine_to_unix(&prefix, r"S:\steamapps\common\Some Game\Binaries\Win64\Game.exe");
        assert_eq!(found, Some(want.clone()));
        // Windows ignores case; so does the lookup.
        assert_eq!(wine_to_unix(&prefix, r"s:\STEAMAPPS\common\some game\binaries\win64\GAME.EXE"), Some(want));
        assert_eq!(wine_to_unix(&prefix, r"S:\steamapps\common\Other\Other.exe"), None);
        assert_eq!(wine_to_unix(&prefix, r"C:\windows"), None, "a folder is not an exe");
        assert_eq!(wine_to_unix(&prefix, r"Q:\x.exe"), None, "no such drive");
        assert_eq!(wine_to_unix(&prefix, "Game.exe"), None);
    }

    #[test]
    fn reads_this_process() {
        let pid = std::process::id();
        let me = snapshot().into_iter().find(|p| p.pid == pid).expect("listed");
        let exe = std::env::current_exe().unwrap();
        assert_eq!(me.exe, exe.file_name().unwrap().to_string_lossy());
        assert_eq!(image_path(pid).as_deref(), Some(exe.as_path()));
        assert!(working_set(pid).unwrap() > 1024 * 1024);
        assert!(cpu_time(pid).is_some());
        assert!(read_bytes(pid).unwrap() > 0);
        assert!(modules(pid).unwrap().contains(&exe));
    }
}
