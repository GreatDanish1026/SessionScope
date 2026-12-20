//! The in-game DLL's shared memory (a named file mapping), loading the DLL
//! into a game, and the modules a game has loaded (see crate::ingame).

use std::ffi::{c_void, OsStr};
use std::path::Path;

use windows_sys::Win32::Foundation::HANDLE;

use crate::ingame::anti_cheat_name;

/// `Local\SessionScopeOverlay-<pid>`, mapped read-write; unmapped and closed
/// when dropped.
pub struct Mapping {
    handle: HANDLE,
    view: *mut c_void,
}

impl Mapping {
    pub fn create(pid: u32, size: usize) -> Result<Mapping, String> {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE};
        let name: Vec<u16> = format!("Local\\SessionScopeOverlay-{pid}").encode_utf16().chain([0]).collect();
        unsafe {
            let handle = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, size as u32, name.as_ptr());
            if handle.is_null() {
                return Err(format!("Could not create the overlay's shared memory ({})", std::io::Error::last_os_error()));
            }
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);
            if view.Value.is_null() {
                CloseHandle(handle);
                return Err(format!("Could not map the overlay's shared memory ({})", std::io::Error::last_os_error()));
            }
            Ok(Mapping { handle, view: view.Value })
        }
    }

    pub fn ptr(&self) -> *mut u8 {
        self.view as *mut u8
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{UnmapViewOfFile, MEMORY_MAPPED_VIEW_ADDRESS};
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view });
            CloseHandle(self.handle);
        }
    }
}

/// UTF-16 for the DLL (wide Windows paths).
pub fn wide(s: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().collect()
}

/// Anti-cheat modules loaded in the running game.
pub fn anti_cheat_in_process(pid: u32) -> Option<&'static str> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: MODULEENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
        let mut found = None;
        let mut ok = Module32FirstW(snap, &mut entry) != 0;
        while ok && found.is_none() {
            let len = entry.szModule.iter().position(|&c| c == 0).unwrap_or(entry.szModule.len());
            found = anti_cheat_name(&String::from_utf16_lossy(&entry.szModule[..len]));
            ok = Module32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found
    }
}

/// The DLL can be loaded once the game presents.
pub fn can_load(_pid: u32) -> bool {
    true
}

/// Loads the DLL into the game: LoadLibraryW on a thread in the game. Refuses
/// 32-bit games (the DLL is 64-bit).
pub fn load_into(pid: u32, dll: &Path) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Memory::{VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE};
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, IsWow64Process2, OpenProcess, WaitForSingleObject, PROCESS_CREATE_THREAD,
        PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
    };
    let err = |what: &str| format!("{what} ({})", std::io::Error::last_os_error());
    let path: Vec<u16> = wide(dll.as_os_str()).into_iter().chain([0]).collect();
    let bytes = path.len() * 2;
    unsafe {
        let process = OpenProcess(
            PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_WRITE | PROCESS_VM_READ,
            0,
            pid,
        );
        if process.is_null() {
            return Err(err("Could not open the game process"));
        }
        let result = (|| {
            let (mut machine, mut native) = (0u16, 0u16);
            if IsWow64Process2(process, &mut machine, &mut native) != 0 && machine != 0 {
                return Err("the game is 32-bit (the in-game overlay is 64-bit only)".to_string());
            }
            let memory = VirtualAllocEx(process, std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
            if memory.is_null() {
                return Err(err("Could not reserve memory in the game"));
            }
            let mut thread = std::ptr::null_mut();
            let written = WriteProcessMemory(process, memory, path.as_ptr().cast(), bytes, std::ptr::null_mut());
            let kernel32: Vec<u16> = "kernel32.dll".encode_utf16().chain([0]).collect();
            let load = GetProcAddress(GetModuleHandleW(kernel32.as_ptr()), c"LoadLibraryW".as_ptr().cast());
            if written != 0 {
                if let Some(load) = load {
                    thread = CreateRemoteThread(
                        process,
                        std::ptr::null(),
                        0,
                        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(*mut core::ffi::c_void) -> u32>(load)),
                        memory,
                        0,
                        std::ptr::null_mut(),
                    );
                }
            }
            let outcome = if thread.is_null() {
                Err(err("Could not start the overlay in the game"))
            } else {
                let waited = WaitForSingleObject(thread, 10_000);
                let mut code = 0u32;
                GetExitCodeThread(thread, &mut code);
                CloseHandle(thread);
                if waited != WAIT_OBJECT_0 {
                    Err("the game did not load the overlay in time".to_string())
                } else if code == 0 {
                    Err("the game refused to load the overlay".to_string())
                } else {
                    Ok(())
                }
            };
            VirtualFreeEx(process, memory, 0, MEM_RELEASE);
            outcome
        })();
        CloseHandle(process);
        result
    }
}

