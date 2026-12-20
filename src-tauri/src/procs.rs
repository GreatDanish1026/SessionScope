//! Process enumeration: a cheap list of every process each tick, full image
//! paths and memory only for processes we have not seen before or that belong
//! to a game (see platform::procs).

pub use crate::platform::procs::{cpu_time, image_path, read_bytes, snapshot, steam_app_id, vulkan_layer_enabled, working_set};

#[derive(Debug, Clone)]
pub struct ProcEntry {
    pub pid: u32,
    pub exe: String,
}

#[cfg(test)]
mod tests {
    use crate::games::IndexEntry;
    use crate::matcher::Matcher;
    use crate::tracker::{Observation, Tracker};
    use std::collections::HashMap;

    /// Watches for games as the monitor does (same calls, same tracker
    /// timings) and prints what it sees. Linux: the matcher is built from
    /// the Steam libraries under `SS_STEAM` (default ~/.local/share/Steam).
    /// `SS_WATCH_SECS=300 cargo test watch_games -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn watch_games() {
        let secs: u64 = std::env::var("SS_WATCH_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
        let root = std::env::var("SS_STEAM")
            .unwrap_or_else(|_| format!("{}/.local/share/Steam", std::env::var("HOME").unwrap()));
        let games = crate::library::steam::scan_from(std::path::Path::new(&root));
        let index: Vec<IndexEntry> = games
            .iter()
            .enumerate()
            .map(|(i, g)| IndexEntry {
                game_id: i as i64 + 1,
                name: g.name.clone(),
                install_dir: g.install_dir.to_string_lossy().to_string(),
                ignored: g.ignored_by_default,
                exe_names: g.exe_hints.clone(),
                exact_exe: None,
                steam_app_id: Some(g.store_id.clone()),
            })
            .collect();
        for g in &index {
            println!("library: {} = {} ({})", g.steam_app_id.as_deref().unwrap(), g.name, g.install_dir);
        }
        let matcher = Matcher::new(&index);
        let mut tracker = Tracker::new(10_000, 10_000);
        let mut cache: HashMap<u32, (String, Option<i64>)> = HashMap::new();
        let start = std::time::Instant::now();
        let mut last_seen: Vec<(u32, String)> = Vec::new();
        while start.elapsed().as_secs() < secs {
            let tick = std::time::Instant::now();
            let snapshot = super::snapshot();
            let alive: std::collections::HashSet<u32> = snapshot.iter().map(|p| p.pid).collect();
            cache.retain(|pid, _| alive.contains(pid));
            let mut observations = Vec::new();
            for proc in &snapshot {
                let stale = cache.get(&proc.pid).is_some_and(|(exe, _)| *exe != proc.exe);
                if stale || !cache.contains_key(&proc.pid) {
                    let path = super::image_path(proc.pid);
                    let app_id = super::steam_app_id(proc.pid);
                    let game_id = matcher.match_launched(&proc.exe, path.as_deref(), app_id.as_deref());
                    if app_id.is_some() || game_id.is_some() {
                        println!(
                            "{:>5.1}s pid {} {:?} app {:?} path {:?} -> {}",
                            start.elapsed().as_secs_f32(),
                            proc.pid,
                            proc.exe,
                            app_id,
                            path,
                            game_id.and_then(|id| matcher.game_name(id)).unwrap_or("-")
                        );
                    }
                    cache.insert(proc.pid, (proc.exe.clone(), game_id));
                }
                if let Some(game_id) = cache[&proc.pid].1 {
                    observations.push(Observation {
                        game_id,
                        pid: proc.pid,
                        exe: proc.exe.clone(),
                        working_set: super::working_set(proc.pid).unwrap_or(0),
                    });
                }
            }
            let now = crate::games::now_ms();
            for event in tracker.tick(now, &observations) {
                println!("{:>5.1}s EVENT {event:?}", start.elapsed().as_secs_f32());
            }
            let seen: Vec<(u32, String)> = observations.iter().map(|o| (o.pid, o.exe.clone())).collect();
            if seen != last_seen {
                for o in &observations {
                    println!(
                        "{:>5.1}s   game process pid {} {} rss {} MB cpu {:?} read {:?}",
                        start.elapsed().as_secs_f32(),
                        o.pid,
                        o.exe,
                        o.working_set / 1_048_576,
                        super::cpu_time(o.pid),
                        super::read_bytes(o.pid)
                    );
                }
                last_seen = seen;
            }
            std::thread::sleep(std::time::Duration::from_secs(1).saturating_sub(tick.elapsed()));
        }
        for event in tracker.finish_all() {
            println!("EVENT at end {event:?}");
        }
    }
}
