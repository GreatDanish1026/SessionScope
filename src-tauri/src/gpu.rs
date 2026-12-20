//! GPU readings from the system itself, for every vendor (AMD, Intel, NVIDIA).
//! This describes Windows; on Linux `platform::linux::gpu` fills the same
//! adapter list and counters from the kernel's DRM drivers.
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

use crate::platform::gpu as platform;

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
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) handle: u32,
}

pub const VENDOR_NVIDIA: u32 = 0x10DE;

impl Adapter {
    /// Integrated GPUs have only a small carve-out of dedicated memory.
    pub fn is_integrated(&self) -> bool {
        self.dedicated_mb < 2048.0
    }
}

/// Readings the system has for one adapter (Windows: temperature, fan and
/// memory clock; Linux also the clock, power and fan speed).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Perf {
    pub temp_c: Option<f64>,
    pub fan_rpm: Option<f64>,
    pub mem_clock_mhz: Option<f64>,
    pub clock_mhz: Option<f64>,
    pub power_w: Option<f64>,
    pub fan_pct: Option<f64>,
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
        let (load, mut busiest) = summarize(&engines, pids);
        if busiest.is_none() {
            busiest = counters.device_for_pids(pids);
        }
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

    /// Windows' adapter list and counters. Linux lists no adapters yet (DRM
    /// sysfs comes with the amdgpu back end); NVML is tested in telemetry.
    #[cfg(windows)]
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
