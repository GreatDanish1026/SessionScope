//! CPU load per core (/proc/stat), RAM (/proc/meminfo) and the CPU's name
//! (/proc/cpuinfo).

use std::fs;

pub struct Cores {
    previous: Vec<(u64, u64)>,
}

impl Cores {
    pub fn new() -> Self {
        Cores { previous: read_cores() }
    }

    /// Logical CPUs the kernel counts (every one, not just those this process
    /// may run on: process CPU use is a share of the whole CPU).
    pub fn count(&self) -> usize {
        self.previous.len()
    }

    /// (mean of cores, busiest core) since the previous call.
    pub fn sample(&mut self) -> Option<(f64, f64)> {
        let now = read_cores();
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

fn read_cores() -> Vec<(u64, u64)> {
    fs::read_to_string("/proc/stat").map(|s| parse_cores(&s)).unwrap_or_default()
}

/// (idle, total) clock ticks per core from /proc/stat's `cpuN` lines. Idle
/// includes iowait; guest time is already inside user and nice.
fn parse_cores(stat: &str) -> Vec<(u64, u64)> {
    stat.lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
        .filter_map(|l| {
            let v: Vec<u64> = l.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
            (v.len() >= 5).then(|| (v[3] + v[4], v.iter().sum()))
        })
        .collect()
}

fn meminfo_kb(key: &str) -> Option<u64> {
    let info = fs::read_to_string("/proc/meminfo").ok()?;
    parse_meminfo_kb(&info, key)
}

fn parse_meminfo_kb(info: &str, key: &str) -> Option<u64> {
    let line = info.lines().find(|l| l.split(':').next() == Some(key))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Memory in use: total minus what is available (as Windows counts it).
pub fn ram_used_mb() -> Option<f64> {
    let total = meminfo_kb("MemTotal")?;
    let available = meminfo_kb("MemAvailable")?;
    Some(total.saturating_sub(available) as f64 / 1024.0)
}

/// Memory the kernel manages (installed memory minus firmware and reserved
/// areas; the installed amount needs root to read).
pub fn ram_total_mb() -> Option<f64> {
    meminfo_kb("MemTotal").map(|kb| kb as f64 / 1024.0)
}

pub fn name() -> Option<String> {
    let info = fs::read_to_string("/proc/cpuinfo").ok()?;
    let line = info.lines().find(|l| l.starts_with("model name"))?;
    Some(line.split_once(':')?.1.trim().to_string()).filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_and_meminfo() {
        let stat = "cpu  72663 88369 35670 1242441 3801 10713 2009 0 0 0\n\
                    cpu0 9935 3375 3076 165728 320 400 147 0 0 0\n\
                    cpu1 12739 26075 8006 132210 750 494 72 0 5 0\n\
                    intr 123 4 5\n";
        assert_eq!(
            parse_cores(stat),
            vec![(165728 + 320, 9935 + 3375 + 3076 + 165728 + 320 + 400 + 147), (132210 + 750, 12739 + 26075 + 8006 + 132210 + 750 + 494 + 72)]
        );
        let info = "MemTotal:       31686728 kB\nMemFree:         1000000 kB\nMemAvailable:   26809788 kB\n";
        assert_eq!(parse_meminfo_kb(info, "MemTotal"), Some(31686728));
        assert_eq!(parse_meminfo_kb(info, "MemAvailable"), Some(26809788));
        assert_eq!(parse_meminfo_kb(info, "Mem"), None);
    }
}
