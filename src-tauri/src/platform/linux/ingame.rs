//! The in-game overlay on Linux is drawn by SessionScope's Vulkan layer, which
//! is already inside games started with `SESSIONSCOPE_LAYER=1`: nothing is
//! loaded into the game. SessionScope writes the overlay's settings and
//! figures to `/dev/shm/sessionscope-overlay-<pid>` (the same `Block` as on
//! Windows, layout in overlay-hook/src/shared.h) and the layer reads them.

use std::ffi::{CString, OsStr};
use std::path::Path;

/// The shared-memory name for a game process (also used by the layer).
pub fn shm_name(pid: u32) -> String {
    format!("/sessionscope-overlay-{pid}")
}

/// A read-write mapping of the overlay block, removed from /dev/shm when
/// dropped (the layer keeps its own view until it notices).
pub struct Mapping {
    name: CString,
    ptr: *mut u8,
    size: usize,
}

impl Mapping {
    pub fn create(pid: u32, size: usize) -> Result<Mapping, String> {
        remove_stale();
        let name = CString::new(shm_name(pid)).map_err(|e| e.to_string())?;
        // SAFETY: plain POSIX calls; the fd is closed once mapped.
        unsafe {
            let fd = libc::shm_open(name.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC, 0o600);
            if fd < 0 {
                return Err(format!("shared memory: {}", std::io::Error::last_os_error()));
            }
            if libc::ftruncate(fd, size as libc::off_t) != 0 {
                let e = std::io::Error::last_os_error();
                libc::close(fd);
                libc::shm_unlink(name.as_ptr());
                return Err(format!("shared memory size: {e}"));
            }
            let ptr = libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0);
            libc::close(fd);
            if ptr == libc::MAP_FAILED {
                let e = std::io::Error::last_os_error();
                libc::shm_unlink(name.as_ptr());
                return Err(format!("shared memory map: {e}"));
            }
            Ok(Mapping { name, ptr: ptr as *mut u8, size })
        }
    }

    pub fn ptr(&self) -> *mut u8 {
        self.ptr
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: mapped in create, unmapped once.
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.size);
            libc::shm_unlink(self.name.as_ptr());
        }
    }
}

/// Blocks left by a SessionScope that was killed (it removes its own when it
/// stops following a game), for processes that are gone.
fn remove_stale() {
    let Ok(entries) = std::fs::read_dir("/dev/shm") else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix("sessionscope-overlay-")?.parse::<u32>().ok()) else {
            continue;
        };
        if !Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn wide(s: &OsStr) -> Vec<u16> {
    s.to_string_lossy().encode_utf16().collect()
}

pub fn anti_cheat_in_process(_pid: u32) -> Option<&'static str> {
    None
}

/// Whether the game's own process has the layer in it (its frame block):
/// frames can come from another process of the game (a launcher still
/// primary), and nothing is tried on it then.
pub fn can_load(pid: u32) -> bool {
    Path::new(&format!("/dev/shm/sessionscope-{pid}")).exists()
}

/// Nothing to load: the layer is in the game if the game was started with
/// `SESSIONSCOPE_LAYER=1`, which shows as its frame block in /dev/shm.
pub fn load_into(pid: u32, _dll: &Path) -> Result<(), String> {
    if Path::new(&format!("/dev/shm/sessionscope-{pid}")).exists() {
        Ok(())
    } else {
        Err("SessionScope's Vulkan layer is not in this game: start it with SESSIONSCOPE_LAYER=1 %command%".into())
    }
}
