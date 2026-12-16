//! The in-game DLL is Windows only; on Linux the Vulkan layer draws the
//! overlay (step 4).

use std::ffi::OsStr;
use std::path::Path;

pub struct Mapping;

impl Mapping {
    pub fn create(_pid: u32, _size: usize) -> Result<Mapping, String> {
        Err("The in-game overlay is Windows-only".into())
    }

    pub fn ptr(&self) -> *mut u8 {
        std::ptr::null_mut()
    }
}

pub fn wide(s: &OsStr) -> Vec<u16> {
    s.to_string_lossy().encode_utf16().collect()
}

pub fn anti_cheat_in_process(_pid: u32) -> Option<&'static str> {
    None
}

pub fn load_into(_pid: u32, _dll: &Path) -> Result<(), String> {
    Err("The in-game overlay is Windows-only".into())
}
