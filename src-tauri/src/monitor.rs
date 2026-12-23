//! Background monitor thread: scans the library, watches processes every
//! second, captures frames with PresentMon while a game runs, turns tracker
//! events into database sessions, and tells the UI.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::applog::AppLog;
use crate::candidates::{self, Candidate};
use crate::capture::Capture;
use crate::framestats::{SecondSample, SessionFrames};
use crate::games;
use crate::library;
use crate::matcher::Matcher;
use crate::setup;
use crate::procs;
use crate::telemetry::{self, HwSample, ProcessReading, SystemReading, Telemetry};
use crate::tracker::{Event, Observation, Tracker};

const TICK: Duration = Duration::from_secs(1);
const RESCAN_EVERY: Duration = Duration::from_secs(10 * 60);
const CONFIRM_MS: i64 = 10_000;
const GRACE_MS: i64 = 10_000;
/// A second is closed once no more of its frames can arrive. PresentMon hands
/// frames over in batches that fall further behind when the CPU is saturated:
/// at 1.5 s a CPU-limited 34-minute TLOU Part I session lost 745 frames
/// (0.6%) as late. Costs only delay of the saved timeline.
const SETTLE_MS: i64 = 3_000;
/// Seconds of FPS kept for the live sparkline.
const HISTORY: usize = 120;
/// Wait before restarting a PresentMon that exited on its own.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// Samples are written in batches.
const FLUSH_EVERY: Duration = Duration::from_secs(5);
/// Running summaries are saved so a crash keeps the session's numbers.
const SUMMARY_EVERY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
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
    /// capturing | waiting | unavailable
    pub capture: String,
    pub capture_detail: Option<String>,
    pub fps: Option<f64>,
    pub displayed_fps: Option<f64>,
    pub frame_p99_ms: Option<f64>,
    pub avg_fps: Option<f64>,
    pub low_1pct_fps: Option<f64>,
    pub stutters: u64,
    /// Last `HISTORY` seconds of FPS (oldest first; None = no frames that second).
    pub fps_history: Vec<Option<f32>>,
    pub system: Option<SystemReading>,
    pub process: Option<ProcessReading>,
    pub gpu_limit: Option<String>,
    /// Most common present mode so far (e.g. "Hardware: Independent Flip").
    pub present_mode: Option<String>,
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
    /// The game the overlay follows (first logged game) and its frames.
    focus: Option<(i64, Arc<Mutex<SessionFrames>>)>,
    /// An unknown full-screen app offered as a game, until answered.
    prompt: Option<Candidate>,
}

pub struct Monitor {
    shared: Arc<Mutex<Shared>>,
    rescan: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Monitor {
    pub fn start(app: AppHandle, db_path: PathBuf, log: AppLog) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let rescan = Arc::new(AtomicBool::new(true));
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            app,
            db_path,
            log,
            shared: shared.clone(),
            rescan: rescan.clone(),
            paused: paused.clone(),
            stop: stop.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("session-monitor".into())
            .spawn(move || worker.run())
            .expect("spawn monitor thread");
        Monitor { shared, rescan, paused, stop, thread: Mutex::new(Some(thread)) }
    }

    pub fn live(&self) -> Vec<LiveSession> {
        self.shared.lock().map(|s| s.live.clone()).unwrap_or_default()
    }

    /// The logged game the overlay follows, with its live frame feed.
    pub fn focus(&self) -> Option<(LiveSession, Arc<Mutex<SessionFrames>>)> {
        let shared = self.shared.lock().ok()?;
        let (id, frames) = shared.focus.as_ref()?;
        let live = shared.live.iter().find(|g| g.game_id == *id)?.clone();
        Some((live, frames.clone()))
    }

    pub fn scan_info(&self) -> Option<ScanInfo> {
        self.shared.lock().ok().and_then(|s| s.scan.clone())
    }

    /// Paused: running sessions end now and no game is detected until resumed.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn request_rescan(&self) {
        self.rescan.store(true, Ordering::SeqCst);
    }

    /// The app currently offered as a game ("Track this as a game?").
    pub fn track_prompt(&self) -> Option<Candidate> {
        self.shared.lock().ok().and_then(|s| s.prompt.clone())
    }

    pub fn clear_track_prompt(&self) {
        if let Ok(mut s) = self.shared.lock() {
            s.prompt = None;
        }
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
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

/// Hardware names stored with every session.
struct HwInfo {
    gpu: Option<String>,
    driver: Option<String>,
    cpu: Option<String>,
}

/// What we know about a running process (resolved once per pid).
struct ProcInfo {
    exe: String,
    path: Option<String>,
    game_id: Option<i64>,
}

/// Frame capture for one running game (exists from first sight, before the
/// session is confirmed, so the first seconds are not lost).
/// First look at a game's DLLs after it starts, then how often again.
const SETUP_FIRST: Duration = Duration::from_secs(15);
const SETUP_EVERY: Duration = Duration::from_secs(60);

struct GameCapture {
    frames: Arc<Mutex<SessionFrames>>,
    capture: Option<Capture>,
    exes: BTreeSet<String>,
    retry_at: Option<Instant>,
    detail: Option<String>,
    last: Option<SecondSample>,
    history: VecDeque<(i64, f32)>,
    pending_frames: Vec<SecondSample>,
    pending_hw: Vec<HwSample>,
    hw: Option<(SystemReading, ProcessReading)>,
    /// GPU name last written to this session (it follows the GPU in use).
    gpu_recorded: Option<String>,
    vram_total_recorded: bool,
    /// Next look at the game's loaded DLLs (setup), and what was logged.
    setup_at: Instant,
    setup_logged: Option<Vec<setup::Item>>,
    last_flush: Instant,
    last_summary: Instant,
}

impl GameCapture {
    fn new(started_at: i64) -> Self {
        GameCapture {
            frames: Arc::new(Mutex::new(SessionFrames::new(started_at))),
            capture: None,
            exes: BTreeSet::new(),
            retry_at: None,
            detail: None,
            last: None,
            history: VecDeque::new(),
            pending_frames: Vec::new(),
            pending_hw: Vec::new(),
            hw: None,
            gpu_recorded: None,
            vram_total_recorded: false,
            setup_at: Instant::now() + SETUP_FIRST,
            setup_logged: None,
            last_flush: Instant::now(),
            last_summary: Instant::now(),
        }
    }

    fn stop(&mut self) {
        if let Some(capture) = self.capture.take() {
            capture.stop();
        }
    }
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
        match crate::idle::mark_loading_once(&conn) {
            Ok(Some((sessions, seconds))) => {
                self.log.line(format!("Loading hitches: {seconds} second(s) in {sessions} stored session(s) left out"))
            }
            Ok(None) => {}
            Err(e) => self.log.line(format!("Could not check stored sessions for loading hitches: {e}")),
        }
        match crate::idle::rescore_drops_once(&conn) {
            Ok(Some((sessions, stutters))) => self.log.line(format!(
                "Frame rate drops: {stutters} false stutter(s) taken out of {sessions} stored session(s)"
            )),
            Ok(None) => {}
            Err(e) => self.log.line(format!("Could not check stored sessions for frame rate drops: {e}")),
        }
        let capture_source = match crate::capture::source(&self.app) {
            Ok(source) => Some(source),
            Err(e) => {
                self.log.line(format!("Frame capture disabled: {e}"));
                None
            }
        };

        let mut telemetry = Telemetry::new();
        let mut hw = HwInfo {
            gpu: telemetry.gpu().map(|g| g.name.clone()),
            driver: telemetry.gpu().and_then(|g| g.driver.clone()),
            cpu: telemetry::cpu_name(),
        };
        self.log.line(format!("Telemetry: {}; CPU {}", telemetry.gpu_status(), hw.cpu.as_deref().unwrap_or("unknown")));

        let own_pid = std::process::id();
        let mut detector = candidates::Detector::default();
        let mut setup_scanner = setup::Scanner::default();
        let mut matcher = Matcher::default();
        let mut tracker = Tracker::new(CONFIRM_MS, GRACE_MS);
        let mut cache: HashMap<u32, ProcInfo> = HashMap::new();
        let mut sessions: HashMap<i64, i64> = HashMap::new(); // game id -> session id
        let mut captures: HashMap<i64, GameCapture> = HashMap::new();
        let mut last_scan = Instant::now();

        while !self.stop.load(Ordering::SeqCst) {
            let tick_started = Instant::now();

            if self.paused.load(Ordering::SeqCst) {
                let events = tracker.finish_all();
                let ended = !events.is_empty();
                for event in events {
                    self.apply(&conn, &matcher, &cache, &hw, &mut sessions, &mut captures, event);
                }
                for (_, mut cap) in captures.drain() {
                    cap.stop();
                }
                if ended {
                    self.log.line("Tracking paused");
                }
                self.publish(&matcher, &tracker, &sessions, &captures, games::now_ms(), ended);
                self.sleep_rest(tick_started);
                continue;
            }

            if self.rescan.swap(false, Ordering::SeqCst) || last_scan.elapsed() >= RESCAN_EVERY {
                if let Some(m) = self.scan(&mut conn) {
                    matcher = m;
                    cache.clear(); // folders or ignore flags may have changed
                }
                last_scan = Instant::now();
            }

            let observations = self.observe(&matcher, &mut cache, own_pid);
            let now = games::now_ms();
            let events = tracker.tick(now, &observations);
            let sessions_changed = !events.is_empty();
            for event in events {
                self.apply(&conn, &matcher, &cache, &hw, &mut sessions, &mut captures, event);
            }

            // Captures follow the tracker: start for new games, refresh exe
            // filters, drop games that never got confirmed.
            let live = tracker.live(now);
            let live_ids: HashSet<i64> = live.iter().map(|g| g.game_id).collect();
            captures.retain(|id, cap| {
                let keep = live_ids.contains(id);
                if !keep {
                    cap.stop();
                }
                keep
            });
            // Hardware: system-wide once, the game's own process per game.
            let game_pids: Vec<u32> = observations
                .iter()
                .filter(|o| live_ids.contains(&o.game_id))
                .map(|o| o.pid)
                .chain(live.iter().map(|g| g.pid))
                .collect();
            let system = (!live.is_empty()).then(|| telemetry.system(&game_pids));
            // The GPU read follows the one the games draw on.
            if let Some(g) = telemetry.gpu() {
                if hw.gpu.as_deref() != Some(g.name.as_str()) {
                    self.log.line(format!("GPU in use: {} ({})", g.name, g.source));
                    hw.gpu = Some(g.name.clone());
                    hw.driver = g.driver.clone();
                }
            }
            telemetry.retain_processes(&live.iter().map(|g| g.pid).collect::<Vec<_>>());
            for game in &live {
                let cap = captures
                    .entry(game.game_id)
                    .or_insert_with(|| GameCapture::new(game.started_at));
                if let Some(source) = &capture_source {
                    let exes: BTreeSet<String> = observations
                        .iter()
                        .filter(|o| o.game_id == game.game_id)
                        .map(|o| o.exe.clone())
                        .collect();
                    self.refresh_capture(source, game.game_id, cap, &exes);
                }
                if let Some(system) = &system {
                    let process = telemetry.process(game.pid);
                    // Not after the game closed (grace period before the session ends).
                    if now >= game.started_at && !game.waiting_to_end {
                        cap.pending_hw.push(HwSample {
                            t_ms: (now - game.started_at) / 1000 * 1000,
                            system: system.clone(),
                            process: process.clone(),
                        });
                    }
                    cap.hw = Some((system.clone(), process));
                }
                if let Some(session_id) = sessions.get(&game.game_id) {
                    if cap.gpu_recorded != hw.gpu && hw.gpu.is_some() {
                        games::set_session_hardware(&conn, *session_id, hw.gpu.as_deref(), hw.driver.as_deref(), hw.cpu.as_deref());
                        cap.gpu_recorded = hw.gpu.clone();
                    }
                    if !cap.vram_total_recorded {
                        if let Some((system, _)) = &cap.hw {
                            if let Some(total) = system.gpu.vram_total_mb {
                                games::set_session_vram_total(&conn, *session_id, system.gpu_name.as_deref(), total);
                                cap.vram_total_recorded = true;
                            }
                        }
                    }
                    // Upscaler and mod DLLs load late (after the menu), so look again now and then.
                    if Instant::now() >= cap.setup_at && !game.waiting_to_end {
                        cap.setup_at = Instant::now() + SETUP_EVERY;
                        if let Some(items) = setup_scanner.scan(game.pid) {
                            games::add_session_setup(&conn, *session_id, &items);
                            if cap.setup_logged.as_ref() != Some(&items) {
                                let list: Vec<String> = items.iter().map(|i| i.label()).collect();
                                self.log.line(format!(
                                    "  Setup: {}",
                                    if list.is_empty() { "no upscaler or mod DLLs".to_string() } else { list.join(", ") }
                                ));
                                if items.iter().any(|i| i.name == setup::LSFG_VK) {
                                    self.log.line("  lsfg-vk is loaded: its generated frames count as presents");
                                }
                                cap.setup_logged = Some(items);
                            }
                        }
                    }
                }
                self.drain(&conn, cap, sessions.get(&game.game_id).copied(), now);
            }

            if live.is_empty() {
                setup_scanner.forget();
                self.look_for_games(&mut conn, &mut matcher, &cache, &mut telemetry, &mut detector, own_pid, now);
            }

            self.publish(&matcher, &tracker, &sessions, &captures, now, sessions_changed);

            self.sleep_rest(tick_started);
        }

        for event in tracker.finish_all() {
            self.apply(&conn, &matcher, &cache, &hw, &mut sessions, &mut captures, event);
        }
        for (_, mut cap) in captures.drain() {
            cap.stop();
        }
        self.log.line("Monitor stopped");
    }

    /// Sleeps out the rest of the tick in short steps (quick shutdown).
    fn sleep_rest(&self, tick_started: Instant) {
        let spent = tick_started.elapsed();
        if spent < TICK {
            let mut left = TICK - spent;
            while left > Duration::ZERO && !self.stop.load(Ordering::SeqCst) {
                let step = left.min(Duration::from_millis(200));
                std::thread::sleep(step);
                left -= step;
            }
        }
    }

    /// Process snapshot -> observations for game processes.
    fn observe(&self, matcher: &Matcher, cache: &mut HashMap<u32, ProcInfo>, own_pid: u32) -> Vec<Observation> {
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
                let app_id = procs::steam_app_id(proc.pid);
                let game_id = matcher.match_launched(&proc.exe, path.as_deref(), app_id.as_deref());
                cache.insert(
                    proc.pid,
                    ProcInfo {
                        exe: proc.exe.clone(),
                        path: path.map(|p| p.to_string_lossy().to_string()),
                        game_id,
                    },
                );
            }
            if let Some(game_id) = cache[&proc.pid].game_id {
                observations.push(Observation {
                    game_id,
                    pid: proc.pid,
                    exe: proc.exe.clone(),
                    working_set: procs::working_set(proc.pid).unwrap_or(0),
                });
            }
        }
        observations
    }

    /// (Re)starts PresentMon when there is none, when the game spawned a new
    /// exe (launcher -> game), or after PresentMon exited (with back-off).
    fn refresh_capture(&self, source: &crate::capture::Source, game_id: i64, cap: &mut GameCapture, exes: &BTreeSet<String>) {
        if exes.is_empty() {
            return;
        }
        let exited = match cap.capture.as_mut() {
            Some(c) => !c.is_running(),
            None => false,
        };
        if exited {
            cap.stop();
            cap.detail = Some("PresentMon stopped unexpectedly; retrying".into());
            cap.retry_at = Some(Instant::now() + RETRY_AFTER);
            self.log.line(format!("  Frame capture for game {game_id} stopped; retrying in 30 s"));
            return;
        }
        let grew = !exes.is_subset(&cap.exes);
        let waiting = cap.retry_at.is_some_and(|t| Instant::now() < t);
        if (cap.capture.is_none() && !waiting) || grew {
            cap.stop();
            cap.exes.extend(exes.iter().cloned());
            let names: Vec<String> = cap.exes.iter().cloned().collect();
            match Capture::start(
                source,
                &format!("SessionScope-{game_id}"),
                &names,
                cap.frames.clone(),
                self.log.clone(),
            ) {
                Ok(c) => {
                    cap.capture = Some(c);
                    cap.retry_at = None;
                    cap.detail = None;
                    self.log.line(format!("  Frame capture on: {}", names.join(", ")));
                }
                Err(e) => {
                    cap.detail = Some(e.clone());
                    cap.retry_at = Some(Instant::now() + RETRY_AFTER);
                    self.log.line(format!("  Frame capture failed: {e}"));
                }
            }
        }
    }

    /// Closes finished seconds; saves them in batches once the session exists
    /// (seconds from before the launch was confirmed wait in memory).
    fn drain(&self, conn: &Connection, cap: &mut GameCapture, session_id: Option<i64>, now: i64) {
        let samples = match cap.frames.lock() {
            Ok(mut frames) => {
                frames.close_until(now, SETTLE_MS);
                frames.take_samples()
            }
            Err(_) => return,
        };
        for s in &samples {
            cap.history.push_back((s.t_ms, s.fps as f32));
        }
        while cap.history.len() > HISTORY {
            cap.history.pop_front();
        }
        if let Some(last) = samples.last() {
            cap.last = Some(last.clone());
        }
        cap.pending_frames.extend(samples);
        if let Some(session_id) = session_id {
            if cap.last_flush.elapsed() >= FLUSH_EVERY {
                self.flush(conn, cap, session_id);
            }
            if cap.last_summary.elapsed() >= SUMMARY_EVERY {
                cap.last_summary = Instant::now();
                self.save_summaries(conn, cap, session_id);
            }
        }
    }

    fn flush(&self, conn: &Connection, cap: &mut GameCapture, session_id: i64) {
        cap.last_flush = Instant::now();
        if let Err(e) = games::insert_samples(conn, session_id, &cap.pending_frames) {
            self.log.line(format!("Could not save samples: {e}"));
        }
        if let Err(e) = games::insert_hw_samples(conn, session_id, &cap.pending_hw) {
            self.log.line(format!("Could not save telemetry: {e}"));
        }
        cap.pending_frames.clear();
        cap.pending_hw.clear();
    }

    /// Frame and hardware summaries from everything so far.
    fn save_summaries(&self, conn: &Connection, cap: &GameCapture, session_id: i64) -> Option<crate::framestats::SessionSummary> {
        let summary = cap.frames.lock().ok().map(|frames| {
            let summary = frames.summary();
            if let Err(e) = games::save_frame_summary(conn, session_id, &summary, frames.histogram()) {
                self.log.line(format!("Could not save frame summary: {e}"));
            }
            summary
        });
        if let Err(e) = games::save_hw_summary(conn, session_id) {
            self.log.line(format!("Could not save hardware summary: {e}"));
        }
        summary
    }

    /// "Track this as a game?": watches the foreground app while no game is
    /// logged and offers it once it qualifies (see candidates.rs).
    #[allow(clippy::too_many_arguments)]
    fn look_for_games(
        &self,
        conn: &mut Connection,
        matcher: &mut Matcher,
        cache: &HashMap<u32, ProcInfo>,
        telemetry: &mut Telemetry,
        detector: &mut candidates::Detector,
        own_pid: u32,
        now: i64,
    ) {
        let fg = crate::overlay::foreground_fullscreen()
            .filter(|(pid, _)| *pid != own_pid)
            .and_then(|(pid, fullscreen)| {
                let info = cache.get(&pid)?;
                let path = info.path.as_ref().map(PathBuf::from);
                Some(candidates::Foreground { pid, exe: info.exe.clone(), path, fullscreen })
            })
            .filter(|f| !matcher.is_known(&f.exe, f.path.as_deref()));
        // GPU counters are read only for an app that could qualify.
        let gpu_3d = fg
            .as_ref()
            .filter(|f| f.fullscreen && f.path.as_deref().is_some_and(|p| candidates::eligible(&f.exe, p)))
            .and_then(|f| telemetry.process_gpu_3d(f.pid));
        let Some(candidate) = detector.tick(now, fg.as_ref(), gpu_3d) else { return };
        if games::is_marked_not_a_game(conn, std::path::Path::new(&candidate.path)) {
            return;
        }
        // A game installed since the last library scan isn't known yet: scan
        // first, so it is logged as the store's game rather than offered (and
        // added by hand as a duplicate).
        if let Some(m) = self.scan(conn) {
            *matcher = m;
            if matcher.is_known(&candidate.exe, Some(std::path::Path::new(&candidate.path))) {
                self.log.line(format!("{} belongs to a game the library scan just found", candidate.exe));
                return;
            }
        }
        self.log.line(format!("Unknown full-screen app using the GPU: {} ({}) - asking whether it is a game", candidate.exe, candidate.path));
        let title = format!("Track {} as a game?", candidate.name);
        if let Ok(mut shared) = self.shared.lock() {
            shared.prompt = Some(candidate);
        }
        let _ = self.app.emit("track-prompt", ());
        if let Err(e) = crate::notify::show(&self.app, &title, "It has been full screen for 30 seconds. Open SessionScope to choose.", None) {
            self.log.line(format!("Track prompt notification failed: {e}"));
        }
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
        hw: &HwInfo,
        sessions: &mut HashMap<i64, i64>,
        captures: &mut HashMap<i64, GameCapture>,
        event: Event,
    ) {
        let name = |id: i64| matcher.game_name(id).unwrap_or("unknown game").to_string();
        let path_of = |pid: u32| cache.get(&pid).and_then(|i| i.path.clone());
        match event {
            Event::Started { game_id, started_at, pid, exe } => {
                match games::start_session(conn, game_id, started_at, &exe, pid) {
                    Ok(session_id) => {
                        sessions.insert(game_id, session_id);
                        games::set_session_hardware(conn, session_id, hw.gpu.as_deref(), hw.driver.as_deref(), hw.cpu.as_deref());
                        games::set_session_version(conn, session_id, game_id, path_of(pid).as_deref());
                        games::remember_executable(conn, game_id, &exe, path_of(pid).as_deref());
                        self.log.line(format!(
                            "Game started: {} ({exe}, pid {pid}) session {session_id}",
                            name(game_id)
                        ));
                        if procs::vulkan_layer_enabled(pid) == Some(false) {
                            self.log.line(format!("  No frames from {exe}: {}", crate::overlay::NO_LAYER));
                        }
                        let read_at = Instant::now();
                        let mut state = crate::pccheck::session_state(&exe, Some(pid));
                        state.extend(crate::dxvk::session_state(conn, game_id));
                        crate::pccheck::save_session_state(conn, session_id, &state);
                        let list: Vec<String> = state.iter().map(|(n, v)| format!("{n}: {v}")).collect();
                        if !list.is_empty() {
                            self.log.line(format!("  PC: {} ({} ms)", list.join(", "), read_at.elapsed().as_millis()));
                        }
                    }
                    Err(e) => self.log.line(format!("Could not start session: {e}")),
                }
            }
            Event::PrimaryChanged { game_id, pid, exe } => {
                if let Some(session_id) = sessions.get(&game_id) {
                    let kind = games::change_session_process(conn, *session_id, &exe, pid, games::now_ms());
                    games::set_session_version(conn, *session_id, game_id, path_of(pid).as_deref());
                    games::remember_executable(conn, game_id, &exe, path_of(pid).as_deref());
                    // Wording kept: `events_from_log` reads "now runs as".
                    self.log.line(format!(
                        "  {} now runs as {exe} (pid {pid}){}",
                        name(game_id),
                        if kind == "restart" { ", restarted" } else { "" }
                    ));
                }
            }
            Event::Ended { game_id, ended_at } => {
                let Some(session_id) = sessions.remove(&game_id) else { return };
                let mut status = "no capture".to_string();
                if let Some(mut cap) = captures.remove(&game_id) {
                    cap.stop();
                    let mut timing = None;
                    let mut hitch_frames = crate::idle::ExactFrames::new();
                    if let Ok(mut frames) = cap.frames.lock() {
                        frames.close_all();
                        let rest = frames.take_samples();
                        cap.pending_frames.extend(rest);
                        timing = Some(frames.timing_report());
                        hitch_frames = frames.take_hitch_frames();
                    }
                    self.flush(conn, &mut cap, session_id);
                    if let Some(summary) = self.save_summaries(conn, &cap, session_id) {
                        // Loading hitches and menus / idle time out of the summary
                        // (re-scores the stored session).
                        let marked = crate::idle::mark(conn, session_id, &hitch_frames, true).unwrap_or_else(|e| {
                            self.log.line(format!("Could not check for loading / menu / idle time: {e}"));
                            crate::idle::Marked::default()
                        });
                        let summary = if marked.total() > 0 { games::rescored_summary(conn, session_id, summary) } else { summary };
                        if let Err(e) = games::save_latency_summary(conn, session_id) {
                            self.log.line(format!("Could not save latency: {e}"));
                        }
                        status = if summary.frames_presented > 0 {
                            self.log.line(format!(
                                "  {} frames: avg {:.1} fps, 1% low {:.1}, 0.1% low {:.1}, {} stutter(s), {}",
                                summary.frames_presented,
                                summary.avg_fps.unwrap_or(0.0),
                                summary.low_1pct_fps.unwrap_or(0.0),
                                summary.low_01pct_fps.unwrap_or(0.0),
                                summary.stutter_count,
                                summary.present_mode.as_deref().unwrap_or("unknown present mode")
                            ));
                            if summary.late_frames > 0 {
                                self.log.line(format!("  {} frame(s) arrived after their second closed, left out", summary.late_frames));
                            }
                            if marked.loading > 0 {
                                self.log.line(format!("  Loading hitches: {} s left out of the stats", marked.loading));
                            }
                            if marked.idle > 0 {
                                self.log.line(format!("  Menu or idle: {} s left out of the stats", marked.idle));
                            }
                            if let Some(report) = timing {
                                self.log.line(format!("  Frame timing: {report}"));
                            }
                            if summary.overflowed > 0 {
                                self.log.line("  Frame data incomplete: PresentMon lost present events, FPS and stutters are unreliable");
                                games::CAPTURE_INCOMPLETE.into()
                            } else {
                                "captured".into()
                            }
                        } else {
                            cap.detail.clone().unwrap_or_else(|| "no frames".into())
                        };
                    }
                }
                games::set_capture_status(conn, session_id, &status);
                if let Err(e) = games::end_session(conn, session_id, ended_at) {
                    self.log.line(format!("Could not end session: {e}"));
                } else {
                    crate::shell::notify_session_end(&self.app, conn, session_id);
                }
                self.log.line(format!("Game ended: {} session {session_id}", name(game_id)));
            }
        }
    }

    fn publish(
        &self,
        matcher: &Matcher,
        tracker: &Tracker,
        sessions: &HashMap<i64, i64>,
        captures: &HashMap<i64, GameCapture>,
        now: i64,
        sessions_changed: bool,
    ) {
        let live: Vec<LiveSession> = tracker
            .live(now)
            .into_iter()
            .map(|g| {
                let cap = captures.get(&g.game_id);
                let summary = cap.and_then(|c| c.frames.lock().ok().map(|f| (f.summary(), f.last_frame_wall_ms())));
                let recent_frames = summary
                    .as_ref()
                    .and_then(|(_, last)| *last)
                    .is_some_and(|t| now - t < 3_000);
                let (capture, detail) = match cap {
                    Some(c) if c.capture.is_some() && recent_frames => ("capturing".to_string(), None),
                    Some(c) if c.capture.is_some() => ("waiting".to_string(), Some("No frames yet (menu, loading or minimised)".to_string())),
                    Some(c) => ("unavailable".to_string(), c.detail.clone()),
                    None => ("unavailable".to_string(), None),
                };
                let last = cap.and_then(|c| c.last.clone()).filter(|_| recent_frames);
                // Sparkline: one slot per second, None for seconds without frames.
                let fps_history = cap
                    .map(|c| {
                        let end = c.history.back().map(|(t, _)| *t).unwrap_or(0);
                        let start = end - (HISTORY as i64 - 1) * 1000;
                        let by_t: HashMap<i64, f32> = c.history.iter().copied().collect();
                        (0..HISTORY as i64)
                            .map(|i| by_t.get(&(start + i * 1000)).copied())
                            .collect()
                    })
                    .unwrap_or_default();
                let summary = summary.map(|(s, _)| s);
                LiveSession {
                    name: matcher.game_name(g.game_id).unwrap_or("unknown game").to_string(),
                    session_id: sessions.get(&g.game_id).copied(),
                    game_id: g.game_id,
                    started_at: g.started_at,
                    exe: g.exe,
                    pid: g.pid,
                    confirmed: g.confirmed,
                    waiting_to_end: g.waiting_to_end,
                    capture,
                    capture_detail: detail,
                    fps: last.as_ref().map(|s| s.fps),
                    displayed_fps: last.as_ref().and_then(|s| s.displayed_fps),
                    frame_p99_ms: last.as_ref().map(|s| s.frame_p99_ms),
                    avg_fps: summary.as_ref().and_then(|s| s.avg_fps),
                    low_1pct_fps: summary.as_ref().and_then(|s| s.low_1pct_fps),
                    stutters: summary.as_ref().map(|s| s.stutter_count).unwrap_or(0),
                    fps_history,
                    system: cap.and_then(|c| c.hw.as_ref()).map(|(s, _)| s.clone()),
                    process: cap.and_then(|c| c.hw.as_ref()).map(|(_, p)| p.clone()),
                    present_mode: summary.as_ref().and_then(|s| s.present_mode.clone()),
                    gpu_limit: cap
                        .and_then(|c| c.hw.as_ref())
                        .and_then(|(s, _)| s.gpu.throttle)
                        .and_then(telemetry::throttle_label)
                        .map(str::to_string),
                }
            })
            .collect();
        let focus = live
            .iter()
            .find(|g| g.confirmed && !g.waiting_to_end)
            .and_then(|g| captures.get(&g.game_id).map(|c| (g.game_id, c.frames.clone())));
        if let Ok(mut shared) = self.shared.lock() {
            shared.focus = focus;
        }
        let changed = match self.shared.lock() {
            Ok(mut shared) if shared.live != live => {
                shared.live = live.clone();
                true
            }
            _ => false,
        };
        if changed {
            let tip = if self.paused.load(Ordering::SeqCst) {
                "SessionScope: tracking paused".to_string()
            } else {
                match live.iter().filter(|g| g.confirmed).map(|g| g.name.as_str()).collect::<Vec<_>>() {
                    names if names.is_empty() => "SessionScope: watching for games".to_string(),
                    names => format!("SessionScope: logging {}", names.join(", ")),
                }
            };
            crate::shell::set_tooltip(&self.app, &tip);
            let _ = self.app.emit("live-changed", &live);
        }
        if sessions_changed {
            let _ = self.app.emit("sessions-changed", ());
        }
    }
}
