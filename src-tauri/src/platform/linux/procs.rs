//! Processes: stand-ins until the /proc back end (step 3).

use crate::procs::ProcEntry;
use std::path::PathBuf;

pub fn snapshot() -> Vec<ProcEntry> {
    Vec::new()
}

pub fn image_path(_pid: u32) -> Option<PathBuf> {
    None
}

pub fn working_set(_pid: u32) -> Option<u64> {
    None
}

pub fn cpu_time(_pid: u32) -> Option<u64> {
    None
}

pub fn read_bytes(_pid: u32) -> Option<u64> {
    None
}

/// The files (exe and DLLs) loaded in a process; None if it cannot be read.
pub fn modules(_pid: u32) -> Option<Vec<PathBuf>> {
    None
}

/// Child processes have no console window to hide.
pub fn no_console_window(_cmd: &mut std::process::Command) {}

/// No share modes on Linux.
pub fn share_read_only(_options: &mut std::fs::OpenOptions) {}
