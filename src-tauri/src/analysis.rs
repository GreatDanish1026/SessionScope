//! Session analysis: everything the session page draws, read in one call:
//! the session's summary, its per-second samples (column arrays, compact to
//! send), its frame-time histogram, a per-second bottleneck verdict, and the
//! game's other captured sessions to compare against.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::framestats::BUCKETS;

fn sql_err(context: &'static str) -> impl Fn(rusqlite::Error) -> String {
    move |e| format!("{context}: {e}")
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: i64,
    pub game_id: i64,
    pub game_name: String,
    pub store: String,
    pub cover_path: Option<String>,
    pub hero_path: Option<String>,
    pub art_version: Option<i64>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub state: String,
    pub exe_name: Option<String>,
    pub frames_presented: Option<i64>,
    pub frames_displayed: Option<i64>,
    pub frames_generated: Option<i64>,
    pub avg_fps: Option<f64>,
    pub low_1pct_fps: Option<f64>,
    pub low_01pct_fps: Option<f64>,
    pub p99_frame_ms: Option<f64>,
    pub stutter_count: Option<i64>,
    pub present_mode: Option<String>,
    pub present_runtime: Option<String>,
    pub gpu_name: Option<String>,
    pub gpu_driver: Option<String>,
    pub game_version: Option<String>,
    pub game_build: Option<String>,
    /// Gameplay averages (None before 1.4.0, or when the game reports none).
    pub avg_pc_latency_ms: Option<f64>,
    pub avg_input_latency_ms: Option<f64>,
    /// Upscalers and mods the game loaded; None when never scanned.
    pub setup: Option<Vec<crate::setup::Item>>,
    pub cpu_name: Option<String>,
    pub capture_status: Option<String>,
    pub avg_cpu_busy_ms: Option<f64>,
    pub avg_gpu_time_ms: Option<f64>,
    /// GPU busy time per frame (None for sessions from before 1.0.1).
    pub avg_gpu_busy_ms: Option<f64>,
    pub avg_cpu_pct: Option<f64>,
    pub avg_cpu_max_core_pct: Option<f64>,
    pub avg_process_cpu_pct: Option<f64>,
    pub avg_gpu_pct: Option<f64>,
    pub avg_gpu_clock_mhz: Option<f64>,
    pub max_gpu_temp_c: Option<f64>,
    pub avg_gpu_power_w: Option<f64>,
    pub max_vram_mb: Option<f64>,
    pub max_ram_mb: Option<f64>,
    pub max_process_ram_mb: Option<f64>,
    pub avg_cpu_temp_c: Option<f64>,
    pub max_cpu_temp_c: Option<f64>,
    pub loading_ms: Option<i64>,
    /// The per-second timeline was removed by data retention.
    pub timeline_pruned: bool,
    pub notes: Option<String>,
    pub tags: Vec<String>,
}

/// Per-second samples as parallel arrays (index = second of the session).
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Samples {
    pub t: Vec<f64>,
    pub fps: Vec<Option<f64>>,
    pub displayed_fps: Vec<Option<f64>>,
    /// The game's own frames per second with frame generation (presents
    /// less generated ones); None without generated frames.
    pub rendered_fps: Vec<Option<f64>>,
    pub frame_p50_ms: Vec<Option<f64>>,
    pub frame_p99_ms: Vec<Option<f64>>,
    pub frame_max_ms: Vec<Option<f64>>,
    pub stutters: Vec<Option<i64>>,
    pub cpu_pct: Vec<Option<f64>>,
    pub cpu_max_core_pct: Vec<Option<f64>>,
    pub process_cpu_pct: Vec<Option<f64>>,
    pub gpu_pct: Vec<Option<f64>>,
    pub gpu_clock_mhz: Vec<Option<f64>>,
    pub gpu_temp_c: Vec<Option<f64>>,
    pub cpu_temp_c: Vec<Option<f64>>,
    pub gpu_power_w: Vec<Option<f64>>,
    pub vram_used_mb: Vec<Option<f64>>,
    pub ram_used_mb: Vec<Option<f64>>,
    pub process_ram_mb: Vec<Option<f64>>,
    pub cpu_busy_ms: Vec<Option<f64>>,
    pub gpu_time_ms: Vec<Option<f64>>,
    pub gpu_busy_ms: Vec<Option<f64>>,
    /// Data the game read, MB/s (None in sessions from before 1.2.0).
    pub process_read_mbps: Vec<Option<f64>>,
    /// PC latency and keyboard/mouse input-to-photon latency, ms.
    pub pc_latency_ms: Vec<Option<f64>>,
    pub input_latency_ms: Vec<Option<f64>>,
    /// Loading / not gameplay: shaded on the timeline, left out of the stats.
    pub loading: Vec<bool>,
    /// Per-second limit class (see `classify`), None while not rendering.
    pub limit: Vec<Option<&'static str>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistogramView {
    pub bucket_ms: f64,
    pub counts: Vec<u32>,
    pub overflow_count: i64,
    pub overflow_sum_ms: f64,
}

/// Share of rendering seconds per limit class.
#[derive(Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub gpu: u32,
    pub cpu: u32,
    /// CPU and GPU both busy for the whole frame.
    pub both: u32,
    pub capped: u32,
    pub mixed: u32,
    /// The class covering most seconds, or None without enough data.
    pub main: Option<&'static str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sibling {
    pub id: i64,
    pub started_at: i64,
    pub duration_ms: i64,
    pub avg_fps: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetail {
    pub session: SessionInfo,
    pub samples: Samples,
    pub histogram: Option<HistogramView>,
    pub verdict: Verdict,
    /// Other sessions of the same game with frame data, newest first.
    pub siblings: Vec<Sibling>,
    /// The worst hitch clusters, worst first (at most `MAX_HITCHES`).
    pub hitches: Vec<Hitch>,
    /// How many clusters the session had in all.
    pub hitch_total: usize,
    /// Restarts and process switches, for the timeline.
    pub events: Vec<crate::games::SessionEvent>,
    /// Time with the GPU's memory nearly full, when there was enough of it.
    pub vram_full: Option<VramFull>,
}

/// VRAM in use at this share of the GPU's own memory is "nearly full":
/// past it Windows starts moving the game's data out to system memory.
const VRAM_FULL_SHARE: f64 = 0.95;
/// Less time than this nearly full is a passing peak, not worth a note.
const VRAM_FULL_MIN_S: usize = 30;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VramFull {
    pub total_mb: f64,
    pub peak_mb: f64,
    /// Play seconds (loading and menus left out) at or above the line.
    pub seconds: usize,
    pub play_seconds: usize,
    /// Stutters in those seconds, and in all play.
    pub stutters: i64,
    pub stutters_total: i64,
}

/// Seconds of play with VRAM nearly full and the stutters in them.
pub fn vram_full(s: &Samples, total_mb: Option<f64>) -> Option<VramFull> {
    let total = total_mb.filter(|t| *t > 0.0)?;
    let line = total * VRAM_FULL_SHARE;
    let (mut seconds, mut play, mut stutters, mut stutters_total, mut peak) = (0, 0, 0, 0, 0.0f64);
    for i in 0..s.t.len() {
        if s.loading.get(i).copied().unwrap_or(false) {
            continue;
        }
        let st = s.stutters.get(i).copied().flatten().unwrap_or(0);
        play += 1;
        stutters_total += st;
        if let Some(v) = s.vram_used_mb.get(i).copied().flatten() {
            peak = peak.max(v);
            if v >= line {
                seconds += 1;
                stutters += st;
            }
        }
    }
    (seconds >= VRAM_FULL_MIN_S).then_some(VramFull { total_mb: total, peak_mb: peak, seconds, play_seconds: play, stutters, stutters_total })
}

/// Stutter seconds this close together are one hitch cluster.
const HITCH_MERGE_S: f64 = 3.0;
const MAX_HITCHES: usize = 10;
/// Smooth seconds needed to say how often they have a burst of reads.
const MIN_SMOOTH_S: usize = 30;
/// With bursts near more of the smooth seconds than this, one near a stutter
/// says little: most hitches are a single second, which has one or hasn't.
const READS_COMMON_PCT: f64 = 25.0;

/// A run of stuttering seconds, and what the game was doing around it.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Hitch {
    /// Seconds from the session start: first and last stuttering second.
    pub start_s: f64,
    pub end_s: f64,
    pub stutters: i64,
    pub worst_ms: f64,
    /// Median frame time in those seconds (the usual pace).
    pub usual_ms: Option<f64>,
    /// Most the game read in a second around the hitch, and its usual rate.
    pub read_peak_mbps: Option<f64>,
    pub read_usual_mbps: Option<f64>,
    /// Stutters with a burst of reads in their own second or the 2 s before
    /// (a long hitch nearly always holds a burst somewhere, so each stutter
    /// is judged on its own moment; reads after it can't have caused it).
    pub read_stutters: Option<i64>,
    /// Share of the session's smooth seconds with such a burst, %.
    pub read_smooth_pct: Option<f64>,
    /// What the reads say, which is a hint and not a measured cause.
    /// "reads": half or more of the stutters followed a burst, and smooth play
    /// seldom does; "common": half or more did, but so does smooth play
    /// (`READS_COMMON_PCT`); "quiet": fewer; None: no read data.
    pub cause: Option<&'static str>,
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    Some(values[values.len() / 2])
}

/// Groups stuttering gameplay seconds into clusters and ranks them by how
/// many stutters they held, then by their slowest frame.
pub fn hitches(s: &Samples) -> (Vec<Hitch>, usize) {
    let n = s.t.len();
    let stuttering: Vec<usize> = (0..n).filter(|&i| s.stutters[i].unwrap_or(0) > 0 && !s.loading[i]).collect();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for i in stuttering {
        match groups.last_mut() {
            Some(g) if s.t[i] - s.t[*g.last().unwrap()] <= HITCH_MERGE_S => g.push(i),
            _ => groups.push(vec![i]),
        }
    }
    let usual_reads = median((0..n).filter(|&i| !s.loading[i]).filter_map(|i| s.process_read_mbps.get(i).copied().flatten()).collect());
    // A burst: well above the usual rate (3x and 10 MB/s more, 10 MB/s at least).
    let burst_at: Vec<f64> = match usual_reads {
        Some(usual) => (0..n)
            .filter(|&i| s.process_read_mbps.get(i).copied().flatten().is_some_and(|v| v >= 10.0 && v >= usual * 3.0 && v >= usual + 10.0))
            .map(|i| s.t[i])
            .collect(),
        None => Vec::new(),
    };
    let burst_near = |t: f64| burst_at.iter().any(|b| *b >= t - 2.0 && *b <= t);
    // How often smooth play has a burst near it: RDR2 47 % of the time, where
    // a burst near a stutter means little.
    let smooth: Vec<f64> = (0..n)
        .filter(|&i| !s.loading[i] && s.stutters[i] == Some(0) && s.process_read_mbps.get(i).copied().flatten().is_some())
        .map(|i| s.t[i])
        .collect();
    let read_smooth_pct = (smooth.len() >= MIN_SMOOTH_S)
        .then(|| 100.0 * smooth.iter().filter(|t| burst_near(**t)).count() as f64 / smooth.len() as f64);
    let mut out: Vec<Hitch> = groups
        .iter()
        .map(|g| {
            let (start_s, end_s) = (s.t[g[0]], s.t[*g.last().unwrap()]);
            let window = (0..n).filter(|&i| s.t[i] >= start_s - 2.0 && s.t[i] <= end_s);
            let read_peak = window.filter_map(|i| s.process_read_mbps.get(i).copied().flatten()).fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v))));
            let stutters: i64 = g.iter().map(|&i| s.stutters[i].unwrap_or(0)).sum();
            let read_stutters = (read_peak.is_some() && usual_reads.is_some())
                .then(|| g.iter().filter(|&&i| burst_near(s.t[i])).map(|&i| s.stutters[i].unwrap_or(0)).sum::<i64>());
            let cause = read_stutters.map(|r| {
                let share = 100.0 * r as f64 / stutters.max(1) as f64;
                match read_smooth_pct {
                    _ if r == 0 || share < 50.0 => "quiet",
                    Some(smooth) if smooth > READS_COMMON_PCT => "common",
                    _ => "reads",
                }
            });
            Hitch {
                start_s,
                end_s,
                stutters,
                worst_ms: g.iter().filter_map(|&i| s.frame_max_ms[i]).fold(0.0, f64::max),
                usual_ms: median(g.iter().filter_map(|&i| s.frame_p50_ms[i]).collect()),
                read_peak_mbps: read_peak,
                read_usual_mbps: usual_reads,
                read_stutters,
                read_smooth_pct,
                cause,
            }
        })
        .collect();
    let total = out.len();
    out.sort_by(|a, b| b.stutters.cmp(&a.stutters).then(b.worst_ms.total_cmp(&a.worst_ms)));
    out.truncate(MAX_HITCHES);
    (out, total)
}

/// One second of a session, as `classify` needs it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Second {
    pub fps: Option<f64>,
    /// Median frame time.
    pub frame_ms: Option<f64>,
    /// GPU load (NVML).
    pub gpu_pct: Option<f64>,
    /// Time the GPU actually worked per frame (PresentMon MsGPUBusy).
    /// PresentMon's MsGPUTime is not used: it runs from the frame's first to
    /// its last GPU work, idle gaps included, so it nearly always equals the
    /// frame time.
    pub gpu_busy_ms: Option<f64>,
    /// CPU time per frame up to Present (PresentMon MsCPUBusy). A frame
    /// limiter or Reflex that sleeps inside the game's frame counts here too.
    pub cpu_busy_ms: Option<f64>,
    /// Load of the busiest CPU thread.
    pub busiest_core_pct: Option<f64>,
    /// The session's frame-rate ceiling (`find_cap`), if it has one.
    pub cap_fps: Option<f64>,
}

/// A frame-rate ceiling the session sat against: at least a fifth of the
/// rendering seconds (and 30 or more) within ±0.5 % of one rate, with almost
/// none above it. A cap, V-Sync or Reflex limit holds a rate that flat; a
/// CPU or GPU limit wanders more. Returns the median rate of that plateau.
pub fn find_cap(fps: impl IntoIterator<Item = f64>) -> Option<f64> {
    let mut v: Vec<f64> = fps.into_iter().filter(|f| *f >= 5.0).collect();
    if v.len() < 30 {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    // Widest group of values within 1 % of each other (±0.5 % around its middle).
    let (mut best_lo, mut best_n, mut lo) = (0usize, 0usize, 0usize);
    for hi in 0..v.len() {
        while v[hi] > v[lo] * 1.01 {
            lo += 1;
        }
        if hi + 1 - lo > best_n {
            best_n = hi + 1 - lo;
            best_lo = lo;
        }
    }
    let cap = v[best_lo + best_n / 2];
    let above = v.iter().filter(|f| **f > cap * 1.01).count();
    (best_n >= 30 && best_n * 5 >= v.len() && above * 20 <= v.len()).then_some(cap)
}

/// What held the frame rate back in one second:
/// - "gpu": the GPU was busy (load ≥ 92 %, or GPU busy ≥ 85 % of the frame);
/// - "cpu": the game's CPU work filled the frame (CPU busy ≥ 85 %) and a CPU
///   thread was flat out (≥ 90 %) while the GPU waited;
/// - "both": the GPU and the CPU were both full (the GPU under 97 % load:
///   at 97 % it is never idle and the verdict stays "gpu"). When both are, the one busy
///   for less of the frame waited on the other: 8 % of the frame or more
///   apart makes it "gpu" or "cpu", closer than that "both";
/// - "capped": the frame rate sat at the session's ceiling (`find_cap`), or
///   the GPU had room and no CPU thread was flat out: a frame cap, V-Sync or
///   Reflex set the pace (their sleep can make CPU busy look full);
/// - "mixed": in between.
/// Seconds without real rendering (menus at < 5 fps, loading) are skipped.
pub fn classify(s: &Second) -> Option<&'static str> {
    let fps = s.fps?;
    if fps < 5.0 {
        return None;
    }
    let frame_ms = s.frame_ms.unwrap_or(1000.0 / fps);
    let gpu_full = s.gpu_pct.is_some_and(|g| g >= 92.0) || s.gpu_busy_ms.is_some_and(|g| g >= 0.85 * frame_ms);
    let cpu_fills_frame = s.cpu_busy_ms.is_some_and(|c| c >= 0.85 * frame_ms);
    let thread_flat_out = s.busiest_core_pct.is_none_or(|c| c >= 90.0);
    if gpu_full {
        if cpu_fills_frame && thread_flat_out {
            if let (Some(cpu), Some(gpu)) = (s.cpu_busy_ms, s.gpu_busy_ms) {
                let apart = 0.08 * frame_ms;
                return Some(if cpu - gpu >= apart {
                    "cpu"
                } else if gpu - cpu >= apart || s.gpu_pct.is_some_and(|g| g >= 97.0) {
                    // A GPU at 97 % load is never idle: a CPU thread at 90 %+
                    // (often not the game's) does not make it a shared limit.
                    "gpu"
                } else {
                    "both"
                });
            }
        }
        return Some("gpu");
    }
    if cpu_fills_frame && thread_flat_out {
        return Some("cpu");
    }
    // At the session's ceiling with the GPU not full: the cap set the pace,
    // even when the GPU was busy most of the frame.
    if s.cap_fps.is_some_and(|cap| fps >= cap * 0.99) {
        return Some("capped");
    }
    let gpu_room = match s.gpu_busy_ms {
        Some(busy) => busy < 0.75 * frame_ms && s.gpu_pct.is_none_or(|g| g < 92.0),
        None => s.gpu_pct.is_some_and(|g| g < 85.0),
    };
    let cpu_room = s.cpu_busy_ms.is_none_or(|c| c < 0.75 * frame_ms) || s.busiest_core_pct.is_some_and(|c| c < 90.0);
    if gpu_room && cpu_room {
        return Some("capped");
    }
    (s.gpu_pct.is_some() || s.gpu_busy_ms.is_some()).then_some("mixed")
}

pub fn summarize(limits: &[Option<&'static str>]) -> Verdict {
    let mut v = Verdict::default();
    for l in limits.iter().flatten() {
        match *l {
            "gpu" => v.gpu += 1,
            "cpu" => v.cpu += 1,
            "both" => v.both += 1,
            "capped" => v.capped += 1,
            _ => v.mixed += 1,
        }
    }
    let total = v.gpu + v.cpu + v.both + v.capped + v.mixed;
    if total >= 10 {
        v.main = [("gpu", v.gpu), ("cpu", v.cpu), ("both", v.both), ("capped", v.capped), ("mixed", v.mixed)]
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .map(|(k, _)| k);
    }
    v
}

fn parse_tags(text: Option<String>) -> Vec<String> {
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn session_detail(conn: &Connection, session_id: i64) -> Result<SessionDetail, String> {
    let session = conn
        .query_row(
            "SELECT s.id, s.game_id, g.name, g.store, g.cover_path, g.hero_path, g.art_checked_at,
                    s.started_at, s.ended_at, s.state, s.exe_name,
                    s.frames_presented, s.frames_displayed, s.frames_generated,
                    s.avg_fps, s.low_1pct_fps, s.low_01pct_fps, s.p99_frame_ms, s.stutter_count,
                    s.present_mode, s.present_runtime, s.gpu_name, s.gpu_driver, s.cpu_name, s.capture_status,
                    s.avg_cpu_busy_ms, s.avg_gpu_time_ms, s.avg_cpu_pct, s.avg_cpu_max_core_pct, s.avg_process_cpu_pct,
                    s.avg_gpu_pct, s.avg_gpu_clock_mhz, s.max_gpu_temp_c, s.avg_gpu_power_w,
                    s.max_vram_mb, s.max_ram_mb, s.max_process_ram_mb, s.notes, s.tags, s.loading_ms,
                    COALESCE(s.timeline_pruned, 0), s.avg_cpu_temp_c, s.max_cpu_temp_c, s.avg_gpu_busy_ms,
                    s.game_version, s.game_build, s.avg_pc_latency_ms, s.avg_input_latency_ms
             FROM sessions s JOIN games g ON g.id = s.game_id WHERE s.id = ?1",
            [session_id],
            |r| {
                Ok(SessionInfo {
                    id: r.get(0)?,
                    game_id: r.get(1)?,
                    game_name: r.get(2)?,
                    store: r.get(3)?,
                    cover_path: r.get(4)?,
                    hero_path: r.get(5)?,
                    art_version: r.get(6)?,
                    started_at: r.get(7)?,
                    ended_at: r.get(8)?,
                    state: r.get(9)?,
                    exe_name: r.get(10)?,
                    frames_presented: r.get(11)?,
                    frames_displayed: r.get(12)?,
                    frames_generated: r.get(13)?,
                    avg_fps: r.get(14)?,
                    low_1pct_fps: r.get(15)?,
                    low_01pct_fps: r.get(16)?,
                    p99_frame_ms: r.get(17)?,
                    stutter_count: r.get(18)?,
                    present_mode: r.get(19)?,
                    present_runtime: r.get(20)?,
                    gpu_name: r.get(21)?,
                    gpu_driver: r.get(22)?,
                    cpu_name: r.get(23)?,
                    capture_status: r.get(24)?,
                    avg_cpu_busy_ms: r.get(25)?,
                    avg_gpu_time_ms: r.get(26)?,
                    avg_cpu_pct: r.get(27)?,
                    avg_cpu_max_core_pct: r.get(28)?,
                    avg_process_cpu_pct: r.get(29)?,
                    avg_gpu_pct: r.get(30)?,
                    avg_gpu_clock_mhz: r.get(31)?,
                    max_gpu_temp_c: r.get(32)?,
                    avg_gpu_power_w: r.get(33)?,
                    max_vram_mb: r.get(34)?,
                    max_ram_mb: r.get(35)?,
                    max_process_ram_mb: r.get(36)?,
                    notes: r.get(37)?,
                    tags: parse_tags(r.get(38)?),
                    loading_ms: r.get(39)?,
                    timeline_pruned: r.get::<_, i64>(40)? != 0,
                    avg_cpu_temp_c: r.get(41)?,
                    max_cpu_temp_c: r.get(42)?,
                    avg_gpu_busy_ms: r.get(43)?,
                    game_version: r.get(44)?,
                    game_build: r.get(45)?,
                    avg_pc_latency_ms: r.get(46)?,
                    avg_input_latency_ms: r.get(47)?,
                    setup: None,
                })
            },
        )
        .map_err(sql_err("Could not load the session"))?;
    let mut session = session;
    session.setup = crate::games::session_setup(conn, session_id);

    let mut samples = Samples::default();
    {
        let mut stmt = conn
            .prepare(
                "SELECT t_ms, fps, displayed_fps, frame_p50_ms, frame_p99_ms, frame_max_ms, stutters,
                        cpu_pct, cpu_max_core_pct, process_cpu_pct, gpu_pct, gpu_clock_mhz, gpu_temp_c,
                        gpu_power_w, vram_used_mb, ram_used_mb, process_ram_mb, cpu_busy_ms, gpu_time_ms,
                        COALESCE(loading, 0), cpu_temp_c, gpu_busy_ms, process_read_mbps,
                        CASE WHEN generated > 0 AND frames > generated THEN fps * (frames - generated) / frames END,
                        pc_latency_ms, input_latency_ms
                 FROM samples WHERE session_id = ?1 ORDER BY t_ms",
            )
            .map_err(sql_err("Could not read samples"))?;
        let mut rows = stmt.query([session_id]).map_err(sql_err("Could not read samples"))?;
        while let Some(r) = rows.next().map_err(sql_err("Could not read samples"))? {
            let s = &mut samples;
            s.t.push(r.get::<_, i64>(0).unwrap_or(0) as f64 / 1000.0);
            s.fps.push(r.get(1).ok().flatten());
            s.displayed_fps.push(r.get(2).ok().flatten());
            s.frame_p50_ms.push(r.get(3).ok().flatten());
            s.frame_p99_ms.push(r.get(4).ok().flatten());
            s.frame_max_ms.push(r.get(5).ok().flatten());
            s.stutters.push(r.get(6).ok().flatten());
            s.cpu_pct.push(r.get(7).ok().flatten());
            s.cpu_max_core_pct.push(r.get(8).ok().flatten());
            s.process_cpu_pct.push(r.get(9).ok().flatten());
            s.gpu_pct.push(r.get(10).ok().flatten());
            s.gpu_clock_mhz.push(r.get(11).ok().flatten());
            s.gpu_temp_c.push(r.get(12).ok().flatten());
            s.gpu_power_w.push(r.get(13).ok().flatten());
            s.vram_used_mb.push(r.get(14).ok().flatten());
            s.ram_used_mb.push(r.get(15).ok().flatten());
            s.process_ram_mb.push(r.get(16).ok().flatten());
            s.cpu_busy_ms.push(r.get(17).ok().flatten());
            s.gpu_time_ms.push(r.get(18).ok().flatten());
            s.loading.push(r.get::<_, i64>(19).unwrap_or(0) != 0);
            s.cpu_temp_c.push(r.get(20).ok().flatten());
            s.gpu_busy_ms.push(r.get(21).ok().flatten());
            s.process_read_mbps.push(r.get(22).ok().flatten());
            s.rendered_fps.push(r.get(23).ok().flatten());
            s.pc_latency_ms.push(r.get(24).ok().flatten());
            s.input_latency_ms.push(r.get(25).ok().flatten());
        }
    }
    // Rendered frames with frame generation: the rate `classify` is given.
    let cap_fps = find_cap((0..samples.t.len()).filter(|i| !samples.loading[*i]).filter_map(|i| samples.rendered_fps[i].or(samples.fps[i])));
    samples.limit = (0..samples.t.len())
        .map(|i| {
            if samples.loading[i] {
                return None;
            }
            // With frame generation the game's own frame time sets the limit.
            let rendered = samples.rendered_fps[i];
            classify(&Second {
                fps: rendered.or(samples.fps[i]),
                frame_ms: rendered.map(|r| 1000.0 / r).or(samples.frame_p50_ms[i]),
                gpu_pct: samples.gpu_pct[i],
                gpu_busy_ms: samples.gpu_busy_ms[i],
                cpu_busy_ms: samples.cpu_busy_ms[i],
                busiest_core_pct: samples.cpu_max_core_pct[i],
                cap_fps,
            })
        })
        .collect();
    let verdict = summarize(&samples.limit);

    let histogram = conn
        .query_row(
            "SELECT bucket_ms, counts, overflow_count, overflow_sum_ms FROM frame_histograms WHERE session_id = ?1",
            [session_id],
            |r| {
                let blob: Vec<u8> = r.get(1)?;
                let counts: Vec<u32> = blob.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).take(BUCKETS).collect();
                Ok(HistogramView { bucket_ms: r.get(0)?, counts, overflow_count: r.get(2)?, overflow_sum_ms: r.get(3)? })
            },
        )
        .optional()
        .map_err(sql_err("Could not read the histogram"))?;

    let siblings = {
        let mut stmt = conn
            .prepare(
                "SELECT id, started_at, ended_at - started_at, avg_fps FROM sessions
                 WHERE game_id = ?1 AND id != ?2 AND ended_at IS NOT NULL AND avg_fps IS NOT NULL
                 ORDER BY started_at DESC LIMIT 50",
            )
            .map_err(sql_err("Could not list sessions"))?;
        let rows = stmt
            .query_map(params![session.game_id, session_id], |r| {
                Ok(Sibling { id: r.get(0)?, started_at: r.get(1)?, duration_ms: r.get(2)?, avg_fps: r.get(3)? })
            })
            .map_err(sql_err("Could not list sessions"))?;
        rows.flatten().collect()
    };

    let (hitches, hitch_total) = hitches(&samples);
    let events = crate::games::session_events(conn, session_id);
    let vram_total: Option<f64> = conn
        .query_row("SELECT vram_total_mb FROM sessions WHERE id = ?1", [session_id], |r| r.get(0))
        .ok()
        .flatten();
    let vram_full = vram_full(&samples, vram_total);
    Ok(SessionDetail { session, samples, histogram, verdict, siblings, hitches, hitch_total, events, vram_full })
}

pub fn set_notes(conn: &Connection, session_id: i64, notes: &str, tags: &[String]) -> Result<(), String> {
    let notes = notes.trim();
    let mut clean: Vec<String> = tags.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
    clean.dedup();
    conn.execute(
        "UPDATE sessions SET notes = ?2, tags = ?3 WHERE id = ?1",
        params![
            session_id,
            (!notes.is_empty()).then_some(notes),
            (!clean.is_empty()).then(|| serde_json::to_string(&clean).unwrap_or_default())
        ],
    )
    .map_err(sql_err("Could not save notes"))?;
    Ok(())
}

/// Every tag used so far, most used first (for suggestions).
pub fn all_tags(conn: &Connection) -> Vec<String> {
    let mut counts: std::collections::HashMap<String, usize> = Default::default();
    if let Ok(mut stmt) = conn.prepare("SELECT tags FROM sessions WHERE tags IS NOT NULL") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, Option<String>>(0)) {
            for tag in rows.flatten().flat_map(parse_tags) {
                *counts.entry(tag).or_default() += 1;
            }
        }
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    list.into_iter().map(|(t, _)| t).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sec(fps: f64, frame: f64, gpu: Option<f64>, gpu_busy: Option<f64>, cpu_busy: Option<f64>, core: Option<f64>) -> Second {
        Second { fps: Some(fps), frame_ms: Some(frame), gpu_pct: gpu, gpu_busy_ms: gpu_busy, cpu_busy_ms: cpu_busy, busiest_core_pct: core, cap_fps: None }
    }

    #[test]
    fn hitches_cluster_and_name_their_cause() {
        // 60 s at 8 ms; the game reads ~5 MB/s.
        let mut s = Samples::default();
        for i in 0..60 {
            s.t.push(i as f64);
            s.stutters.push(Some(0));
            s.frame_max_ms.push(Some(12.0));
            s.frame_p50_ms.push(Some(8.0));
            s.loading.push(false);
            s.process_read_mbps.push(Some(5.0));
        }
        let hitch = |s: &mut Samples, i: usize, n: i64, worst: f64| {
            s.stutters[i] = Some(n);
            s.frame_max_ms[i] = Some(worst);
        };
        // Cluster A: seconds 10, 12, 13 (gaps <= 3 s), 5 stutters, read bursts at 9 and 12.
        hitch(&mut s, 10, 2, 80.0);
        hitch(&mut s, 12, 1, 40.0);
        hitch(&mut s, 13, 2, 120.0);
        s.process_read_mbps[9] = Some(240.0);
        s.process_read_mbps[12] = Some(90.0);
        // Cluster B: second 30, one stutter, no extra reads.
        hitch(&mut s, 30, 1, 300.0);
        // Cluster C: second 45, two stutters while loading: left out.
        hitch(&mut s, 45, 2, 500.0);
        s.loading[45] = true;

        let (list, total) = hitches(&s);
        assert_eq!(total, 2);
        assert_eq!((list[0].start_s, list[0].end_s, list[0].stutters, list[0].worst_ms), (10.0, 13.0, 5, 120.0));
        assert_eq!((list[0].cause, list[0].read_stutters), (Some("reads"), Some(5)));
        assert_eq!(list[0].read_peak_mbps, Some(240.0));
        assert_eq!(list[0].usual_ms, Some(8.0));
        assert_eq!((list[1].start_s, list[1].cause), (30.0, Some("quiet")));
        // Sessions from before 1.2.0 have no read data: cause unknown.
        s.process_read_mbps = vec![None; 60];
        assert_eq!(hitches(&s).0[0].cause, None);
        // A 6 s gap makes two clusters.
        s.stutters[12] = Some(0);
        s.stutters[13] = Some(0);
        hitch(&mut s, 17, 1, 50.0);
        assert_eq!(hitches(&s).1, 3);
    }

    #[test]
    fn a_long_hitch_is_judged_stutter_by_stutter() {
        // 40 s of stutters every 2 s: one cluster. Only the first two stutters
        // come with a burst of reads: not asset streaming, though the window
        // around the whole cluster holds a 300 MB/s peak.
        let mut s = Samples::default();
        for i in 0..80 {
            s.t.push(i as f64);
            s.stutters.push(Some(if (20..60).contains(&i) && i % 2 == 0 { 1 } else { 0 }));
            s.frame_max_ms.push(Some(30.0));
            s.frame_p50_ms.push(Some(8.0));
            s.loading.push(false);
            s.process_read_mbps.push(Some(5.0));
        }
        s.process_read_mbps[21] = Some(300.0);
        let (list, total) = hitches(&s);
        assert_eq!(total, 1);
        assert_eq!((list[0].stutters, list[0].read_stutters, list[0].cause), (20, Some(1), Some("quiet")));
        assert_eq!(list[0].read_peak_mbps, Some(300.0));
    }

    #[test]
    fn reads_are_no_hint_when_smooth_play_has_them_too() {
        // RDR2: bursts every 5 s whether it stutters or not; stutters at 30 and 32.
        let mut s = Samples::default();
        for i in 0..100 {
            s.t.push(i as f64);
            s.stutters.push(Some((i == 30 || i == 32) as i64));
            s.frame_max_ms.push(Some(40.0));
            s.frame_p50_ms.push(Some(6.4));
            s.loading.push(false);
            s.process_read_mbps.push(Some(if i % 5 == 0 { 90.0 } else { 5.0 }));
        }
        let hitch = &hitches(&s).0[0];
        assert_eq!((hitch.read_stutters, hitch.cause), (Some(2), Some("common")));
        assert!((hitch.read_smooth_pct.unwrap() - 59.2).abs() < 0.1);
        // Reads that only follow the stutter did not cause it.
        s.process_read_mbps = (0..100).map(|i| Some(if i == 33 { 90.0 } else { 5.0 })).collect();
        s.stutters[30] = Some(0);
        assert_eq!(hitches(&s).0[0].cause, Some("quiet"));
    }

    #[test]
    fn vram_nearly_full_needs_time_and_counts_its_stutters() {
        // 16 GB card: 40 s at 15.6 GB with 6 stutters, 100 s below with 2;
        // 20 s of loading at 16 GB do not count.
        let mut s = Samples::default();
        for i in 0..160 {
            let (vram, stutter, loading) = match i {
                0..20 => (16_200.0, 1, true),
                20..60 => (15_600.0, (i % 7 == 0) as i64, false),
                _ => (12_000.0, (i % 50 == 0) as i64, false),
            };
            s.t.push(i as f64);
            s.vram_used_mb.push(Some(vram));
            s.stutters.push(Some(stutter));
            s.loading.push(loading);
        }
        let full = vram_full(&s, Some(16_303.0)).unwrap();
        assert_eq!((full.seconds, full.play_seconds, full.stutters, full.stutters_total), (40, 140, 6, 8));
        assert_eq!(full.peak_mb, 15_600.0);
        // A passing peak (under 30 s) or an unknown card size: no note.
        assert!(vram_full(&s, Some(16_303.0)).is_some() && vram_full(&s, None).is_none());
        for v in s.vram_used_mb.iter_mut().skip(45) {
            *v = Some(12_000.0);
        }
        assert!(vram_full(&s, Some(16_303.0)).is_none());
    }

    #[test]
    fn a_flat_ceiling_is_a_cap() {
        // Stage Tour: held at 157 fps for most of 53 minutes, dips when the
        // game hitches. GPU busy 73-80 % of the frame: "mixed" before.
        let mut fps: Vec<f64> = (0..600).map(|i| 157.0 + (i % 7) as f64 * 0.01).collect();
        fps.extend((0..200).map(|i| 140.0 + (i % 15) as f64));
        let cap = find_cap(fps.iter().copied()).unwrap();
        assert!((cap - 157.03).abs() < 0.05);
        let at_cap = Second { cap_fps: Some(cap), ..sec(157.0, 6.37, Some(70.0), Some(4.9), Some(1.4), Some(50.0)) };
        assert_eq!(classify(&at_cap), Some("capped"));
        let below = Second { cap_fps: Some(cap), ..sec(144.0, 6.9, Some(70.0), Some(5.6), Some(2.5), Some(45.0)) };
        assert_eq!(classify(&below), Some("mixed"));
        // A full GPU at the cap still reads GPU-limited.
        let full = Second { cap_fps: Some(cap), ..sec(157.0, 6.37, Some(97.0), Some(6.1), Some(1.4), Some(50.0)) };
        assert_eq!(classify(&full), Some("gpu"));

        // TLOU, CPU-limited around 72-74 fps: wanders too much for a cap, and
        // a thread flat out keeps it CPU-limited even if a plateau were found.
        let tlou: Vec<f64> = (0..1500).map(|i| 71.0 + (i % 40) as f64 * 0.08).collect();
        assert_eq!(find_cap(tlou.iter().copied()), None);
        let cpu = Second { cap_fps: Some(72.6), ..sec(72.6, 13.6, Some(52.0), Some(7.5), Some(13.6), Some(100.0)) };
        assert_eq!(classify(&cpu), Some("cpu"));
        // Too few seconds or no plateau: no cap.
        assert_eq!(find_cap([157.0; 20]), None);
        assert_eq!(find_cap((0..300).map(|i| 60.0 + i as f64 * 0.5)), None);
    }

    #[test]
    fn classifies_limits() {
        // 60 fps (16.7 ms), GPU 99 %: GPU-bound.
        assert_eq!(classify(&sec(60.0, 16.7, Some(99.0), Some(16.0), Some(6.0), Some(60.0))), Some("gpu"));
        // GPU at 60 %, CPU work fills the frame, one thread flat out: CPU-bound.
        assert_eq!(classify(&sec(90.0, 11.1, Some(60.0), Some(6.0), Some(10.5), Some(98.0))), Some("cpu"));
        // 120 fps cap with both mostly idle: capped.
        assert_eq!(classify(&sec(120.0, 8.33, Some(55.0), Some(4.5), Some(4.0), Some(50.0))), Some("capped"));
        // In-game cap / Reflex: CPU busy covers the frame (the sleep), but no
        // thread is flat out and the GPU only works half the frame: capped.
        assert_eq!(classify(&sec(152.0, 6.6, Some(88.0), Some(3.4), Some(6.5), Some(72.0))), Some("capped"));
        // Vodka: GPU busy 98 % and CPU busy 101 % of the frame, a thread flat
        // out: both at the limit. CPU busy well ahead (GPU idles 12 % of the
        // frame waiting for it): CPU-bound despite NVML's 93 %.
        assert_eq!(classify(&sec(76.0, 13.2, Some(93.0), Some(12.9), Some(13.3), Some(100.0))), Some("both"));
        assert_eq!(classify(&sec(76.0, 13.2, Some(93.0), Some(11.6), Some(13.2), Some(100.0))), Some("cpu"));
        // Both full but no thread flat out (a limiter's sleep in CPU busy): GPU.
        assert_eq!(classify(&sec(76.0, 13.2, Some(97.0), Some(12.9), Some(13.2), Some(70.0))), Some("gpu"));
        // Menus / loading: skipped.
        assert_eq!(classify(&sec(2.0, 500.0, Some(10.0), None, None, None)), None);
        assert_eq!(classify(&Second { gpu_pct: Some(99.0), ..Default::default() }), None);
    }

    #[test]
    fn sessions_without_gpu_busy_use_gpu_load() {
        // 1.0.0 sessions: no GPU busy column; GPU at 24 % at a steady 151 fps.
        assert_eq!(classify(&sec(151.0, 6.6, Some(24.0), None, Some(1.2), Some(68.0))), Some("capped"));
        assert_eq!(classify(&sec(128.0, 7.8, Some(97.0), None, Some(7.7), Some(80.0))), Some("gpu"));
        // GPU at 88 % without busy data: not clearly either way.
        assert_eq!(classify(&sec(140.0, 7.1, Some(88.0), None, Some(7.0), Some(80.0))), Some("mixed"));
    }

    #[test]
    fn verdict_needs_enough_seconds() {
        let few = vec![Some("gpu"); 5];
        assert_eq!(summarize(&few).main, None);
        let mut many = vec![Some("gpu"); 30];
        many.extend(vec![Some("capped"); 40]);
        many.push(None);
        let v = summarize(&many);
        assert_eq!((v.gpu, v.capped, v.main), (30, 40, Some("capped")));
    }
}

#[cfg(test)]
mod real_db {
    /// SS_DB=<copy> SS_SESSION=<id> cargo test --lib review_session -- --ignored --nocapture
    #[test]
    #[ignore]
    fn review_session() {
        let conn = crate::db::open(std::path::Path::new(&std::env::var("SS_DB").unwrap())).unwrap();
        let id: i64 = std::env::var("SS_SESSION").unwrap().parse().unwrap();
        let d = super::session_detail(&conn, id).unwrap();
        let s = &d.session;
        println!("{} #{} {:?}..{:?} state {} capture {:?}", s.game_name, s.id, s.started_at, s.ended_at, s.state, s.capture_status);
        println!("fps {:?} 1% {:?} 0.1% {:?} p99 {:?} stutters {:?} loading_ms {:?}", s.avg_fps, s.low_1pct_fps, s.low_01pct_fps, s.p99_frame_ms, s.stutter_count, s.loading_ms);
        println!("frames presented {:?} displayed {:?} generated {:?} mode {:?} runtime {:?}", s.frames_presented, s.frames_displayed, s.frames_generated, s.present_mode, s.present_runtime);
        println!("gpu {:?} drv {:?} gpu% {:?} cpu {:?} core {:?} game cpu {:?} vram {:?} ram {:?} proc ram {:?}", s.gpu_name, s.gpu_driver, s.avg_gpu_pct, s.avg_cpu_pct, s.avg_cpu_max_core_pct, s.avg_process_cpu_pct, s.max_vram_mb, s.max_ram_mb, s.max_process_ram_mb);
        println!("cpu busy {:?} gpu time {:?} gpu busy {:?} version {:?} build {:?}", s.avg_cpu_busy_ms, s.avg_gpu_time_ms, s.avg_gpu_busy_ms, s.game_version, s.game_build);
        println!("setup {:?}", s.setup);
        println!("verdict {:?}", d.verdict);
        let n = d.samples.t.len();
        let reads: Vec<f64> = d.samples.process_read_mbps.iter().flatten().copied().collect();
        println!("samples {n}, with reads {}, reads max {:?}, loading seconds {}", reads.len(), reads.iter().copied().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v)))), d.samples.loading.iter().filter(|l| **l).count());
        // Gaps in the per-second timeline and seconds without fps.
        let mut gaps = Vec::new();
        for w in d.samples.t.windows(2) {
            if w[1] - w[0] > 1.5 { gaps.push((w[0], w[1] - w[0])); }
        }
        println!("timeline gaps > 1.5 s: {:?}", gaps);
        let no_fps: Vec<f64> = (0..n).filter(|&i| d.samples.fps[i].is_none()).map(|i| d.samples.t[i]).collect();
        println!("seconds without fps: {} first {:?}", no_fps.len(), no_fps.iter().take(30).collect::<Vec<_>>());
        let loading: Vec<f64> = (0..n).filter(|&i| d.samples.loading[i]).map(|i| d.samples.t[i]).collect();
        println!("loading seconds: first {:?} last {:?}", loading.iter().take(20).collect::<Vec<_>>(), loading.iter().rev().take(5).collect::<Vec<_>>());
        println!("hitches total {}", d.hitch_total);
        for h in &d.hitches { println!("  {h:?}"); }
        // fps by 5-minute block
        let mut block = std::collections::BTreeMap::<i64, (f64, usize, i64)>::new();
        for i in 0..n {
            if let Some(f) = d.samples.fps[i] {
                let e = block.entry((d.samples.t[i] / 300.0) as i64).or_default();
                e.0 += f; e.1 += 1; e.2 += d.samples.stutters[i].unwrap_or(0);
            }
        }
        for (b, (sum, c, st)) in block { println!("  {:>3}-{:>3} min: fps {:.1} over {} s, stutters {}", b * 5, b * 5 + 5, sum / c as f64, c, st); }
    }

    /// Verdict of one session in a copy of a real database: SS_DB=<copy> SS_SESSION=<id>.
    #[test]
    #[ignore]
    fn verdict_on_a_real_database_copy() {
        let conn = crate::db::open(std::path::Path::new(&std::env::var("SS_DB").unwrap())).unwrap();
        let id: i64 = std::env::var("SS_SESSION").unwrap().parse().unwrap();
        let d = super::session_detail(&conn, id).unwrap();
        eprintln!("session {id} {}: {:?}", d.session.game_name, d.verdict);
    }
}
