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

use rusqlite::{params, Connection};

/// Stored in `samples.loading` for menu / idle seconds (1 = loading screen).
pub const IDLE: i64 = 2;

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
    /// The game's own frame time with frame generation (on-screen frames
    /// come twice as often, the GPU's work is per game frame); None without.
    pub game_frame_ms: Option<f64>,
    pub gpu_busy_ms: Option<f64>,
    pub gpu_pct: Option<f64>,
    /// The game's own CPU use (share of all cores).
    pub process_cpu_pct: Option<f64>,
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

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[v.len() / 2])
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

/// Finds menu / idle time in a stored session, marks it and re-scores the
/// summary without it. Frames of a marked second come out of the histogram
/// at its median and slowest frame: the pace in those seconds is flat, so the
/// estimate is close. Returns the seconds marked.
pub fn mark(conn: &Connection, session_id: i64) -> rusqlite::Result<usize> {
    type Row = (i64, i64, f64, f64, f64, f64, i64, Option<f64>, Option<f64>, Option<f64>, Option<f64>);
    let rows: Vec<Row> = {
        let mut stmt = conn.prepare(
            "SELECT t_ms, frames, fps, frame_p50_ms, COALESCE(frame_p99_ms, frame_p50_ms), COALESCE(frame_max_ms, frame_p50_ms),
                    COALESCE(stutters, 0), gpu_busy_ms, gpu_pct, process_cpu_pct,
                    CASE WHEN generated > 0 AND frames > generated THEN 1000.0 * frames / (fps * (frames - generated)) END
             FROM samples WHERE session_id = ?1 AND COALESCE(loading, 0) = 0 AND frames > 0 AND fps > 0
                   AND frame_p50_ms IS NOT NULL ORDER BY t_ms",
        )?;
        let rows = stmt.query_map([session_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?))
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
            game_frame_ms: r.10,
            gpu_busy_ms: r.7,
            gpu_pct: r.8,
            process_cpu_pct: r.9,
        })
        .collect();
    let idle = find(&seconds);
    let marked = idle.iter().filter(|x| **x).count();
    if marked == 0 {
        return Ok(0);
    }
    for (r, _) in rows.iter().zip(&idle).filter(|(_, i)| **i) {
        conn.execute("UPDATE samples SET loading = ?3 WHERE session_id = ?1 AND t_ms = ?2", params![session_id, r.0, IDLE])?;
    }
    let (mut frames, mut ms, mut stutters) = (0i64, 0.0f64, 0i64);
    for (r, _) in rows.iter().zip(&idle).filter(|(_, i)| !**i) {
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
            for (r, _) in rows.iter().zip(&idle).filter(|(_, i)| **i) {
                h.remove(r.5, 1);
                h.remove(r.3, (r.1 - 1).max(0) as u64);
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

/// Marks menu / idle time in every stored session (sessions recorded before
/// it was told apart).
pub fn mark_all(conn: &Connection) -> rusqlite::Result<()> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT DISTINCT session_id FROM samples WHERE frames IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for id in ids {
        mark(conn, id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(t: i64) -> Second {
        Second { t_s: t, fps: 80.0 + (t % 7) as f64, p50_ms: 12.5, p99_ms: 16.0, game_frame_ms: None, gpu_busy_ms: Some(12.0), gpu_pct: Some(95.0), process_cpu_pct: Some(80.0) }
    }

    fn menu(t: i64) -> Second {
        Second { t_s: t, fps: 60.0, p50_ms: 16.7, p99_ms: 17.2, game_frame_ms: None, gpu_busy_ms: Some(3.0), gpu_pct: Some(20.0), process_cpu_pct: Some(30.0) }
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
        let capped = |t| Second { fps: 157.0, p50_ms: 6.37, p99_ms: 7.0, game_frame_ms: None, gpu_busy_ms: Some(4.6), gpu_pct: Some(70.0), process_cpu_pct: Some(21.0), t_s: t };
        let mut s: Vec<Second> = (0..300).map(capped).collect();
        s.extend((300..360).map(|t| Second { gpu_busy_ms: Some(1.7), gpu_pct: Some(25.0), process_cpu_pct: Some(10.0), ..capped(t) }));
        assert!(find(&s).iter().all(|x| !x));
    }

    #[test]
    fn frame_generation_compares_gpu_work_with_the_game_frame() {
        // FG 2x: on screen every 8.3 ms, the game renders every 16.7 ms with
        // the GPU busy 15 ms. Busy against the on-screen frame reads 1.8 (full).
        // A menu without FG next to it is still found.
        let play_fg = |t| Second { fps: 120.0 + (t % 7) as f64, p50_ms: 8.3, p99_ms: 10.0, game_frame_ms: Some(16.7), gpu_busy_ms: Some(15.0), gpu_pct: Some(97.0), process_cpu_pct: Some(60.0), t_s: t };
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
