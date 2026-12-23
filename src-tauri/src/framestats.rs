//! Frame statistics from PresentMon 2.x CSV rows (pure: no I/O).
//!
//! Rows are grouped into wall-clock seconds relative to the session start.
//! When a second closes, only frames from that second's busiest swap chain
//! count (a launcher window, splash screen or second swap chain never mixes
//! into the game's numbers). Closed seconds become `SecondSample`s and feed a
//! whole-session frame-time histogram (0.1 ms buckets up to 250 ms), which
//! gives exact-enough 1% / 0.1% lows without keeping every frame.
//!
//! FPS counts presents; frame times, lows and stutters use display pacing
//! (time between frames reaching the screen), so frame generation's
//! back-to-back presents do not read as constant stutter.

use std::collections::{HashMap, VecDeque};

use serde::Serialize;

pub const BUCKET_MS: f64 = 0.1;
/// Without frames for this long, seconds close by the clock.
pub const QUIET_MS: i64 = 10_000;
pub const BUCKETS: usize = 2500; // 0 .. 250 ms; slower frames go to the overflow total
/// Frames kept for the live overlay's frame-time graph: enough for its time
/// span (`graph`) at well over 1000 fps.
pub const RECENT: usize = 8192;

/// Frames of stuttering seconds kept for the session-end check for loading
/// hitches (`idle::mark`), at most this many.
pub const HITCH_FRAMES_MAX: usize = 100_000;

/// A second whose median frame takes this long (under 10 fps) is a loading
/// screen, not gameplay.
pub const LOADING_P50_MS: f64 = 100.0;

/// Which seconds are loading / not gameplay: slow seconds (median frame
/// ≥ 100 ms), plus the seconds right next to them, to a gap without frames,
/// and at the start and end of the session (launch, splash, shutdown); the
/// first frame after a load is a long one that the player never sees as a
/// stutter. `seconds` ascending; `slow[i]` = that second's own median rule.
pub fn loading_flags(seconds: &[i64], slow: &[bool]) -> Vec<bool> {
    let n = seconds.len();
    (0..n)
        .map(|i| {
            let before = i == 0 || slow[i - 1] || seconds[i - 1] != seconds[i] - 1;
            let after = i + 1 == n || slow[i + 1] || seconds[i + 1] != seconds[i] + 1;
            slow[i] || before || after
        })
        .collect()
}

/// Column positions in PresentMon's header.
#[derive(Debug, Clone)]
pub struct Columns {
    pid: usize,
    swap_chain: usize,
    runtime: Option<usize>,
    present_mode: Option<usize>,
    frame_type: Option<usize>,
    time_ms: usize,
    between_presents: usize,
    between_display: Option<usize>,
    cpu_busy: Option<usize>,
    gpu_time: Option<usize>,
    gpu_busy: Option<usize>,
    pc_latency: Option<usize>,
    input_latency: Option<usize>,
}

impl Columns {
    pub fn from_header(line: &str) -> Option<Columns> {
        let names: Vec<&str> = line.trim().split(',').collect();
        let find = |name: &str| names.iter().position(|n| *n == name);
        Some(Columns {
            pid: find("ProcessID")?,
            swap_chain: find("SwapChainAddress")?,
            runtime: find("PresentRuntime"),
            present_mode: find("PresentMode"),
            frame_type: find("FrameType"),
            time_ms: find("TimeInMs")?,
            between_presents: find("MsBetweenPresents")?,
            between_display: find("MsBetweenDisplayChange"),
            cpu_busy: find("MsCPUBusy"),
            gpu_time: find("MsGPUTime"),
            gpu_busy: find("MsGPUBusy"),
            pc_latency: find("MsPCLatency"),
            input_latency: find("MsAllInputToPhotonLatency"),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub pid: u32,
    pub swap_chain: String,
    pub time_ms: f64,
    pub frame_ms: f64,
    /// None when the frame was never displayed (dropped).
    pub displayed_ms: Option<f64>,
    pub cpu_busy_ms: Option<f64>,
    /// First to last GPU work of the frame, idle gaps included.
    pub gpu_time_ms: Option<f64>,
    /// Time the GPU actually worked on the frame.
    pub gpu_busy_ms: Option<f64>,
    pub runtime: Option<String>,
    pub present_mode: Option<String>,
    /// True for frames the driver or a frame generator inserted.
    pub generated: bool,
    /// Game's input sampling to the frame on screen; only games with latency
    /// markers (Reflex, XeLL) report it.
    pub pc_latency_ms: Option<f64>,
    /// Keyboard/mouse input to the frame it changed on screen; only frames
    /// that followed an input (controllers are not seen).
    pub input_latency_ms: Option<f64>,
}

/// A present this soon after the previous one, with almost no CPU work, is
/// a frame generator handing over a frame, not the game rendering one.
const HANDOVER_MS: f64 = 2.0;

/// Which of a second's frames (one swap chain, in order) were generated.
/// PresentMon marks Intel and AMD frame generation itself; DLSS Frame
/// Generation (Streamline) it shows as ordinary frames. Those are told by
/// their pattern: each of the game's frames is followed by one to three
/// presents within 2 ms with almost no CPU time (0.25 ms apart, 0.05 ms
/// CPU), so in a second where at least a quarter of the presents are such
/// hand-overs, never more than three in a row, between frames that took the
/// game real time (median 2.5 ms or more and 4x longer), they are generated.
/// A menu at 2000 fps has every present quick, so none count.
pub fn generated_frames(main: &[&Frame]) -> Vec<bool> {
    if main.iter().any(|f| f.generated) {
        return main.iter().map(|f| f.generated).collect();
    }
    let quick: Vec<bool> =
        main.iter().map(|f| f.frame_ms < HANDOVER_MS && f.cpu_busy_ms.is_none_or(|c| c < 1.0)).collect();
    let n_quick = quick.iter().filter(|q| **q).count();
    let none = vec![false; main.len()];
    if n_quick * 4 < main.len() || n_quick == main.len() {
        return none;
    }
    let mut run = 0;
    for q in &quick {
        run = if *q { run + 1 } else { 0 };
        if run > 3 {
            return none;
        }
    }
    let mut real: Vec<f64> = main.iter().zip(&quick).filter(|(_, q)| !**q).map(|(f, _)| f.frame_ms).collect();
    real.sort_by(f64::total_cmp);
    let real_p50 = real[real.len() / 2];
    let quick_max = main.iter().zip(&quick).filter(|(_, q)| **q).map(|(f, _)| f.frame_ms).fold(0.0, f64::max);
    if real_p50 < 2.5 || real_p50 < quick_max * 4.0 {
        return none;
    }
    quick
}

fn number(fields: &[&str], index: Option<usize>) -> Option<f64> {
    let v: f64 = fields.get(index?)?.trim().parse().ok()?;
    v.is_finite().then_some(v)
}

fn text(fields: &[&str], index: Option<usize>) -> Option<String> {
    let v = fields.get(index?)?.trim();
    (!v.is_empty() && v != "NA").then(|| v.to_string())
}

/// One CSV data row; `None` for headers, warnings and unusable rows.
/// (PresentMon's fields never contain commas.)
pub fn parse_row(columns: &Columns, line: &str) -> Option<Frame> {
    let fields: Vec<&str> = line.trim_end().split(',').collect();
    let frame_ms = number(&fields, Some(columns.between_presents))?;
    if frame_ms <= 0.0 || frame_ms > 5000.0 {
        return None;
    }
    let frame_type = text(&fields, columns.frame_type);
    Some(Frame {
        pid: fields.get(columns.pid)?.trim().parse().ok()?,
        swap_chain: fields.get(columns.swap_chain)?.trim().to_string(),
        time_ms: number(&fields, Some(columns.time_ms))?,
        frame_ms,
        displayed_ms: number(&fields, columns.between_display).filter(|v| *v > 0.0),
        cpu_busy_ms: number(&fields, columns.cpu_busy),
        gpu_time_ms: number(&fields, columns.gpu_time),
        gpu_busy_ms: number(&fields, columns.gpu_busy),
        runtime: text(&fields, columns.runtime),
        present_mode: text(&fields, columns.present_mode),
        generated: frame_type.is_some_and(|t| t != "Application" && t != "NotSet"),
        pc_latency_ms: number(&fields, columns.pc_latency).filter(|v| *v > 0.0 && *v < 2000.0),
        input_latency_ms: number(&fields, columns.input_latency).filter(|v| *v > 0.0 && *v < 2000.0),
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SecondSample {
    /// Offset from session start, whole seconds in ms.
    pub t_ms: i64,
    pub pid: u32,
    pub frames: u32,
    pub fps: f64,
    pub displayed_fps: Option<f64>,
    pub frame_p50_ms: f64,
    pub frame_p99_ms: f64,
    pub frame_max_ms: f64,
    pub cpu_busy_ms: Option<f64>,
    pub gpu_time_ms: Option<f64>,
    pub gpu_busy_ms: Option<f64>,
    pub stutters: u32,
    /// Loading / not gameplay (see `loading_flags`): left out of the summary.
    pub loading: bool,
    /// Generated frames in this second (`generated_frames`).
    pub generated: u32,
    /// Mean PC latency / input-to-photon latency of the frames reporting it.
    pub pc_latency_ms: Option<f64>,
    pub input_latency_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub frames_presented: u64,
    pub frames_displayed: u64,
    pub frames_generated: u64,
    pub avg_fps: Option<f64>,
    pub low_1pct_fps: Option<f64>,
    pub low_01pct_fps: Option<f64>,
    pub p99_frame_ms: Option<f64>,
    pub stutter_count: u64,
    /// Seconds left out of lows, stutters and average as loading.
    pub loading_seconds: u64,
    pub present_mode: Option<String>,
    pub present_runtime: Option<String>,
    pub avg_cpu_busy_ms: Option<f64>,
    pub avg_gpu_time_ms: Option<f64>,
    pub avg_gpu_busy_ms: Option<f64>,
    /// Frames that arrived after their second was closed (left out).
    pub late_frames: u64,
    /// Present events PresentMon had no room for: frames are missing, so the
    /// numbers above can't be trusted.
    pub overflowed: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Histogram {
    pub counts: Vec<u32>,
    pub overflow_count: u64,
    pub overflow_sum_ms: f64,
}

impl Histogram {
    pub fn new() -> Self {
        Histogram { counts: vec![0; BUCKETS], overflow_count: 0, overflow_sum_ms: 0.0 }
    }

    pub fn add(&mut self, frame_ms: f64) {
        let index = (frame_ms / BUCKET_MS) as usize;
        if index < BUCKETS {
            self.counts[index] = self.counts[index].saturating_add(1);
        } else {
            self.overflow_count += 1;
            self.overflow_sum_ms += frame_ms;
        }
    }

    /// Adds another histogram's frames (several sessions as one group).
    pub fn merge(&mut self, other: &Histogram) {
        for (mine, theirs) in self.counts.iter_mut().zip(&other.counts) {
            *mine = mine.saturating_add(*theirs);
        }
        self.overflow_count += other.overflow_count;
        self.overflow_sum_ms += other.overflow_sum_ms;
    }

    pub fn total(&self) -> u64 {
        self.counts.iter().map(|c| *c as u64).sum::<u64>() + self.overflow_count
    }

    /// Average of the slowest `fraction` of frames (e.g. 0.01 for the 1% low).
    pub fn worst_average_ms(&self, fraction: f64) -> Option<f64> {
        let total = self.total();
        if total == 0 {
            return None;
        }
        let wanted = ((total as f64 * fraction).ceil() as u64).max(1);
        let mut taken = 0u64;
        let mut sum = 0.0;
        if self.overflow_count > 0 {
            let take = self.overflow_count.min(wanted);
            sum += self.overflow_sum_ms / self.overflow_count as f64 * take as f64;
            taken += take;
        }
        for (index, count) in self.counts.iter().enumerate().rev() {
            if taken >= wanted {
                break;
            }
            let take = (*count as u64).min(wanted - taken);
            sum += (index as f64 + 0.5) * BUCKET_MS * take as f64;
            taken += take;
        }
        Some(sum / taken as f64)
    }

    /// Frame time at percentile `p` (0..1), bucket midpoint.
    pub fn percentile_ms(&self, p: f64) -> Option<f64> {
        let total = self.total();
        if total == 0 {
            return None;
        }
        let rank = ((total as f64 * p).ceil() as u64).max(1);
        let mut seen = 0u64;
        for (index, count) in self.counts.iter().enumerate() {
            seen += *count as u64;
            if seen >= rank {
                return Some((index as f64 + 0.5) * BUCKET_MS);
            }
        }
        Some(self.overflow_sum_ms / self.overflow_count.max(1) as f64)
    }

    /// Takes `n` frames out of the bucket holding `frame_ms` (estimates for
    /// sessions recorded before loading screens were told apart).
    pub fn remove(&mut self, frame_ms: f64, n: u64) {
        let index = (frame_ms / BUCKET_MS) as usize;
        if index < BUCKETS {
            self.counts[index] = self.counts[index].saturating_sub(n.min(u32::MAX as u64) as u32);
        } else if self.overflow_count > 0 {
            let take = n.min(self.overflow_count);
            self.overflow_sum_ms = (self.overflow_sum_ms - frame_ms * take as f64).max(0.0);
            self.overflow_count -= take;
            if self.overflow_count == 0 {
                self.overflow_sum_ms = 0.0;
            }
        }
    }

    pub fn from_blob(blob: &[u8], overflow_count: u64, overflow_sum_ms: f64) -> Histogram {
        let mut counts: Vec<u32> = blob.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        counts.resize(BUCKETS, 0);
        Histogram { counts, overflow_count, overflow_sum_ms }
    }

    /// Little-endian u32 per bucket, for the database.
    pub fn counts_blob(&self) -> Vec<u8> {
        self.counts.iter().flat_map(|c| c.to_le_bytes()).collect()
    }
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    let rank = ((sorted.len() as f64 * p).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn most_common(map: &HashMap<String, u64>) -> Option<String> {
    map.iter().max_by_key(|(_, n)| **n).map(|(k, _)| k.clone())
}

#[derive(Debug, Default)]
struct Mean {
    sum: f64,
    n: u64,
}
impl Mean {
    fn add(&mut self, v: Option<f64>) {
        if let Some(v) = v {
            self.sum += v;
            self.n += 1;
        }
    }
    fn get(&self) -> Option<f64> {
        (self.n > 0).then(|| self.sum / self.n as f64)
    }
}

/// A frame is a stutter when it takes over 2.5x the previous second's median
/// and at least 10 ms longer (small spikes at high frame rates do not count).
pub fn is_stutter(frame_ms: f64, reference_ms: f64) -> bool {
    frame_ms > reference_ms * 2.5 && frame_ms > reference_ms + 10.0
}

/// A slower pace that holds this long is a lower frame rate (a menu, a
/// cutscene, a heavier scene), not a row of stutters.
const NEW_PACE_MS: f64 = 1000.0;
/// Fewer slow frames than this in that time are freezes, not a pace.
const NEW_PACE_FRAMES: usize = 10;
/// Quicker frames in a row that do not end a slower pace.
const NEW_PACE_BREAK: usize = 2;

/// Stutters in `current` (frame times in order) against the previous second's
/// median. Frames within a new, slower pace are judged by that pace's own
/// median. `before` / `after`: the neighbouring seconds' frames, since a drop
/// rarely starts on a second's boundary.
fn count_stutters(before: &[f64], current: &[f64], after: &[f64], reference: f64) -> u32 {
    let all: Vec<f64> = before.iter().chain(current).chain(after).copied().collect();
    // Looser than a stutter: a pace just over the limit wavers across it.
    let slow = |ms: f64| ms > reference * 1.5 && ms > reference + 5.0;
    let mut pace = vec![reference; all.len()];
    let mut i = 0;
    while i < all.len() {
        if !slow(all[i]) {
            i += 1;
            continue;
        }
        let (start, mut end, mut j) = (i, i, i + 1);
        while j < all.len() && j - end <= NEW_PACE_BREAK + 1 {
            if slow(all[j]) {
                end = j;
            }
            j += 1;
        }
        let mut run = all[start..=end].to_vec();
        if run.len() >= NEW_PACE_FRAMES && run.iter().sum::<f64>() >= NEW_PACE_MS {
            run.sort_by(f64::total_cmp);
            let own = percentile_sorted(&run, 0.5).max(reference);
            pace[start..=end].fill(own);
        }
        i = end + 1;
    }
    let here = before.len()..before.len() + current.len();
    here.filter(|&k| is_stutter(all[k], pace[k])).count() as u32
}

/// A swap chain with at least this share of the busiest one's frames shows
/// the same frames again (an HDR mod or overlay presenting its own copy).
const TWIN_CHAIN_SHARE: f64 = 0.8;

/// The swap chain a second is measured on: the busiest, or its twin in the
/// same process when more of the twin's frames reach the screen. The hidden
/// copy's display times are not the pace the player sees.
fn main_chain(frames: &[Frame]) -> Option<(u32, String)> {
    let mut chains: HashMap<(u32, &str), (u32, u32)> = HashMap::new(); // presented, displayed
    for f in frames {
        let n = chains.entry((f.pid, f.swap_chain.as_str())).or_default();
        n.0 += 1;
        n.1 += f.displayed_ms.is_some() as u32;
    }
    let (busiest, most) = chains.iter().max_by_key(|(key, n)| (n.0, n.1, **key)).map(|(key, n)| (*key, n.0))?;
    chains
        .into_iter()
        .filter(|(key, n)| key.0 == busiest.0 && n.0 as f64 >= most as f64 * TWIN_CHAIN_SHARE)
        .max_by_key(|(key, n)| (n.1, n.0, *key))
        .map(|((pid, chain), _)| (pid, chain.to_string()))
}

/// Pacing values of one swap chain's frames, in order.
fn chain_pacing(frames: &[Frame], pid: u32, chain: &str, display: bool) -> Vec<f64> {
    frames
        .iter()
        .filter(|f| f.pid == pid && f.swap_chain == chain)
        .filter_map(|f| if display { display_pacing(f) } else { Some(f.frame_ms) })
        .collect()
}

/// A gap between display changes longer than this, while the game kept
/// presenting at its normal pace, means the game was not on screen (another
/// window over it, alt-tab): not a stall the player saw.
pub const OFF_SCREEN_GAP_MS: f64 = 1000.0;

/// Pacing value of one displayed frame: the display interval, unless that
/// interval only spans time the game was off screen.
fn display_pacing(f: &Frame) -> Option<f64> {
    let shown = f.displayed_ms?;
    Some(if shown > OFF_SCREEN_GAP_MS && f.frame_ms < OFF_SCREEN_GAP_MS { f.frame_ms } else { shown })
}

pub struct SessionFrames {
    session_start_ms: i64,
    /// wall-clock ms minus PresentMon's TimeInMs; reset for every capture stream.
    offset_ms: Option<f64>,
    open: HashMap<i64, Vec<Frame>>,
    pending: Vec<SecondSample>,
    /// Gameplay seconds only (the summary's numbers).
    histogram: Histogram,
    /// Every second, used when a session has no gameplay seconds at all.
    all_histogram: Histogram,
    reference_p50: Option<f64>,
    /// The last closed second and its frames in order.
    last_pacing: (i64, Vec<f64>),
    total_frames: u64,
    total_ms: f64,
    play_frames: u64,
    play_ms: f64,
    all_stutters: u64,
    loading_seconds: u64,
    /// The newest closed second waits for the next one: whether it is loading
    /// depends on its neighbours.
    held: Option<(SecondSample, Vec<f64>, f64)>,
    /// (second, own median rule) of the last committed second.
    last_committed: Option<(i64, bool)>,
    displayed: u64,
    generated: u64,
    stutters: u64,
    cpu: Mean,
    gpu: Mean,
    gpu_busy: Mean,
    /// Newest second already closed: frames for it or earlier that arrive
    /// late are left out (re-closing it would count it twice).
    closed_through: Option<i64>,
    late_frames: u64,
    overflowed: u64,
    /// Newest frame time received (wall ms): seconds close behind it.
    newest_at: Option<i64>,
    timing: Timing,
    modes: HashMap<String, u64>,
    runtimes: HashMap<String, u64>,
    last_frame_wall_ms: Option<i64>,
    /// Swap chain and pacing source of the last closed second; the live
    /// feed follows it (all frames until the first second closes).
    main_chain: Option<(u32, String)>,
    display_pacing: bool,
    /// (wall ms, pacing ms) of the newest frames, for the overlay.
    recent: VecDeque<(i64, f32)>,
    /// Pacing of gameplay seconds with stutters, by the second's t_ms.
    hitch_frames: HashMap<i64, Vec<f64>>,
    hitch_frame_count: usize,
}

/// Arrival delay of frames (wall time a row arrived minus the time it maps
/// to), and where late frames fell. Diagnostics for the log.
#[derive(Debug, Default)]
struct Timing {
    streams: u32,
    /// Arrival delay in 250 ms steps, the last bucket 10 s and more.
    lag: Vec<u64>,
    lag_max_ms: i64,
    lag_min_ms: Option<i64>,
    late_seconds: Option<(i64, i64)>,
    late_lag: Option<(i64, i64)>,
    /// How many seconds before the newest closed one late frames belonged to.
    late_behind_max: i64,
    /// Longest wait between two rows arriving (reader or PresentMon stalls).
    last_wall_ms: Option<i64>,
    gap_max_ms: i64,
}

impl Timing {
    fn arrival(&mut self, lag_ms: i64, wall_ms: i64) {
        if let Some(last) = self.last_wall_ms {
            self.gap_max_ms = self.gap_max_ms.max(wall_ms - last);
        }
        self.last_wall_ms = Some(wall_ms);
        if self.lag.is_empty() {
            self.lag = vec![0; 41];
        }
        let i = (lag_ms.max(0) / 250).min(40) as usize;
        self.lag[i] += 1;
        self.lag_max_ms = self.lag_max_ms.max(lag_ms);
        self.lag_min_ms = Some(self.lag_min_ms.map_or(lag_ms, |m| m.min(lag_ms)));
    }

    fn late(&mut self, second: i64, lag_ms: i64, behind: i64) {
        self.late_seconds = Some(self.late_seconds.map_or((second, second), |(a, b)| (a.min(second), b.max(second))));
        self.late_lag = Some(self.late_lag.map_or((lag_ms, lag_ms), |(a, b)| (a.min(lag_ms), b.max(lag_ms))));
        self.late_behind_max = self.late_behind_max.max(behind);
    }

    fn quantile(&self, q: f64) -> i64 {
        let total: u64 = self.lag.iter().sum();
        let rank = ((total as f64) * q).ceil() as u64;
        let mut seen = 0;
        for (i, n) in self.lag.iter().enumerate() {
            seen += n;
            if seen >= rank.max(1) {
                return i as i64 * 250;
            }
        }
        10_000
    }

    fn report(&self) -> String {
        let mut s = format!(
            "arrival delay p50 {} ms, p99 {} ms, min {} ms, max {} ms, longest gap between rows {} ms, {} stream(s)",
            self.quantile(0.5),
            self.quantile(0.99),
            self.lag_min_ms.unwrap_or(0),
            self.lag_max_ms,
            self.gap_max_ms,
            self.streams
        );
        if let (Some((a, b)), Some((lo, hi))) = (self.late_seconds, self.late_lag) {
            s.push_str(&format!(
                "; late frames from seconds {a}-{b} of the session, delay {lo}-{hi} ms, up to {} s behind the newest closed second",
                self.late_behind_max
            ));
        }
        s
    }
}

impl SessionFrames {
    pub fn new(session_start_ms: i64) -> Self {
        SessionFrames {
            session_start_ms,
            offset_ms: None,
            open: HashMap::new(),
            pending: Vec::new(),
            histogram: Histogram::new(),
            all_histogram: Histogram::new(),
            reference_p50: None,
            last_pacing: (i64::MIN, Vec::new()),
            total_frames: 0,
            total_ms: 0.0,
            play_frames: 0,
            play_ms: 0.0,
            all_stutters: 0,
            loading_seconds: 0,
            held: None,
            last_committed: None,
            displayed: 0,
            generated: 0,
            stutters: 0,
            cpu: Mean::default(),
            gpu: Mean::default(),
            gpu_busy: Mean::default(),
            closed_through: None,
            late_frames: 0,
            overflowed: 0,
            newest_at: None,
            timing: Timing::default(),
            modes: HashMap::new(),
            runtimes: HashMap::new(),
            last_frame_wall_ms: None,
            main_chain: None,
            display_pacing: true,
            recent: VecDeque::with_capacity(RECENT),
            hitch_frames: HashMap::new(),
            hitch_frame_count: 0,
        }
    }

    /// A new PresentMon process starts its own clock.
    pub fn new_stream(&mut self) {
        self.offset_ms = None;
    }

    /// The capture lost this many present events (reported when it stops).
    #[cfg_attr(not(windows), allow(dead_code))] // PresentMon only
    pub fn add_overflowed(&mut self, events: u64) {
        self.overflowed += events;
    }

    /// A stream whose frame times are on a clock that maps to wall time by a
    /// known offset (the Vulkan layer's CLOCK_MONOTONIC): no anchoring on the
    /// first frame, which would shift the stream by how late it was read.
    #[cfg_attr(windows, allow(dead_code))] // Linux's layer reader only
    pub fn new_stream_with_offset(&mut self, offset_ms: f64) {
        self.offset_ms = Some(offset_ms);
        self.timing.streams += 1;
        self.timing.last_wall_ms = None;
    }

    /// `wall_ms`: when the row arrived. The first row of a stream anchors
    /// PresentMon's clock to wall time; later rows use their own timestamps.
    pub fn push(&mut self, frame: Frame, wall_ms: i64) {
        if self.offset_ms.is_none() {
            self.timing.streams += 1;
            self.timing.last_wall_ms = None;
        }
        let offset = *self.offset_ms.get_or_insert(wall_ms as f64 - frame.time_ms);
        let at = (offset + frame.time_ms) as i64;
        self.last_frame_wall_ms = Some(wall_ms);
        self.timing.arrival(wall_ms - at, wall_ms);
        if at < self.session_start_ms {
            return;
        }
        let follows = self
            .main_chain
            .as_ref()
            .is_none_or(|(pid, chain)| *pid == frame.pid && *chain == frame.swap_chain);
        if follows {
            let pacing = if self.display_pacing { display_pacing(&frame) } else { Some(frame.frame_ms) };
            if let Some(ms) = pacing.or(if self.main_chain.is_none() { Some(frame.frame_ms) } else { None }) {
                if self.recent.len() == RECENT {
                    self.recent.pop_front();
                }
                self.recent.push_back((wall_ms, ms as f32));
            }
        }
        self.newest_at = Some(self.newest_at.map_or(at, |n| n.max(at)));
        let second = (at - self.session_start_ms) / 1000;
        if self.closed_through.is_some_and(|c| second <= c) {
            self.late_frames += 1;
            self.timing.late(second, wall_ms - at, self.closed_through.unwrap_or(0) - second);
            return;
        }
        self.open.entry(second).or_default().push(frame);
    }

    /// How frames arrived compared with their own time: for the log.
    pub fn timing_report(&self) -> String {
        self.timing.report()
    }

    /// Newest pacing frame times (oldest first), at most `max`.
    #[cfg(test)]
    pub fn recent_frames(&self, max: usize) -> Vec<f32> {
        let skip = self.recent.len().saturating_sub(max);
        self.recent.iter().skip(skip).map(|(_, ms)| *ms).collect()
    }

    /// The newest `span_ms` of pacing frames in `buckets` equal slices of time
    /// (oldest first), each the slowest frame in it, so a spike stays on the graph
    /// for the whole span whatever the frame rate. Times are frame intervals added
    /// up back from the newest frame; a frame longer than a slice fills every slice
    /// it covers. Fewer than `buckets` while less than the span has been seen.
    pub fn graph(&self, span_ms: f64, buckets: usize) -> Vec<f32> {
        let width = span_ms / buckets as f64;
        let mut out: Vec<f32> = Vec::with_capacity(buckets);
        let mut back = 0.0; // ms from the newest frame to the end of this one
        for (_, ms) in self.recent.iter().rev() {
            if back >= span_ms {
                break;
            }
            // Slices from where the frame ends (nearer now) to where it starts.
            let first = (back / width) as usize;
            back += *ms as f64;
            let last = ((back / width).ceil() as usize).saturating_sub(1).clamp(first, buckets - 1);
            for b in first..=last {
                if b == out.len() {
                    out.push(*ms);
                } else {
                    out[b] = out[b].max(*ms);
                }
            }
        }
        out.reverse();
        out
    }

    /// Live FPS and median frame time over the newest second of frames;
    /// None when no frames arrived for 3 s (menu, alt-tab, loading); PresentMon
    /// hands frames over in batches, so a shorter cutoff would flicker.
    pub fn live_rate(&self, now_wall_ms: i64) -> Option<(f64, f64)> {
        let (last_wall, _) = *self.recent.back()?;
        if now_wall_ms - last_wall > 3_000 {
            return None;
        }
        let mut sum = 0.0;
        let mut times = Vec::new();
        for (_, ms) in self.recent.iter().rev() {
            if sum >= 1000.0 {
                break;
            }
            sum += *ms as f64;
            times.push(*ms as f64);
        }
        times.sort_by(f64::total_cmp);
        Some((1000.0 * times.len() as f64 / sum, percentile_sorted(&times, 0.5)))
    }

    pub fn last_frame_wall_ms(&self) -> Option<i64> {
        self.last_frame_wall_ms
    }

    /// Closes every second that ended more than `settle_ms` before the newest
    /// frame received, and before `wall_ms`. Frame data, not the clock, sets
    /// the pace: PresentMon's rows can arrive seconds late when the CPU is
    /// saturated (4 s seen in a test, 745 frames lost in a TLOU session when
    /// seconds closed by the clock alone). When no frame has arrived for
    /// QUIET_MS (paused, minimised, menus without presents) the clock closes
    /// what is left.
    pub fn close_until(&mut self, wall_ms: i64, settle_ms: i64) {
        let quiet = self.last_frame_wall_ms.is_none_or(|last| wall_ms - last >= QUIET_MS);
        let mut until = wall_ms - settle_ms;
        if !quiet {
            if let Some(newest) = self.newest_at {
                until = until.min(newest - settle_ms);
            }
        }
        self.close_before(until);
    }

    /// Closes every second that ended at or before `until_ms` (wall time).
    fn close_before(&mut self, until_ms: i64) {
        let limit = (until_ms - self.session_start_ms).div_euclid(1000);
        let mut ready: Vec<i64> = self.open.keys().copied().filter(|s| *s < limit).collect();
        ready.sort_unstable();
        for second in ready {
            let frames = self.open.remove(&second).unwrap_or_default();
            self.closed_through = Some(self.closed_through.map_or(second, |c| c.max(second)));
            self.close_second(second, frames);
        }
    }

    /// Closes everything still open (session end).
    pub fn close_all(&mut self) {
        self.close_before(i64::MAX / 2);
        if let Some(held) = self.held.take() {
            self.commit(held, None);
        }
    }

    /// Adds a closed second to the totals once its next neighbour is known
    /// (`next`: that second and its own median rule; None = session end).
    fn commit(&mut self, (mut sample, pacing, present_sum): (SecondSample, Vec<f64>, f64), next: Option<(i64, bool)>) {
        let second = sample.t_ms / 1000;
        let slow = sample.frame_p50_ms >= LOADING_P50_MS;
        let before = self.last_committed.is_none_or(|(s, l)| l || s != second - 1);
        let after = next.is_none_or(|(s, l)| l || s != second + 1);
        sample.loading = slow || before || after;
        for ms in &pacing {
            self.all_histogram.add(*ms);
        }
        self.all_stutters += sample.stutters as u64;
        if sample.loading {
            self.loading_seconds += 1;
        } else {
            for ms in &pacing {
                self.histogram.add(*ms);
            }
            self.stutters += sample.stutters as u64;
            self.play_frames += sample.frames as u64;
            self.play_ms += present_sum;
            if sample.stutters > 0 && self.hitch_frame_count + pacing.len() <= HITCH_FRAMES_MAX {
                self.hitch_frame_count += pacing.len();
                self.hitch_frames.insert(sample.t_ms, pacing);
            }
        }
        self.last_committed = Some((second, slow));
        self.pending.push(sample);
    }

    fn close_second(&mut self, second: i64, frames: Vec<Frame>) {
        let Some((pid, chain)) = main_chain(&frames) else { return };
        let main: Vec<&Frame> = frames.iter().filter(|f| f.pid == pid && f.swap_chain == chain).collect();

        // Pacing = what reaches the screen: time between display changes of
        // displayed frames. Time between presents misleads with frame
        // generation (real + generated frame presented back to back: 0.8 ms /
        // 16 ms pairs at an even 120 fps on screen). Without display data
        // (tracking off, most frames dropped) fall back to present intervals.
        // A display gap that only spans time off screen uses the present
        // interval instead (see `display_pacing`).
        let shown = chain_pacing(&frames, pid, &chain, true);
        self.display_pacing = shown.len() * 2 >= main.len();
        self.main_chain = Some((pid, chain.clone()));
        let mut pacing: Vec<f64> = if self.display_pacing {
            shown
        } else {
            chain_pacing(&frames, pid, &chain, false)
        };
        let in_order = pacing.clone();
        pacing.sort_by(f64::total_cmp);
        let p50 = percentile_sorted(&pacing, 0.5);
        let reference = self.reference_p50.unwrap_or(p50);
        let present_sum: f64 = main.iter().map(|f| f.frame_ms).sum();

        let before = if self.last_pacing.0 == second - 1 { std::mem::take(&mut self.last_pacing.1) } else { Vec::new() };
        let after = self.open.get(&(second + 1)).map(|f| chain_pacing(f, pid, &chain, self.display_pacing)).unwrap_or_default();
        let stutters = count_stutters(&before, &in_order, &after, reference);
        self.last_pacing = (second, in_order);
        let mut displayed = Mean::default();
        let mut cpu = Mean::default();
        let mut gpu = Mean::default();
        let mut gpu_busy = Mean::default();
        let mut pc_latency = Mean::default();
        let mut input_latency = Mean::default();
        let generated = generated_frames(&main);
        let generated_count = generated.iter().filter(|g| **g).count() as u32;
        for (f, generated) in main.iter().zip(&generated) {
            displayed.add(f.displayed_ms);
            pc_latency.add(f.pc_latency_ms);
            input_latency.add(f.input_latency_ms);
            if f.displayed_ms.is_some() {
                self.displayed += 1;
            }
            if *generated {
                // Its CPU and GPU time is the hand-over, not the game's work.
                self.generated += 1;
            } else {
                cpu.add(f.cpu_busy_ms);
                gpu.add(f.gpu_time_ms);
                gpu_busy.add(f.gpu_busy_ms);
                self.cpu.add(f.cpu_busy_ms);
                self.gpu.add(f.gpu_time_ms);
                self.gpu_busy.add(f.gpu_busy_ms);
            }
            if let Some(m) = &f.present_mode {
                *self.modes.entry(m.clone()).or_default() += 1;
            }
            if let Some(r) = &f.runtime {
                *self.runtimes.entry(r.clone()).or_default() += 1;
            }
        }
        self.total_frames += main.len() as u64;
        self.total_ms += present_sum;
        self.reference_p50 = Some(p50);

        let sample = SecondSample {
            t_ms: second * 1000,
            pid,
            frames: main.len() as u32,
            fps: 1000.0 * main.len() as f64 / present_sum,
            displayed_fps: displayed.get().map(|ms| 1000.0 / ms),
            frame_p50_ms: p50,
            frame_p99_ms: percentile_sorted(&pacing, 0.99),
            frame_max_ms: *pacing.last().unwrap_or(&0.0),
            cpu_busy_ms: cpu.get(),
            gpu_time_ms: gpu.get(),
            gpu_busy_ms: gpu_busy.get(),
            stutters,
            loading: false,
            generated: generated_count,
            pc_latency_ms: pc_latency.get(),
            input_latency_ms: input_latency.get(),
        };
        if let Some(held) = self.held.take() {
            self.commit(held, Some((second, p50 >= LOADING_P50_MS)));
        }
        self.held = Some((sample, pacing, present_sum));
    }

    /// Pacing of the gameplay seconds that had stutters (see `idle::mark`).
    pub fn take_hitch_frames(&mut self) -> HashMap<i64, Vec<f64>> {
        self.hitch_frame_count = 0;
        std::mem::take(&mut self.hitch_frames)
    }

    pub fn take_samples(&mut self) -> Vec<SecondSample> {
        std::mem::take(&mut self.pending)
    }

    /// Gameplay frames; every frame when no second counts as gameplay.
    fn played(&self) -> bool {
        self.histogram.total() > 0
    }

    pub fn histogram(&self) -> &Histogram {
        if self.played() {
            &self.histogram
        } else {
            &self.all_histogram
        }
    }

    pub fn summary(&self) -> SessionSummary {
        let played = self.played();
        let (frames, ms) = if played { (self.play_frames, self.play_ms) } else { (self.total_frames, self.total_ms) };
        let h = self.histogram();
        SessionSummary {
            frames_presented: self.total_frames,
            frames_displayed: self.displayed,
            frames_generated: self.generated,
            avg_fps: (frames > 0 && ms > 0.0).then(|| 1000.0 * frames as f64 / ms),
            low_1pct_fps: h.worst_average_ms(0.01).map(|ms| 1000.0 / ms),
            low_01pct_fps: h.worst_average_ms(0.001).map(|ms| 1000.0 / ms),
            p99_frame_ms: h.percentile_ms(0.99),
            stutter_count: if played { self.stutters } else { self.all_stutters },
            loading_seconds: if played { self.loading_seconds } else { 0 },
            present_mode: most_common(&self.modes),
            present_runtime: most_common(&self.runtimes),
            avg_cpu_busy_ms: self.cpu.get(),
            avg_gpu_time_ms: self.gpu.get(),
            avg_gpu_busy_ms: self.gpu_busy.get(),
            late_frames: self.late_frames,
            overflowed: self.overflowed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Application,ProcessID,SwapChainAddress,PresentRuntime,SyncInterval,PresentFlags,AllowsTearing,PresentMode,FrameType,TimeInMs,MsBetweenSimulationStart,MsBetweenPresents,MsBetweenDisplayChange,MsInPresentAPI,MsRenderPresentLatency,MsUntilDisplayed,MsPCLatency,CPUStartTimeInMs,MsBetweenAppStart,MsCPUBusy,MsCPUWait,MsGPULatency,MsGPUTime,MsGPUBusy,MsGPUWait,MsAnimationError,AnimationTime,MsFlipDelay,MsAllInputToPhotonLatency,MsClickToPhotonLatency";

    fn row(pid: u32, chain: &str, time: f64, frame: f64, displayed: &str) -> String {
        format!(
            "game.exe,{pid},{chain},DXGI,0,0,1,Hardware: Independent Flip,Application,{time},NA,{frame},{displayed},0.1,0.3,1.8,NA,23.8,{frame},5.0,0.1,0.4,8.0,7.5,0.5,NA,23.8,NA,NA,NA"
        )
    }

    fn frame(pid: u32, chain: &str, time: f64, ms: f64) -> Frame {
        Frame {
            pid,
            swap_chain: chain.into(),
            time_ms: time,
            frame_ms: ms,
            displayed_ms: Some(ms),
            cpu_busy_ms: Some(4.0),
            gpu_time_ms: Some(8.0),
            gpu_busy_ms: Some(7.5),
            runtime: Some("DXGI".into()),
            present_mode: Some("Hardware: Independent Flip".into()),
            generated: false,
            pc_latency_ms: None,
            input_latency_ms: None,
        }
    }

    #[test]
    fn parses_presentmon_2_5_rows() {
        let cols = Columns::from_header(HEADER).unwrap();
        let f = parse_row(&cols, &row(100, "0xA", 68.4, 16.6, "16.7")).unwrap();
        assert_eq!(f.pid, 100);
        assert_eq!(f.frame_ms, 16.6);
        assert_eq!(f.displayed_ms, Some(16.7));
        assert_eq!(f.cpu_busy_ms, Some(5.0));
        assert_eq!(f.gpu_time_ms, Some(8.0));
        assert_eq!(f.gpu_busy_ms, Some(7.5));
        assert!(!f.generated);
        let dropped = parse_row(&cols, &row(100, "0xA", 70.0, 16.6, "NA")).unwrap();
        assert_eq!(dropped.displayed_ms, None);
        assert!(parse_row(&cols, HEADER).is_none());
        assert!(parse_row(&cols, "warning: something").is_none());
    }

    #[test]
    fn latency_is_averaged_per_second_over_the_frames_reporting_it() {
        let cols = Columns::from_header(HEADER).unwrap();
        // MsPCLatency is column 16, MsAllInputToPhotonLatency 28.
        let with = |line: String, pcl: &str, input: &str| {
            let mut f: Vec<String> = line.split(',').map(String::from).collect();
            f[16] = pcl.into();
            f[28] = input.into();
            f.join(",")
        };
        let f = parse_row(&cols, &with(row(1, "a", 10.0, 16.6, "16.6"), "31.5", "NA")).unwrap();
        assert_eq!((f.pc_latency_ms, f.input_latency_ms), (Some(31.5), None));
        let mut sf = SessionFrames::new(0);
        for i in 0..60 {
            let t = 1000.0 + i as f64 * 16.6;
            let input = if i % 20 == 0 { "40" } else { "NA" };
            let line = with(row(1, "a", t, 16.6, "16.6"), if i % 2 == 0 { "30" } else { "34" }, input);
            sf.push(parse_row(&cols, &line).unwrap(), t as i64);
        }
        sf.close_all();
        let s = &sf.take_samples()[0];
        assert_eq!(s.pc_latency_ms, Some(32.0));
        assert_eq!(s.input_latency_ms, Some(40.0));
    }

    #[test]
    fn seconds_use_only_the_busiest_swap_chain() {
        let mut s = SessionFrames::new(1_000_000);
        // 100 fps game frames + a 2 fps launcher window, all in second 0.
        for i in 0..100 {
            s.push(frame(1, "0xGAME", i as f64 * 10.0, 10.0), 1_000_000 + i * 10);
        }
        s.push(frame(2, "0xLAUNCHER", 100.0, 500.0), 1_000_100);
        s.push(frame(2, "0xLAUNCHER", 600.0, 500.0), 1_000_600);
        s.close_until(1_003_000, 1000);
        assert!(s.take_samples().is_empty(), "the newest second waits for its neighbour");
        s.close_all();
        let samples = s.take_samples();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].pid, 1);
        assert_eq!(samples[0].frames, 100);
        assert!((samples[0].fps - 100.0).abs() < 1e-9);
        assert_eq!(samples[0].stutters, 0);
    }

    #[test]
    fn clock_anchors_on_first_row_and_frames_before_start_are_dropped() {
        let mut s = SessionFrames::new(10_000);
        // PresentMon clock 0 arrives at wall 9_500: first frame lands before the session start.
        s.push(frame(1, "a", 0.0, 10.0), 9_500);
        s.push(frame(1, "a", 600.0, 10.0), 10_200); // wall 10_100 -> second 0
        s.push(frame(1, "a", 1_600.0, 10.0), 11_100); // wall 11_100 -> second 1
        s.close_all();
        let t: Vec<i64> = s.take_samples().iter().map(|x| x.t_ms).collect();
        assert_eq!(t, vec![0, 1000]);
    }

    #[test]
    fn frame_generation_pairs_use_display_pacing() {
        // 120 presents/s as 0.8 ms + 15.87 ms pairs, shown evenly every 8.33 ms.
        let mut s = SessionFrames::new(0);
        let mut t = 0.0;
        for second in 0..5 {
            for i in 0..120 {
                let present = if i % 2 == 0 { 0.8 } else { 15.87 };
                let mut f = frame(1, "a", t, present);
                f.displayed_ms = Some(8.335);
                s.push(f, 0);
                t += present;
            }
            let _ = second;
        }
        s.close_all();
        let samples = s.take_samples();
        let summary = s.summary();
        assert_eq!(summary.stutter_count, 0);
        assert!(samples.iter().all(|x| (x.frame_p50_ms - 8.335).abs() < 1e-9));
        assert!((summary.low_1pct_fps.unwrap() - 1000.0 / 8.35).abs() < 0.2);
        assert!((summary.avg_fps.unwrap() - 120.0).abs() < 0.5);
    }

    #[test]
    fn live_rate_follows_the_main_swap_chain() {
        let mut s = SessionFrames::new(0);
        // Second 0: game at 100 fps plus a 2 fps launcher; closes and locks the chain.
        for i in 0..100 {
            s.push(frame(1, "game", i as f64 * 10.0, 10.0), i * 10);
        }
        s.push(frame(2, "launcher", 500.0, 500.0), 500);
        s.close_until(QUIET_MS + 1_000, 1000);
        // Second 1: game speeds up to 200 fps; the launcher keeps presenting.
        for i in 0..200 {
            s.push(frame(1, "game", 1000.0 + i as f64 * 5.0, 5.0), 1000 + i * 5);
        }
        s.push(frame(2, "launcher", 1500.0, 900.0), 1500);
        let (fps, median) = s.live_rate(2000).unwrap();
        assert!((fps - 200.0).abs() < 1e-9, "{fps}");
        assert!((median - 5.0).abs() < 1e-9);
        assert_eq!(s.recent_frames(3), vec![5.0, 5.0, 5.0]);
        assert!(s.live_rate(2_500).is_some());
        assert!(s.live_rate(5_500).is_none(), "stale after 3 s without frames");
    }

    #[test]
    fn falls_back_to_present_intervals_without_display_data() {
        let mut s = SessionFrames::new(0);
        for i in 0..100 {
            let mut f = frame(1, "a", i as f64 * 10.0, 10.0);
            f.displayed_ms = None;
            s.push(f, 0);
        }
        s.close_all();
        assert!((s.take_samples()[0].frame_p50_ms - 10.0).abs() < 1e-9);
        assert!((s.summary().p99_frame_ms.unwrap() - 10.05).abs() < 0.01);
    }

    #[test]
    fn summary_lows_and_stutters() {
        let mut s = SessionFrames::new(0);
        // 10 s at 100 fps; second 5 has ten 60 ms hitches.
        let mut t = 0.0;
        for second in 0..10 {
            let n = if second == 5 { 90 } else { 100 };
            for i in 0..n {
                let ms = if second == 5 && i < 10 { 60.0 } else { 10.0 };
                s.push(frame(1, "a", t, ms), 0);
                t += ms;
            }
            // place frames by their own clock: wall anchor 0 at t=0
        }
        s.close_all();
        let samples = s.take_samples();
        let summary = s.summary();
        assert_eq!(summary.frames_presented, 990);
        assert_eq!(summary.stutter_count, 10);
        // Worst 1% = 10 frames = the ten 60 ms hitches.
        assert!((summary.low_1pct_fps.unwrap() - 1000.0 / 60.05).abs() < 0.1);
        // 980 of 990 frames are 10 ms: the 99th percentile (rank 981) is a hitch.
        assert!((summary.p99_frame_ms.unwrap() - 60.05).abs() < 0.01);
        assert!((s.histogram().percentile_ms(0.98).unwrap() - 10.05).abs() < 0.01);
        assert!(summary.avg_fps.unwrap() < 100.0);
        assert_eq!(samples.iter().map(|x| x.stutters).sum::<u32>(), 10);
        assert_eq!(summary.present_runtime.as_deref(), Some("DXGI"));
    }

    #[test]
    fn loading_screens_stay_out_of_lows_and_stutters() {
        let mut s = SessionFrames::new(0);
        // 3 s at 100 fps, a 2-second loading screen (2 fps), the 800 ms first
        // frame after it, then 5 s at 100 fps.
        let mut t = 0.0;
        let mut add = |s: &mut SessionFrames, ms: f64, n: usize| {
            for _ in 0..n {
                s.push(frame(1, "a", t, ms), 0);
                t += ms;
            }
        };
        add(&mut s, 10.0, 300);
        add(&mut s, 500.0, 4);
        add(&mut s, 800.0, 1);
        add(&mut s, 10.0, 520);
        s.close_all();
        let samples = s.take_samples();
        let loading: Vec<i64> = samples.iter().filter(|x| x.loading).map(|x| x.t_ms / 1000).collect();
        // Start, the two slow seconds and their neighbours, and the end.
        assert_eq!(loading, vec![0, 2, 3, 4, 5, 10]);
        let summary = s.summary();
        assert_eq!(summary.stutter_count, 0, "the hitch after the load is not a stutter");
        assert_eq!(summary.loading_seconds, 6);
        assert!((summary.low_01pct_fps.unwrap() - 100.0).abs() < 0.6, "{:?}", summary.low_01pct_fps);
        assert!((summary.avg_fps.unwrap() - 100.0).abs() < 0.1);
    }

    #[test]
    fn loading_flags_mark_neighbours_and_gaps() {
        let secs = [0, 1, 2, 3, 4, 6, 7, 8, 9];
        let slow = [false, false, true, false, false, false, false, false, false];
        assert_eq!(
            loading_flags(&secs, &slow),
            vec![true, true, true, true, true, true, false, false, true]
        );
    }

    #[test]
    fn histogram_overflow_counts_slow_frames_exactly() {
        let mut h = Histogram::new();
        for _ in 0..99 {
            h.add(10.0);
        }
        h.add(400.0);
        assert_eq!(h.total(), 100);
        assert_eq!(h.worst_average_ms(0.01), Some(400.0));
        assert_eq!(h.counts_blob().len(), BUCKETS * 4);
    }

    #[test]
    fn seconds_wait_for_frames_that_arrive_late() {
        let mut s = SessionFrames::new(0);
        // Second 0 arrives on time; seconds 1-4 are held up and arrive
        // together at 5.5 s (PresentMon behind on a saturated CPU).
        for i in 0..100 {
            s.push(frame(1, "a", i as f64 * 10.0, 10.0), i * 10);
        }
        for wall in [2_000, 3_000, 4_000, 5_000] {
            s.close_until(wall, 3_000);
        }
        for i in 100..500 {
            s.push(frame(1, "a", i as f64 * 10.0, 10.0), 5_500);
        }
        s.close_until(6_000, 3_000);
        s.close_all();
        let samples = s.take_samples();
        let summary = s.summary();
        assert_eq!(summary.late_frames, 0);
        assert_eq!(summary.frames_presented, 500);
        assert_eq!(samples.iter().map(|x| x.frames).collect::<Vec<_>>(), vec![100; 5]);
    }

    #[test]
    fn quiet_capture_closes_by_the_clock() {
        let mut s = SessionFrames::new(0);
        for i in 0..100 {
            s.push(frame(1, "a", i as f64 * 10.0, 10.0), i * 10);
        }
        // No frames afterwards (minimised): the clock closes second 0 once
        // the capture has been quiet long enough.
        s.close_until(5_000, 3_000);
        assert_eq!(s.closed_through, None);
        s.close_until(QUIET_MS + 1_000, 3_000);
        assert_eq!(s.closed_through, Some(0));
    }

    #[test]
    fn a_lasting_drop_is_a_lower_frame_rate_not_stutters() {
        // RDR2 (session 345): 157 fps into a steady 33 fps screen, partway
        // through a second; every frame of a second counted before.
        let mut s = SessionFrames::new(0);
        let mut t = 0.0;
        let mut play = |s: &mut SessionFrames, ms: f64, n: usize| {
            for _ in 0..n {
                s.push(frame(1, "a", t, ms), 0);
                t += ms;
            }
        };
        play(&mut s, 6.4, 580); // to 3.7 s
        play(&mut s, 30.0, 60);
        play(&mut s, 6.4, 400);
        s.close_all();
        assert_eq!(s.summary().stutter_count, 0);
    }

    #[test]
    fn freezes_and_uneven_frames_still_count() {
        let even = vec![6.4; 150];
        let count = |now: &[f64]| count_stutters(&even, now, &even, 6.4);
        // One long freeze, and a short burst of slow frames.
        assert_eq!(count(&[&even[..50], &[1500.0], &even[..50]].concat()), 1);
        assert_eq!(count(&[&even[..50], &[40.0; 12], &even[..50]].concat()), 12);
        // Spikes spread through a second.
        assert_eq!(count(&[&even[..20], &[30.0], &even[..20], &[30.0], &even[..20]].concat()), 2);
        // A freeze inside the slower pace is a stutter of that pace.
        assert_eq!(count(&[&[30.0; 20][..], &[200.0], &[30.0; 20]].concat()), 1);
        // The same pace split by the second's end: part of it lies in the next.
        assert_eq!(count_stutters(&even, &[&even[..100], &[30.0; 10]].concat(), &[30.0; 30], 6.4), 0);
        assert_eq!(count_stutters(&even, &[&even[..100], &[30.0; 10]].concat(), &even, 6.4), 10);
    }

    #[test]
    fn a_copy_of_the_frames_that_reaches_the_screen_is_followed() {
        // GTA IV with an HDR mod: the game's own chain is copied and only
        // now and then displayed; the mod's chain shows every frame. The
        // copy has a frame more in some seconds.
        let mut s = SessionFrames::new(0);
        for i in 0..471 {
            let t = i as f64 * 6.37;
            let mut own = frame(1, "0xGAME", t, 6.37);
            own.displayed_ms = if i % 5 < 3 { Some(if i % 5 == 0 { 31.0 } else { 6.37 }) } else { None };
            s.push(own, 0);
            if i % 157 != 156 {
                let mut shown = frame(1, "0xMOD", t + 0.1, 6.37);
                shown.displayed_ms = Some(6.37);
                s.push(shown, 0);
            }
        }
        s.close_all();
        let summary = s.summary();
        assert_eq!((summary.stutter_count, summary.frames_displayed), (0, 468));
        // Another process, or a chain with far fewer frames, is no twin.
        let mut f = vec![frame(1, "a", 0.0, 5.0), frame(1, "a", 5.0, 5.0), frame(2, "b", 0.0, 5.0), frame(1, "c", 0.0, 5.0)];
        f[0].displayed_ms = None;
        f[1].displayed_ms = None;
        assert_eq!(main_chain(&f), Some((1, "a".to_string())));
    }

    /// Replays a PresentMon CSV (UTF-8):
    /// `SS_CSV=<file> cargo test --lib replays_a_recording -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a recording"]
    fn replays_a_recording() {
        let text = std::fs::read_to_string(std::env::var("SS_CSV").expect("SS_CSV")).unwrap();
        let mut lines = text.lines();
        let cols = Columns::from_header(lines.next().unwrap().trim_start_matches('\u{feff}')).unwrap();
        let mut s = SessionFrames::new(0);
        for f in lines.filter_map(|l| parse_row(&cols, l)) {
            s.push(f, 0);
        }
        s.close_all();
        let r = s.summary();
        println!(
            "{} frames, {} displayed, avg {:.1}, 1% {:.1}, 0.1% {:.1}, stutters {}, loading {} s, {:?}",
            r.frames_presented, r.frames_displayed, r.avg_fps.unwrap_or(0.0), r.low_1pct_fps.unwrap_or(0.0),
            r.low_01pct_fps.unwrap_or(0.0), r.stutter_count, r.loading_seconds, r.present_mode
        );
    }

    #[test]
    fn overflowed_events_add_up_across_captures() {
        // PresentMon restarts when a launcher starts the game's exe.
        let mut frames = SessionFrames::new(0);
        assert_eq!(frames.summary().overflowed, 0);
        frames.add_overflowed(3656);
        frames.new_stream();
        frames.add_overflowed(4);
        assert_eq!(frames.summary().overflowed, 3660);
    }

    #[test]
    fn late_frames_never_reopen_a_closed_second() {
        let mut s = SessionFrames::new(0);
        for second in 0..4i64 {
            for i in 0..100 {
                s.push(frame(1, "a", (second * 1000 + i * 10) as f64, 10.0), second * 1000 + i * 10);
            }
        }
        s.close_until(3_000, 0); // closes seconds 0..2
        // A late batch for second 1 arrives after it closed.
        for i in 0..40 {
            s.push(frame(1, "a", 1_000.0 + i as f64 * 10.0, 10.0), 3_100);
        }
        s.close_all();
        let samples = s.take_samples();
        let summary = s.summary();
        assert_eq!(samples.len(), 4, "second 1 is not closed twice");
        assert_eq!(samples[1].frames, 100);
        assert_eq!(summary.late_frames, 40);
        assert_eq!(summary.frames_presented, 400);
        // Seconds 0 and 3 (session edges) are loading; 1 and 2 are gameplay.
        assert_eq!(summary.loading_seconds, 2);
    }

    #[test]
    fn display_gap_while_off_screen_is_not_a_stutter() {
        let mut s = SessionFrames::new(0);
        let mut t = 0.0;
        for second in 0..5 {
            for i in 0..100 {
                let mut f = frame(1, "a", t, 10.0);
                // Second 2: the game kept presenting but nothing reached the
                // screen for 8.7 s (another window over it).
                if second == 2 && i == 50 {
                    f.displayed_ms = Some(8_740.0);
                }
                s.push(f, t as i64);
                t += 10.0;
            }
        }
        s.close_all();
        let samples = s.take_samples();
        assert!(samples.iter().all(|x| x.frame_max_ms < 11.0), "{:?}", samples.iter().map(|x| x.frame_max_ms).collect::<Vec<_>>());
        assert_eq!(s.summary().stutter_count, 0);
        assert_eq!(s.histogram().overflow_count, 0);
    }

    #[test]
    fn a_real_long_stall_still_counts() {
        let mut s = SessionFrames::new(0);
        let mut t = 0.0;
        for second in 0..5 {
            for i in 0..100 {
                // Second 2 ends in a 1.5 s hang: presents stop too.
                let ms = if second == 2 && i == 99 { 1_500.0 } else { 10.0 };
                t += ms;
                s.push(frame(1, "a", t, ms), t as i64);
            }
        }
        s.close_all();
        let samples = s.take_samples();
        // Kept as a 1.5 s frame (the second without frames it leaves makes its
        // neighbours count as loading, as before).
        assert!(samples.iter().any(|x| x.frame_max_ms == 1_500.0));
    }

    #[test]
    fn dlss_frame_generation_is_told_by_its_handovers() {
        // Vodka with DLSS FG 2x: each game frame (~27 ms, CPU busy = frame)
        // is followed 0.25 ms later by the generated one (CPU busy 0.05 ms).
        let mut frames = Vec::new();
        for i in 0..36 {
            let real = 24.0 + (i % 5) as f64;
            frames.push(Frame { cpu_busy_ms: Some(real - 0.2), gpu_busy_ms: Some(25.0), ..frame(1, "a", 0.0, real) });
            frames.push(Frame { cpu_busy_ms: Some(0.05), gpu_busy_ms: Some(0.2), ..frame(1, "a", 0.0, 0.25) });
        }
        let refs: Vec<&Frame> = frames.iter().collect();
        let generated = generated_frames(&refs);
        assert_eq!(generated.iter().filter(|g| **g).count(), 36);
        assert!(generated.iter().step_by(2).all(|g| !g));
        // 4x: three hand-overs after each game frame.
        let mut mfg = Vec::new();
        for _ in 0..20 {
            mfg.push(Frame { cpu_busy_ms: Some(30.0), ..frame(1, "a", 0.0, 30.0) });
            for _ in 0..3 {
                mfg.push(Frame { cpu_busy_ms: Some(0.05), ..frame(1, "a", 0.0, 0.3) });
            }
        }
        let refs: Vec<&Frame> = mfg.iter().collect();
        assert_eq!(generated_frames(&refs).iter().filter(|g| **g).count(), 60);
    }

    #[test]
    fn fast_menus_and_ordinary_frames_are_not_generated() {
        // A title screen at 2000 fps: every present quick.
        let menu: Vec<Frame> = (0..2000).map(|_| Frame { cpu_busy_ms: Some(0.3), ..frame(1, "a", 0.0, 0.5) }).collect();
        let refs: Vec<&Frame> = menu.iter().collect();
        assert!(generated_frames(&refs).iter().all(|g| !g));
        // A steady 60 fps game.
        let game: Vec<Frame> = (0..60).map(|_| frame(1, "a", 0.0, 16.7)).collect();
        let refs: Vec<&Frame> = game.iter().collect();
        assert!(generated_frames(&refs).iter().all(|g| !g));
        // A few quick presents (a game presenting twice now and then) stay real.
        let mut odd: Vec<Frame> = (0..60).map(|_| frame(1, "a", 0.0, 16.7)).collect();
        for i in [5, 20, 40] {
            odd[i] = Frame { cpu_busy_ms: Some(0.05), ..frame(1, "a", 0.0, 0.3) };
        }
        let refs: Vec<&Frame> = odd.iter().collect();
        assert!(generated_frames(&refs).iter().all(|g| !g));
    }

    /// SS_CSV=<PresentMon csv> cargo test --lib replay_capture -- --ignored --nocapture
    #[test]
    #[ignore]
    fn replay_capture() {
        let text = std::fs::read_to_string(std::env::var("SS_CSV").unwrap()).unwrap();
        let mut lines = text.lines();
        let columns = Columns::from_header(lines.next().unwrap().trim_start_matches('\u{feff}')).unwrap();
        let mut sf = SessionFrames::new(0);
        let mut wall = None;
        for line in lines {
            if let Some(f) = parse_row(&columns, line) {
                let w = *wall.get_or_insert(f.time_ms as i64) ;
                let t = f.time_ms as i64 - w;
                sf.push(f, t);
            }
        }
        sf.close_all();
        for s in sf.take_samples() {
            println!("{:>3} s  frames {:>3}  generated {:>3}  fps {:>6.1}  p50 {:>5.1} ms  cpu busy {:>5.1?}  gpu busy {:>5.1?}  loading {}",
                s.t_ms / 1000, s.frames, s.generated, s.fps, s.frame_p50_ms, s.cpu_busy_ms, s.gpu_busy_ms, s.loading);
        }
        let sum = sf.summary();
        println!("presented {} generated {} avg {:?}", sum.frames_presented, sum.frames_generated, sum.avg_fps);
    }

    #[test]
    fn graph_keeps_the_slowest_frame_per_slice() {
        let mut s = SessionFrames::new(0);
        // 4 s at 100 fps (10 ms), one 50 ms spike, then 1 s more at 10 ms.
        let mut t = 0.0;
        let mut push = |s: &mut SessionFrames, ms: f64| {
            t += ms;
            s.push(frame(1, "game", t, ms), t as i64);
        };
        for _ in 0..400 {
            push(&mut s, 10.0);
        }
        push(&mut s, 50.0);
        for _ in 0..100 {
            push(&mut s, 10.0);
        }
        // 5 s in 100 slices of 50 ms: 5 frames each, the spike exactly one slice.
        let g = s.graph(5_000.0, 100);
        assert_eq!(g.len(), 100);
        assert_eq!(g.iter().filter(|ms| **ms == 50.0).count(), 1, "{g:?}");
        assert_eq!(g[100 - 21], 50.0, "1 s of frames after it: 20 slices");
        assert!(g.iter().all(|ms| *ms == 10.0 || *ms == 50.0));
        // A frame longer than a slice fills each slice it covers.
        push(&mut s, 120.0);
        let g = s.graph(5_000.0, 100);
        assert_eq!(&g[97..], &[120.0, 120.0, 120.0], "120 ms over 50 ms slices");
        // Less history than the span: only the slices seen.
        let mut short = SessionFrames::new(0);
        for i in 1..=10 {
            short.push(frame(1, "game", i as f64 * 10.0, 10.0), i * 10);
        }
        assert_eq!(short.graph(5_000.0, 100).len(), 2);
    }
}
