//! CPU temperature from the kernel's hwmon drivers: no root, no helper and
//! no setup. AMD: k10temp or zenpower (Tdie, else Tctl, and each CCD);
//! Intel: coretemp (the package). The Windows paths below are what the
//! callers got before the platform split.

use std::fs;
use std::path::{Path, PathBuf};

use crate::sensors::{HelperStatus, Reading};

const HWMON: &str = "/sys/class/hwmon";

/// The hwmon files of the CPU's temperatures.
#[derive(Debug, Default, Clone, PartialEq)]
struct CpuSensor {
    driver: String,
    /// (label, `tempN_input`) of the CPU temperature.
    cpu: Option<(String, PathBuf)>,
    ccds: Vec<(String, PathBuf)>,
}

/// Finds the CPU's sensor under `root` (/sys/class/hwmon).
fn find_sensor(root: &Path) -> Option<CpuSensor> {
    let mut found: Vec<CpuSensor> = Vec::new();
    for entry in fs::read_dir(root).ok()?.flatten() {
        let dir = entry.path();
        let Ok(driver) = fs::read_to_string(dir.join("name")) else { continue };
        let driver = driver.trim().to_string();
        if !["k10temp", "zenpower", "coretemp"].contains(&driver.as_str()) {
            continue;
        }
        let mut temps: Vec<(String, PathBuf)> = Vec::new();
        for file in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = file.file_name().to_string_lossy().to_string();
            let Some(n) = name.strip_prefix("temp").and_then(|r| r.strip_suffix("_input")) else { continue };
            let label = fs::read_to_string(dir.join(format!("temp{n}_label")))
                .map(|l| l.trim().to_string())
                .unwrap_or_default();
            temps.push((label, file.path()));
        }
        temps.sort_by(|a, b| a.1.cmp(&b.1));
        let pick = |names: &[&str]| temps.iter().find(|(l, _)| names.contains(&l.as_str())).cloned();
        let cpu = match driver.as_str() {
            "coretemp" => pick(&["Package id 0"]),
            _ => pick(&["Tdie"]).or_else(|| pick(&["Tctl"])),
        };
        let ccds = temps.iter().filter(|(l, _)| l.starts_with("Tccd")).cloned().collect();
        found.push(CpuSensor { driver, cpu, ccds });
    }
    // One sensor per CPU package; the first that has a CPU temperature.
    found.into_iter().find(|s| s.cpu.is_some())
}

/// Millidegrees in a hwmon file -> degrees.
fn read_temp(path: &Path) -> Option<f64> {
    let milli: f64 = fs::read_to_string(path).ok()?.trim().parse().ok()?;
    crate::sensors::plausible(milli / 1000.0)
}

/// What the readings come from, for the log ("hwmon k10temp: Tctl, Tccd1").
pub fn source() -> Option<String> {
    let s = find_sensor(Path::new(HWMON))?;
    let mut labels: Vec<&str> = s.cpu.iter().map(|(l, _)| l.as_str()).collect();
    labels.extend(s.ccds.iter().map(|(l, _)| l.as_str()));
    Some(format!("hwmon {}: {}", s.driver, labels.join(", ")))
}

pub fn program_files() -> PathBuf {
    PathBuf::from(r"C:\Program Files")
}

pub fn windows_dir() -> PathBuf {
    PathBuf::from(r"C:\Windows")
}

pub fn system_tool(name: &str) -> PathBuf {
    PathBuf::from(r"C:\Windows\System32").join(name)
}

pub struct Reader {
    sensor: Option<CpuSensor>,
}

impl Reader {
    pub fn new() -> Self {
        Reader { sensor: find_sensor(Path::new(HWMON)) }
    }

    /// Read now (age 0). No CPU sensor: a reading that says so.
    pub fn read(&mut self) -> Option<Reading> {
        let Some(sensor) = &self.sensor else {
            return Some(Reading { status: HelperStatus::UnsupportedCpu, cpu_c: None, ccd_c: Vec::new(), age_ms: 0 });
        };
        Some(Reading {
            status: HelperStatus::Ok,
            cpu_c: sensor.cpu.as_ref().and_then(|(_, p)| read_temp(p)),
            ccd_c: sensor.ccds.iter().filter_map(|(_, p)| read_temp(p)).collect(),
            age_ms: 0,
        })
    }
}

pub fn hold_app_mutex() {}

pub fn run_elevated(_source_dir: &Path, _args: &str) -> Result<(), String> {
    Err("Windows only".into())
}

/// The helper is Windows only.
pub fn helper_main() -> i32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sensor(root: &Path, dir: &str, driver: &str, temps: &[(&str, i64)]) {
        let d = root.join(dir);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("name"), format!("{driver}\n")).unwrap();
        for (i, (label, milli)) in temps.iter().enumerate() {
            fs::write(d.join(format!("temp{}_input", i + 1)), format!("{milli}\n")).unwrap();
            if !label.is_empty() {
                fs::write(d.join(format!("temp{}_label", i + 1)), format!("{label}\n")).unwrap();
            }
        }
    }

    #[test]
    fn finds_the_cpu_among_hwmon_sensors() {
        // As on the 7800X3D test PC: NVMe, board, amdgpu and k10temp sensors.
        let root = tempfile::tempdir().unwrap();
        sensor(root.path(), "hwmon0", "nvme", &[("Composite", 32850)]);
        sensor(root.path(), "hwmon3", "nct6687", &[("CPU", 47000), ("System", 37500)]);
        sensor(root.path(), "hwmon4", "amdgpu", &[("edge", 42000)]);
        sensor(root.path(), "hwmon7", "k10temp", &[("Tctl", 47375), ("Tccd1", 42375)]);
        let s = find_sensor(root.path()).unwrap();
        assert_eq!(s.driver, "k10temp");
        assert_eq!(read_temp(&s.cpu.as_ref().unwrap().1), Some(47.375));
        assert_eq!(s.ccds.len(), 1);
        assert_eq!(read_temp(&s.ccds[0].1), Some(42.375));

        // Intel: the package, not a core.
        let root = tempfile::tempdir().unwrap();
        sensor(root.path(), "hwmon2", "coretemp", &[("Package id 0", 61000), ("Core 0", 58000), ("Core 1", 66000)]);
        let s = find_sensor(root.path()).unwrap();
        assert_eq!(s.cpu.as_ref().unwrap().0, "Package id 0");

        // No CPU sensor (a VM).
        let root = tempfile::tempdir().unwrap();
        sensor(root.path(), "hwmon0", "nvme", &[("Composite", 32850)]);
        assert_eq!(find_sensor(root.path()), None);
    }
}
