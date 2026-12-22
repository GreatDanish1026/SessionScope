//! Menus, pause screens and idle time: stretches where the game kept
//! rendering at a flat rate but did almost no work. They are left out of the
//! summary like loading screens (stored as `samples.loading = 2`).
//!
//! A second is a candidate when the GPU worked under 35 % of the frame and
//! the frame pace was even. A run of candidates (brief breaks of up to 2 s
//! bridged) counts as menu / idle when it lasts 30 s or more, holds a steady
//! rate, and the rest of the session was much heavier: the GPU busy at least
//! twice as much of the frame, and the game's CPU use well above the run's.
//! A run at the same cap gameplay sat at is a light scene, not a menu.
//! Without heavier play to compare against nothing is marked, so a light game
//! held at a cap all session keeps its numbers.
//!
//! Loading hitches: a game that keeps presenting while it loads (start-up,
//! a menu leading into a level) freezes for a quarter second or more while
//! its GPU sits idle. The second-by-second rule in `framestats` only catches
//! loading screens whose median frame is slow, so these seconds are found
//! here and stored as loading (`samples.loading = 1`): a freeze of at least
//! `HITCH_MS` in a second where the GPU was under `HITCH_GPU_PCT` busy, and
//! the stuttering seconds next to it or to a loading screen with the GPU
//! under `JOIN_GPU_PCT` (a second where play starts partway shows more). A
//! freeze with the GPU busy is a stutter in play (streaming, shader
//! compiles) and stays. Where the session recorded the game's disk reads,
//! the freeze also needs the game reading in bulk in that second or one
//! beside it (at least `HITCH_READ_MBPS` and twice its usual rate, the
//! lower quartile of its seconds): a light game's GPU is idle in every
//! hitch, and only loading reads in bulk (Vodka at 60 fps, GPU under 10 %,
//! froze for 300-800 ms in play reading 0-17 MB/s; loading read 70-700 MB/s;
//! Resonance streams about 90 MB/s in play and loads at 300-1000). Not the
//! median: on Linux `rchar` counts reads served from the page cache, and The
//! Sinking City 2 read 300-850 MB/s in much of its play (median 193-319) while
//! its loading freezes read 160-370.

use std::collections::HashMap;

use rusqlite::{params, Connection};

/// Stored in `samples.loading` for loading seconds.
pub const LOADING: i64 = 1;
/// Stored in `samples.loading` for menu / idle seconds.
pub const IDLE: i64 = 2;

const HITCH_MS: f64 = 250.0;
const HITCH_GPU_PCT: f64 = 25.0;
const JOIN_GPU_PCT: f64 = 35.0;
const HITCH_READ_MBPS: f64 = 50.0;
/// Setting: stored sessions have been checked for loading hitches once.
const HITCHES_DONE: &str = "loading_hitches_marked_3";

const GPU_SHARE_MAX: f64 = 0.35;
const MIN_RUN_S: usize = 30;
const BRIDGE_S: i64 = 2;
const MIN_REST_S: usize = 60;

/// One gameplay second, as the detection needs it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Second {
    pub t_s: i64,
    pub fps: f64,
    pub p50_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub stutters: i64,
    /// The game's own frame time with frame generation (on-screen frames
    /// come twice as often, the GPU's work is per game frame); None without.
    pub game_frame_ms: Option<f64>,
    pub gpu_busy_ms: Option<f64>,
    pub gpu_pct: Option<f64>,
    /// The game's own CPU use (share of all cores).
    pub process_cpu_pct: Option<f64>,
    /// What the game read from disk in this second, MB/s.
    pub read_mbps: Option<f64>,
}

impl Second {
    /// Share of the frame the GPU worked.
    fn gpu_share(&self) -> Option<f64> {
        let frame = self.game_frame_ms.unwrap_or(self.p50_ms);
        match self.gpu_busy_ms {
            Some(b) if frame > 0.0 => Some(b / frame),
            _ => self.gpu_pct.map(|g| g / 100.0),
        }
    }

    fn candidate(&self) -> bool {
        self.gpu_share().is_some_and(|s| s < GPU_SHARE_MAX) && self.p99_ms <= self.p50_ms * 1.5
    }
}

fn median(v: Vec<f64>) -> Option<f64> {
    quantile(v, 2)
}

/// The value 1/`parts` of the way up (2: the median, 4: the lower quartile).
fn quantile(mut v: Vec<f64>, parts: usize) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[v.len() / parts])
}

/// Which seconds (gameplay only, sorted by time) are loading hitches: a
/// freeze with the GPU idle, spread to the stuttering idle seconds around it.
/// `loading`: seconds already stored as loading screens, which spread too.
pub fn find_loading(seconds: &[Second], loading: &[i64]) -> Vec<bool> {
    let n = seconds.len();
    let gpu_under = |s: &Second, pct: f64| s.gpu_pct.is_some_and(|g| g < pct);
    let joins = |i: usize| seconds[i].stutters > 0 && gpu_under(&seconds[i], JOIN_GPU_PCT);
    let beside_loading = |i: usize| loading.contains(&(seconds[i].t_s - 1)) || loading.contains(&(seconds[i].t_s + 1));
    // With disk reads recorded, a freeze is loading only while the game reads
    // in bulk (in the second itself or one beside it): at least
    // HITCH_READ_MBPS and twice what it usually reads, since a game
    // that streams as it plays reads steadily. Usually: the lower quartile,
    // as a game that streams heavily reads in bulk much of the time.
    let usual_read = quantile(seconds.iter().filter_map(|s| s.read_mbps).collect(), 4);
    let bulk = usual_read.map(|u| HITCH_READ_MBPS.max(u * 2.0));
    let reading = |i: usize| {
        let Some(bulk) = bulk else { return true };
        let near =
            |j: usize| seconds[j].t_s.abs_diff(seconds[i].t_s) <= 1 && seconds[j].read_mbps.is_some_and(|r| r >= bulk);
        (i.saturating_sub(1)..(i + 2).min(n)).any(near)
    };
    let seeds: Vec<usize> = (0..n)
        .filter(|&i| {
            (seconds[i].max_ms >= HITCH_MS && gpu_under(&seconds[i], HITCH_GPU_PCT) && reading(i))
                || (joins(i) && beside_loading(i))
        })
        .collect();
    let mut out = vec![false; n];
    for i in seeds {
        out[i] = true;
        let mut j = i;
        while j > 0 && seconds[j - 1].t_s == seconds[j].t_s - 1 && joins(j - 1) {
            j -= 1;
            out[j] = true;
        }
        let mut j = i;
        while j + 1 < n && seconds[j + 1].t_s == seconds[j].t_s + 1 && joins(j + 1) {
            j += 1;
            out[j] = true;
        }
    }
    out
}

/// Which seconds (gameplay only, sorted by time) are menu / idle.
pub fn find(seconds: &[Second]) -> Vec<bool> {
    let n = seconds.len();
    let mut out = vec![false; n];
    // Runs of candidates, bridging breaks of up to BRIDGE_S seconds.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < n {
        if !seconds[i].candidate() {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i;
        let mut j = i + 1;
        while j < n {
            if seconds[j].t_s - seconds[end].t_s > BRIDGE_S + 1 {
                break;
            }
            if seconds[j].candidate() {
                end = j;
            }
            j += 1;
        }
        runs.push((start, end));
        i = end + 1;
    }
    let long: Vec<(usize, usize)> = runs
        .into_iter()
        .filter(|&(a, b)| {
            let run = &seconds[a..=b];
            if run.len() < MIN_RUN_S || seconds[b].t_s - seconds[a].t_s + 1 < MIN_RUN_S as i64 {
                return false;
            }
            let Some(fps) = median(run.iter().map(|s| s.fps).collect()) else { return false };
            let steady = run.iter().filter(|s| (s.fps - fps).abs() <= fps * 0.05).count();
            steady * 10 >= run.len() * 9
        })
        .collect();
    if long.is_empty() {
        return out;
    }
    let mut in_run = vec![false; n];
    for &(a, b) in &long {
        in_run[a..=b].iter_mut().for_each(|x| *x = true);
    }
    let rest: Vec<&Second> = (0..n).filter(|&i| !in_run[i]).map(|i| &seconds[i]).collect();
    if rest.len() < MIN_REST_S {
        return out;
    }
    let Some(rest_share) = median(rest.iter().filter_map(|s| s.gpu_share()).collect()) else { return out };
    if rest_share < 0.6 {
        return out;
    }
    let rest_cpu = median(rest.iter().filter_map(|s| s.process_cpu_pct).collect());
    // The cap gameplay itself sat at: a light scene under it is still play.
    let rest_cap = crate::analysis::find_cap(rest.iter().map(|s| s.fps));
    for (a, b) in long {
        let run = &seconds[a..=b];
        let run_fps = median(run.iter().map(|s| s.fps).collect()).unwrap_or(0.0);
        if rest_cap.is_some_and(|cap| (run_fps - cap).abs() <= cap * 0.01) {
            continue;
        }
        let share = median(run.iter().filter_map(|s| s.gpu_share()).collect()).unwrap_or(1.0);
        let cpu = median(run.iter().filter_map(|s| s.process_cpu_pct).collect());
        let lighter_cpu = match (cpu, rest_cpu) {
            (Some(c), Some(r)) => c <= r * 0.6,
            _ => true,
        };
        if share <= rest_share * 0.5 && lighter_cpu {
            out[a..=b].iter_mut().for_each(|x| *x = true);
        }
    }
    out
}

/// Seconds `mark` left out.
#[derive(Debug, Clone, Copy, Default)]
pub struct Marked {
    pub loading: usize,
    pub idle: usize,
}

impl Marked {
    pub fn total(&self) -> usize {
        self.loading + self.idle
    }
}

/// Frame times of single seconds, kept while the session ran
/// (`SessionFrames::take_hitch_frames`): a marked second in it comes out of
/// the histogram exactly.
pub type ExactFrames = HashMap<i64, Vec<f64>>;

/// Finds loading hitches and menu / idle time in a stored session, marks them
/// and re-scores the summary without them. A marked second's frames come out
/// of the histogram exactly when `exact` has them (keyed by the second's
/// `t_ms`), else at its median and slowest frame: the pace in idle seconds is
/// flat, so the estimate is close. `idle` false looks for loading hitches
/// only. Returns the seconds marked.
pub fn mark(conn: &Connection, session_id: i64, exact: &ExactFrames, idle: bool) -> rusqlite::Result<Marked> {
    type Row = (i64, i64, f64, f64, f64, f64, i64, Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>);
    let rows: Vec<Row> = {
        let mut stmt = conn.prepare(
            "SELECT t_ms, frames, fps, frame_p50_ms, COALESCE(frame_p99_ms, frame_p50_ms), COALESCE(frame_max_ms, frame_p50_ms),
                    COALESCE(stutters, 0), gpu_busy_ms, gpu_pct, process_cpu_pct,
                    CASE WHEN generated > 0 AND frames > generated THEN 1000.0 * frames / (fps * (frames - generated)) END,
                    process_read_mbps
             FROM samples WHERE session_id = ?1 AND COALESCE(loading, 0) = 0 AND frames > 0 AND fps > 0
                   AND frame_p50_ms IS NOT NULL ORDER BY t_ms",
        )?;
        let rows = stmt.query_map([session_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    let seconds: Vec<Second> = rows
        .iter()
        .map(|r| Second {
            t_s: r.0 / 1000,
            fps: r.2,
            p50_ms: r.3,
            p99_ms: r.4,
            max_ms: r.5,
            stutters: r.6,
            game_frame_ms: r.10,
            gpu_busy_ms: r.7,
            gpu_pct: r.8,
            process_cpu_pct: r.9,
            read_mbps: r.11,
        })
        .collect();
    let stored_loading: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT t_ms / 1000 FROM samples WHERE session_id = ?1 AND loading = ?2")?;
        let rows = stmt.query_map(params![session_id, LOADING], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    let loading = find_loading(&seconds, &stored_loading);
    let idle = if idle { find(&seconds) } else { vec![false; seconds.len()] };
    // 0 play, else the value stored in `samples.loading`.
    let kind: Vec<i64> = loading.iter().zip(&idle).map(|(&l, &i)| if l { LOADING } else if i { IDLE } else { 0 }).collect();
    let marked = Marked {
        loading: kind.iter().filter(|k| **k == LOADING).count(),
        idle: kind.iter().filter(|k| **k == IDLE).count(),
    };
    if marked.total() == 0 {
        return Ok(marked);
    }
    for (r, k) in rows.iter().zip(&kind).filter(|(_, k)| **k != 0) {
        conn.execute("UPDATE samples SET loading = ?3 WHERE session_id = ?1 AND t_ms = ?2", params![session_id, r.0, k])?;
    }
    let (mut frames, mut ms, mut stutters) = (0i64, 0.0f64, 0i64);
    for (r, _) in rows.iter().zip(&kind).filter(|(_, k)| **k == 0) {
        frames += r.1;
        ms += r.1 as f64 * 1000.0 / r.2;
        stutters += r.6;
    }
    let not_play: i64 =
        conn.query_row("SELECT COUNT(*) FROM samples WHERE session_id = ?1 AND COALESCE(loading, 0) != 0", [session_id], |r| r.get(0))?;
    let stored: Option<(Vec<u8>, i64, f64)> = conn
        .query_row(
            "SELECT counts, overflow_count, overflow_sum_ms FROM frame_histograms WHERE session_id = ?1",
            [session_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    let (low1, low01, p99) = match stored {
        Some((blob, count, sum)) => {
            let mut h = crate::framestats::Histogram::from_blob(&blob, count.max(0) as u64, sum);
            for (r, _) in rows.iter().zip(&kind).filter(|(_, k)| **k != 0) {
                match exact.get(&r.0) {
                    Some(frames) => frames.iter().for_each(|ms| h.remove(*ms, 1)),
                    None => {
                        h.remove(r.5, 1);
                        h.remove(r.3, (r.1 - 1).max(0) as u64);
                    }
                }
            }
            conn.execute(
                "UPDATE frame_histograms SET counts = ?2, overflow_count = ?3, overflow_sum_ms = ?4 WHERE session_id = ?1",
                params![session_id, h.counts_blob(), h.overflow_count as i64, h.overflow_sum_ms],
            )?;
            (h.worst_average_ms(0.01).map(|v| 1000.0 / v), h.worst_average_ms(0.001).map(|v| 1000.0 / v), h.percentile_ms(0.99))
        }
        None => (None, None, None),
    };
    conn.execute(
        "UPDATE sessions SET avg_fps = COALESCE(?2, avg_fps), stutter_count = ?3, loading_ms = ?4,
             low_1pct_fps = COALESCE(?5, low_1pct_fps), low_01pct_fps = COALESCE(?6, low_01pct_fps),
             p99_frame_ms = COALESCE(?7, p99_frame_ms)
         WHERE id = ?1",
        params![session_id, (ms > 0.0).then(|| 1000.0 * frames as f64 / ms), stutters, not_play * 1000, low1, low01, p99],
    )?;
    Ok(marked)
}

fn session_ids(conn: &Connection) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT DISTINCT session_id FROM samples WHERE frames IS NOT NULL")?;
    let rows = stmt.query_map([], |r| r.get(0))?;
    rows.collect()
}

/// Marks menu / idle time in every stored session (sessions recorded before
/// it was told apart).
pub fn mark_all(conn: &Connection) -> rusqlite::Result<()> {
    for id in session_ids(conn)? {
        mark(conn, id, &ExactFrames::new(), true)?;
    }
    Ok(())
}

/// Once: marks loading hitches in the sessions stored before they were told
/// apart (their frames are estimated). Returns (sessions changed, seconds).
pub fn mark_loading_once(conn: &Connection) -> rusqlite::Result<Option<(usize, usize)>> {
    if crate::games::get_setting::<bool>(conn, HITCHES_DONE) == Some(true) {
        return Ok(None);
    }
    let (mut sessions, mut seconds) = (0, 0);
    let tx = conn.unchecked_transaction()?;
    for id in session_ids(&tx)? {
        let n = mark(&tx, id, &ExactFrames::new(), false)?.loading;
        if n > 0 {
            sessions += 1;
            seconds += n;
        }
    }
    tx.commit()?;
    let _ = crate::games::set_setting(conn, HITCHES_DONE, &true);
    Ok(Some((sessions, seconds)))
}

/// Setting: stored sessions have had their false stutters at a lasting drop
/// in frame rate taken out once.
const DROPS_DONE: &str = "rate_drops_rescored_1";

/// Which stored seconds only counted stutters because the frame rate dropped
/// and stayed there (`framestats` judges new sessions frame by frame). Per
/// second: (t_s, frames, median, slowest frame, stutters). Only clear cases:
/// the second's slowest frame is no stutter at the new pace.
pub fn find_drops(seconds: &[(i64, i64, f64, f64, i64)]) -> Vec<bool> {
    let stutter = crate::framestats::is_stutter;
    let mut out = vec![false; seconds.len()];
    for i in 1..seconds.len() {
        let (before, now) = (seconds[i - 1], seconds[i]);
        if now.0 != before.0 + 1 || now.1 < 10 || !stutter(now.2, before.2) {
            continue;
        }
        out[i] = now.4 > 0 && !stutter(now.3, now.2);
        // The drop began within the second before: a row of slow frames there,
        // none slower than the new pace allows.
        out[i - 1] |= before.4 >= 5 && !stutter(before.3, now.2);
    }
    out
}

/// Once: takes those stutters out of stored sessions. Returns (sessions
/// changed, stutters).
pub fn rescore_drops_once(conn: &Connection) -> rusqlite::Result<Option<(usize, i64)>> {
    if crate::games::get_setting::<bool>(conn, DROPS_DONE) == Some(true) {
        return Ok(None);
    }
    let (mut sessions, mut total) = (0, 0i64);
    let tx = conn.unchecked_transaction()?;
    for id in session_ids(&tx)? {
        let rows: Vec<(i64, i64, f64, f64, i64, bool)> = {
            let mut stmt = tx.prepare(
                "SELECT t_ms, frames, frame_p50_ms, COALESCE(frame_max_ms, frame_p50_ms), COALESCE(stutters, 0), COALESCE(loading, 0) != 0
                 FROM samples WHERE session_id = ?1 AND frames > 0 AND frame_p50_ms IS NOT NULL ORDER BY t_ms",
            )?;
            let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        let seconds: Vec<_> = rows.iter().map(|r| (r.0 / 1000, r.1, r.2, r.3, r.4)).collect();
        let mut removed = 0;
        for (r, _) in rows.iter().zip(find_drops(&seconds)).filter(|(_, drop)| *drop) {
            tx.execute("UPDATE samples SET stutters = 0 WHERE session_id = ?1 AND t_ms = ?2", params![id, r.0])?;
            if !r.5 {
                removed += r.4;
            }
        }
        if removed > 0 {
            tx.execute("UPDATE sessions SET stutter_count = MAX(0, stutter_count - ?2) WHERE id = ?1", params![id, removed])?;
            sessions += 1;
            total += removed;
        }
    }
    tx.commit()?;
    let _ = crate::games::set_setting(conn, DROPS_DONE, &true);
    Ok(Some((sessions, total)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_rate_drops_lose_their_false_stutters() {
        // RDR2 (session 345): 157 fps, then a steady ~33 fps screen.
        let drops = find_drops(&[
            (263, 157, 6.4, 8.0, 0), (264, 157, 6.4, 8.0, 1), (265, 37, 30.5, 41.6, 35), (266, 33, 30.3, 33.0, 0),
            // The drop starts within 2625 and goes on in 2626.
            (2624, 157, 6.4, 7.0, 0), (2625, 66, 6.4, 38.2, 28), (2626, 53, 17.9, 32.2, 32),
            // A freeze in the slower second, and a gap before one: left alone.
            (3000, 157, 6.4, 7.0, 0), (3001, 30, 30.0, 148.6, 30), (3005, 33, 30.3, 33.0, 5),
        ]);
        let found: Vec<usize> = drops.iter().enumerate().filter(|(_, d)| **d).map(|(i, _)| i).collect();
        assert_eq!(found, [2, 5, 6]);
    }

    fn play(t: i64) -> Second {
        Second { t_s: t, fps: 80.0 + (t % 7) as f64, p50_ms: 12.5, p99_ms: 16.0, max_ms: 17.0, stutters: 0, game_frame_ms: None, gpu_busy_ms: Some(12.0), gpu_pct: Some(95.0), process_cpu_pct: Some(80.0), read_mbps: None }
    }

    fn menu(t: i64) -> Second {
        Second { t_s: t, fps: 60.0, p50_ms: 16.7, p99_ms: 17.2, max_ms: 17.5, stutters: 0, game_frame_ms: None, gpu_busy_ms: Some(3.0), gpu_pct: Some(20.0), process_cpu_pct: Some(30.0), read_mbps: None }
    }

    /// A second with a freeze of `max` ms and `stutters`, the GPU `gpu` % busy.
    fn hitch(t: i64, max: f64, stutters: i64, gpu: Option<f64>) -> Second {
        Second { max_ms: max, p99_ms: max, stutters, gpu_pct: gpu, gpu_busy_ms: None, ..play(t) }
    }

    #[test]
    fn freeze_with_idle_gpu_is_loading() {
        // The Sinking City 2 (session 21): start-up and a menu leading into play.
        let mut s: Vec<Second> = (0..40).map(play).collect();
        s[5] = hitch(5, 294.0, 10, Some(4.0));
        s[6] = hitch(6, 403.0, 3, Some(1.0));
        s[7] = hitch(7, 121.0, 4, Some(5.0));
        s[8] = hitch(8, 111.0, 4, Some(12.0));
        s[9] = hitch(9, 8.0, 0, Some(11.0)); // smooth: the stretch ends
        s[20] = hitch(20, 96.0, 2, Some(12.0));
        s[21] = hitch(21, 379.0, 2, Some(12.0));
        s[22] = hitch(22, 19.0, 7, Some(96.0)); // play again: GPU busy
        let l = find_loading(&s, &[]);
        let marked: Vec<i64> = s.iter().zip(&l).filter(|(_, m)| **m).map(|(x, _)| x.t_s).collect();
        assert_eq!(marked, vec![5, 6, 7, 8, 20, 21]);
    }

    #[test]
    fn loading_screens_and_part_seconds_spread() {
        // The Sinking City 2 (session 23): second 5 a loading screen (stored),
        // 6 stutters with the GPU idle; 12-13 freezes, 14 starts play (27 %).
        let mut s: Vec<Second> = (6..40).map(play).collect();
        s[0] = hitch(6, 125.0, 4, Some(4.0));
        s[6] = hitch(12, 483.0, 2, Some(12.0));
        s[7] = hitch(13, 486.0, 7, Some(17.0));
        s[8] = hitch(14, 118.0, 14, Some(27.0));
        s[9] = hitch(15, 72.0, 1, Some(3.0));
        s[10] = hitch(16, 21.0, 4, Some(96.0));
        let l = find_loading(&s, &[5]);
        let marked: Vec<i64> = s.iter().zip(&l).filter(|(_, m)| **m).map(|(x, _)| x.t_s).collect();
        assert_eq!(marked, vec![6, 12, 13, 14, 15]);
    }

    #[test]
    fn freeze_in_play_stays() {
        let mut s: Vec<Second> = (0..40).map(play).collect();
        // Resonance (session 12): a 254 ms freeze with the GPU at 98 %.
        s[10] = hitch(10, 254.0, 1, Some(98.0));
        // No GPU reading: nothing to tell it by.
        s[20] = hitch(20, 500.0, 1, None);
        // An idle GPU but no long freeze.
        s[30] = hitch(30, 120.0, 3, Some(10.0));
        assert!(find_loading(&s, &[]).iter().all(|m| !m));
    }

    #[test]
    fn light_game_freeze_without_reads_stays() {
        // Vodka (Windows session 148): 60 fps with the GPU under 10 % all
        // session, so every freeze has an idle GPU. Loading read in bulk.
        let light = |t, read| Second { gpu_pct: Some(5.0), read_mbps: Some(read), ..play(t) };
        let mut s: Vec<Second> = (0..60).map(|t| light(t, 2.5)).collect();
        s[22] = Second { max_ms: 2659.0, p99_ms: 2659.0, stutters: 1, gpu_pct: Some(0.0), read_mbps: Some(51.9), ..play(22) };
        s[23] = Second { max_ms: 1522.0, p99_ms: 1522.0, stutters: 1, gpu_pct: Some(1.0), read_mbps: Some(72.9), ..play(23) };
        s[24] = Second { max_ms: 589.0, p99_ms: 589.0, stutters: 2, gpu_pct: Some(3.0), read_mbps: Some(8.4), ..play(24) };
        // Play: a 436 ms freeze reading almost nothing.
        s[40] = Second { max_ms: 436.0, p99_ms: 436.0, stutters: 2, gpu_pct: Some(3.0), read_mbps: Some(0.1), ..play(40) };
        let l = find_loading(&s, &[]);
        let marked: Vec<i64> = s.iter().zip(&l).filter(|(_, m)| **m).map(|(x, _)| x.t_s).collect();
        assert_eq!(marked, vec![22, 23, 24]);
    }

    #[test]
    fn streaming_game_loading_reads_less_than_play() {
        // The Sinking City 2 (Linux session 23, its gameplay seconds): play
        // reads 300-850 MB/s much of the time, the loading freezes before
        // play starts (12-15) and at 24 read 160-370 MB/s. 5 and 55 are
        // stored loading screens. (t, fps, max ms, stutters, GPU %, MB/s)
        let rows = [
            (6, 89.0, 125.0, 4, 4.0, 926.0), (7, 165.0, 8.0, 0, 13.0, 216.0), (8, 157.0, 88.0, 1, 13.0, 2.0),
            (9, 165.0, 8.0, 0, 12.0, 71.0), (10, 165.0, 8.0, 0, 12.0, 1.0), (11, 165.0, 6.0, 0, 13.0, 0.0),
            (12, 80.0, 483.0, 2, 12.0, 0.0), (13, 33.0, 486.0, 7, 17.0, 208.0), (14, 40.0, 118.0, 14, 27.0, 315.0),
            (15, 145.0, 72.0, 1, 3.0, 368.0), (16, 149.0, 21.0, 4, 96.0, 124.0), (17, 156.0, 27.0, 4, 97.0, 8.0),
            (18, 75.0, 59.0, 42, 97.0, 7.0), (19, 61.0, 19.0, 0, 9.0, 571.0), (20, 61.0, 17.0, 0, 8.0, 901.0),
            (21, 48.0, 76.0, 5, 8.0, 0.0), (22, 113.0, 17.0, 0, 11.0, 120.0), (23, 163.0, 14.0, 0, 21.0, 78.0),
            (24, 53.0, 629.0, 6, 23.0, 163.0), (25, 102.0, 14.0, 0, 93.0, 437.0), (26, 106.0, 15.0, 0, 95.0, 447.0),
            (27, 107.0, 14.0, 0, 95.0, 463.0), (28, 114.0, 11.0, 0, 94.0, 854.0), (29, 114.0, 15.0, 0, 94.0, 500.0),
            (30, 113.0, 10.0, 0, 94.0, 413.0), (31, 113.0, 11.0, 0, 94.0, 459.0), (32, 113.0, 10.0, 0, 94.0, 460.0),
            (33, 113.0, 10.0, 0, 94.0, 450.0), (34, 112.0, 11.0, 0, 94.0, 473.0), (35, 112.0, 11.0, 0, 94.0, 480.0),
            (36, 112.0, 12.0, 0, 94.0, 438.0), (37, 111.0, 11.0, 0, 94.0, 400.0), (38, 109.0, 12.0, 0, 94.0, 341.0),
            (39, 109.0, 12.0, 0, 94.0, 496.0), (40, 110.0, 12.0, 0, 94.0, 374.0), (41, 110.0, 11.0, 0, 94.0, 282.0),
            (42, 111.0, 11.0, 0, 94.0, 192.0), (43, 111.0, 11.0, 0, 94.0, 128.0), (44, 111.0, 11.0, 0, 94.0, 141.0),
            (45, 112.0, 12.0, 0, 94.0, 80.0), (46, 111.0, 11.0, 0, 94.0, 88.0), (47, 111.0, 11.0, 0, 94.0, 81.0),
            (48, 113.0, 11.0, 0, 94.0, 88.0), (49, 80.0, 108.0, 3, 94.0, 458.0), (50, 102.0, 18.0, 0, 60.0, 383.0),
            (51, 111.0, 15.0, 0, 94.0, 428.0), (52, 111.0, 11.0, 0, 94.0, 451.0), (53, 108.0, 19.0, 0, 94.0, 319.0),
            (54, 114.0, 12.0, 0, 94.0, 244.0),
        ];
        let s: Vec<Second> = rows
            .iter()
            .map(|&(t, fps, max, stutters, gpu, read)| Second {
                fps,
                p99_ms: max,
                max_ms: max,
                stutters,
                gpu_pct: Some(gpu),
                read_mbps: Some(read),
                ..play(t)
            })
            .collect();
        let l = find_loading(&s, &[5, 55]);
        let marked: Vec<i64> = s.iter().zip(&l).filter(|(_, m)| **m).map(|(x, _)| x.t_s).collect();
        assert_eq!(marked, vec![6, 12, 13, 14, 15, 24]);
    }

    #[test]
    fn menu_after_heavy_play_is_idle() {
        let mut s: Vec<Second> = (0..300).map(play).collect();
        s.extend((300..400).map(menu));
        // A one-second blip inside the menu is bridged.
        s[350] = play(350);
        let idle = find(&s);
        assert!(idle[..300].iter().all(|x| !x));
        assert!(idle[300..400].iter().all(|x| *x));
    }

    #[test]
    fn short_or_light_stretches_stay() {
        // 20 s of menu: too short.
        let mut s: Vec<Second> = (0..300).map(play).collect();
        s.extend((300..320).map(menu));
        assert!(find(&s).iter().all(|x| !x));
        // A light game at 60 fps all session: nothing heavier to compare with.
        let s: Vec<Second> = (0..600).map(menu).collect();
        assert!(find(&s).iter().all(|x| !x));
        // A light scene where the game still works hard on the CPU: gameplay.
        let mut s: Vec<Second> = (0..300).map(play).collect();
        s.extend((300..400).map(|t| Second { process_cpu_pct: Some(75.0), ..menu(t) }));
        assert!(find(&s).iter().all(|x| !x));
    }

    #[test]
    fn light_scene_under_the_gameplay_cap_stays() {
        // Gameplay capped at 157 fps most of the time, the GPU fairly busy.
        let capped = |t| Second { fps: 157.0, p50_ms: 6.37, p99_ms: 7.0, max_ms: 7.5, stutters: 0, game_frame_ms: None, gpu_busy_ms: Some(4.6), gpu_pct: Some(70.0), process_cpu_pct: Some(21.0), read_mbps: None, t_s: t };
        let mut s: Vec<Second> = (0..300).map(capped).collect();
        s.extend((300..360).map(|t| Second { gpu_busy_ms: Some(1.7), gpu_pct: Some(25.0), process_cpu_pct: Some(10.0), ..capped(t) }));
        assert!(find(&s).iter().all(|x| !x));
    }

    #[test]
    fn frame_generation_compares_gpu_work_with_the_game_frame() {
        // FG 2x: on screen every 8.3 ms, the game renders every 16.7 ms with
        // the GPU busy 15 ms. Busy against the on-screen frame reads 1.8 (full).
        // A menu without FG next to it is still found.
        let play_fg = |t| Second { fps: 120.0 + (t % 7) as f64, p50_ms: 8.3, p99_ms: 10.0, max_ms: 11.0, stutters: 0, game_frame_ms: Some(16.7), gpu_busy_ms: Some(15.0), gpu_pct: Some(97.0), process_cpu_pct: Some(60.0), read_mbps: None, t_s: t };
        let mut s: Vec<Second> = (0..300).map(play_fg).collect();
        s.extend((300..360).map(menu));
        let idle = find(&s);
        assert!(idle[..300].iter().all(|x| !x) && idle[300..].iter().all(|x| *x));
        // The same game frames counted against the on-screen frame time would
        // be "twice as busy"; the share is per game frame.
        assert!((play_fg(0).gpu_share().unwrap() - 15.0 / 16.7).abs() < 1e-9);
    }

    #[test]
    fn uneven_pace_is_not_a_menu() {
        let mut s: Vec<Second> = (0..300).map(play).collect();
        s.extend((300..400).map(|t| Second { fps: 40.0 + (t % 30) as f64, ..menu(t) }));
        assert!(find(&s).iter().all(|x| !x));
    }
}

#[cfg(test)]
mod real_db {
    /// SS_DB=<copy> cargo test --lib loading_hitches_on_copy -- --ignored --nocapture
    /// SS_DB=<copy> cargo test --lib rate_drops_on_copy -- --ignored --nocapture
    #[test]
    #[ignore]
    fn rate_drops_on_copy() {
        let conn = crate::db::open(std::path::Path::new(&std::env::var("SS_DB").unwrap())).unwrap();
        let read = |conn: &rusqlite::Connection| -> Vec<(i64, i64)> {
            let mut stmt = conn.prepare("SELECT id, stutter_count FROM sessions WHERE stutter_count IS NOT NULL ORDER BY id").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        let before = read(&conn);
        println!("{:?}", super::rescore_drops_once(&conn).unwrap());
        for (b, a) in before.iter().zip(read(&conn)).filter(|(b, a)| b.1 != a.1) {
            println!("session {}: stutters {} -> {}", b.0, b.1, a.1);
        }
        assert_eq!(super::rescore_drops_once(&conn).unwrap(), None);
    }

    #[test]
    #[ignore]
    fn loading_hitches_on_copy() {
        let conn = crate::db::open(std::path::Path::new(&std::env::var("SS_DB").unwrap())).unwrap();
        let read = |conn: &rusqlite::Connection| -> Vec<(i64, f64, f64, f64, i64, i64)> {
            let mut stmt = conn
                .prepare("SELECT id, avg_fps, low_1pct_fps, low_01pct_fps, stutter_count, loading_ms FROM sessions WHERE avg_fps IS NOT NULL ORDER BY id")
                .unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        let before = read(&conn);
        println!("{:?}", super::mark_loading_once(&conn).unwrap());
        for (b, a) in before.iter().zip(read(&conn)) {
            if (b.1, b.2, b.4, b.5) != (a.1, a.2, a.4, a.5) {
                println!(
                    "session {}: avg {:.1} -> {:.1}, 1% {:.1} -> {:.1}, 0.1% {:.1} -> {:.1}, stutters {} -> {}, loading {} -> {} s",
                    b.0, b.1, a.1, b.2, a.2, b.3, a.3, b.4, a.4, b.5 / 1000, a.5 / 1000
                );
            }
        }
    }
}
