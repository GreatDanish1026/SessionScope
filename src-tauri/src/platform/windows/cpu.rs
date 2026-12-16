//! CPU load per core (NtQuerySystemInformation), RAM (GlobalMemoryStatusEx)
//! and the CPU's name (registry).

use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: i32 = 8;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CoreTimes {
    idle: i64,
    kernel: i64, // includes idle
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
}

pub struct Cores {
    previous: Vec<(u64, u64)>,
}

impl Cores {
    pub fn new() -> Self {
        let mut cores = Cores { previous: Vec::new() };
        cores.previous = cores.read();
        cores
    }

    pub fn count(&self) -> usize {
        self.previous.len()
    }

    fn read(&self) -> Vec<(u64, u64)> {
        let mut buffer = vec![CoreTimes::default(); 256];
        let mut returned = 0u32;
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * std::mem::size_of::<CoreTimes>()) as u32,
                &mut returned,
            )
        };
        if status < 0 {
            return Vec::new();
        }
        let n = returned as usize / std::mem::size_of::<CoreTimes>();
        buffer[..n]
            .iter()
            .map(|c| (c.idle as u64, (c.kernel + c.user) as u64))
            .collect()
    }

    /// (mean of cores, busiest core) since the previous call.
    pub fn sample(&mut self) -> Option<(f64, f64)> {
        let now = self.read();
        let per_core: Vec<f64> = self
            .previous
            .iter()
            .zip(&now)
            .filter_map(|(b, a)| crate::telemetry::busy_pct(*b, *a))
            .collect();
        self.previous = now;
        if per_core.is_empty() {
            return None;
        }
        let mean = per_core.iter().sum::<f64>() / per_core.len() as f64;
        let max = per_core.iter().copied().fold(0.0, f64::max);
        Some((mean, max))
    }
}

pub fn ram_used_mb() -> Option<f64> {
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then(|| (status.ullTotalPhys - status.ullAvailPhys) as f64 / 1_048_576.0)
}

/// Installed memory (what the PC is sold with, as Task Manager's header
/// shows), else what Windows can use.
pub fn ram_total_mb() -> Option<f64> {
    let mut kb = 0u64;
    if unsafe { windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory(&mut kb) } != 0 && kb > 0 {
        return Some(kb as f64 / 1024.0);
    }
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then(|| status.ullTotalPhys as f64 / 1_048_576.0)
}

pub fn name() -> Option<String> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        .ok()?;
    let name: String = key.get_value("ProcessorNameString").ok()?;
    Some(name.trim().to_string())
}
