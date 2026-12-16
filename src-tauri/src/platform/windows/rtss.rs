//! RTSS's shared memory ("RTSSSharedMemoryV2"): see crate::rtss.

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS,
};

/// Our OSD slot's owner name.
const OWNER: &[u8] = b"SessionScope";

const SIGNATURE: u32 = 0x5254_5353; // 'RTSS'
const OSD_TEXT: usize = 256; // szOSD[256]
const OSD_OWNER_AT: usize = 256; // szOSDOwner[256]
const OSD_EX_AT: usize = 512; // szOSDEx[4096] (v2.7+)
const OSD_EX_LEN: usize = 4096;

struct Mapping {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.view);
            CloseHandle(self.handle);
        }
    }
}

fn open() -> Option<Mapping> {
    let name: Vec<u16> = "RTSSSharedMemoryV2".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let handle = OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, name.as_ptr());
        if handle.is_null() {
            return None;
        }
        let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0);
        if view.Value.is_null() {
            CloseHandle(handle);
            return None;
        }
        Some(Mapping { handle, view })
    }
}

/// Header fields (all u32): signature, version, app entry size, app array
/// offset, app array size, OSD entry size, OSD array offset, OSD array
/// size, OSD frame.
unsafe fn header(base: *mut u8, index: usize) -> *mut u32 {
    (base as *mut u32).add(index)
}

pub fn running() -> bool {
    let Some(map) = open() else { return false };
    unsafe {
        let base = map.view.Value as *mut u8;
        *header(base, 0) == SIGNATURE && *header(base, 1) >= 0x0002_0000
    }
}

fn c_len(bytes: &[u8]) -> usize {
    bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len())
}

/// Writes `text` into our OSD slot (None clears and frees the slot).
pub fn write(text: Option<&str>) -> bool {
    let Some(map) = open() else { return false };
    unsafe {
        let base = map.view.Value as *mut u8;
        if *header(base, 0) != SIGNATURE || *header(base, 1) < 0x0002_0000 {
            return false;
        }
        let version = *header(base, 1);
        let entry_size = *header(base, 5) as usize;
        let array_at = *header(base, 6) as usize;
        let count = *header(base, 7) as usize;
        if entry_size < OSD_EX_AT || count == 0 {
            return false;
        }
        let use_ex = version >= 0x0002_0007 && entry_size >= OSD_EX_AT + OSD_EX_LEN;
        // Pass 0: our own slot; pass 1: claim a free one. Slot 0 belongs to RTSS.
        for pass in 0..2 {
            if text.is_none() && pass == 1 {
                break;
            }
            for i in 1..count {
                let entry = base.add(array_at + i * entry_size);
                let owner = std::slice::from_raw_parts_mut(entry.add(OSD_OWNER_AT), 256);
                let owner_len = c_len(owner);
                let ours = &owner[..owner_len] == OWNER;
                if pass == 1 && owner_len == 0 {
                    owner[..OWNER.len()].copy_from_slice(OWNER);
                    owner[OWNER.len()] = 0;
                } else if !ours {
                    continue;
                }
                let (at, len) = if use_ex { (OSD_EX_AT, OSD_EX_LEN) } else { (0, OSD_TEXT) };
                let field = std::slice::from_raw_parts_mut(entry.add(at), len);
                match text {
                    Some(text) => {
                        let bytes = text.as_bytes();
                        let n = bytes.len().min(len - 1);
                        field[..n].copy_from_slice(&bytes[..n]);
                        field[n] = 0;
                    }
                    None => {
                        field[0] = 0;
                        owner.fill(0);
                    }
                }
                *header(base, 8) = (*header(base, 8)).wrapping_add(1);
                return true;
            }
        }
        false
    }
}
