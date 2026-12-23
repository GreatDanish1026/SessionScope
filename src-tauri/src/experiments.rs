//! Guided experiments: "play this game a while with X changed" and a verdict
//! from comparing the sessions before and after. The setting under test is
//! one of the PC states recorded with every session (pccheck.rs); driver
//! settings are changed by SessionScope (and put back on Undo), Windows and
//! BIOS settings by the user.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::compare::{self, Comparison};
use crate::dxvk::DXVK;
use crate::pccheck::{FRAME_CAP, MEMORY_INTEGRITY, RESIZABLE_BAR, SMT};

/// Gameplay each side needs before a verdict.
pub const MIN_GAMEPLAY_MS: i64 = 20 * 60 * 1000;
/// Sessions shorter than this don't count (menus, crashes, quick checks).
const MIN_SESSION_MS: i64 = 3 * 60 * 1000;
/// Baseline sessions taken from before the experiment, newest first.
const MAX_BASELINE_SESSIONS: usize = 10;
/// Assumed session-to-session spread when a side has one session.
const DEFAULT_SPREAD: f64 = 0.04;
/// Differences smaller than this share are "about the same" however steady.
const MIN_EFFECT: f64 = 0.02;
/// DXVK changes a game's files: a gain has to be worth that.
const DXVK_MIN_GAIN_PCT: f64 = 5.0;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Experiment {
    pub id: i64,
    pub game_id: i64,
    pub name: String,
    pub baseline: String,
    pub trial: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    /// kept | undone | cancelled; None while running.
    pub outcome: Option<String>,
    /// SessionScope changes this setting itself (driver settings).
    pub applied_by_app: bool,
    /// What the user has to do before playing, when the PC isn't set up for
    /// the trial yet.
    pub to_do: Option<String>,
    pub baseline_ms: i64,
    pub trial_ms: i64,
    pub comparison: Option<Comparison>,
    pub result: Option<Judgement>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Judgement {
    /// notEnough | better | worse | same
    pub verdict: String,
    /// What was judged: "average fps", "smoothness" or the slowest frames.
    pub measure: String,
    /// Change in that measure, percent (trial against baseline).
    pub change_pct: Option<f64>,
    pub text: String,
}

/// Experiments a game can run, given the PC's current state.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub name: String,
    pub current: String,
    pub title: String,
    pub detail: String,
    pub applied_by_app: bool,
    /// Why it can't be tried in this game.
    pub blocked: Option<String>,
    /// Whether it is likely to help, from the game's recorded play.
    pub hint: Option<crate::dxvk::Hint>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn flip(v: &str) -> &'static str {
    if v == "on" {
        "off"
    } else {
        "on"
    }
}

/// The game's current PC state (its newest exe's driver profile).
fn live_state(conn: &Connection, game_id: i64) -> Vec<(String, String)> {
    let exes = crate::gamedriver::game_exes(conn, game_id);
    crate::pccheck::session_state(exes.first().map(String::as_str).unwrap_or(""), None)
}

fn dxvk_offer(conn: &Connection, game_id: i64) -> Option<Offer> {
    let o = crate::dxvk::offer(conn, game_id)?;
    let current = if o.on { "on" } else { "off" };
    let detail = match o.api {
        None => "SessionScope takes its DXVK files out of the game's folder again; Undo puts them back.".to_string(),
        Some(api) => format!(
            "DXVK runs this {api} game on Vulkan, which can lift the slow moments of older games. SessionScope adds DXVK {} to the game's folder without replacing anything; Undo takes it out. The first session can stutter while it prepares. On an HDR desktop the picture can look darker. Don't use it in online games: some ban added files. Judged on the slowest 1 % of frames.",
            crate::dxvk::VERSION
        ),
    };
    Some(Offer {
        name: DXVK.into(),
        title: format!("DXVK {} (experimental)", flip(current)),
        current: current.into(),
        detail,
        applied_by_app: true,
        blocked: o.blocked,
        hint: o.hint,
    })
}

pub fn offers(conn: &Connection, game_id: i64) -> Vec<Offer> {
    let has_exe = !crate::gamedriver::game_exes(conn, game_id).is_empty();
    let mut out = Vec::new();
    for (name, current) in live_state(conn, game_id) {
        let (title, detail, by_app) = match name.as_str() {
            MEMORY_INTEGRITY => (
                format!("Memory Integrity {}", flip(&current)),
                "You turn Memory Integrity (Windows Security > Device security > Core isolation) on or off and restart, then play as usual. Its cost shows mostly in CPU-limited games. Keep in mind it's a security feature.".to_string(),
                false,
            ),
            SMT => (
                format!("SMT {}", flip(&current)),
                "You change SMT in the BIOS, then play as usual. Some games run better with one thread per core, others with two.".to_string(),
                false,
            ),
            RESIZABLE_BAR if has_exe => (
                format!("Resizable BAR {} for this game", flip(&current)),
                "SessionScope changes the game's NVIDIA driver profile; Undo puts it back. NVIDIA turns Resizable BAR on only in games it has tested, and some games gain a few percent from it. It needs Resizable BAR on in the BIOS.".to_string(),
                true,
            ),
            FRAME_CAP if has_exe => (
                "A frame-rate cap for this game".to_string(),
                "SessionScope sets the NVIDIA driver's frame cap for the game; Undo puts it back. A cap a little below what the game usually reaches gives steadier frame pacing and often lower latency, at the cost of peak fps. Judged on smoothness (1% lows against the average).".to_string(),
                true,
            ),
            _ => continue,
        };
        out.push(Offer {
            name,
            current,
            title,
            detail,
            applied_by_app: by_app,
            blocked: None,
            hint: None,
        });
    }
    out.extend(dxvk_offer(conn, game_id));
    out
}

fn judged_by_smoothness(name: &str) -> bool {
    name == FRAME_CAP
}

/// Changed (and put back) by SessionScope itself.
fn applied_by_app(name: &str) -> bool {
    [FRAME_CAP, RESIZABLE_BAR, DXVK].contains(&name)
}

pub fn start(conn: &Connection, game_id: i64, name: &str, trial: Option<String>) -> Result<i64, String> {
    if active(conn, game_id)?.is_some() {
        return Err("This game already has an experiment running: finish it first.".into());
    }
    let state = if name == DXVK {
        vec![(DXVK.to_string(), if crate::dxvk::is_on(conn, game_id) { "on" } else { "off" }.to_string())]
    } else {
        live_state(conn, game_id)
    };
    let baseline = state
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.clone())
        .ok_or_else(|| format!("{name} can't be read on this PC."))?;
    let (trial, restore) = match name {
        FRAME_CAP => {
            let fps: u32 = trial
                .as_deref()
                .and_then(|t| t.trim().trim_end_matches(" fps").parse().ok())
                .ok_or("Choose a frame cap.")?;
            if !(20..=1023).contains(&fps) {
                return Err("Choose a cap between 20 and 1023 fps.".into());
            }
            let restore = crate::gamedriver::own_value(conn, game_id, "frameCap")?;
            crate::gamedriver::set(conn, game_id, "frameCap", Some(fps))?;
            (format!("{fps} fps"), restore)
        }
        RESIZABLE_BAR => {
            let restore = crate::gamedriver::own_value(conn, game_id, "resizableBar")?;
            let on = baseline != "on";
            crate::gamedriver::set(conn, game_id, "resizableBar", Some(on as u32))?;
            (flip(&baseline).to_string(), restore)
        }
        DXVK => {
            crate::dxvk::set(conn, game_id, baseline != "on")?;
            (flip(&baseline).to_string(), None)
        }
        MEMORY_INTEGRITY | SMT => (flip(&baseline).to_string(), None),
        other => return Err(format!("{other} can't be tested.")),
    };
    if trial == baseline {
        return Err(format!("{name} is already {trial}."));
    }
    conn.execute(
        "INSERT INTO experiments (game_id, name, baseline, trial, started_at, restore) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![game_id, name, baseline, trial, now_ms(), restore],
    )
    .map_err(|e| {
        if name == DXVK {
            let _ = crate::dxvk::set(conn, game_id, baseline == "on");
        }
        format!("Could not save the experiment: {e}")
    })?;
    Ok(conn.last_insert_rowid())
}

fn active(conn: &Connection, game_id: i64) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT id FROM experiments WHERE game_id = ?1 AND ended_at IS NULL",
        [game_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Ends an experiment: keep the trial setting, or undo it (driver settings
/// go back to what the game had; Windows settings are the user's to change).
pub fn finish(conn: &Connection, id: i64, keep: bool) -> Result<(), String> {
    let (game_id, name, restore, ended, baseline): (i64, String, Option<u32>, Option<i64>, String) = conn
        .query_row(
            "SELECT game_id, name, restore, ended_at, baseline FROM experiments WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(|_| "Unknown experiment".to_string())?;
    if ended.is_some() {
        return Ok(());
    }
    if !keep {
        match name.as_str() {
            FRAME_CAP => crate::gamedriver::set(conn, game_id, "frameCap", restore)?,
            RESIZABLE_BAR => crate::gamedriver::set(conn, game_id, "resizableBar", restore)?,
            DXVK => crate::dxvk::set(conn, game_id, baseline == "on")?,
            _ => {}
        }
    }
    conn.execute(
        "UPDATE experiments SET ended_at = ?2, outcome = ?3 WHERE id = ?1",
        params![id, now_ms(), if keep { "kept" } else { "undone" }],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn delete(conn: &Connection, id: i64) -> Result<(), String> {
    finish(conn, id, false)?;
    conn.execute("DELETE FROM experiments WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

struct Run {
    id: i64,
    started_at: i64,
    gameplay_ms: i64,
    avg_fps: f64,
    low_1pct_fps: Option<f64>,
    state: Option<String>,
}

fn runs(conn: &Connection, game_id: i64, name: &str) -> Vec<Run> {
    let mut stmt = match conn.prepare(
        "SELECT s.id, s.started_at, s.ended_at - s.started_at - COALESCE(s.loading_ms, 0), s.avg_fps, s.low_1pct_fps,
                (SELECT value FROM session_system WHERE session_id = s.id AND name = ?2)
         FROM sessions s
         WHERE s.game_id = ?1 AND s.ended_at IS NOT NULL AND s.avg_fps IS NOT NULL
         ORDER BY s.started_at",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    stmt.query_map(params![game_id, name], |r| {
        Ok(Run {
            id: r.get(0)?,
            started_at: r.get(1)?,
            gameplay_ms: r.get::<_, i64>(2)?.max(0),
            avg_fps: r.get(3)?,
            low_1pct_fps: r.get(4)?,
            // Recorded only since DXVK was first tried: before that it was off.
            state: r.get::<_, Option<String>>(5)?.or_else(|| (name == DXVK).then(|| "off".to_string())),
        })
    })
    .map(|rows| rows.flatten().filter(|r| r.gameplay_ms >= MIN_SESSION_MS).collect())
    .unwrap_or_default()
}

/// The sessions on each side: trial = during the experiment with the trial
/// state; baseline = the baseline state during it, plus the newest from
/// before it (unrecorded state counts as the baseline: it's what the PC had).
fn sides<'a>(runs: &'a [Run], e: &Experiment) -> (Vec<&'a Run>, Vec<&'a Run>) {
    let end = e.ended_at.unwrap_or(i64::MAX);
    let during = |r: &&Run| r.started_at >= e.started_at && r.started_at <= end;
    let trial: Vec<&Run> = runs
        .iter()
        .filter(during)
        .filter(|r| r.state.as_deref() == Some(e.trial.as_str()))
        .collect();
    let mut baseline: Vec<&Run> = runs
        .iter()
        .filter(during)
        .filter(|r| r.state.as_deref() == Some(e.baseline.as_str()))
        .collect();
    let before = runs
        .iter()
        .rev()
        .filter(|r| r.started_at < e.started_at)
        .filter(|r| r.state.is_none() || r.state.as_deref() == Some(e.baseline.as_str()))
        .take(MAX_BASELINE_SESSIONS);
    baseline.extend(before);
    (baseline, trial)
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

/// Relative spread (standard deviation / mean) of per-session values.
fn spread(v: &[f64]) -> Option<f64> {
    if v.len() < 2 {
        return None;
    }
    let m = mean(v);
    let var = v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (v.len() - 1) as f64;
    (m > 0.0).then(|| var.sqrt() / m)
}

/// Verdict from per-session values (higher is better) and gameplay per side.
pub fn judge(measure: &str, base: &[f64], trial: &[f64], base_ms: i64, trial_ms: i64, a: f64, b: f64) -> Judgement {
    let need = |ms: i64| ((MIN_GAMEPLAY_MS - ms).max(0) + 59_999) / 60_000;
    if base_ms < MIN_GAMEPLAY_MS || trial_ms < MIN_GAMEPLAY_MS || base.is_empty() || trial.is_empty() || a <= 0.0 {
        let text = match (need(base_ms), need(trial_ms)) {
            (0, t) => format!("Play about {t} more minutes with the change for a verdict."),
            (b, 0) => format!("Needs about {b} more minutes without the change (put it back for a session or two)."),
            (b, t) => format!("Needs about {t} more minutes with the change and {b} without."),
        };
        return Judgement {
            verdict: "notEnough".into(),
            measure: measure.into(),
            change_pct: None,
            text,
        };
    }
    let change = (b - a) / a;
    // Noise: standard error of the difference from the sessions' spread.
    let sa = spread(base).or(spread(trial)).unwrap_or(DEFAULT_SPREAD);
    let sb = spread(trial).or(spread(base)).unwrap_or(DEFAULT_SPREAD);
    let se = (sa * sa / base.len() as f64 + sb * sb / trial.len() as f64).sqrt();
    let pct = change * 100.0;
    let (verdict, text) = if change.abs() < MIN_EFFECT.max(2.0 * se) {
        (
            "same",
            if change.abs() < MIN_EFFECT {
                format!("About the same: {pct:+.1} % {measure}, too small to matter.")
            } else {
                format!("No clear difference: {pct:+.1} % {measure}, but sessions vary by about {:.0} % on their own. More sessions would tell.", sa.max(sb) * 100.0)
            },
        )
    } else if change > 0.0 {
        (
            "better",
            format!("Better: {pct:+.1} % {measure}, more than sessions vary on their own."),
        )
    } else {
        (
            "worse",
            format!("Worse: {pct:+.1} % {measure}, more than sessions vary on their own."),
        )
    };
    Judgement {
        verdict: verdict.into(),
        measure: measure.into(),
        change_pct: Some(pct),
        text,
    }
}

fn load(conn: &Connection, game_id: i64) -> Vec<Experiment> {
    let mut stmt = match conn.prepare(
        "SELECT id, name, baseline, trial, started_at, ended_at, outcome FROM experiments
         WHERE game_id = ?1 ORDER BY started_at DESC",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    stmt.query_map([game_id], |r| {
        let name: String = r.get(1)?;
        Ok(Experiment {
            id: r.get(0)?,
            game_id,
            applied_by_app: applied_by_app(&name),
            name,
            baseline: r.get(2)?,
            trial: r.get(3)?,
            started_at: r.get(4)?,
            ended_at: r.get(5)?,
            outcome: r.get(6)?,
            to_do: None,
            baseline_ms: 0,
            trial_ms: 0,
            comparison: None,
            result: None,
        })
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

/// A game's experiments, newest first, with their progress and verdicts.
pub fn list(conn: &Connection, game_id: i64) -> Vec<Experiment> {
    let mut list = load(conn, game_id);
    let live = if list.iter().any(|e| e.ended_at.is_none() && !e.applied_by_app) {
        live_state(conn, game_id)
    } else {
        Vec::new()
    };
    for e in &mut list {
        let runs = runs(conn, game_id, &e.name);
        let (base, trial) = sides(&runs, e);
        e.baseline_ms = base.iter().map(|r| r.gameplay_ms).sum();
        e.trial_ms = trial.iter().map(|r| r.gameplay_ms).sum();
        let ids = |v: &[&Run]| v.iter().map(|r| r.id).collect::<Vec<_>>();
        let cmp = compare::compare_sessions(conn, game_id, &ids(&base), &ids(&trial)).ok();
        let smooth = judged_by_smoothness(&e.name);
        let lows = e.name == DXVK;
        let value = |r: &&Run| {
            if lows {
                r.low_1pct_fps
            } else if smooth {
                r.low_1pct_fps.map(|l| l / r.avg_fps)
            } else {
                Some(r.avg_fps)
            }
        };
        let bv: Vec<f64> = base.iter().filter_map(value).collect();
        let tv: Vec<f64> = trial.iter().filter_map(value).collect();
        let pick = |g: &crate::compare::GroupStats| {
            if lows {
                g.low_1pct_fps
            } else if smooth {
                g.low_1pct_fps.zip(g.avg_fps).map(|(l, a)| l / a)
            } else {
                g.avg_fps
            }
        };
        let (a, b) = cmp
            .as_ref()
            .map(|c| (pick(&c.a).unwrap_or(0.0), pick(&c.b).unwrap_or(0.0)))
            .unwrap_or((0.0, 0.0));
        e.result = Some(judge(
            if lows {
                "in the slowest 1 % of frames"
            } else if smooth {
                "smoothness"
            } else {
                "average fps"
            },
            &bv,
            &tv,
            e.baseline_ms,
            e.trial_ms,
            a,
            b,
        ));
        // Better lows can come with a lower average: say so.
        if let (true, Some(r), Some(c)) = (lows, e.result.as_mut(), cmp.as_ref()) {
            if r.verdict == "better" && r.change_pct.is_some_and(|p| p < DXVK_MIN_GAIN_PCT) {
                r.verdict = "same".into();
                r.text = format!("A small gain: {:+.1} % {}, hardly noticeable.", r.change_pct.unwrap_or(0.0), r.measure);
            }
            if let (true, Some(x), Some(y)) = (r.verdict != "notEnough", c.a.avg_fps, c.b.avg_fps) {
                r.text += &format!(" Average fps: {:+.1} %.", (y / x - 1.0) * 100.0);
            }
        }
        e.comparison = cmp;
        if e.ended_at.is_none() && lows && e.trial == "on" {
            e.to_do = crate::dxvk::trouble(conn, game_id, e.started_at);
        }
        if e.ended_at.is_none() && !e.applied_by_app {
            let now = live.iter().find(|(n, _)| n == &e.name).map(|(_, v)| v.as_str());
            if now != Some(e.trial.as_str()) {
                e.to_do = Some(match e.name.as_str() {
                    MEMORY_INTEGRITY => format!(
                        "Turn Memory Integrity {} (Windows Security > Device security > Core isolation) and restart, then play.",
                        e.trial
                    ),
                    SMT => format!("Turn SMT {} in the BIOS, then play.", e.trial),
                    _ => format!("Set {} to {}, then play.", e.name, e.trial),
                });
            }
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_runs_ask_for_more_play() {
        let j = judge("average fps", &[100.0], &[110.0], 30 * 60_000, 5 * 60_000, 100.0, 110.0);
        assert_eq!(j.verdict, "notEnough");
        assert!(j.text.contains("15 more minutes"), "{}", j.text);
    }

    #[test]
    fn a_clear_gain_is_better_and_noise_is_same() {
        let steady = [100.0, 101.0, 99.0, 100.0];
        let j = judge(
            "average fps",
            &steady,
            &[108.0, 109.0, 107.0],
            3_600_000,
            3_600_000,
            100.0,
            108.0,
        );
        assert_eq!(j.verdict, "better");
        let noisy = [80.0, 120.0, 95.0, 105.0];
        let j = judge(
            "average fps",
            &noisy,
            &[110.0, 104.0],
            3_600_000,
            3_600_000,
            100.0,
            107.0,
        );
        assert_eq!(j.verdict, "same", "{}", j.text);
        let j = judge(
            "average fps",
            &steady,
            &[100.5, 101.0],
            3_600_000,
            3_600_000,
            100.0,
            100.7,
        );
        assert_eq!(j.verdict, "same");
        let j = judge("average fps", &steady, &[90.0, 91.0], 3_600_000, 3_600_000, 100.0, 90.5);
        assert_eq!(j.verdict, "worse");
    }

    #[test]
    fn dxvk_is_judged_on_the_slowest_frames() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        conn.execute("INSERT INTO games (id, name, store, created_at) VALUES (1, 'Old', 'manual', 0)", []).unwrap();
        let hour = 3_600_000i64;
        // Two sessions from before (no DXVK state recorded), two with it:
        // a lower average, far better lows.
        for (id, avg, low) in [(1i64, 280.0, 68.0), (2, 282.0, 69.0), (3, 267.0, 99.0), (4, 266.0, 98.0)] {
            let start = id * 2 * hour;
            conn.execute(
                "INSERT INTO sessions (id, game_id, started_at, ended_at, avg_fps, low_1pct_fps) VALUES (?1, 1, ?2, ?3, ?4, ?5)",
                params![id, start, start + hour, avg, low],
            )
            .unwrap();
            let mut h = crate::framestats::Histogram::new();
            (0..990).for_each(|_| h.add(1000.0 / avg));
            (0..10).for_each(|_| h.add(1000.0 / low));
            conn.execute(
                "INSERT INTO frame_histograms (session_id, bucket_ms, counts, overflow_count, overflow_sum_ms) VALUES (?1, 0.1, ?2, 0, 0)",
                params![id, h.counts_blob()],
            )
            .unwrap();
            if id >= 3 {
                conn.execute("INSERT INTO session_system VALUES (?1, 'DXVK', 'on')", [id]).unwrap();
            }
        }
        let start = |trial: &str, base: &str, at: i64| {
            conn.execute("DELETE FROM experiments", []).unwrap();
            conn.execute(
                "INSERT INTO experiments (game_id, name, baseline, trial, started_at) VALUES (1, 'DXVK', ?1, ?2, ?3)",
                params![base, trial, at],
            )
            .unwrap();
        };
        start("on", "off", 5 * hour);
        let e = &list(&conn, 1)[0];
        assert_eq!((e.baseline_ms, e.trial_ms), (2 * hour, 2 * hour));
        let r = e.result.as_ref().unwrap();
        println!("{}", r.text);
        assert_eq!(r.verdict, "better");
        assert!(r.text.contains("slowest 1 %") && r.text.contains("Average fps: -"), "{}", r.text);
        // Trying "off" later: sessions from before DXVK don't count as "on".
        start("off", "on", 9 * hour);
        assert_eq!(list(&conn, 1)[0].baseline_ms, 2 * hour);
    }

    #[test]
    fn sides_split_by_recorded_state() {
        let run = |id, at, state: Option<&str>| Run {
            id,
            started_at: at,
            gameplay_ms: 600_000,
            avg_fps: 100.0,
            low_1pct_fps: None,
            state: state.map(String::from),
        };
        let runs = vec![
            run(1, 10, None),
            run(2, 20, Some("on")),
            run(3, 30, Some("off")),
            run(4, 40, Some("on")),
            run(5, 50, Some("off")),
        ];
        let e = Experiment {
            id: 1,
            game_id: 1,
            name: MEMORY_INTEGRITY.into(),
            baseline: "on".into(),
            trial: "off".into(),
            started_at: 25,
            ended_at: None,
            outcome: None,
            applied_by_app: false,
            to_do: None,
            baseline_ms: 0,
            trial_ms: 0,
            comparison: None,
            result: None,
        };
        let (b, t) = sides(&runs, &e);
        let ids = |v: Vec<&Run>| {
            let mut i: Vec<i64> = v.iter().map(|r| r.id).collect();
            i.sort();
            i
        };
        assert_eq!(ids(b), vec![1, 2, 4]);
        assert_eq!(ids(t), vec![3, 5]);
    }
}
