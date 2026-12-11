//! CPU temperature through the PawnIO driver.
//!
//! PawnIO only accepts administrators, so the reading happens in a helper
//! (SessionScope's own exe started with `--sensors-helper`) run elevated by a
//! scheduled task that the one-time setup registers (one UAC prompt). Setup
//! copies the exe (as `sessionscope-sensors.exe`) and the signed PawnIO
//! modules into Program Files first: an elevated task must never run a file
//! that an unelevated program could replace.
//!
//! The helper publishes readings once a second in a small shared memory
//! block that the app (unelevated) reads, and exits when SessionScope is no
//! longer running. It takes no input from the app.

use std::path::{Path, PathBuf};

pub const TASK_NAME: &str = "SessionScope Sensors";
pub const HELPER_EXE: &str = "sessionscope-sensors.exe";
const SHARED_NAME: &str = "Local\\SessionScopeSensors";
const APP_MUTEX: &str = "Local\\SessionScopeApp";
const MAGIC: u32 = 0x3153_5353; // "SSS1"
pub const PROTOCOL: u32 = 1;

/// What the helper reports besides the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum HelperStatus {
    Ok = 0,
    PawnIoMissing = 1,
    ModuleMissing = 2,
    UnsupportedCpu = 3,
    DriverError = 4,
}

impl HelperStatus {
    fn from_u32(v: u32) -> HelperStatus {
        match v {
            0 => HelperStatus::Ok,
            1 => HelperStatus::PawnIoMissing,
            2 => HelperStatus::ModuleMissing,
            3 => HelperStatus::UnsupportedCpu,
            _ => HelperStatus::DriverError,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Shared {
    magic: u32,
    protocol: u32,
    seq: u64,
    updated_ms: i64,
    status: u32,
    ccd_count: u32,
    /// Tctl / Tdie (AMD) or package (Intel), °C; NaN when unknown.
    cpu_c: f32,
    ccd_c: [f32; 8],
    helper_pid: u32,
}

/// A reading the app can use.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub status: HelperStatus,
    pub cpu_c: Option<f64>,
    pub ccd_c: Vec<f64>,
    pub age_ms: i64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 64-bit Program Files, from HKLM (admin-only). Never from environment
/// variables: user variables can be set by any program the user runs, and the
/// elevated helper must not load or run files from a folder they choose.
fn program_files() -> PathBuf {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
        if let Ok(dir) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion")
            .and_then(|k| k.get_value::<String, _>("ProgramFilesDir"))
        {
            let dir = PathBuf::from(dir);
            if dir.is_absolute() {
                return dir;
            }
        }
    }
    PathBuf::from(r"C:\Program Files")
}

/// The Windows folder by API (C:\\Windows), for tools started by full path.
pub fn windows_dir() -> PathBuf {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
        let mut buf = [0u16; 260];
        let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n > 0 && n < buf.len() {
            return PathBuf::from(String::from_utf16_lossy(&buf[..n]));
        }
    }
    PathBuf::from(r"C:\Windows")
}

/// A Windows tool by full path (System32), never searched for: a bare name
/// would be looked up in SessionScope's own (user-writable) folder first.
pub fn system_tool(name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut buf = [0u16; 260];
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n > 0 && n < buf.len() {
            return PathBuf::from(String::from_utf16_lossy(&buf[..n])).join(name);
        }
    }
    PathBuf::from(r"C:\Windows\System32").join(name)
}

/// Where setup puts the helper (admin-only folder).
pub fn installed_dir() -> PathBuf {
    program_files().join("SessionScope").join("Sensors")
}

pub fn pawnio_installed() -> bool {
    pawnio_lib_path().is_file()
}

fn pawnio_lib_path() -> PathBuf {
    program_files().join("PawnIO").join("PawnIOLib.dll")
}

// ------------------------------------------------------------------ CPU id

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cpu {
    /// AMD Zen (family 17h and later): Tctl through SMN, CCD temperatures.
    AmdZen { family: u32, model: u32 },
    /// Intel Core: package temperature through MSRs.
    Intel,
    Other,
}

pub fn detect_cpu() -> Cpu {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let v = __cpuid(0);
        let mut vendor = [0u8; 12];
        vendor[0..4].copy_from_slice(&v.ebx.to_le_bytes());
        vendor[4..8].copy_from_slice(&v.edx.to_le_bytes());
        vendor[8..12].copy_from_slice(&v.ecx.to_le_bytes());
        let sig = __cpuid(1).eax;
        let base_family = (sig >> 8) & 0xF;
        let family = if base_family == 0xF { base_family + ((sig >> 20) & 0xFF) } else { base_family };
        let model = ((sig >> 4) & 0xF) | (((sig >> 16) & 0xF) << 4);
        match &vendor {
            b"AuthenticAMD" if family >= 0x17 => Cpu::AmdZen { family, model },
            b"GenuineIntel" => Cpu::Intel,
            _ => Cpu::Other,
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    Cpu::Other
}

/// SMN address of the first CCD temperature register, if the chip has CCDs.
fn ccd_base(cpu: Cpu) -> Option<u32> {
    match cpu {
        // Zen 4 desktop (Raphael), Zen 5 desktop (Granite Ridge)
        Cpu::AmdZen { family: 0x19, model: 0x60..=0x6F } | Cpu::AmdZen { family: 0x1A, model: 0x40..=0x4F } => Some(0x0005_9B08),
        // Zen 2 / Zen 3 desktop and server (Matisse, Vermeer, Rome, Milan)
        Cpu::AmdZen { family: 0x17, model: 0x31 | 0x71 } | Cpu::AmdZen { family: 0x19, model: 0x01 | 0x21 } => {
            Some(0x0005_9954)
        }
        _ => None,
    }
}

/// Tctl from the THM_TCON_CUR_TMP register.
pub fn amd_tctl(raw: u32) -> f64 {
    let mut t = ((raw >> 21) & 0x7FF) as f64 * 0.125;
    if raw & 0x80000 != 0 {
        t -= 49.0;
    }
    t
}

/// One CCD temperature register; None when the CCD is absent.
pub fn amd_ccd(raw: u32) -> Option<f64> {
    (raw & 0x800 != 0).then(|| (raw & 0x7FF) as f64 * 0.125 - 49.0)
}

/// Intel package temperature from IA32_TEMPERATURE_TARGET and
/// IA32_PACKAGE_THERM_STATUS.
pub fn intel_package(target: u64, status: u64) -> Option<f64> {
    let tjmax = ((target >> 16) & 0xFF) as f64;
    let below = ((status >> 16) & 0x7F) as f64;
    (status & 0x8000_0000 != 0 && tjmax > 0.0).then(|| tjmax - below)
}

/// A plausible temperature (rejects garbage reads).
fn plausible(t: f64) -> Option<f64> {
    (5.0..=125.0).contains(&t).then_some(t)
}

// ------------------------------------------------------------------ Windows

#[cfg(windows)]
mod win {
    use super::*;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, ERROR_ALREADY_EXISTS, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE,
        MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
    };
    use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW, ReleaseMutex, WaitForSingleObject};

    const SYNCHRONIZE: u32 = 0x0010_0000;

    /// Marks this process as SessionScope running (the helper exits without it).
    pub fn hold_app_mutex() {
        let name = wide(APP_MUTEX);
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            let _ = GetLastError() == ERROR_ALREADY_EXISTS;
            // Kept open for the life of the process.
            let _ = h;
        }
    }

    pub fn app_running() -> bool {
        let name = wide(APP_MUTEX);
        unsafe {
            let h = OpenMutexW(SYNCHRONIZE, 0, name.as_ptr());
            if h.is_null() {
                false
            } else {
                CloseHandle(h);
                true
            }
        }
    }

    /// Read side, kept open between reads.
    pub struct Reader {
        handle: HANDLE,
        view: MEMORY_MAPPED_VIEW_ADDRESS,
    }

    unsafe impl Send for Reader {}

    impl Reader {
        pub fn new() -> Self {
            Reader { handle: std::ptr::null_mut(), view: MEMORY_MAPPED_VIEW_ADDRESS { Value: std::ptr::null_mut() } }
        }

        fn open(&mut self) -> bool {
            if !self.view.Value.is_null() {
                return true;
            }
            let name = wide(SHARED_NAME);
            unsafe {
                let h = OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr());
                if h.is_null() {
                    return false;
                }
                let v = MapViewOfFile(h, FILE_MAP_READ, 0, 0, std::mem::size_of::<Shared>());
                if v.Value.is_null() {
                    CloseHandle(h);
                    return false;
                }
                self.handle = h;
                self.view = v;
            }
            true
        }

        fn close(&mut self) {
            unsafe {
                if !self.view.Value.is_null() {
                    UnmapViewOfFile(self.view);
                }
                if !self.handle.is_null() {
                    CloseHandle(self.handle);
                }
            }
            self.handle = std::ptr::null_mut();
            self.view = MEMORY_MAPPED_VIEW_ADDRESS { Value: std::ptr::null_mut() };
        }

        pub fn read(&mut self) -> Option<Reading> {
            if !self.open() {
                return None;
            }
            let ptr = self.view.Value as *const Shared;
            let (a, b) = unsafe {
                let a = std::ptr::read_volatile(ptr);
                let b = std::ptr::read_volatile(ptr);
                (a, b)
            };
            if a.magic != MAGIC || a.protocol != PROTOCOL {
                self.close();
                return None;
            }
            let s = if a.seq == b.seq { a } else { b };
            let age_ms = now_ms() - s.updated_ms;
            if age_ms > 10_000 {
                // A helper that went away: look again next time.
                self.close();
                return None;
            }
            let n = (s.ccd_count as usize).min(8);
            Some(Reading {
                status: HelperStatus::from_u32(s.status),
                cpu_c: (!s.cpu_c.is_nan()).then_some(s.cpu_c as f64),
                ccd_c: s.ccd_c[..n].iter().filter(|v| !v.is_nan()).map(|v| *v as f64).collect(),
                age_ms,
            })
        }
    }

    impl Drop for Reader {
        fn drop(&mut self) {
            self.close();
        }
    }

    // -------------------------------------------------------------- helper

    type OpenFn = unsafe extern "system" fn(*mut HANDLE) -> i32;
    type LoadFn = unsafe extern "system" fn(HANDLE, *const u8, usize) -> i32;
    type ExecFn = unsafe extern "system" fn(HANDLE, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
    type CloseFn = unsafe extern "system" fn(HANDLE) -> i32;

    struct PawnIo {
        handle: HANDLE,
        execute: ExecFn,
        close: CloseFn,
    }

    impl PawnIo {
        fn open(module: &[u8]) -> Result<PawnIo, HelperStatus> {
            let path = wide(&pawnio_lib_path().display().to_string());
            unsafe {
                let lib = LoadLibraryW(path.as_ptr());
                if lib.is_null() {
                    return Err(HelperStatus::PawnIoMissing);
                }
                let get = |name: &[u8]| GetProcAddress(lib, name.as_ptr());
                let (Some(open), Some(load), Some(execute), Some(close)) =
                    (get(b"pawnio_open\0"), get(b"pawnio_load\0"), get(b"pawnio_execute\0"), get(b"pawnio_close\0"))
                else {
                    return Err(HelperStatus::PawnIoMissing);
                };
                let open: OpenFn = std::mem::transmute(open);
                let load: LoadFn = std::mem::transmute(load);
                let mut handle: HANDLE = std::ptr::null_mut();
                if open(&mut handle) < 0 || handle.is_null() {
                    return Err(HelperStatus::DriverError);
                }
                let close: CloseFn = std::mem::transmute(close);
                if load(handle, module.as_ptr(), module.len()) < 0 {
                    close(handle);
                    return Err(HelperStatus::DriverError);
                }
                Ok(PawnIo { handle, execute: std::mem::transmute(execute), close })
            }
        }

        fn call(&self, name: &[u8], arg: u64) -> Option<u64> {
            let mut out = 0u64;
            let mut written = 0usize;
            let hr = unsafe { (self.execute)(self.handle, name.as_ptr(), &arg, 1, &mut out, 1, &mut written) };
            (hr >= 0 && written == 1).then_some(out)
        }
    }

    impl Drop for PawnIo {
        fn drop(&mut self) {
            unsafe {
                (self.close)(self.handle);
            }
        }
    }

    /// The mutex hardware monitors share around PCI config access.
    struct PciLock(HANDLE);

    impl PciLock {
        fn new() -> PciLock {
            let name = wide("Global\\Access_PCI");
            PciLock(unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) })
        }

        fn with<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
            if self.0.is_null() {
                return Some(f());
            }
            let r = unsafe { WaitForSingleObject(self.0, 200) };
            if r != WAIT_OBJECT_0 && r != WAIT_ABANDONED {
                return None;
            }
            let out = f();
            unsafe {
                ReleaseMutex(self.0);
            }
            Some(out)
        }
    }

    struct Writer {
        view: *mut Shared,
        seq: u64,
    }

    impl Writer {
        fn create() -> Option<Writer> {
            // SYSTEM and admins full, the signed-in (interactive) user read.
            let sddl = wide("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GR;;;IU)");
            let name = wide(SHARED_NAME);
            unsafe {
                let mut sd = std::ptr::null_mut();
                if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut sd, std::ptr::null_mut()) == 0 {
                    return None;
                }
                let sa = SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: sd,
                    bInheritHandle: 0,
                };
                let h = CreateFileMappingW(
                    windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
                    &sa,
                    PAGE_READWRITE,
                    0,
                    std::mem::size_of::<Shared>() as u32,
                    name.as_ptr(),
                );
                let existed = GetLastError() == ERROR_ALREADY_EXISTS;
                LocalFree(sd as _);
                if h.is_null() {
                    return None;
                }
                if existed {
                    // Another helper, or a program squatting the name: never
                    // write into a block someone else created.
                    CloseHandle(h);
                    return None;
                }
                let v = MapViewOfFile(h, FILE_MAP_WRITE, 0, 0, std::mem::size_of::<Shared>());
                if v.Value.is_null() {
                    return None;
                }
                Some(Writer { view: v.Value as *mut Shared, seq: 0 })
            }
        }

        fn publish(&mut self, status: HelperStatus, cpu_c: Option<f64>, ccd: &[f64]) {
            self.seq += 1;
            let mut ccd_c = [f32::NAN; 8];
            for (slot, v) in ccd_c.iter_mut().zip(ccd) {
                *slot = *v as f32;
            }
            let s = Shared {
                magic: MAGIC,
                protocol: PROTOCOL,
                seq: self.seq,
                updated_ms: now_ms(),
                status: status as u32,
                ccd_count: ccd.len().min(8) as u32,
                cpu_c: cpu_c.map(|v| v as f32).unwrap_or(f32::NAN),
                ccd_c,
                helper_pid: std::process::id(),
            };
            unsafe { std::ptr::write_volatile(self.view, s) };
        }
    }

    fn module_name(cpu: Cpu) -> Option<&'static str> {
        match cpu {
            Cpu::AmdZen { .. } => Some("AMDFamily17.bin"),
            Cpu::Intel => Some("IntelMSR.bin"),
            Cpu::Other => None,
        }
    }

    fn read_temps(io: &PawnIo, lock: &PciLock, cpu: Cpu) -> (Option<f64>, Vec<f64>) {
        match cpu {
            Cpu::AmdZen { .. } => lock
                .with(|| {
                    let tctl = io.call(b"ioctl_read_smn\0", 0x0005_9800).map(|r| amd_tctl(r as u32)).and_then(plausible);
                    let ccds = ccd_base(cpu)
                        .map(|base| {
                            (0..8u64)
                                .filter_map(|i| io.call(b"ioctl_read_smn\0", base as u64 + i * 4))
                                .filter_map(|r| amd_ccd(r as u32))
                                .filter_map(plausible)
                                .collect()
                        })
                        .unwrap_or_default();
                    (tctl, ccds)
                })
                .unwrap_or((None, vec![])),
            Cpu::Intel => {
                let t = match (io.call(b"ioctl_read_msr\0", 0x1A2), io.call(b"ioctl_read_msr\0", 0x1B1)) {
                    (Some(target), Some(status)) => intel_package(target, status).and_then(plausible),
                    _ => None,
                };
                (t, vec![])
            }
            Cpu::Other => (None, vec![]),
        }
    }

    /// `sessionscope-sensors.exe` with no arguments: publish until the app exits.
    pub fn helper_main() -> i32 {
        let Some(mut out) = Writer::create() else { return 2 };
        let cpu = detect_cpu();
        // The module built into this exe (also written next to it at setup).
        let opened = match module_name(cpu) {
            None => Err(HelperStatus::UnsupportedCpu),
            Some(name) => match super::MODULES.iter().find(|(n, _)| *n == name) {
                None => Err(HelperStatus::ModuleMissing),
                Some((_, module)) => PawnIo::open(module),
            },
        };
        let lock = PciLock::new();
        let mut idle = 0;
        loop {
            match &opened {
                Ok(io) => {
                    let (cpu_c, ccd) = read_temps(io, &lock, cpu);
                    out.publish(HelperStatus::Ok, cpu_c, &ccd);
                }
                Err(status) => out.publish(*status, None, &[]),
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
            // Leave a few seconds' grace for an app restart.
            idle = if app_running() { 0 } else { idle + 1 };
            if idle >= 5 {
                return 0;
            }
        }
    }
}

#[cfg(windows)]
pub use win::{app_running, helper_main, hold_app_mutex, Reader};

#[cfg(not(windows))]
pub struct Reader;
#[cfg(not(windows))]
impl Reader {
    pub fn new() -> Self {
        Reader
    }
    pub fn read(&mut self) -> Option<Reading> {
        None
    }
}
#[cfg(not(windows))]
pub fn hold_app_mutex() {}

// ------------------------------------------------------------------ setup

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

/// Helper command lines of SessionScope's exe:
/// - `--sensors-helper`: run as the helper (what the scheduled task starts);
/// - `--sensors-install --source DIR --user NAME --result FILE`: elevated
///   setup (copy into Program Files, register the task);
/// - `--sensors-uninstall [--result FILE]`: elevated removal (also run by the
///   uninstaller).
pub fn cli(args: &[String]) -> i32 {
    let result_file = arg(args, "--result").map(PathBuf::from);
    let outcome = match args.first().map(String::as_str) {
        Some("--sensors-install") => match (arg(args, "--source"), arg(args, "--user")) {
            (Some(source), Some(user)) => install(Path::new(source), user),
            _ => Err("missing arguments".into()),
        },
        Some("--sensors-uninstall") => uninstall(),
        Some("--sensors-helper") => {
            #[cfg(windows)]
            return helper_main();
            #[cfg(not(windows))]
            return 1;
        }
        _ => Err("unknown command".into()),
    };
    let code = if outcome.is_ok() { 0 } else { 1 };
    if let Some(file) = result_file {
        // Runs elevated and the path is in the user's temp folder: only ever
        // create a new file, never follow a link planted there.
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(file) {
            let _ = f.write_all(outcome.err().unwrap_or_else(|| "ok".into()).as_bytes());
        }
    }
    code
}

fn run_quiet(program: &str, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = std::process::Command::new(system_tool(program));
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.output().map_err(|e| format!("{program}: {e}"))
}

fn stop_running_helpers() {
    let me = format!("PID ne {}", std::process::id());
    let _ = run_quiet("taskkill.exe", &["/f", "/fi", &me, "/im", HELPER_EXE]);
}

/// The PawnIO modules, built into the exe: the elevated setup never reads
/// them from the user's (writable) app folder.
const MODULES: &[(&str, &[u8])] = &[
    ("AMDFamily17.bin", include_bytes!("../pawnio/AMDFamily17.bin")),
    ("IntelMSR.bin", include_bytes!("../pawnio/IntelMSR.bin")),
];

/// Opens this exe so that nothing can rename, replace or write it while the
/// handle is open: the elevated setup copies exactly the file it runs from,
/// not one swapped in at the same path after the UAC prompt.
fn open_self_locked() -> Result<std::fs::File, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0x1); // FILE_SHARE_READ only: no write, rename or delete
    }
    options.open(&me).map_err(|e| format!("Could not read the helper: {e}"))
}

/// Elevated: copies the helper and modules into Program Files and registers
/// the scheduled task for `user`. `_source` (the app folder) is no longer
/// read: everything comes from this exe.
fn install(_source: &Path, user: &str) -> Result<(), String> {
    let mut me = open_self_locked()?;
    let dest = installed_dir();
    stop_running_helpers();
    std::fs::create_dir_all(dest.join("pawnio")).map_err(|e| format!("Could not create {}: {e}", dest.display()))?;
    let helper = dest.join(HELPER_EXE);
    let mut out = std::fs::File::create(&helper).map_err(|e| format!("Could not copy the helper: {e}"))?;
    std::io::copy(&mut me, &mut out).map_err(|e| format!("Could not copy the helper: {e}"))?;
    drop(out);
    for (name, bytes) in MODULES {
        std::fs::write(dest.join("pawnio").join(name), bytes).map_err(|e| format!("Could not write {name}: {e}"))?;
    }
    std::fs::write(dest.join("version.txt"), PROTOCOL.to_string()).map_err(|e| e.to_string())?;
    // Task Scheduler reads UTF-16 XML.
    let xml_path = dest.join("task.xml");
    let mut bytes = vec![0xFF, 0xFE];
    for unit in task_xml(user, &helper).encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(&xml_path, bytes).map_err(|e| e.to_string())?;
    let out = run_quiet("schtasks.exe", &["/create", "/tn", TASK_NAME, "/xml", &xml_path.display().to_string(), "/f"]);
    let _ = std::fs::remove_file(&xml_path);
    let out = out?;
    if !out.status.success() {
        return Err(format!("schtasks: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// Elevated: removes the task and the Program Files copy.
fn uninstall() -> Result<(), String> {
    stop_running_helpers();
    let _ = run_quiet("schtasks.exe", &["/delete", "/tn", TASK_NAME, "/f"]);
    let dest = installed_dir();
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| format!("Could not remove {}: {e}", dest.display()))?;
    }
    if let Some(parent) = dest.parent() {
        let _ = std::fs::remove_dir(parent); // only if empty
    }
    Ok(())
}

/// Shared-memory protocol of the helper copy in Program Files, if set up. The
/// copy only needs replacing (one more prompt) when the protocol changes, not
/// with every app update.
pub fn installed_version() -> Option<String> {
    let dir = installed_dir();
    if !dir.join(HELPER_EXE).is_file() {
        return None;
    }
    std::fs::read_to_string(dir.join("version.txt")).ok().map(|v| v.trim().to_string())
}

/// Starts the helper through its task (no prompt: the task already has the
/// rights).
pub fn start_helper() -> Result<(), String> {
    let out = run_quiet("schtasks.exe", &["/run", "/tn", TASK_NAME])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("Could not start the sensor helper: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Runs the helper from `source_dir` elevated (one UAC prompt) with `args`
/// and returns its result text.
#[cfg(windows)]
pub fn run_elevated(source_dir: &Path, args: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let _ = source_dir;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let result = std::env::temp_dir().join(format!("sessionscope-sensors-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&result);
    let params = format!("{args} --result \"{}\"", result.display());
    let verb = wide("runas");
    let file = wide(&exe.display().to_string());
    let params_w = wide(&params);
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params_w.as_ptr();
        info.nShow = SW_HIDE;
        if ShellExecuteExW(&mut info) == 0 {
            return Err(if GetLastError() == 1223 {
                "The Windows prompt was cancelled.".into()
            } else {
                format!("Could not start the setup (error {}).", GetLastError())
            });
        }
        if info.hProcess.is_null() {
            return Err("The setup did not start.".into());
        }
        WaitForSingleObject(info.hProcess, 120_000);
        let mut code = 1u32;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        let text = std::fs::read_to_string(&result).unwrap_or_default();
        let _ = std::fs::remove_file(&result);
        if code == 0 {
            Ok(())
        } else {
            Err(if text.is_empty() { format!("Setup failed (exit {code}).") } else { text })
        }
    }
}

#[cfg(not(windows))]
pub fn run_elevated(_source_dir: &Path, _args: &str) -> Result<(), String> {
    Err("Windows only".into())
}

/// Task Scheduler XML for the helper: on demand only, highest privileges,
/// the signed-in user's own session, no battery or time limits.
pub fn task_xml(user: &str, helper: &Path) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>SessionScope</Author>
    <Description>Reads the CPU temperature for SessionScope while it runs. Started by SessionScope; exits when it closes.</Description>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{helper}"</Command>
      <Arguments>--sensors-helper</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        user = esc(user),
        helper = esc(&helper.display().to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amd_registers_decode() {
        // 45.5 °C, no range select
        assert_eq!(amd_tctl((364 << 21) as u32), 45.5);
        // range select subtracts 49
        assert_eq!(amd_tctl(((800u32) << 21) | 0x80000), 51.0);
        assert_eq!(amd_ccd(0x800 | 760), Some(46.0));
        assert_eq!(amd_ccd(760), None);
    }

    #[test]
    fn intel_package_decodes() {
        let target = 100u64 << 16;
        let status = 0x8000_0000u64 | (38 << 16);
        assert_eq!(intel_package(target, status), Some(62.0));
        assert_eq!(intel_package(target, 38 << 16), None);
    }

    #[test]
    fn zen4_desktop_has_ccds() {
        assert_eq!(ccd_base(Cpu::AmdZen { family: 0x19, model: 0x61 }), Some(0x59B08));
        assert_eq!(ccd_base(Cpu::AmdZen { family: 0x19, model: 0x21 }), Some(0x59954));
        assert_eq!(ccd_base(Cpu::AmdZen { family: 0x19, model: 0x74 }), None);
    }

    #[test]
    fn task_xml_escapes() {
        let xml = task_xml("PC\\A&B", Path::new(r"C:\Program Files\SessionScope\Sensors\sessionscope-sensors.exe"));
        assert!(xml.contains("<UserId>PC\\A&amp;B</UserId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains(r#"<Command>"C:\Program Files\SessionScope\Sensors\sessionscope-sensors.exe"</Command>"#));
    }
}
