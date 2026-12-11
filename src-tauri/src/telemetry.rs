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
    /// The GPU's own (dedicated) memory.
    pub vram_total_mb: Option<f64>,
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
    pub ram_total_mb: Option<f64>,
    pub gpu: GpuReading,
    /// The GPU these readings are from, and "NVML" or "Windows".
    pub gpu_name: Option<String>,
    pub gpu_source: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessReading {
    /// Share of the whole CPU (100 = every core busy).
    pub cpu_pct: Option<f64>,
    pub ram_mb: Option<f64>,
    /// Data the game read, MB per second (disk or file cache).
    pub read_mb_s: Option<f64>,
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

/// The GPU being read and where its numbers come from.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuChoice {
    pub name: String,
    pub driver: Option<String>,
    /// "NVML" (NVIDIA's driver library, every field) or "Windows" (load,
    /// VRAM, temperature and memory clock from Windows, any vendor).
    pub source: &'static str,
    luid: Option<u64>,
    nvml_index: Option<usize>,
}

pub struct Telemetry {
    nvml: Option<nvml::Nvml>,
    windows: crate::gpu::WinGpu,
    /// Adapter the games used last; kept while they show no GPU work.
    game_luid: Option<u64>,
    /// The processes that showed that adapter's work.
    game_luid_pids: Vec<u32>,
    choice: Option<GpuChoice>,
    cores: cpu::Cores,
    processes: std::collections::HashMap<u32, ProcessCounters>,
    logical_cpus: usize,
    sensors: crate::sensors::Reader,
}

impl Telemetry {
    pub fn new() -> Self {
        let cores = cpu::Cores::new();
        let logical_cpus = cores.count().max(1);
        let mut t = Telemetry {
            nvml: nvml::Nvml::load(),
            windows: crate::gpu::WinGpu::new(),
            game_luid: None,
            game_luid_pids: Vec::new(),
            choice: None,
            cores,
            processes: Default::default(),
            logical_cpus,
            sensors: crate::sensors::Reader::new(),
        };
        t.choice = t.choose(None);
        t
    }

    /// Picks the adapter (the game's, else the one with the most memory) and
    /// its source: NVML when it is an NVIDIA card NVML can see, else Windows.
    fn choose(&mut self, luid: Option<u64>) -> Option<GpuChoice> {
        let adapter = match luid {
            Some(luid) => self.windows.adapter(luid).cloned(),
            None => self.windows.primary().cloned(),
        };
        let nvml_index = match (&self.nvml, &adapter) {
            (Some(n), Some(a)) if a.vendor == crate::gpu::VENDOR_NVIDIA => n.find(a.bus, &a.name),
            (Some(_), Some(_)) => None,
            // Windows lists no adapters: NVML alone, as before.
            (Some(n), None) => Some(n.largest()),
            (None, _) => None,
        };
        match (nvml_index, adapter) {
            (Some(i), adapter) => {
                let n = self.nvml.as_ref()?;
                Some(GpuChoice {
                    name: n.devices[i].name.clone(),
                    driver: n.driver.clone(),
                    source: "NVML",
                    luid: adapter.map(|a| a.luid),
                    nvml_index: Some(i),
                })
            }
            (None, Some(a)) => Some(GpuChoice { name: a.name, driver: a.driver, source: "Windows", luid: Some(a.luid), nvml_index: None }),
            (None, None) => None,
        }
    }

    /// The GPU currently read (the game's once it has drawn something).
    pub fn gpu(&self) -> Option<&GpuChoice> {
        self.choice.as_ref()
    }

    pub fn gpu_status(&self) -> String {
        let mut parts: Vec<String> = gpu_sources(self.nvml.as_ref(), &self.windows.adapters)
            .into_iter()
            .map(|g| format!("{} ({}, driver {})", g.name, g.source, g.driver.as_deref().unwrap_or("?")))
            .collect();
        if !self.windows.has_counters() {
            parts.push("GPU performance counters unavailable".into());
        }
        if parts.is_empty() {
            "No GPU found: GPU telemetry off".into()
        } else {
            parts.join("; ")
        }
    }

    /// 3D-engine use of one process this second, for an app that is not a
    /// known game. Only while no game is logged (`system` samples then).
    pub fn process_gpu_3d(&mut self, pid: u32) -> Option<f64> {
        if !self.windows.has_counters() {
            return None;
        }
        let usage = self.windows.sample(&[]);
        if usage.load_pct.is_empty() {
            return None; // first sample after a pause
        }
        Some(usage.pid_3d_pct.get(&pid).copied().unwrap_or(0.0))
    }

    /// System-wide readings. `game_pids` are the running games' processes:
    /// the GPU they draw on is the one read.
    pub fn system(&mut self, game_pids: &[u32]) -> SystemReading {
        let (cpu_pct, cpu_max_core_pct) = self.cores.sample().unzip();
        let usage = self.windows.sample(game_pids);
        if usage.busiest_for_pids.is_some() {
            self.game_luid = usage.busiest_for_pids;
            self.game_luid_pids = game_pids.to_vec();
        } else if !game_pids.iter().any(|p| self.game_luid_pids.contains(p)) {
            // Other games now: the last game's GPU says nothing about them.
            self.game_luid = None;
            self.game_luid_pids.clear();
        }
        // With several GPUs, a game that has drawn nothing yet could be on
        // any of them: no GPU readings until it does, rather than another
        // card's numbers in its session.
        let known = self.game_luid.is_some() || game_pids.is_empty() || self.windows.adapters.len() <= 1;
        if let Some(luid) = self.game_luid {
            if self.choice.as_ref().map_or(true, |c| c.luid != Some(luid)) {
                if let Some(choice) = self.choose(Some(luid)) {
                    self.choice = Some(choice);
                }
            }
        }
        let choice = self.choice.as_ref().filter(|_| known);
        let gpu = match choice {
            Some(GpuChoice { nvml_index: Some(i), .. }) => self.nvml.as_ref().map(|n| n.read(*i)).unwrap_or_default(),
            Some(GpuChoice { luid: Some(luid), .. }) => {
                let perf = self.windows.perf(*luid);
                let vram_total_mb = self.windows.adapters.iter().find(|a| a.luid == *luid).map(|a| a.dedicated_mb).filter(|mb| *mb > 0.0);
                GpuReading {
                    pct: usage.load_pct.get(luid).copied(),
                    vram_used_mb: usage.vram_mb.get(luid).copied(),
                    vram_total_mb,
                    temp_c: perf.temp_c,
                    mem_clock_mhz: perf.mem_clock_mhz,
                    ..Default::default()
                }
            }
            _ => GpuReading::default(),
        };
        SystemReading {
            cpu_pct,
            cpu_max_core_pct,
            cpu_temp_c: self.sensors.read().filter(|r| r.age_ms < 3000).and_then(|r| r.cpu_c),
            ram_used_mb: cpu::ram_used_mb(),
            ram_total_mb: cpu::ram_total_mb(),
            gpu,
            gpu_name: choice.map(|c| c.name.clone()),
            gpu_source: choice.map(|c| c.source.to_string()),
        }
    }

    /// CPU use is measured between two calls for the same pid; the first call
    /// for a pid only records the starting point.
    pub fn process(&mut self, pid: u32) -> ProcessReading {
        let now = Instant::now();
        let current = ProcessCounters { cpu: procs::cpu_time(pid), read: procs::read_bytes(pid), at: now };
        let previous = self.processes.insert(pid, current);
        let wall = previous.map(|p| now.duration_since(p.at).as_secs_f64()).filter(|w| *w > 0.2);
        let rate = |before: Option<u64>, after: Option<u64>| -> Option<(u64, f64)> {
            Some((after?.saturating_sub(before?), wall?))
        };
        let cpu_pct = rate(previous.and_then(|p| p.cpu), current.cpu)
            .map(|(busy, wall)| (busy as f64 / 1e7 / wall / self.logical_cpus as f64 * 100.0).clamp(0.0, 100.0));
        let read_mb_s = rate(previous.and_then(|p| p.read), current.read).map(|(bytes, wall)| bytes as f64 / 1_048_576.0 / wall);
        ProcessReading { cpu_pct, ram_mb: procs::working_set(pid).map(|b| b as f64 / 1_048_576.0), read_mb_s }
    }

    /// Drops pids that are no longer watched.
    pub fn retain_processes(&mut self, pids: &[u32]) {
        self.processes.retain(|pid, _| pids.contains(pid));
    }
}

/// A watched process's counters at one reading.
#[derive(Debug, Clone, Copy)]
struct ProcessCounters {
    cpu: Option<u64>,
    read: Option<u64>,
    at: Instant,
}

/// A GPU and where SessionScope reads it from.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuSource {
    pub name: String,
    /// "NVML" or "Windows".
    pub source: &'static str,
    pub driver: Option<String>,
}

fn gpu_sources(nvml: Option<&nvml::Nvml>, adapters: &[crate::gpu::Adapter]) -> Vec<GpuSource> {
    let mut out: Vec<GpuSource> = adapters
        .iter()
        .map(|a| {
            let on_nvml = a.vendor == crate::gpu::VENDOR_NVIDIA && nvml.is_some_and(|n| n.find(a.bus, &a.name).is_some());
            if on_nvml {
                GpuSource { name: a.name.clone(), source: "NVML", driver: nvml.and_then(|n| n.driver.clone()) }
            } else {
                GpuSource { name: a.name.clone(), source: "Windows", driver: a.driver.clone() }
            }
        })
        .collect();
    if out.is_empty() {
        if let Some(n) = nvml {
            out.extend(n.devices.iter().map(|d| GpuSource { name: d.name.clone(), source: "NVML", driver: n.driver.clone() }));
        }
    }
    out
}

/// The PC's GPUs and their reading source (loads NVML briefly; for Settings).
pub fn describe_gpus() -> Vec<GpuSource> {
    gpu_sources(nvml::Nvml::load().as_ref(), &crate::gpu::WinGpu::adapters_only().adapters)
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
    pub fn ram_total_mb() -> Option<f64> {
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
    struct PciInfo {
        bus_id_legacy: [c_char; 16],
        domain: u32,
        bus: u32,
        device: u32,
        pci_device_id: u32,
        pci_subsystem_id: u32,
        bus_id: [c_char; 32],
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

    pub struct NvDevice {
        device: Device,
        pub name: String,
        /// PCI (bus, device), to match the Windows adapter.
        pub bus: Option<(u32, u32)>,
        pub total_mb: f64,
    }

    pub struct Nvml {
        module: HMODULE,
        api: Api,
        pub devices: Vec<NvDevice>,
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

            let pci_fn: Option<unsafe extern "C" fn(Device, *mut PciInfo) -> Ret> =
                symbol(module, "nvmlDeviceGetPciInfo_v3").or_else(|| symbol(module, "nvmlDeviceGetPciInfo_v2"));

            let mut count = 0u32;
            if count_fn(&mut count) != 0 || count == 0 {
                shutdown();
                return None;
            }
            let mut devices = Vec::new();
            for i in 0..count {
                let mut device: Device = std::ptr::null_mut();
                if by_index(i, &mut device) != 0 {
                    continue;
                }
                let mut memory = Memory::default();
                let total = if (api.memory)(device, &mut memory) == 0 { memory.total } else { 0 };
                let mut name = [0 as c_char; 96];
                let name = if name_fn(device, name.as_mut_ptr(), name.len() as u32) == 0 { text(&name) } else { "NVIDIA GPU".into() };
                let bus = pci_fn.and_then(|f| {
                    let mut pci = PciInfo::default();
                    (f(device, &mut pci) == 0).then_some((pci.bus, pci.device))
                });
                devices.push(NvDevice { device, name, bus, total_mb: total as f64 / 1_048_576.0 });
            }
            if devices.is_empty() {
                shutdown();
                return None;
            }
            let driver = driver_fn.and_then(|f| {
                let mut buffer = [0 as c_char; 96];
                (f(buffer.as_mut_ptr(), buffer.len() as u32) == 0).then(|| text(&buffer))
            });
            Some(Nvml { module, api, devices, driver })
        }

        /// The device with the most memory (the gaming card), when nothing
        /// says which GPU the game uses.
        pub fn largest(&self) -> usize {
            (0..self.devices.len()).max_by(|&a, &b| self.devices[a].total_mb.total_cmp(&self.devices[b].total_mb)).unwrap_or(0)
        }

        /// The device on this PCI bus, else the only one with this name.
        pub fn find(&self, bus: Option<(u32, u32)>, name: &str) -> Option<usize> {
            if let Some(bus) = bus {
                if let Some(i) = self.devices.iter().position(|d| d.bus == Some(bus)) {
                    return Some(i);
                }
            }
            let named: Vec<usize> = (0..self.devices.len()).filter(|&i| self.devices[i].name == name).collect();
            (named.len() == 1).then(|| named[0])
        }

        pub fn read(&self, index: usize) -> GpuReading {
            let Some(dev) = self.devices.get(index) else { return GpuReading::default() };
            let d = dev.device;
            let api = &self.api;
            unsafe {
                let u32_of = |f: &dyn Fn(*mut u32) -> Ret| {
                    let mut v = 0u32;
                    (f(&mut v) == 0).then_some(v as f64)
                };
                let mut util = Utilization::default();
                let mut memory = Memory::default();
                let memory_ok = (api.memory)(d, &mut memory) == 0;
                GpuReading {
                    pct: ((api.utilization)(d, &mut util) == 0).then_some(util.gpu as f64),
                    clock_mhz: u32_of(&|p| (api.clock)(d, 0, p)),
                    mem_clock_mhz: u32_of(&|p| (api.clock)(d, 2, p)),
                    temp_c: u32_of(&|p| (api.temperature)(d, 0, p)),
                    power_w: u32_of(&|p| (api.power)(d, p)).map(|mw| mw / 1000.0),
                    vram_used_mb: memory_ok.then(|| memory.used as f64 / 1_048_576.0),
                    vram_total_mb: (memory_ok && memory.total > 0).then(|| memory.total as f64 / 1_048_576.0),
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
    pub struct NvDevice {
        pub name: String,
    }
    pub struct Nvml {
        pub devices: Vec<NvDevice>,
        pub driver: Option<String>,
    }
    impl Nvml {
        pub fn load() -> Option<Nvml> {
            None
        }
        pub fn largest(&self) -> usize {
            0
        }
        pub fn find(&self, _: Option<(u32, u32)>, _: &str) -> Option<usize> {
            None
        }
        pub fn read(&self, _: usize) -> GpuReading {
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
        let s = t.system(&[]);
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

    /// Manual check: start a GPU load on one adapter, then
    /// `SS_GPU_PID=<its pid> cargo test follows_the_games_gpu -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn follows_the_games_gpu() {
        let pid: u32 = std::env::var("SS_GPU_PID").expect("SS_GPU_PID").parse().unwrap();
        let mut t = Telemetry::new();
        eprintln!("before: {:?}", t.gpu().map(|g| (&g.name, g.source)));
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let s = t.system(&[pid]);
            eprintln!("{:?} {:?}: {:?}", s.gpu_name, s.gpu_source, s.gpu);
        }
    }
}

#[cfg(test)]
mod real_totals {
    /// cargo test --lib real_memory_totals -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_memory_totals() {
        let mut t = super::Telemetry::new();
        let _ = t.system(&[]);
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let r = t.system(&[]);
        let pid = std::process::id();
        let _ = t.process(pid);
        let _ = std::fs::read(std::env::current_exe().unwrap());
        std::thread::sleep(std::time::Duration::from_millis(300));
        println!("this test's reads: {:?} MB/s", t.process(pid).read_mb_s);
        println!(
            "GPU {:?} ({:?}): VRAM {:?} / {:?} MB; RAM {:?} / {:?} MB",
            r.gpu_name, r.gpu_source, r.gpu.vram_used_mb, r.gpu.vram_total_mb, r.ram_used_mb, r.ram_total_mb
        );
    }
}
