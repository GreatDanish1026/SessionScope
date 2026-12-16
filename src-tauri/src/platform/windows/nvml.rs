//! NVIDIA readings through NVML (nvml.dll ships with every NVIDIA driver),
//! loaded at run time so the app still starts on AMD/Intel machines.

use std::ffi::{c_char, c_void, CStr};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

use crate::telemetry::GpuReading;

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
