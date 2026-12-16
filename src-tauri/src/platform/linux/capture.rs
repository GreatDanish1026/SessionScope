//! Linux: frames from the SessionScope Vulkan layer (`linux-layer/`), which
//! runs inside each game started with `SESSIONSCOPE_LAYER=1` and writes the
//! time of every present to `/dev/shm/sessionscope-<pid>` (layout in
//! `linux-layer/src/shm.h`, mirrored here).
//!
//! One reader thread per game. Every 100 ms it attaches to the blocks of the
//! game's processes (by exe name, as PresentMon filters on Windows), copies
//! the frames it has not seen and hands them to `SessionFrames` as frames
//! with a present interval only: the layer sees presents, not when they
//! reached the screen, nor CPU or GPU time. The busiest swap chain of each
//! second is the game's, as on Windows.
//!
//! Frame generation inside the game (DLSS FG, FSR FG) presents every frame,
//! so the count is what reaches the screen, generated frames included, and
//! they cannot be told apart by timing. A Vulkan layer above ours (lsfg-vk)
//! adds its own generated frames; the setup scan flags it.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::applog::AppLog;
use crate::framestats::{Frame, SessionFrames};
use crate::games::now_ms;

const SHM_DIR: &str = "/dev/shm";
const PREFIX: &str = "sessionscope-";
const POLL: Duration = Duration::from_millis(100);
/// A block whose process is gone is dropped after this long without frames
/// (it may be a game in a container with its own pid numbers).
const GONE_AFTER_MS: i64 = 3_000;

// shm.h, version 1.
const MAGIC: &[u8; 8] = b"SSLAYER1";
const VERSION: u32 = 1;
const OFF_VERSION: usize = 8;
const OFF_HEADER_SIZE: usize = 12;
const OFF_FRAME_SIZE: usize = 16;
const OFF_CAPACITY: usize = 20;
const OFF_PID: usize = 24;
const OFF_PRESENT_MODE: usize = 56;
const OFF_EXE: usize = 64;
const OFF_ARGV0: usize = 320;
const OFF_STEAM_APP_ID: usize = 576;
const OFF_WRITTEN: usize = 656;
const HEADER_MIN: usize = 664;
const FRAME_SIZE: usize = 16;

/// Frame capture is possible once the layer is installed (`make install` in
/// linux-layer, or a package); games still need `SESSIONSCOPE_LAYER=1`.
pub struct Source;

pub fn source(_app: &tauri::AppHandle) -> Result<Source, String> {
    if layer_installed() {
        Ok(Source)
    } else {
        Err("the SessionScope Vulkan layer is not installed".into())
    }
}

/// The layer's manifest is where the Vulkan loader looks for implicit layers.
pub fn layer_installed() -> bool {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        dirs.push(PathBuf::from(data));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(Path::new(&home).join(".local/share"));
    }
    dirs.extend(["/usr/local/share", "/usr/share", "/etc"].map(PathBuf::from));
    dirs.iter().any(|d| d.join("vulkan/implicit_layer.d/sessionscope_layer.json").is_file())
}

/// CLOCK_MONOTONIC in ns: the layer's clock.
fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Wall ms minus monotonic ms, read back to back.
fn clock_offset_ms() -> f64 {
    let mono = monotonic_ns();
    let wall = now_ms();
    wall as f64 - mono as f64 / 1e6
}

fn present_mode_name(mode: u32) -> String {
    match mode {
        0 => "Vulkan: Immediate".into(),
        1 => "Vulkan: Mailbox".into(),
        2 => "Vulkan: FIFO".into(),
        3 => "Vulkan: FIFO relaxed".into(),
        n => format!("Vulkan: mode {n}"),
    }
}

/// One mapped block.
struct Block {
    ptr: *const u8,
    len: usize,
    header_size: usize,
    capacity: u64,
    pid: u32,
    exe: String,
    argv0: String,
    steam_app_id: String,
    /// Frames before this index were read (or skipped).
    seen: u64,
    /// Last present per swap chain, for intervals.
    last: HashMap<u32, u64>,
    last_frame_ms: i64,
}

// The mapping is only read, from the one thread that owns the block.
unsafe impl Send for Block {}

impl Drop for Block {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len) };
    }
}

/// Why a block was not attached.
#[derive(Debug, PartialEq)]
enum OpenError {
    /// Not ready yet (the layer sets the magic last): look again later.
    NotYet,
    /// Not a block this reader can use (other layout version, too small).
    Unusable(String),
}

impl Block {
    fn open(path: &Path) -> Result<Block, OpenError> {
        use std::os::unix::io::AsRawFd;
        let file = fs::File::open(path).map_err(|_| OpenError::NotYet)?;
        let len = file.metadata().map_err(|_| OpenError::NotYet)?.len() as usize;
        if len < HEADER_MIN {
            return Err(OpenError::NotYet);
        }
        let ptr = unsafe {
            libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, file.as_raw_fd(), 0)
        };
        if ptr == libc::MAP_FAILED {
            return Err(OpenError::NotYet);
        }
        let mut block = Block {
            ptr: ptr as *const u8,
            len,
            header_size: 0,
            capacity: 0,
            pid: 0,
            exe: String::new(),
            argv0: String::new(),
            steam_app_id: String::new(),
            seen: 0,
            last: HashMap::new(),
            last_frame_ms: now_ms(),
        };
        if block.bytes(0, 8) != MAGIC {
            return Err(OpenError::NotYet); // dropped: unmapped
        }
        let version = block.u32_at(OFF_VERSION);
        if version != VERSION {
            return Err(OpenError::Unusable(format!("layout version {version}, this SessionScope reads {VERSION}")));
        }
        block.header_size = block.u32_at(OFF_HEADER_SIZE) as usize;
        block.capacity = block.u32_at(OFF_CAPACITY) as u64;
        let frame_size = block.u32_at(OFF_FRAME_SIZE) as usize;
        if block.header_size < HEADER_MIN
            || frame_size != FRAME_SIZE
            || block.capacity == 0
            || len < block.header_size + FRAME_SIZE * block.capacity as usize
        {
            return Err(OpenError::Unusable("unexpected sizes".into()));
        }
        block.pid = block.u32_at(OFF_PID);
        block.exe = block.text(OFF_EXE, 256);
        block.argv0 = block.text(OFF_ARGV0, 256);
        block.steam_app_id = block.text(OFF_STEAM_APP_ID, 16);
        Ok(block)
    }

    fn bytes(&self, offset: usize, n: usize) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr.add(offset), n) }
    }

    fn u32_at(&self, offset: usize) -> u32 {
        unsafe { std::ptr::read_volatile(self.ptr.add(offset) as *const u32) }
    }

    fn text(&self, offset: usize, max: usize) -> String {
        let raw = self.bytes(offset, max);
        let end = raw.iter().position(|b| *b == 0).unwrap_or(max);
        String::from_utf8_lossy(&raw[..end]).into_owned()
    }

    fn written(&self) -> u64 {
        // Published by the layer with release ordering.
        let atomic = unsafe { &*(self.ptr.add(OFF_WRITTEN) as *const AtomicU64) };
        atomic.load(Ordering::Acquire)
    }

    /// (present ns, swap chain) of frame `i`.
    fn frame(&self, i: u64) -> (u64, u32) {
        let at = self.header_size + (i % self.capacity) as usize * FRAME_SIZE;
        unsafe {
            let present = std::ptr::read_volatile(self.ptr.add(at) as *const u64);
            let chain = std::ptr::read_volatile(self.ptr.add(at + 8) as *const u32);
            (present, chain)
        }
    }

    /// The name the game's process goes by in the monitor: argv0's file name
    /// for Wine (a Windows path), else the program's file name.
    fn matches(&self, names: &HashSet<String>) -> bool {
        [crate::library::file_name_any(&self.argv0), crate::library::file_name_any(&self.exe)]
            .iter()
            .any(|n| !n.is_empty() && names.contains(&n.to_lowercase()))
    }

    /// Starts reading at the first frame presented at or after `from_ns`
    /// (earlier ones belong to before this capture: a capture restarted for a
    /// new exe must not count them twice).
    fn skip_before(&mut self, from_ns: u64) {
        let written = self.written();
        let mut i = written.saturating_sub(self.capacity);
        while i < written && self.frame(i).0 < from_ns {
            i += 1;
        }
        self.seen = i;
    }

    /// Frames written since the last call: (present ns, swap chain). Frames
    /// the layer may have overwritten while they were copied are left out.
    fn take_new(&mut self) -> Vec<(u64, u32)> {
        let written = self.written();
        let from = self.seen.max(written.saturating_sub(self.capacity));
        let mut got: Vec<(u64, u32)> = (from..written).map(|i| self.frame(i)).collect();
        let safe = self.written().saturating_sub(self.capacity);
        if safe > from {
            got.drain(..((safe - from) as usize).min(got.len()));
        }
        self.seen = written;
        got
    }

    fn present_mode(&self) -> String {
        present_mode_name(self.u32_at(OFF_PRESENT_MODE))
    }

    /// Present times -> frames with the interval since the swap chain's
    /// previous present (a swap chain's first present has none and is skipped).
    fn to_frames(&mut self, raw: &[(u64, u32)]) -> Vec<Frame> {
        let mode = self.present_mode();
        let mut out = Vec::with_capacity(raw.len());
        for &(present_ns, chain) in raw {
            let previous = self.last.insert(chain, present_ns);
            let Some(previous) = previous.filter(|p| *p < present_ns) else { continue };
            out.push(Frame {
                pid: self.pid,
                swap_chain: chain.to_string(),
                time_ms: present_ns as f64 / 1e6,
                frame_ms: (present_ns - previous) as f64 / 1e6,
                displayed_ms: None,
                cpu_busy_ms: None,
                gpu_time_ms: None,
                gpu_busy_ms: None,
                runtime: Some("Vulkan".into()),
                present_mode: Some(mode.clone()),
                generated: false,
                pc_latency_ms: None,
                input_latency_ms: None,
            });
        }
        out
    }
}

fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// The reader's state, apart from the thread (tests drive it directly).
struct Reader {
    dir: PathBuf,
    names: HashSet<String>,
    start_ns: u64,
    blocks: HashMap<String, Block>,
    /// Blocks of other processes, or ones that could not be used.
    skipped: HashSet<String>,
}

impl Reader {
    fn new(dir: &Path, exe_names: &[String], start_ns: u64) -> Self {
        Reader {
            dir: dir.to_path_buf(),
            names: exe_names.iter().map(|n| n.to_lowercase()).collect(),
            start_ns,
            blocks: HashMap::new(),
            skipped: HashSet::new(),
        }
    }

    /// Attaches to new blocks of the game's processes; returns what to log.
    fn discover(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        let Ok(entries) = fs::read_dir(&self.dir) else { return notes };
        let mut present = HashSet::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with(PREFIX) {
                continue;
            }
            present.insert(name.clone());
            if self.blocks.contains_key(&name) || self.skipped.contains(&name) {
                continue;
            }
            match Block::open(&entry.path()) {
                Ok(mut block) if block.matches(&self.names) => {
                    block.skip_before(self.start_ns);
                    notes.push(format!(
                        "  Vulkan layer: pid {} ({}), SteamAppId {}, {}",
                        block.pid,
                        crate::library::file_name_any(&block.argv0),
                        if block.steam_app_id.is_empty() { "-" } else { &block.steam_app_id },
                        block.present_mode()
                    ));
                    self.blocks.insert(name, block);
                }
                Ok(_) => {
                    self.skipped.insert(name);
                }
                Err(OpenError::NotYet) => {}
                Err(OpenError::Unusable(why)) => {
                    notes.push(format!("  Vulkan layer block {name} skipped: {why}"));
                    self.skipped.insert(name);
                }
            }
        }
        // A pid's block can come back (pid reuse): forget names that went.
        self.skipped.retain(|n| present.contains(n));
        notes
    }

    /// New frames of every attached block; drops blocks of processes gone
    /// quiet (and removes the files a crash left behind).
    fn read(&mut self, now: i64) -> Vec<Frame> {
        let mut frames = Vec::new();
        let mut gone = Vec::new();
        for (name, block) in self.blocks.iter_mut() {
            let raw = block.take_new();
            if !raw.is_empty() {
                block.last_frame_ms = now;
            }
            frames.extend(block.to_frames(&raw));
            if !pid_alive(block.pid) && now - block.last_frame_ms >= GONE_AFTER_MS {
                gone.push(name.clone());
            }
        }
        for name in gone {
            self.blocks.remove(&name);
            // The layer removes its block at exit; a crash leaves it.
            let _ = fs::remove_file(self.dir.join(&name));
        }
        frames.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        frames
    }
}

pub struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    pub fn start(
        _source: &Source,
        session_name: &str,
        exe_names: &[String],
        frames: Arc<Mutex<SessionFrames>>,
        log: AppLog,
    ) -> Result<Capture, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let mut reader = Reader::new(Path::new(SHM_DIR), exe_names, monotonic_ns());
        let thread = std::thread::Builder::new()
            .name(format!("{session_name}-layer"))
            .spawn(move || {
                if let Ok(mut f) = frames.lock() {
                    f.new_stream_with_offset(clock_offset_ms());
                }
                while !stopping.load(Ordering::SeqCst) {
                    for note in reader.discover() {
                        log.line(note);
                    }
                    let now = now_ms();
                    let got = reader.read(now);
                    if !got.is_empty() {
                        if let Ok(mut f) = frames.lock() {
                            for frame in got {
                                f.push(frame, now);
                            }
                        }
                    }
                    std::thread::sleep(POLL);
                }
            })
            .map_err(|e| format!("Could not start the frame reader: {e}"))?;
        Ok(Capture { stop, thread: Some(thread) })
    }

    /// True while the reader thread runs.
    pub fn is_running(&mut self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block as the layer writes it (shm.h), `capacity` frames.
    fn write_block(path: &Path, pid: u32, argv0: &str, app: &str, capacity: u32, frames: &[(u64, u32)]) {
        let header = HEADER_MIN;
        let mut b = vec![0u8; header + capacity as usize * FRAME_SIZE];
        b[0..8].copy_from_slice(MAGIC);
        let put = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut b, OFF_VERSION, VERSION);
        put(&mut b, OFF_HEADER_SIZE, header as u32);
        put(&mut b, OFF_FRAME_SIZE, FRAME_SIZE as u32);
        put(&mut b, OFF_CAPACITY, capacity);
        put(&mut b, OFF_PID, pid);
        put(&mut b, OFF_PRESENT_MODE, 2);
        b[OFF_ARGV0..OFF_ARGV0 + argv0.len()].copy_from_slice(argv0.as_bytes());
        b[OFF_STEAM_APP_ID..OFF_STEAM_APP_ID + app.len()].copy_from_slice(app.as_bytes());
        for (i, (ns, chain)) in frames.iter().enumerate() {
            let at = header + (i % capacity as usize) * FRAME_SIZE;
            b[at..at + 8].copy_from_slice(&ns.to_le_bytes());
            b[at + 8..at + 12].copy_from_slice(&chain.to_le_bytes());
        }
        b[OFF_WRITTEN..OFF_WRITTEN + 8].copy_from_slice(&(frames.len() as u64).to_le_bytes());
        fs::write(path, b).unwrap();
    }

    const MS: u64 = 1_000_000;

    #[test]
    fn reads_the_games_blocks_as_frames() {
        let dir = tempfile::tempdir().unwrap();
        let me = std::process::id();
        let argv0 = r"S:\steamapps\common\Resonance A Plague Tale Legacy\Resonance.exe";
        // Swap chain 1 for a moment, then 2 at 6 ms; one frame before the start.
        let mut frames = vec![(500 * MS, 1), (1_000 * MS, 1), (1_010 * MS, 1)];
        frames.extend((0..10).map(|i| (1_100 * MS + i * 6 * MS, 2)));
        write_block(&dir.path().join(format!("sessionscope-{me}")), me, argv0, "2713000", 64, &frames);
        // Another game's block, and one the layer has not finished yet.
        write_block(&dir.path().join("sessionscope-1"), 1, r"C:\x\Other.exe", "", 64, &[(1_000 * MS, 1)]);
        fs::write(dir.path().join("sessionscope-2"), vec![0u8; 100]).unwrap();

        let mut reader = Reader::new(dir.path(), &["Resonance.exe".into()], 900 * MS);
        let notes = reader.discover();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("Resonance.exe") && notes[0].contains("2713000") && notes[0].contains("FIFO"));
        assert_eq!(reader.blocks.len(), 1);
        assert!(reader.skipped.contains("sessionscope-1"));
        assert!(!reader.skipped.contains("sessionscope-2"), "looked at again later");

        let got = reader.read(now_ms());
        // The 500 ms frame is before the start; each chain's first present has no interval.
        let intervals: Vec<(String, f64)> = got.iter().map(|f| (f.swap_chain.clone(), f.frame_ms)).collect();
        assert_eq!(intervals[0], ("1".to_string(), 10.0));
        assert_eq!(intervals.len(), 1 + 9);
        assert!(intervals[1..].iter().all(|(c, ms)| c == "2" && (*ms - 6.0).abs() < 1e-9));
        assert_eq!(got[0].pid, me);
        assert_eq!(got[0].present_mode.as_deref(), Some("Vulkan: FIFO"));
        assert!(reader.read(now_ms()).is_empty(), "nothing new");
    }

    #[test]
    fn frames_overwritten_while_behind_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let me = std::process::id();
        // 100 frames through a ring of 16: only the newest 16 can be read.
        let frames: Vec<(u64, u32)> = (0..100).map(|i| (1_000 * MS + i * 10 * MS, 1)).collect();
        write_block(&dir.path().join(format!("sessionscope-{me}")), me, "/usr/bin/vkcube", "", 16, &frames);
        let mut reader = Reader::new(dir.path(), &["vkcube".into()], 0);
        reader.discover();
        let got = reader.read(now_ms());
        assert_eq!(got.len(), 15, "16 readable, the first has no interval");
        assert_eq!(got.last().unwrap().time_ms, (1_000 + 99 * 10) as f64);
    }

    #[test]
    fn blocks_of_dead_processes_are_removed_after_a_quiet_spell() {
        let dir = tempfile::tempdir().unwrap();
        // A pid that does not exist.
        let dead = 4_000_000_000u32;
        let path = dir.path().join(format!("sessionscope-{dead}"));
        write_block(&path, dead, "Game.exe", "", 16, &[(MS, 1), (2 * MS, 1)]);
        let mut reader = Reader::new(dir.path(), &["game.exe".into()], 0);
        reader.discover();
        let now = now_ms();
        assert_eq!(reader.read(now).len(), 1);
        reader.read(now + 1_000);
        assert!(path.exists(), "frames came in under 3 s ago");
        reader.read(now + GONE_AFTER_MS);
        assert!(reader.blocks.is_empty());
        assert!(!path.exists(), "left behind by a crash: removed");
    }

    /// Live: start a Vulkan program with the layer, then run this; it reads it
    /// through `Capture` for `SS_SECS` (default 10) and prints each second
    /// and the summary. `SS_EXE` names the process (default vkcube).
    /// `SESSIONSCOPE_LAYER=1 DISABLE_LSFG=1 vkcube & cargo test live_capture -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_capture() {
        let secs: i64 = std::env::var("SS_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(10);
        let exe = std::env::var("SS_EXE").unwrap_or_else(|_| "vkcube".into());
        let dir = tempfile::tempdir().unwrap();
        let log = AppLog::new(dir.path().join("log.txt"));
        let start = now_ms();
        let frames = Arc::new(Mutex::new(SessionFrames::new(start)));
        let capture = Capture::start(&Source, "live", &[exe], frames.clone(), log).unwrap();
        while now_ms() - start < secs * 1000 {
            std::thread::sleep(Duration::from_secs(1));
            let mut f = frames.lock().unwrap();
            f.close_until(now_ms(), 1_000);
            for s in f.take_samples() {
                println!(
                    "second {:>3}: {:>4} frames {:>7.1} fps  p50 {:>6.2} ms  p99 {:>6.2} ms  max {:>7.2} ms  stutters {}  loading {}",
                    s.t_ms / 1000, s.frames, s.fps, s.frame_p50_ms, s.frame_p99_ms, s.frame_max_ms, s.stutters, s.loading
                );
            }
        }
        capture.stop();
        let mut f = frames.lock().unwrap();
        f.close_all();
        print!("{}", fs::read_to_string(dir.path().join("log.txt")).unwrap_or_default());
        println!("summary: {:?}", f.summary());
        println!("timing: {}", f.timing_report());
    }
}
