//! Windows process enumeration: a ToolHelp snapshot each tick (cheap), full
//! image paths and memory only for processes we have not seen before or that
//! belong to a game.

#[cfg(not(windows))]
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct ProcEntry {
    pub pid: u32,
    pub exe: String,
}

#[cfg(windows)]
mod imp {
    use super::ProcEntry;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32) -> Option<Handle> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        (!handle.is_null()).then(|| Handle(handle))
    }

    pub fn snapshot() -> Vec<ProcEntry> {
        let mut list = Vec::with_capacity(400);
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return list;
            }
            let snap = Handle(snap);
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap.0, &mut entry);
            while ok != 0 {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                list.push(ProcEntry {
                    pid: entry.th32ProcessID,
                    exe: String::from_utf16_lossy(&entry.szExeFile[..len]),
                });
                ok = Process32NextW(snap.0, &mut entry);
            }
        }
        list
    }

    pub fn image_path(pid: u32) -> Option<PathBuf> {
        let handle = open(pid)?;
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut size)
        };
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..size as usize])))
    }

    pub fn working_set(pid: u32) -> Option<u64> {
        let handle = open(pid)?;
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = unsafe { K32GetProcessMemoryInfo(handle.0, &mut counters, counters.cb) };
        (ok != 0).then_some(counters.WorkingSetSize as u64)
    }

    /// Bytes the process has read (files from disk or the file cache,
    /// pipes, devices) since it started.
    pub fn read_bytes(pid: u32) -> Option<u64> {
        use windows_sys::Win32::System::Threading::{GetProcessIoCounters, IO_COUNTERS};
        let handle = open(pid)?;
        let mut io: IO_COUNTERS = unsafe { std::mem::zeroed() };
        (unsafe { GetProcessIoCounters(handle.0, &mut io) } != 0).then_some(io.ReadTransferCount)
    }

    /// Kernel + user CPU time in 100 ns units.
    pub fn cpu_time(pid: u32) -> Option<u64> {
        let handle = open(pid)?;
        let zero = windows_sys::Win32::Foundation::FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let ok = unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) };
        let ft = |f: windows_sys::Win32::Foundation::FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        (ok != 0).then(|| ft(kernel) + ft(user))
    }
}

#[cfg(windows)]
pub use imp::{cpu_time, image_path, read_bytes, snapshot, working_set};

#[cfg(not(windows))]
pub fn snapshot() -> Vec<ProcEntry> {
    Vec::new()
}
#[cfg(not(windows))]
pub fn image_path(_pid: u32) -> Option<PathBuf> {
    None
}
#[cfg(not(windows))]
pub fn working_set(_pid: u32) -> Option<u64> {
    None
}
#[cfg(not(windows))]
pub fn cpu_time(_pid: u32) -> Option<u64> {
    None
}
#[cfg(not(windows))]
pub fn read_bytes(_pid: u32) -> Option<u64> {
    None
}
