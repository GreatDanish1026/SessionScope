//! Background monitor thread: scans the library, watches processes every
//! 2 seconds, turns tracker events into database sessions, and tells the UI.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::applog::AppLog;
use crate::games;
use crate::library;
use crate::matcher::Matcher;
use crate::procs;
use crate::tracker::{Event, Observation, Tracker};

const TICK: Duration = Duration::from_secs(2);
const RESCAN_EVERY: Duration = Duration::from_secs(10 * 60);
const CONFIRM_MS: i64 = 10_000;
const GRACE_MS: i64 = 10_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveSession {
    pub game_id: i64,
    pub name: String,
    pub session_id: Option<i64>,
    pub started_at: i64,
    pub exe: String,
    pub pid: u32,
    pub confirmed: bool,
    pub waiting_to_end: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanInfo {
    pub finished_at: i64,
    pub duration_ms: u64,
    pub total: usize,
    pub merged_duplicates: usize,
    pub counts: Vec<(String, usize)>,
}

#[derive(Default)]
struct Shared {
    live: Vec<LiveSession>,
    scan: Option<ScanInfo>,
}

pub struct Monitor {
    shared: Arc<Mutex<Shared>>,
    rescan: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Monitor {
    pub fn start(app: AppHandle, db_path: PathBuf, log: AppLog) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let rescan = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            app,
            db_path,
            log,
            shared: shared.clone(),
            rescan: rescan.clone(),
            stop: stop.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("session-monitor".into())
            .spawn(move || worker.run())
            .expect("spawn monitor thread");
        Monitor { shared, rescan, stop, thread: Mutex::new(Some(thread)) }
    }

    pub fn live(&self) -> Vec<LiveSession> {
        self.shared.lock().map(|s| s.live.clone()).unwrap_or_default()
    }

    pub fn scan_info(&self) -> Option<ScanInfo> {
        self.shared.lock().ok().and_then(|s| s.scan.clone())
    }

    pub fn request_rescan(&self) {
        self.rescan.store(true, Ordering::SeqCst);
    }

    /// Ends running sessions cleanly and waits for the thread (app exit).
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.lock().ok().and_then(|mut t| t.take()) {
            let _ = handle.join();
        }
    }
}

struct Worker {
    app: AppHandle,
    db_path: PathBuf,
    log: AppLog,
    shared: Arc<Mutex<Shared>>,
    rescan: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

/// What we know about a running process (resolved once per pid).
struct ProcInfo {
    exe: String,
    path: Option<String>,
    game_id: Option<i64>,
}

impl Worker {
    fn run(self) {
        let mut conn = match crate::db::open(&self.db_path) {
            Ok(conn) => conn,
            Err(e) => {
                self.log.line(format!("Monitor stopped: {e}"));
                return;
            }
        };
        let recovered = games::recover_interrupted(&conn);
        if recovered > 0 {
            self.log.line(format!("Marked {recovered} unfinished session(s) as interrupted"));
        }

        let own_pid = std::process::id();
        let mut matcher = Matcher::default();
        let mut tracker = Tracker::new(CONFIRM_MS, GRACE_MS);
        let mut cache: HashMap<u32, ProcInfo> = HashMap::new();
        let mut sessions: HashMap<i64, i64> = HashMap::new(); // game id -> session id
        let mut last_scan = Instant::now();

        while !self.stop.load(Ordering::SeqCst) {
            let tick_started = Instant::now();

            if self.rescan.swap(false, Ordering::SeqCst) || last_scan.elapsed() >= RESCAN_EVERY {
                if let Some(m) = self.scan(&mut conn) {
                    matcher = m;
                    cache.clear(); // folders or ignore flags may have changed
                }
                last_scan = Instant::now();
            }

            // Processes: resolve new ones, forget exited ones.
            let snapshot = procs::snapshot();
            let alive: HashSet<u32> = snapshot.iter().map(|p| p.pid).collect();
            cache.retain(|pid, _| alive.contains(pid));
            let mut observations = Vec::new();
            for proc in &snapshot {
                if proc.pid == own_pid || proc.pid <= 4 {
                    continue;
                }
                let stale = cache.get(&proc.pid).is_some_and(|i| i.exe != proc.exe);
                if stale || !cache.contains_key(&proc.pid) {
                    let path = procs::image_path(proc.pid);
                    let game_id = matcher.match_process(&proc.exe, path.as_deref());
                    cache.insert(
                        proc.pid,
                        ProcInfo {
                            exe: proc.exe.clone(),
                            path: path.map(|p| p.to_string_lossy().to_string()),
                            game_id,
                        },
                    );
                }
                let info = &cache[&proc.pid];
                if let Some(game_id) = info.game_id {
                    observations.push(Observation {
                        game_id,
                        pid: proc.pid,
                        exe: proc.exe.clone(),
                        working_set: procs::working_set(proc.pid).unwrap_or(0),
                    });
                }
            }

            let now = games::now_ms();
            let events = tracker.tick(now, &observations);
            let sessions_changed = !events.is_empty();
            for event in events {
                self.apply(&conn, &matcher, &cache, &mut sessions, event);
            }
            self.publish(&matcher, &tracker, &sessions, now, sessions_changed);

            let spent = tick_started.elapsed();
            if spent < TICK {
                // Sleep in short steps so shutdown is quick.
                let mut left = TICK - spent;
                while left > Duration::ZERO && !self.stop.load(Ordering::SeqCst) {
                    let step = left.min(Duration::from_millis(200));
                    std::thread::sleep(step);
                    left -= step;
                }
            }
        }

        for event in tracker.finish_all() {
            self.apply(&conn, &matcher, &cache, &mut sessions, event);
        }
        self.log.line("Monitor stopped");
    }

    fn scan(&self, conn: &mut Connection) -> Option<Matcher> {
        let folders = games::library_folders(conn);
        let result = library::scan_all(&folders);
        let index = match games::sync_library(conn, &result) {
            Ok(index) => index,
            Err(e) => {
                self.log.line(format!("Library sync failed: {e}"));
                return None;
            }
        };
        let counts: Vec<(String, usize)> = result
            .counts
            .iter()
            .map(|(store, n)| (store.as_str().to_string(), *n))
            .collect();
        self.log.line(format!(
            "Library scan: {} games in {} ms ({}), {} duplicate(s) merged",
            result.games.len(),
            result.duration_ms,
            counts
                .iter()
                .filter(|(_, n)| *n > 0)
                .map(|(s, n)| format!("{s} {n}"))
                .collect::<Vec<_>>()
                .join(", "),
            result.merged_duplicates
        ));
        if let Ok(mut shared) = self.shared.lock() {
            shared.scan = Some(ScanInfo {
                finished_at: games::now_ms(),
                duration_ms: result.duration_ms,
                total: result.games.len(),
                merged_duplicates: result.merged_duplicates,
                counts,
            });
        }
        let _ = self.app.emit("library-changed", ());
        Some(Matcher::new(&index))
    }

    fn apply(
        &self,
        conn: &Connection,
        matcher: &Matcher,
        cache: &HashMap<u32, ProcInfo>,
        sessions: &mut HashMap<i64, i64>,
        event: Event,
    ) {
        let name = |id: i64| matcher.game_name(id).unwrap_or("unknown game").to_string();
        let path_of = |pid: u32| cache.get(&pid).and_then(|i| i.path.clone());
        match event {
            Event::Started { game_id, started_at, pid, exe } => {
                match games::start_session(conn, game_id, started_at, &exe, pid) {
                    Ok(session_id) => {
                        sessions.insert(game_id, session_id);
                        games::remember_executable(conn, game_id, &exe, path_of(pid).as_deref());
                        self.log.line(format!(
                            "Game started: {} ({exe}, pid {pid}) session {session_id}",
                            name(game_id)
                        ));
                    }
                    Err(e) => self.log.line(format!("Could not start session: {e}")),
                }
            }
            Event::PrimaryChanged { game_id, pid, exe } => {
                if let Some(session_id) = sessions.get(&game_id) {
                    games::update_session_process(conn, *session_id, &exe, pid);
                    games::remember_executable(conn, game_id, &exe, path_of(pid).as_deref());
                    self.log.line(format!("  {} now runs as {exe} (pid {pid})", name(game_id)));
                }
            }
            Event::Ended { game_id, ended_at } => {
                if let Some(session_id) = sessions.remove(&game_id) {
                    if let Err(e) = games::end_session(conn, session_id, ended_at) {
                        self.log.line(format!("Could not end session: {e}"));
                    }
                    self.log.line(format!("Game ended: {} session {session_id}", name(game_id)));
                }
            }
        }
    }

    fn publish(
        &self,
        matcher: &Matcher,
        tracker: &Tracker,
        sessions: &HashMap<i64, i64>,
        now: i64,
        sessions_changed: bool,
    ) {
        let live: Vec<LiveSession> = tracker
            .live(now)
            .into_iter()
            .map(|g| LiveSession {
                name: matcher.game_name(g.game_id).unwrap_or("unknown game").to_string(),
                session_id: sessions.get(&g.game_id).copied(),
                game_id: g.game_id,
                started_at: g.started_at,
                exe: g.exe,
                pid: g.pid,
                confirmed: g.confirmed,
                waiting_to_end: g.waiting_to_end,
            })
            .collect();
        let changed = match self.shared.lock() {
            Ok(mut shared) if shared.live != live => {
                shared.live = live.clone();
                true
            }
            _ => false,
        };
        if changed {
            let _ = self.app.emit("live-changed", &live);
        }
        if sessions_changed {
            let _ = self.app.emit("sessions-changed", ());
        }
    }
}
