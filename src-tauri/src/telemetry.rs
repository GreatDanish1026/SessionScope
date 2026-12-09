//! Hardware telemetry, read once per second while a game runs.
//!
//! - GPU: NVML (nvml.dll ships with every NVIDIA driver), loaded at run time so
//!   the app still starts on AMD/Intel machines (GPU columns stay empty there).
//! - CPU: per-core busy time from NtQuerySystemInformation; total = mean of
//!   cores, plus the busiest core (a game limited by one thread shows ~100%
//!   there while the total looks idle).
//! - Memory: system RAM in use, and the game process's working set and CPU use.

use std::time::Instant;

use serde::Serialize;

use crate::procs;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GpuReading {
    pub pct: Option<f64>,
    pub clock_mhz: Option<f64>,
    pub mem_clock_mhz: Option<f64>,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
    pub vram_used_mb: Option<f64>,
    pub fan_pct: Option<f64>,
    /// NVML clock-event (throttle) reason bits; 0 = running free.
    pub throttle: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SystemReading {
    pub cpu_pct: Option<f64>,
    pub cpu_max_core_pct: Option<f64>,
    /// CPU temperature from the sensor helper (None when it is not set up).
    pub cpu_temp_c: Option<f64>,
    pub ram_used_mb: Option<f64>,
    pub gpu: GpuReading,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessReading {
    /// Share of the whole CPU (100 = every core busy).
    pub cpu_pct: Option<f64>,
    pub ram_mb: Option<f64>,
}

/// One second of hardware readings for a session.
#[derive(Debug, Clone)]
pub struct HwSample {
    pub t_ms: i64,
    pub system: SystemReading,
    pub process: ProcessReading,
}

/// Throttle bits worth a warning. The SW power cap (0x4) is left out: NVIDIA
/// cards report it almost constantly under full load as part of normal boost
/// (an RTX 5080 showed it for a whole Resonance session). Idle, app clocks
/// and display clock settings are normal states too.
const THROTTLE_THERMAL: u64 = 0x20 | 0x40; // SW / HW thermal slowdown
const THROTTLE_HW: u64 = 0x8 | 0x80; // HW slowdown, HW power brake

/// Plain-language GPU limiter, if any.
pub fn throttle_label(bits: u64) -> Option<&'static str> {
    if bits & THROTTLE_THERMAL != 0 {
        Some("Thermal limit")
    } else if bits & THROTTLE_HW != 0 {
        Some("Hardware slowdown")
    } else {
        None
    }
}

pub struct Telemetry {
    gpu: Option<nvml::Nvml>,
    cores: cpu::Cores,
    processes: std::collections::HashMap<u32, (u64, Instant)>,
    logical_cpus: usize,
    sensors: crate::sensors::Reader,
}

impl Telemetry {
    pub fn new() -> Self {
        let cores = cpu::Cores::new();
        let logical_cpus = cores.count().max(1);
        Telemetry { gpu: nvml::Nvml::load(), cores, processes: Default::default(), logical_cpus, sensors: crate::sensors::Reader::new() }
    }

    pub fn gpu_name(&self) -> Option<String> {
        self.gpu.as_ref().map(|g| g.name.clone())
    }

    pub fn gpu_driver(&self) -> Option<String> {
        self.gpu.as_ref().and_then(|g| g.driver.clone())
    }

    pub fn gpu_status(&self) -> String {
        match &self.gpu {
            Some(g) => format!("{} (NVML, driver {})", g.name, g.driver.as_deref().unwrap_or("?")),
            None => "No NVIDIA GPU found: GPU telemetry off".into(),
        }
    }

    pub fn system(&mut self) -> SystemReading {
        let (cpu_pct, cpu_max_core_pct) = self.cores.sample().unzip();
        SystemReading {
            cpu_pct,
            cpu_max_core_pct,
            cpu_temp_c: self.sensors.read().filter(|r| r.age_ms < 3000).and_then(|r| r.cpu_c),
            ram_used_mb: cpu::ram_used_mb(),
            gpu: self.gpu.as_ref().map(|g| g.read()).unwrap_or_default(),
        }
    }

    /// CPU use is measured between two calls for the same pid; the first call
    /// for a pid only records the starting point.
    pub fn process(&mut self, pid: u32) -> ProcessReading {
        let now = Instant::now();
        let cpu_pct = procs::cpu_time(pid).and_then(|time| {
            let previous = self.processes.insert(pid, (time, now));
            let (before, at) = previous?;
            let wall = now.duration_since(at).as_secs_f64();
            (wall > 0.2).then(|| {
                let busy = time.saturating_sub(before) as f64 / 1e7;
                (busy / wall / self.logical_cpus as f64 * 100.0).clamp(0.0, 100.0)
            })
        });
        ProcessReading { cpu_pct, ram_mb: procs::working_set(pid).map(|b| b as f64 / 1_048_576.0) }
    }

    /// Drops pids that are no longer watched.
    pub fn retain_processes(&mut self, pids: &[u32]) {
        self.processes.retain(|pid, _| pids.contains(pid));
    }
}

pub fn cpu_name() -> Option<String> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_LOCAL_MACHINE;
        let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
            .ok()?;
        let name: String = key.get_value("ProcessorNameString").ok()?;
        Some(name.trim().to_string())
    }
    #[cfg(not(windows))]
    None
}

/// Busy share between two (idle, total) counter readings.
fn busy_pct(before: (u64, u64), after: (u64, u64)) -> Option<f64> {
    let total = after.1.checked_sub(before.1)?;
    let idle = after.0.checked_sub(before.0)?;
    (total > 0).then(|| ((total.saturating_sub(idle)) as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}

#[cfg(windows)]
mod cpu {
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
                .filter_map(|(b, a)| super::busy_pct(*b, *a))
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
}

#[cfg(not(windows))]
mod cpu {
    pub struct Cores;
    impl Cores {
        pub fn new() -> Self {
            Cores
        }
        pub fn count(&self) -> usize {
            1
        }
        pub fn sample(&mut self) -> Option<(f64, f64)> {
            None
        }
    }
    pub fn ram_used_mb() -> Option<f64> {
        None
    }
}

#[cfg(windows)]
mod nvml {
    use std::ffi::{c_char, c_void, CStr};

    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };

    use super::GpuReading;

    type Device = *mut c_void;
    type Ret = i32;

    #[repr(C)]
    #[derive(Default)]
    struct Utilization {
        gpu: u32,
        memory: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Memory {
        total: u64,
        free: u64,
        used: u64,
    }

    struct Api {
        shutdown: unsafe extern "C" fn() -> Ret,
        utilization: unsafe extern "C" fn(Device, *mut Utilization) -> Ret,
        clock: unsafe extern "C" fn(Device, u32, *mut u32) -> Ret,
        temperature: unsafe extern "C" fn(Device, u32, *mut u32) -> Ret,
        power: unsafe extern "C" fn(Device, *mut u32) -> Ret,
        memory: unsafe extern "C" fn(Device, *mut Memory) -> Ret,
        fan: Option<unsafe extern "C" fn(Device, *mut u32) -> Ret>,
        throttle: Option<unsafe extern "C" fn(Device, *mut u64) -> Ret>,
    }

    pub struct Nvml {
        module: HMODULE,
        api: Api,
        device: Device,
        pub name: String,
        pub driver: Option<String>,
    }

    // NVML handles are thread-safe; the struct is only used by the monitor thread.
    unsafe impl Send for Nvml {}

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn symbol<T>(module: HMODULE, name: &str) -> Option<T> {
        let cname = format!("{name}\0");
        let address = GetProcAddress(module, cname.as_ptr())?;
        Some(std::mem::transmute_copy(&address))
    }

    fn text(buffer: &[c_char]) -> String {
        unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().trim().to_string()
    }

    impl Nvml {
        pub fn load() -> Option<Nvml> {
            unsafe {
                let mut module = LoadLibraryExW(wide("nvml.dll").as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                if module.is_null() {
                    let fallback = std::env::var("ProgramFiles").ok()? + r"\NVIDIA Corporation\NVSMI\nvml.dll";
                    module = LoadLibraryExW(wide(&fallback).as_ptr(), std::ptr::null_mut(), 0);
                }
                if module.is_null() {
                    return None;
                }
                match Self::init(module) {
                    Some(nvml) => Some(nvml),
                    None => {
                        FreeLibrary(module);
                        None
                    }
                }
            }
        }

        unsafe fn init(module: HMODULE) -> Option<Nvml> {
            let init: unsafe extern "C" fn() -> Ret = symbol(module, "nvmlInit_v2")?;
            if init() != 0 {
                return None;
            }
            let shutdown: unsafe extern "C" fn() -> Ret = symbol(module, "nvmlShutdown")?;
            let api = (|| {
                Some(Api {
                    shutdown,
                    utilization: symbol(module, "nvmlDeviceGetUtilizationRates")?,
                    clock: symbol(module, "nvmlDeviceGetClockInfo")?,
                    temperature: symbol(module, "nvmlDeviceGetTemperature")?,
                    power: symbol(module, "nvmlDeviceGetPowerUsage")?,
                    memory: symbol(module, "nvmlDeviceGetMemoryInfo")?,
                    fan: symbol(module, "nvmlDeviceGetFanSpeed"),
                    throttle: symbol(module, "nvmlDeviceGetCurrentClocksEventReasons")
                        .or_else(|| symbol(module, "nvmlDeviceGetCurrentClocksThrottleReasons")),
                })
            })();
            let Some(api) = api else {
                shutdown();
                return None;
            };
            let count_fn: unsafe extern "C" fn(*mut u32) -> Ret = symbol(module, "nvmlDeviceGetCount_v2")?;
            let by_index: unsafe extern "C" fn(u32, *mut Device) -> Ret = symbol(module, "nvmlDeviceGetHandleByIndex_v2")?;
            let name_fn: unsafe extern "C" fn(Device, *mut c_char, u32) -> Ret = symbol(module, "nvmlDeviceGetName")?;
            let driver_fn: Option<unsafe extern "C" fn(*mut c_char, u32) -> Ret> = symbol(module, "nvmlSystemGetDriverVersion");

            // Several NVIDIA GPUs: watch the one with the most memory (the gaming card).
            let mut count = 0u32;
            if count_fn(&mut count) != 0 || count == 0 {
                shutdown();
                return None;
            }
            let mut best: Option<(u64, Device)> = None;
            for i in 0..count {
                let mut device: Device = std::ptr::null_mut();
                if by_index(i, &mut device) != 0 {
                    continue;
                }
                let mut memory = Memory::default();
                let total = if (api.memory)(device, &mut memory) == 0 { memory.total } else { 0 };
                if best.map_or(true, |(t, _)| total > t) {
                    best = Some((total, device));
                }
            }
            let Some((_, device)) = best else {
                shutdown();
                return None;
            };
            let mut name = [0 as c_char; 96];
            let name = if name_fn(device, name.as_mut_ptr(), name.len() as u32) == 0 { text(&name) } else { "NVIDIA GPU".into() };
            let driver = driver_fn.and_then(|f| {
                let mut buffer = [0 as c_char; 96];
                (f(buffer.as_mut_ptr(), buffer.len() as u32) == 0).then(|| text(&buffer))
            });
            Some(Nvml { module, api, device, name, driver })
        }

        pub fn read(&self) -> GpuReading {
            let d = self.device;
            let api = &self.api;
            unsafe {
                let u32_of = |f: &dyn Fn(*mut u32) -> Ret| {
                    let mut v = 0u32;
                    (f(&mut v) == 0).then_some(v as f64)
                };
                let mut util = Utilization::default();
                let mut memory = Memory::default();
                GpuReading {
                    pct: ((api.utilization)(d, &mut util) == 0).then_some(util.gpu as f64),
                    clock_mhz: u32_of(&|p| (api.clock)(d, 0, p)),
                    mem_clock_mhz: u32_of(&|p| (api.clock)(d, 2, p)),
                    temp_c: u32_of(&|p| (api.temperature)(d, 0, p)),
                    power_w: u32_of(&|p| (api.power)(d, p)).map(|mw| mw / 1000.0),
                    vram_used_mb: ((api.memory)(d, &mut memory) == 0).then(|| memory.used as f64 / 1_048_576.0),
                    fan_pct: api.fan.and_then(|f| u32_of(&|p| f(d, p))),
                    throttle: api.throttle.and_then(|f| {
                        let mut v = 0u64;
                        (f(d, &mut v) == 0).then_some(v)
                    }),
                }
            }
        }
    }

    impl Drop for Nvml {
        fn drop(&mut self) {
            unsafe {
                (self.api.shutdown)();
                FreeLibrary(self.module);
            }
        }
    }
}

#[cfg(not(windows))]
mod nvml {
    use super::GpuReading;
    pub struct Nvml {
        pub name: String,
        pub driver: Option<String>,
    }
    impl Nvml {
        pub fn load() -> Option<Nvml> {
            None
        }
        pub fn read(&self) -> GpuReading {
            GpuReading::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_share_from_counters() {
        assert_eq!(busy_pct((100, 1000), (150, 1100)), Some(50.0));
        assert_eq!(busy_pct((100, 1000), (100, 1000)), None);
        assert_eq!(busy_pct((100, 1000), (90, 1100)), None); // counter went back
    }

    #[test]
    fn reads_this_machine() {
        let mut t = Telemetry::new();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let s = t.system();
        assert!(s.cpu_pct.is_some(), "per-core CPU counters");
        assert!(s.ram_used_mb.unwrap_or(0.0) > 100.0);
        let pid = std::process::id();
        t.process(pid);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let p = t.process(pid);
        assert!(p.cpu_pct.is_some() && p.ram_mb.is_some());
        assert!(cpu_name().is_some());
        eprintln!("{}\n{s:#?}\n{p:#?}", t.gpu_status());
    }
}
