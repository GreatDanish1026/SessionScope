//! GPU readings from the kernel's DRM drivers: AMD (amdgpu) and Intel (i915,
//! xe). NVIDIA cards are listed too, so the game's GPU can be told apart, but
//! read through NVML (`telemetry`).
//!
//! - The GPUs: `/sys/class/drm/card<N>/device`, named by amdgpu's
//!   `product_name` or the PCI id database (`/usr/share/hwdata/pci.ids`).
//! - Load: amdgpu's `gpu_busy_percent`, and per process the engine time in
//!   DRM fdinfo (`drm-engine-<name>: <ns>`, xe: `drm-cycles-<name>` over
//!   `drm-total-cycles-<name>`). Intel has no device-wide figure, so its load
//!   is the busiest engine summed over processes, as Task Manager counts it.
//! - Memory: amdgpu's `mem_info_vram_used`, plus `mem_info_gtt_used` (system
//!   memory the GPU maps) for an integrated GPU, as Windows' shared memory.
//! - Temperature, clocks, fan and power: the device's hwmon. An APU's power
//!   (`PPT`) is the whole chip's, CPU cores included, so it is left out.
//! - Which GPU a game uses: the one its processes keep busy in fdinfo, else
//!   the NVIDIA card whose `/dev/nvidia<minor>` it has open (NVIDIA's DRM
//!   node has no engine times). Proton opens every GPU, so an open device
//!   alone says nothing for AMD or Intel.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::gpu::{Adapter, Perf};

/// Where readings of non-NVIDIA GPUs come from, as Settings shows it.
pub const SOURCE: &str = "Kernel";

/// How often a process's open files are listed again for DRM devices.
const FD_RESCAN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Amd,
    Intel,
    Nvidia,
}

#[derive(Debug, Clone)]
struct Card {
    luid: u64,
    kind: Kind,
    /// `/sys/class/drm/card<N>`
    card: PathBuf,
    /// Its PCI device folder.
    device: PathBuf,
    /// "0000:0e:00.0"
    pci: String,
    vendor: u32,
    device_id: u32,
    integrated: bool,
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn read_num(path: &Path) -> Option<f64> {
    read(path)?.parse().ok()
}

fn hex(path: &Path) -> Option<u32> {
    u32::from_str_radix(read(path)?.trim_start_matches("0x"), 16).ok()
}

/// "dddd:bb:dd.f" -> a number unique to the device, used as its LUID.
fn pci_luid(pci: &str) -> Option<u64> {
    let (domain, rest) = pci.split_once(':')?;
    let (bus, rest) = rest.split_once(':')?;
    let (dev, func) = rest.split_once('.')?;
    let n = |s: &str| u64::from_str_radix(s, 16).ok();
    Some((n(domain)? << 16) | (n(bus)? << 8) | (n(dev)? << 3) | n(func)?)
}

/// "dddd:bb:dd.f" -> (bus, device), as NVML gives it.
fn pci_bus(pci: &str) -> Option<(u32, u32)> {
    let mut parts = pci.split([':', '.']);
    let _domain = parts.next()?;
    let bus = u32::from_str_radix(parts.next()?, 16).ok()?;
    let dev = u32::from_str_radix(parts.next()?, 16).ok()?;
    Some((bus, dev))
}

/// The counter instance prefix gpu.rs parses ("luid_0x00000000_0x00000E00").
fn luid_text(luid: u64) -> String {
    format!("luid_0x{:08X}_0x{:08X}", luid >> 32, luid & 0xFFFF_FFFF)
}

/// The GPUs DRM lists: one per PCI device (`card<N>` only, not its outputs).
fn cards_in(drm: &Path) -> Vec<Card> {
    let Ok(entries) = fs::read_dir(drm) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            n.strip_prefix("card")
                .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    names.sort_by_key(|n| n[4..].parse::<u32>().unwrap_or(u32::MAX));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for name in names {
        let card = drm.join(&name);
        let Ok(device) = fs::canonicalize(card.join("device")) else {
            continue;
        };
        let pci = device
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(luid) = pci_luid(&pci) else { continue }; // not a PCI device (virtual, USB)
        if !seen.insert(luid) {
            continue;
        }
        let driver = fs::read_link(device.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let kind = match driver.as_str() {
            "amdgpu" => Kind::Amd,
            "i915" | "xe" => Kind::Intel,
            "nvidia" | "nouveau" => Kind::Nvidia,
            _ => continue,
        };
        let vendor = hex(&device.join("vendor")).unwrap_or(0);
        let device_id = hex(&device.join("device")).unwrap_or(0);
        let integrated = match kind {
            // An APU's VRAM is a carve-out of system memory (512 MB here).
            Kind::Amd => read_num(&device.join("mem_info_vram_total")).is_some_and(|b| b < 2048.0 * 1_048_576.0),
            // Intel's discrete cards sit on their own PCI bus; integrated ones are 00:02.0.
            Kind::Intel => pci_bus(&pci).is_some_and(|(bus, dev)| bus == 0 && dev == 2),
            Kind::Nvidia => false,
        };
        out.push(Card {
            luid,
            kind,
            card,
            device,
            pci,
            vendor,
            device_id,
            integrated,
        });
    }
    out
}

fn cards() -> Vec<Card> {
    cards_in(Path::new("/sys/class/drm"))
}

/// The PCI id database's name for a device: the marketing name in brackets
/// when there is one ("Raphael [Radeon 610M]" -> "Radeon 610M").
fn pci_name_in(ids: &str, vendor: u32, device: u32) -> Option<String> {
    let vendor_line = format!("{vendor:04x}  ");
    let device_line = format!("\t{device:04x}  ");
    let mut in_vendor = false;
    for line in ids.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            if in_vendor {
                return None;
            }
            in_vendor = line.starts_with(&vendor_line);
            continue;
        }
        if in_vendor {
            if let Some(name) = line.strip_prefix(&device_line) {
                let name = name.trim();
                let bracket = name
                    .find('[')
                    .and_then(|a| name[a + 1..].find(']').map(|b| name[a + 1..a + 1 + b].to_string()));
                return Some(bracket.unwrap_or_else(|| name.to_string()));
            }
        }
    }
    None
}

fn pci_name(vendor: u32, device: u32) -> Option<String> {
    static IDS: OnceLock<Option<String>> = OnceLock::new();
    let ids = IDS.get_or_init(|| {
        [
            "/usr/share/hwdata/pci.ids",
            "/usr/share/misc/pci.ids",
            "/usr/share/pci.ids",
        ]
        .iter()
        .find_map(|p| fs::read_to_string(p).ok())
    });
    pci_name_in(ids.as_deref()?, vendor, device)
}

fn display_name(c: &Card) -> String {
    let brand = match c.kind {
        Kind::Amd => "AMD",
        Kind::Intel => "Intel",
        Kind::Nvidia => "NVIDIA",
    };
    if let Some(name) = read(&c.device.join("product_name")).filter(|n| !n.is_empty()) {
        return name;
    }
    match pci_name(c.vendor, c.device_id) {
        Some(name) if name.starts_with(brand) => name,
        Some(name) => format!("{brand} {name}"),
        None => format!("{brand} GPU ({:04x}:{:04x})", c.vendor, c.device_id),
    }
}

/// NVIDIA cards' memory by PCI (bus, device), from NVML once: sysfs doesn't say.
fn nvidia_memory(bus: Option<(u32, u32)>) -> f64 {
    static TOTALS: OnceLock<Vec<(Option<(u32, u32)>, f64)>> = OnceLock::new();
    let totals = TOTALS.get_or_init(|| {
        super::nvml::Nvml::load()
            .map(|n| n.devices.iter().map(|d| (d.bus, d.total_mb)).collect())
            .unwrap_or_default()
    });
    totals
        .iter()
        .find(|(b, _)| *b == bus && bus.is_some())
        .map(|(_, mb)| *mb)
        .unwrap_or(0.0)
}

/// The largest memory BAR of a PCI device's `resource` file (BAR0-5; the
/// seventh line is the ROM), in MB.
fn largest_bar_mb(resource: &str) -> Option<u64> {
    resource
        .lines()
        .take(6)
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let start = u64::from_str_radix(f.next()?.trim_start_matches("0x"), 16).ok()?;
            let end = u64::from_str_radix(f.next()?.trim_start_matches("0x"), 16).ok()?;
            (end > start).then(|| (end - start + 1) >> 20)
        })
        .max()
}

/// Discrete GPUs with the CPU's window into their memory (the largest BAR,
/// MB) and their memory (MB, 0 when unknown), for the Resizable BAR check.
pub fn bar_windows() -> Vec<(String, u64, u64)> {
    cards()
        .into_iter()
        .filter(|c| !c.integrated)
        .filter_map(|c| {
            let bar = largest_bar_mb(&read(&c.device.join("resource"))?)?;
            let vram = match c.kind {
                Kind::Amd => read_num(&c.device.join("mem_info_vram_total")).map(|b| b / 1_048_576.0).unwrap_or(0.0),
                _ => nvidia_memory(pci_bus(&c.pci)),
            };
            Some((display_name(&c), bar, vram as u64))
        })
        .collect()
}

pub fn adapters() -> Vec<Adapter> {
    let kernel = read(Path::new("/proc/sys/kernel/osrelease")).map(|r| format!("Linux {r}"));
    cards()
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            let bus = pci_bus(&c.pci);
            let dedicated_mb = match c.kind {
                Kind::Amd => read_num(&c.device.join("mem_info_vram_total"))
                    .map(|b| b / 1_048_576.0)
                    .unwrap_or(0.0),
                Kind::Nvidia => nvidia_memory(bus),
                // Intel reports no total here: integrated has none, discrete counts as dedicated.
                Kind::Intel if c.integrated => 0.0,
                Kind::Intel => 4096.0,
            };
            Adapter {
                luid: c.luid,
                name: display_name(&c),
                driver: kernel.clone(),
                vendor: c.vendor,
                bus,
                dedicated_mb,
                handle: i as u32,
            }
        })
        .collect()
}

pub fn close(_: &[Adapter]) {}

fn hwmon(device: &Path) -> Option<PathBuf> {
    fs::read_dir(device.join("hwmon"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join("name").exists())
}

/// A hwmon reading by label ("edge", "pkg"), else the first of that kind.
fn labelled(hw: &Path, kind: &str, labels: &[&str]) -> Option<f64> {
    for n in 1..=8 {
        let label = read(&hw.join(format!("{kind}{n}_label")));
        if label
            .as_deref()
            .is_some_and(|l| labels.iter().any(|w| l.eq_ignore_ascii_case(w)))
        {
            return read_num(&hw.join(format!("{kind}{n}_input")));
        }
    }
    read_num(&hw.join(format!("{kind}1_input")))
}

/// Watts from a hwmon energy counter (µJ), between two reads of the same card.
fn power_from_energy(luid: u64, micro_joules: f64) -> Option<f64> {
    static LAST: Mutex<Option<HashMap<u64, (f64, Instant)>>> = Mutex::new(None);
    let mut last = LAST.lock().ok()?;
    let map = last.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    let previous = map.insert(luid, (micro_joules, now));
    let (before, at) = previous?;
    let secs = now.duration_since(at).as_secs_f64();
    (secs > 0.2 && micro_joules >= before).then(|| (micro_joules - before) / 1e6 / secs)
}

fn intel_clock(c: &Card) -> Option<f64> {
    read_num(&c.card.join("gt_act_freq_mhz"))
        .or_else(|| read_num(&c.card.join("gt/gt0/rps_act_freq_mhz")))
        .or_else(|| read_num(&c.device.join("tile0/gt0/freq0/act_freq")))
}

fn perf_of(c: &Card) -> Perf {
    let hw = hwmon(&c.device);
    let hw = hw.as_deref();
    let temp_c = hw
        .and_then(|h| labelled(h, "temp", &["edge", "pkg"]))
        .map(|m| m / 1000.0)
        .filter(|t| *t > 0.0 && *t < 150.0);
    let fan_rpm = hw.and_then(|h| read_num(&h.join("fan1_input"))).filter(|r| *r > 0.0);
    let fan_pct = hw
        .filter(|h| h.join("fan1_input").exists())
        .and_then(|h| read_num(&h.join("pwm1")))
        .map(|p| (p / 255.0 * 100.0).clamp(0.0, 100.0));
    let mhz = |label: &str| {
        hw.and_then(|h| labelled_exact(h, "freq", label))
            .map(|hz| hz / 1e6)
            .filter(|m| *m > 0.0)
    };
    match c.kind {
        Kind::Amd => Perf {
            temp_c,
            fan_rpm,
            fan_pct,
            clock_mhz: mhz("sclk"),
            mem_clock_mhz: mhz("mclk"),
            power_w: if c.integrated {
                None
            } else {
                hw.and_then(|h| read_num(&h.join("power1_average")).or_else(|| read_num(&h.join("power1_input"))))
                    .map(|uw| uw / 1e6)
                    .filter(|w| *w > 0.0)
            },
        },
        Kind::Intel => Perf {
            temp_c,
            fan_rpm,
            fan_pct,
            clock_mhz: intel_clock(c).filter(|m| *m > 0.0),
            mem_clock_mhz: None,
            power_w: hw
                .and_then(|h| read_num(&h.join("energy1_input")))
                .and_then(|uj| power_from_energy(c.luid, uj))
                .or_else(|| hw.and_then(|h| read_num(&h.join("power1_input"))).map(|uw| uw / 1e6)),
        },
        Kind::Nvidia => Perf::default(),
    }
}

/// A hwmon reading whose label is exactly this one (no fallback).
fn labelled_exact(hw: &Path, kind: &str, label: &str) -> Option<f64> {
    (1..=8).find_map(|n| {
        (read(&hw.join(format!("{kind}{n}_label"))).as_deref() == Some(label))
            .then(|| read_num(&hw.join(format!("{kind}{n}_input"))))
            .flatten()
    })
}

pub fn perf(adapter: &Adapter) -> Perf {
    cards()
        .into_iter()
        .find(|c| c.luid == adapter.luid)
        .map(|c| perf_of(&c))
        .unwrap_or_default()
}

/// One DRM client's engine counters, from fdinfo.
#[derive(Debug, Default, Clone, PartialEq)]
struct Client {
    luid: u64,
    id: u64,
    /// Engine -> busy ns (amdgpu, i915).
    ns: HashMap<String, u64>,
    /// Engine -> (busy cycles, total cycles) (xe).
    cycles: HashMap<String, (u64, u64)>,
}

fn parse_fdinfo(text: &str) -> Option<Client> {
    let mut client = Client::default();
    let mut pdev = None;
    let mut total_cycles: HashMap<String, u64> = HashMap::new();
    let mut busy_cycles: HashMap<String, u64> = HashMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let number = || value.split_whitespace().next().and_then(|v| v.parse::<u64>().ok());
        if key == "drm-pdev" {
            pdev = pci_luid(value);
        } else if key == "drm-client-id" {
            client.id = number()?;
        } else if let Some(engine) = key.strip_prefix("drm-engine-") {
            // "drm-engine-capacity-<name>" is a count of engines, not time.
            if !engine.starts_with("capacity-") {
                client.ns.insert(engine.to_string(), number()?);
            }
        } else if let Some(engine) = key.strip_prefix("drm-total-cycles-") {
            total_cycles.insert(engine.to_string(), number()?);
        } else if let Some(engine) = key.strip_prefix("drm-cycles-") {
            busy_cycles.insert(engine.to_string(), number()?);
        }
    }
    for (engine, busy) in busy_cycles {
        if let Some(total) = total_cycles.get(&engine) {
            client.cycles.insert(engine, (busy, *total));
        }
    }
    client.luid = pdev?;
    Some(client)
}

/// The engine a game's drawing runs on, counted as Windows' "3D" engine type.
fn engine_type(engine: &str) -> String {
    match engine {
        "gfx" | "render" | "rcs" => "3D".into(),
        other => other.replace('_', "-"),
    }
}

/// Busy share per engine between two readings of a client.
fn client_load(before: &Client, after: &Client, wall_ns: f64) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    for (engine, ns) in &after.ns {
        if let (Some(prev), true) = (before.ns.get(engine), wall_ns > 0.0) {
            out.push((
                engine.clone(),
                (ns.saturating_sub(*prev) as f64 / wall_ns * 100.0).clamp(0.0, 100.0),
            ));
        }
    }
    for (engine, (busy, total)) in &after.cycles {
        if let Some((pb, pt)) = before.cycles.get(engine) {
            let dt = total.saturating_sub(*pt);
            if dt > 0 {
                out.push((
                    engine.clone(),
                    (busy.saturating_sub(*pb) as f64 / dt as f64 * 100.0).clamp(0.0, 100.0),
                ));
            }
        }
    }
    out
}

/// The DRM device files a process has open (fd numbers).
fn drm_fds(pid: u32) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| fs::read_link(e.path()).is_ok_and(|t| t.starts_with("/dev/dri/")))
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect()
}

/// The minor numbers of the `/dev/nvidia<N>` files a process has open.
fn nvidia_minors(pid: u32) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    let mut out: Vec<u32> = entries
        .flatten()
        .filter_map(|e| fs::read_link(e.path()).ok())
        .filter_map(|t| t.to_str()?.strip_prefix("/dev/nvidia")?.parse().ok())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// NVIDIA device minor -> its card's LUID (`/proc/driver/nvidia/gpus/<pci>/information`).
fn nvidia_minor_map() -> HashMap<u32, u64> {
    let mut out = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc/driver/nvidia/gpus") else {
        return out;
    };
    for e in entries.flatten() {
        let pci = e.file_name().to_string_lossy().into_owned();
        let Some(luid) = pci_luid(&pci) else { continue };
        let info = fs::read_to_string(e.path().join("information")).unwrap_or_default();
        let minor = info
            .lines()
            .find_map(|l| l.strip_prefix("Device Minor:"))
            .and_then(|m| m.trim().parse().ok());
        if let Some(minor) = minor {
            out.insert(minor, luid);
        }
    }
    out
}

pub struct Counters {
    cards: Vec<Card>,
    engines: Vec<(String, f64)>,
    memory: Vec<(String, f64)>,
    shared: Vec<(String, f64)>,
    /// Open DRM files per process, and when they were listed.
    fds: HashMap<u32, (Vec<u32>, Instant)>,
    /// Each client's counters at the last collect, by (device, client id).
    clients: HashMap<(u64, u64), (Client, Instant)>,
    nvidia_minors: HashMap<u32, u64>,
    /// The game's NVIDIA card, by its pids, and when that was looked up.
    nvidia_of: Option<(Vec<u32>, Option<u64>, Instant)>,
}

impl Counters {
    pub fn open() -> Option<Counters> {
        let cards = cards();
        if cards.is_empty() {
            return None;
        }
        Some(Counters {
            cards,
            engines: Vec::new(),
            memory: Vec::new(),
            shared: Vec::new(),
            fds: HashMap::new(),
            clients: HashMap::new(),
            nvidia_minors: nvidia_minor_map(),
            nvidia_of: None,
        })
    }

    pub fn collect(&mut self) {
        self.engines.clear();
        self.memory.clear();
        self.shared.clear();
        for c in &self.cards {
            let luid = luid_text(c.luid);
            if c.kind != Kind::Amd {
                continue;
            }
            // pid 0 is never a game: the whole device's load, next to the per-process engines.
            if let Some(busy) = read_num(&c.device.join("gpu_busy_percent")) {
                self.engines.push((
                    format!("pid_0_{luid}_phys_0_eng_device_engtype_Device"),
                    busy.clamp(0.0, 100.0),
                ));
            }
            if let Some(used) = read_num(&c.device.join("mem_info_vram_used")) {
                self.memory.push((luid.clone(), used));
            }
            if let Some(gtt) = read_num(&c.device.join("mem_info_gtt_used")) {
                self.shared.push((luid, gtt));
            }
        }
        if self.cards.iter().any(|c| c.kind != Kind::Nvidia) {
            self.collect_clients();
        }
    }

    /// Engine use per process from DRM fdinfo, for AMD and Intel GPUs.
    fn collect_clients(&mut self) {
        let now = Instant::now();
        let Ok(proc_dir) = fs::read_dir("/proc") else { return };
        let pids: Vec<u32> = proc_dir
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect();
        let live: HashSet<u32> = pids.iter().copied().collect();
        self.fds.retain(|pid, _| live.contains(pid));
        let ours: HashSet<u64> = self
            .cards
            .iter()
            .filter(|c| c.kind != Kind::Nvidia)
            .map(|c| c.luid)
            .collect();
        let mut seen: HashMap<(u64, u64), (Client, Instant)> = HashMap::new();
        for pid in pids {
            let entry = self.fds.entry(pid).or_insert_with(|| (Vec::new(), now - FD_RESCAN));
            if now.duration_since(entry.1) >= FD_RESCAN {
                *entry = (drm_fds(pid), now);
            }
            for fd in entry.0.clone() {
                let Ok(text) = fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")) else {
                    continue;
                };
                let Some(client) = parse_fdinfo(&text) else { continue };
                if !ours.contains(&client.luid) {
                    continue;
                }
                let key = (client.luid, client.id);
                // A client shared by several fds or processes counts once, for the first.
                if seen.contains_key(&key) {
                    continue;
                }
                if let Some((before, at)) = self.clients.get(&key) {
                    let wall_ns = now.duration_since(*at).as_nanos() as f64;
                    let luid = luid_text(client.luid);
                    for (engine, pct) in client_load(before, &client, wall_ns) {
                        let kind = engine_type(&engine);
                        self.engines
                            .push((format!("pid_{pid}_{luid}_phys_0_eng_{engine}_engtype_{kind}"), pct));
                    }
                }
                seen.insert(key, (client, now));
            }
        }
        self.clients = seen;
    }

    pub fn engines(&self) -> Vec<(String, f64)> {
        self.engines.clone()
    }

    pub fn adapter_memory(&self) -> Vec<(String, f64)> {
        self.memory.clone()
    }

    pub fn shared_memory(&self) -> Vec<(String, f64)> {
        self.shared.clone()
    }

    /// The NVIDIA card the processes have open, when none of them drew on an
    /// AMD or Intel GPU (NVIDIA's DRM node has no engine times).
    pub fn device_for_pids(&mut self, pids: &[u32]) -> Option<u64> {
        if pids.is_empty() || self.nvidia_minors.is_empty() {
            return None;
        }
        if let Some((cached, luid, at)) = &self.nvidia_of {
            if cached == pids && at.elapsed() < FD_RESCAN {
                return *luid;
            }
        }
        let luid = pids
            .iter()
            .flat_map(|p| nvidia_minors(*p))
            .find_map(|m| self.nvidia_minors.get(&m).copied());
        self.nvidia_of = Some((pids.to_vec(), luid, Instant::now()));
        luid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn largest_bar_is_read_from_the_resource_file() {
        // The RTX 5080's: Resizable BAR on, a 16 GB BAR1.
        let rtx = "0x00000000d8000000 0x00000000dbffffff 0x0000000000040200
0x000000f800000000 0x000000fbffffffff 0x000000000014220c
0x0000000000000000 0x0000000000000000 0x0000000000000000
0x000000fc00000000 0x000000fc01ffffff 0x000000000014220c
0x0000000000000000 0x0000000000000000 0x0000000000000000
0x000000000000f000 0x000000000000f07f 0x0000000000040101
0x00000000dc000000 0x00000000dc07ffff 0x0000000000046200";
        assert_eq!(largest_bar_mb(rtx), Some(16384));
        // Off: a 256 MB window; a larger seventh line (the ROM) doesn't count.
        let off = "0x00000000d0000000 0x00000000dfffffff 0x000000000014220c
0 0 0
0 0 0
0 0 0
0 0 0
0 0 0
0x0000001000000000 0x00000017ffffffff 0x0000000000046200";
        assert_eq!(largest_bar_mb(off), Some(256));
        assert_eq!(largest_bar_mb(""), None);
    }

    #[test]
    fn pci_addresses() {
        assert_eq!(pci_luid("0000:0e:00.0"), Some(0x0e << 8));
        assert_eq!(pci_luid("0000:01:00.1"), Some((1 << 8) | 1));
        assert_eq!(pci_luid("card1"), None);
        assert_eq!(pci_bus("0000:01:00.0"), Some((1, 0)));
        assert_eq!(luid_text(0x0e00), "luid_0x00000000_0x00000E00");
    }

    #[test]
    fn pci_names() {
        let ids = "# comment\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t164e  Raphael [Radeon 610M]\n\t\t1043 8877  sub\n\t744c  Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]\n10de  NVIDIA Corporation\n\t2c02  GB203 [GeForce RTX 5080]\n8086  Intel Corporation\n\t46a6  Alder Lake-P GT2 [Iris Xe Graphics]\n\t1234  Plain name\n";
        assert_eq!(pci_name_in(ids, 0x1002, 0x164e).as_deref(), Some("Radeon 610M"));
        assert_eq!(pci_name_in(ids, 0x10de, 0x2c02).as_deref(), Some("GeForce RTX 5080"));
        assert_eq!(pci_name_in(ids, 0x8086, 0x46a6).as_deref(), Some("Iris Xe Graphics"));
        assert_eq!(pci_name_in(ids, 0x8086, 0x1234).as_deref(), Some("Plain name"));
        assert_eq!(pci_name_in(ids, 0x1002, 0x2c02), None); // NVIDIA's id under AMD
    }

    #[test]
    fn amdgpu_and_xe_fdinfo() {
        let amd = "pos:\t0\ndrm-driver:\tamdgpu\ndrm-client-id:\t74\ndrm-pdev:\t0000:0e:00.0\ndrm-memory-vram:\t12 KiB\ndrm-engine-gfx:\t2000000 ns\ndrm-engine-compute:\t0 ns\ndrm-engine-capacity-gfx:\t1\n";
        let c = parse_fdinfo(amd).unwrap();
        assert_eq!((c.luid, c.id), (0x0e00, 74));
        assert_eq!(c.ns.get("gfx"), Some(&2_000_000));
        assert!(!c.ns.contains_key("capacity-gfx"));
        let later = Client {
            ns: [("gfx".to_string(), 502_000_000)].into(),
            ..c.clone()
        };
        let load = client_load(&c, &later, 1e9);
        assert_eq!(load, vec![("gfx".to_string(), 50.0)]);

        let xe = "drm-driver:\txe\ndrm-client-id:\t9\ndrm-pdev:\t0000:03:00.0\ndrm-cycles-rcs:\t1000\ndrm-total-cycles-rcs:\t10000\ndrm-cycles-bcs:\t0\ndrm-total-cycles-bcs:\t10000\n";
        let x = parse_fdinfo(xe).unwrap();
        let later = Client {
            cycles: [("rcs".to_string(), (4000, 20000)), ("bcs".to_string(), (0, 20000))].into(),
            ..x.clone()
        };
        let mut load = client_load(&x, &later, 0.0);
        load.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(load, vec![("bcs".to_string(), 0.0), ("rcs".to_string(), 30.0)]);
        assert_eq!(engine_type("rcs"), "3D");
        assert_eq!(engine_type("gfx"), "3D");
        assert_eq!(engine_type("video-enhance"), "video-enhance");
        assert!(parse_fdinfo("drm-driver:\tnvidia-drm\n").is_none()); // no pdev
    }

    /// cargo test --lib reads_drm_gpus -- --ignored --nocapture
    #[test]
    #[ignore]
    fn reads_drm_gpus() {
        for a in adapters() {
            eprintln!(
                "{} vendor {:04x} bus {:?} {:.0} MB driver {:?} luid {:x}",
                a.name, a.vendor, a.bus, a.dedicated_mb, a.driver, a.luid
            );
            eprintln!("  {:?}", perf(&a));
        }
        let mut c = Counters::open().expect("a GPU");
        c.collect();
        std::thread::sleep(Duration::from_millis(1000));
        let t0 = Instant::now();
        c.collect();
        eprintln!("collect took {:?}", t0.elapsed());
        let mut busy: Vec<_> = c.engines().into_iter().filter(|(_, v)| *v >= 0.5).collect();
        busy.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (k, v) in busy.iter().take(15) {
            eprintln!("  {k}: {v:.1} %");
        }
        eprintln!("memory {:?}\nshared {:?}", c.adapter_memory(), c.shared_memory());
        let this = c.device_for_pids(&[std::process::id()]);
        eprintln!("nvidia minors {:?}; this process -> {this:?}", c.nvidia_minors);
    }
}
