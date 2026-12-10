//! GPU readings from Windows itself, for every vendor (AMD, Intel, NVIDIA).
//!
//! - Load and VRAM in use: the "GPU Engine" and "GPU Adapter Memory"
//!   performance counters (the numbers Task Manager shows). Load is the
//!   busiest engine of the adapter, each engine summed over all processes.
//! - Temperature, fan and memory clock: the kernel graphics query
//!   D3DKMTQueryAdapterInfo(ADAPTERPERFDATA), answered by WDDM 2.4+ drivers.
//! - Which GPU the game uses: the adapter its own processes keep busiest in
//!   the per-process engine counters. This also tells NVML which card to read
//!   on PCs with several GPUs.

use std::collections::HashMap;

/// A display adapter Windows knows about (software renderers left out).
#[derive(Debug, Clone)]
pub struct Adapter {
    pub luid: u64,
    pub name: String,
    /// Four-part Windows driver version, e.g. 32.0.21045.29003.
    pub driver: Option<String>,
    pub vendor: u32,
    /// PCI (bus, device), to match an NVML device.
    pub bus: Option<(u32, u32)>,
    pub dedicated_mb: f64,
    handle: u32,
}

pub const VENDOR_NVIDIA: u32 = 0x10DE;

impl Adapter {
    /// Integrated GPUs have only a small carve-out of dedicated memory.
    pub fn is_integrated(&self) -> bool {
        self.dedicated_mb < 2048.0
    }
}

/// Readings Windows has for one adapter.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Perf {
    pub temp_c: Option<f64>,
    pub fan_rpm: Option<f64>,
    pub mem_clock_mhz: Option<f64>,
}

/// One counter sample: load and VRAM per adapter, and the game's adapter.
#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub load_pct: HashMap<u64, f64>,
    /// Dedicated memory in use; integrated GPUs add shared system memory,
    /// where they keep almost everything.
    pub vram_mb: HashMap<u64, f64>,
    /// Adapter the given processes used most this second, if any.
    pub busiest_for_pids: Option<u64>,
    /// 3D-engine use per process (summed over its 3D engines on every GPU).
    pub pid_3d_pct: HashMap<u32, f64>,
}

/// 3D-engine use per process.
fn per_process_3d(engines: &[(String, f64)]) -> HashMap<u32, f64> {
    let mut out: HashMap<u32, f64> = HashMap::new();
    for (instance, value) in engines {
        if !instance.ends_with("_engtype_3D") {
            continue;
        }
        if let Some((pid, _, _)) = parse_engine(instance) {
            *out.entry(pid).or_default() += value;
        }
    }
    out
}

/// Parses "luid_0x00000000_0x0000D1C4" out of a counter instance name.
fn parse_luid(instance: &str) -> Option<u64> {
    let rest = &instance[instance.find("luid_0x")? + 7..];
    let high = u32::from_str_radix(rest.get(..8)?, 16).ok()?;
    let rest = rest.get(8..)?.strip_prefix("_0x")?;
    let low = u32::from_str_radix(rest.get(..8)?, 16).ok()?;
    Some(((high as u64) << 32) | low as u64)
}

/// "pid_1234_luid_..._phys_0_eng_3_engtype_3D" -> (pid, luid, engine key).
fn parse_engine(instance: &str) -> Option<(u32, u64, String)> {
    let pid: u32 = instance.strip_prefix("pid_")?.split('_').next()?.parse().ok()?;
    let luid = parse_luid(instance)?;
    let phys = instance.find("_phys_")?;
    let engine = instance[phys..].split("_engtype_").next()?.to_string();
    Some((pid, luid, engine))
}

/// Task Manager's rule: per engine, sum every process; adapter load = the
/// busiest engine. Also returns the adapter the given pids used most.
fn summarize(engines: &[(String, f64)], pids: &[u32]) -> (HashMap<u64, f64>, Option<u64>) {
    let mut per_engine: HashMap<(u64, String), f64> = HashMap::new();
    let mut per_pid_adapter: HashMap<u64, f64> = HashMap::new();
    for (instance, value) in engines {
        let Some((pid, luid, engine)) = parse_engine(instance) else { continue };
        *per_engine.entry((luid, engine)).or_default() += value;
        if pids.contains(&pid) {
            *per_pid_adapter.entry(luid).or_default() += value;
        }
    }
    let mut load: HashMap<u64, f64> = HashMap::new();
    for ((luid, _), value) in per_engine {
        let entry = load.entry(luid).or_default();
        *entry = entry.max(value.min(100.0));
    }
    let busiest = per_pid_adapter
        .into_iter()
        .filter(|(_, v)| *v >= 1.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(luid, _)| luid);
    (load, busiest)
}

pub struct WinGpu {
    pub adapters: Vec<Adapter>,
    counters: Option<platform::Counters>,
    last_collect: Option<std::time::Instant>,
}

impl WinGpu {
    pub fn new() -> Self {
        let mut gpu = WinGpu { adapters: platform::adapters(), counters: platform::Counters::open(), last_collect: None };
        // Rate counters need a first sample to measure from.
        if let Some(c) = &mut gpu.counters {
            c.collect();
            gpu.last_collect = Some(std::time::Instant::now());
        }
        gpu
    }

    /// Adapters only, without the performance counters (for Settings).
    pub fn adapters_only() -> Self {
        WinGpu { adapters: platform::adapters(), counters: None, last_collect: None }
    }

    pub fn has_counters(&self) -> bool {
        self.counters.is_some()
    }

    /// The adapter a game most likely uses when nothing says otherwise:
    /// the one with the most dedicated memory (the discrete card).
    pub fn primary(&self) -> Option<&Adapter> {
        self.adapters.iter().max_by(|a, b| a.dedicated_mb.total_cmp(&b.dedicated_mb))
    }

    pub fn adapter(&mut self, luid: u64) -> Option<&Adapter> {
        if !self.adapters.iter().any(|a| a.luid == luid) {
            // New adapter (hot-plug, driver update): enumerate again.
            platform::close(&self.adapters);
            self.adapters = platform::adapters();
        }
        self.adapters.iter().find(|a| a.luid == luid)
    }

    /// Samples the counters. Load is None right after a long pause, because a
    /// rate counter then averages over the whole pause.
    pub fn sample(&mut self, pids: &[u32]) -> Usage {
        let Some(counters) = &mut self.counters else { return Usage::default() };
        let fresh = self.last_collect.is_some_and(|t| t.elapsed().as_secs_f64() < 3.0);
        counters.collect();
        self.last_collect = Some(std::time::Instant::now());
        let engines = counters.engines();
        let (load, busiest) = summarize(&engines, pids);
        let pid_3d_pct = if fresh { per_process_3d(&engines) } else { HashMap::new() };
        let integrated: Vec<u64> = self.adapters.iter().filter(|a| a.is_integrated()).map(|a| a.luid).collect();
        let shared = counters.shared_memory();
        let vram_mb = counters
            .adapter_memory()
            .into_iter()
            .chain(shared.into_iter().filter(|(instance, _)| parse_luid(instance).is_some_and(|l| integrated.contains(&l))))
            .filter_map(|(instance, bytes)| Some((parse_luid(&instance)?, bytes / 1_048_576.0)))
            .fold(HashMap::new(), |mut m: HashMap<u64, f64>, (luid, mb)| {
                *m.entry(luid).or_default() += mb;
                m
            });
        Usage { load_pct: if fresh { load } else { HashMap::new() }, vram_mb, busiest_for_pids: busiest, pid_3d_pct }
    }

    pub fn perf(&self, luid: u64) -> Perf {
        self.adapters.iter().find(|a| a.luid == luid).map(platform::perf).unwrap_or_default()
    }
}

impl Drop for WinGpu {
    fn drop(&mut self) {
        platform::close(&self.adapters);
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;

    use windows_sys::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
    };

    use super::{Adapter, Perf};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct AdapterInfo {
        handle: u32,
        luid_low: u32,
        luid_high: i32,
        sources: u32,
        precise: i32,
    }

    #[repr(C)]
    struct EnumAdapters2 {
        count: u32,
        adapters: *mut AdapterInfo,
    }

    #[repr(C)]
    struct QueryAdapterInfo {
        handle: u32,
        kind: i32,
        data: *mut c_void,
        size: u32,
    }

    #[repr(C)]
    struct CloseAdapter {
        handle: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct PerfData {
        physical_index: u32,
        memory_frequency: u64,
        max_memory_frequency: u64,
        max_memory_frequency_oc: u64,
        memory_bandwidth: u64,
        pcie_bandwidth: u64,
        fan_rpm: u32,
        power: u32,
        temperature: u32,
        power_state_override: u8,
    }

    #[repr(C)]
    #[derive(Default)]
    struct DeviceIds {
        physical_index: u32,
        vendor: u32,
        device: u32,
        sub_vendor: u32,
        sub_system: u32,
        revision: u32,
        bus_type: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct SegmentSize {
        dedicated_video: u64,
        dedicated_system: u64,
        shared_system: u64,
    }

    const GETSEGMENTSIZE: i32 = 3;
    const ADAPTERADDRESS: i32 = 6;
    const ADAPTERREGISTRYINFO: i32 = 8;
    const ADAPTERTYPE: i32 = 15;
    const PHYSICALADAPTERDEVICEIDS: i32 = 31;
    const KMD_DRIVER_VERSION: i32 = 49;
    const ADAPTERPERFDATA: i32 = 62;

    #[link(name = "gdi32")]
    extern "system" {
        fn D3DKMTEnumAdapters2(args: *mut EnumAdapters2) -> i32;
        fn D3DKMTQueryAdapterInfo(args: *mut QueryAdapterInfo) -> i32;
        fn D3DKMTCloseAdapter(args: *const CloseAdapter) -> i32;
    }

    fn query<T>(handle: u32, kind: i32, out: &mut T) -> bool {
        let mut args = QueryAdapterInfo {
            handle,
            kind,
            data: (out as *mut T).cast(),
            size: std::mem::size_of::<T>() as u32,
        };
        unsafe { D3DKMTQueryAdapterInfo(&mut args) >= 0 }
    }

    pub fn adapters() -> Vec<Adapter> {
        unsafe {
            let mut args = EnumAdapters2 { count: 0, adapters: std::ptr::null_mut() };
            if D3DKMTEnumAdapters2(&mut args) < 0 || args.count == 0 {
                return Vec::new();
            }
            let mut list = vec![AdapterInfo::default(); args.count as usize];
            args.adapters = list.as_mut_ptr();
            if D3DKMTEnumAdapters2(&mut args) < 0 {
                return Vec::new();
            }
            list.truncate(args.count as usize);
            let mut out = Vec::new();
            for info in list {
                let luid = ((info.luid_high as u32 as u64) << 32) | info.luid_low as u64;
                let mut kind = 0u32;
                query(info.handle, ADAPTERTYPE, &mut kind);
                let render = kind & 1 != 0;
                let software = kind & 4 != 0;
                let mut ids = DeviceIds::default();
                query(info.handle, PHYSICALADAPTERDEVICEIDS, &mut ids);
                // Microsoft Basic Render Driver and other software devices.
                if !render || software || ids.vendor == 0x1414 {
                    close_handle(info.handle);
                    continue;
                }
                let mut registry = [0u16; 260 * 4];
                let name = if query(info.handle, ADAPTERREGISTRYINFO, &mut registry) {
                    let end = registry[..260].iter().position(|&c| c == 0).unwrap_or(260);
                    String::from_utf16_lossy(&registry[..end]).trim().to_string()
                } else {
                    String::new()
                };
                let mut version = 0u64;
                let driver = query(info.handle, KMD_DRIVER_VERSION, &mut version).then(|| {
                    format!("{}.{}.{}.{}", version >> 48, (version >> 32) & 0xFFFF, (version >> 16) & 0xFFFF, version & 0xFFFF)
                });
                let mut address = [0u32; 3];
                let bus = query(info.handle, ADAPTERADDRESS, &mut address).then(|| (address[0], address[1]));
                let mut segments = SegmentSize::default();
                query(info.handle, GETSEGMENTSIZE, &mut segments);
                out.push(Adapter {
                    luid,
                    name: if name.is_empty() { "GPU".into() } else { name },
                    driver,
                    vendor: ids.vendor,
                    bus,
                    dedicated_mb: segments.dedicated_video as f64 / 1_048_576.0,
                    handle: info.handle,
                });
            }
            out
        }
    }

    fn close_handle(handle: u32) {
        unsafe {
            D3DKMTCloseAdapter(&CloseAdapter { handle });
        }
    }

    pub fn close(adapters: &[Adapter]) {
        for a in adapters {
            close_handle(a.handle);
        }
    }

    pub fn perf(adapter: &Adapter) -> Perf {
        let mut data = PerfData::default();
        if !query(adapter.handle, ADAPTERPERFDATA, &mut data) {
            return Perf::default();
        }
        // Drivers that do not fill a field leave it at 0.
        let some = |v: f64| (v > 0.0).then_some(v);
        Perf {
            temp_c: some(data.temperature as f64 / 10.0).filter(|t| *t < 150.0),
            fan_rpm: some(data.fan_rpm as f64),
            mem_clock_mhz: some(data.memory_frequency as f64 / 1e6),
        }
    }

    pub struct Counters {
        query: *mut c_void,
        engines: *mut c_void,
        memory: *mut c_void,
        shared: *mut c_void,
    }

    // Only used from the monitor thread.
    unsafe impl Send for Counters {}

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl Counters {
        pub fn open() -> Option<Counters> {
            unsafe {
                let mut query = std::ptr::null_mut();
                if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                    return None;
                }
                let mut engines = std::ptr::null_mut();
                let mut memory = std::ptr::null_mut();
                let mut shared = std::ptr::null_mut();
                let ok = PdhAddEnglishCounterW(query, wide(r"\GPU Engine(*)\Utilization Percentage").as_ptr(), 0, &mut engines) == 0
                    && PdhAddEnglishCounterW(query, wide(r"\GPU Adapter Memory(*)\Dedicated Usage").as_ptr(), 0, &mut memory) == 0
                    && PdhAddEnglishCounterW(query, wide(r"\GPU Adapter Memory(*)\Shared Usage").as_ptr(), 0, &mut shared) == 0;
                if !ok {
                    PdhCloseQuery(query);
                    return None;
                }
                Some(Counters { query, engines, memory, shared })
            }
        }

        pub fn collect(&mut self) {
            unsafe {
                PdhCollectQueryData(self.query);
            }
        }

        fn array(&self, counter: *mut c_void) -> Vec<(String, f64)> {
            unsafe {
                let mut size = 0u32;
                let mut count = 0u32;
                let status = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut());
                if status != PDH_MORE_DATA || size == 0 {
                    return Vec::new();
                }
                // Item structs followed by their name strings, in one buffer.
                let item = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                let mut buffer = vec![0u8; size as usize + item];
                let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
                    return Vec::new();
                }
                (0..count as usize)
                    .filter_map(|i| {
                        let it = &*items.add(i);
                        // 0 = valid, 1 = new data.
                        if it.FmtValue.CStatus > 1 || it.szName.is_null() {
                            return None;
                        }
                        let mut len = 0;
                        while *it.szName.add(len) != 0 {
                            len += 1;
                        }
                        let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, len));
                        Some((name, it.FmtValue.Anonymous.doubleValue))
                    })
                    .collect()
            }
        }

        pub fn engines(&self) -> Vec<(String, f64)> {
            self.array(self.engines)
        }

        pub fn adapter_memory(&self) -> Vec<(String, f64)> {
            self.array(self.memory)
        }

        pub fn shared_memory(&self) -> Vec<(String, f64)> {
            self.array(self.shared)
        }
    }

    impl Drop for Counters {
        fn drop(&mut self) {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{Adapter, Perf};
    pub fn adapters() -> Vec<Adapter> {
        Vec::new()
    }
    pub fn close(_: &[Adapter]) {}
    pub fn perf(_: &Adapter) -> Perf {
        Perf::default()
    }
    pub struct Counters;
    impl Counters {
        pub fn open() -> Option<Counters> {
            None
        }
        pub fn collect(&mut self) {}
        pub fn engines(&self) -> Vec<(String, f64)> {
            Vec::new()
        }
        pub fn adapter_memory(&self) -> Vec<(String, f64)> {
            Vec::new()
        }
        pub fn shared_memory(&self) -> Vec<(String, f64)> {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_counter_instances() {
        assert_eq!(parse_luid("luid_0x00000000_0x0000D1C4_phys_0"), Some(0xD1C4));
        assert_eq!(parse_luid("luid_0x00000001_0x00000002_phys_0"), Some((1 << 32) | 2));
        assert_eq!(
            parse_engine("pid_1234_luid_0x00000000_0x0000D1C4_phys_0_eng_3_engtype_3D"),
            Some((1234, 0xD1C4, "_phys_0_eng_3".to_string()))
        );
        assert_eq!(parse_engine("garbage"), None);
    }

    #[test]
    fn load_is_busiest_engine_summed_over_processes() {
        let a = "luid_0x00000000_0x0000000A";
        let b = "luid_0x00000000_0x0000000B";
        let engines = vec![
            (format!("pid_10_{a}_phys_0_eng_0_engtype_3D"), 40.0),
            (format!("pid_20_{a}_phys_0_eng_0_engtype_3D"), 30.0),
            (format!("pid_10_{a}_phys_0_eng_5_engtype_Copy"), 50.0),
            (format!("pid_30_{b}_phys_0_eng_0_engtype_3D"), 90.0),
            (format!("pid_10_{b}_phys_0_eng_1_engtype_Copy"), 2.0),
        ];
        let (load, busiest) = summarize(&engines, &[10]);
        assert_eq!(load[&0xA], 70.0); // 3D: 40 + 30, beats Copy 50
        assert_eq!(load[&0xB], 90.0);
        assert_eq!(busiest, Some(0xA)); // pid 10: 90 on A vs 2 on B
        let (_, none) = summarize(&engines, &[99]);
        assert_eq!(none, None);
        let per_pid = per_process_3d(&engines);
        assert_eq!(per_pid[&10], 40.0); // Copy engine left out
        assert_eq!(per_pid[&30], 90.0);
        assert_eq!(per_pid.get(&20), Some(&30.0));
    }

    #[test]
    fn reads_this_machine() {
        let mut gpu = WinGpu::new();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let usage = gpu.sample(&[std::process::id()]);
        for a in &gpu.adapters {
            eprintln!(
                "{} vendor {:04x} bus {:?} {:.0} MB driver {:?} luid {:x} load {:?} vram {:?} {:?}",
                a.name,
                a.vendor,
                a.bus,
                a.dedicated_mb,
                a.driver,
                a.luid,
                usage.load_pct.get(&a.luid),
                usage.vram_mb.get(&a.luid),
                gpu.perf(a.luid)
            );
        }
        assert!(!gpu.adapters.is_empty(), "at least one GPU");
        assert!(gpu.has_counters(), "GPU performance counters");
    }
}
