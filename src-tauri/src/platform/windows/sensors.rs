//! The elevated CPU-temperature helper (PawnIO) and its shared memory, and
//! Windows folders and tools by full path (see crate::sensors).

use std::path::{Path, PathBuf};

use crate::sensors::HelperStatus;

const SHARED_NAME: &str = "Local\\SessionScopeSensors";
const APP_MUTEX: &str = "Local\\SessionScopeApp";
const MAGIC: u32 = 0x3153_5353; // "SSS1"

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
pub fn program_files() -> PathBuf {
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
    PathBuf::from(r"C:\Program Files")
}

/// The Windows folder by API (C:\\Windows), for tools started by full path.
pub fn windows_dir() -> PathBuf {
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n > 0 && n < buf.len() {
        return PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    }
    PathBuf::from(r"C:\Windows")
}

/// A Windows tool by full path (System32), never searched for: a bare name
/// would be looked up in SessionScope's own (user-writable) folder first.
pub fn system_tool(name: &str) -> PathBuf {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n > 0 && n < buf.len() {
        return PathBuf::from(String::from_utf16_lossy(&buf[..n])).join(name);
    }
    PathBuf::from(r"C:\Windows\System32").join(name)
}

use crate::sensors::*;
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
        let path = wide(&crate::sensors::pawnio_lib_path().display().to_string());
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
        Some(name) => match crate::sensors::MODULES.iter().find(|(n, _)| *n == name) {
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

/// Runs the helper from `source_dir` elevated (one UAC prompt) with `args`
/// and returns its result text.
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
