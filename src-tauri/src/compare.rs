//! Before/after: two groups of one game's sessions side by side. A group is
//! the sessions with (or without) a tag, or those on one game version, Steam
//! build or GPU driver. Only sessions with frame data count.
//!
//! - Average FPS is weighted by gameplay time (loading screens left out).
//! - 1% / 0.1% lows and the 99th percentile come from the sessions' merged
//!   frame-time histograms: the group's real lows, not an average of lows.
//! - The limit verdict counts every gameplay second of the group.

use std::collections::BTreeMap;

use rusqlite::{params_from_iter, Connection};
use serde::{Deserialize, Serialize};

use crate::analysis::{classify, find_cap, summarize, Second, Verdict};
use crate::framestats::Histogram;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GroupKey {
    /// tag | version | build | driver
    pub kind: String,
    pub value: String,
    /// Sessions without the tag (tags only).
    #[serde(default)]
    pub without: bool,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GroupOption {
    pub key: GroupKey,
    pub sessions: usize,
    /// Newest session in the group (orders versions and drivers).
    pub last_played: i64,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupStats {
    pub sessions: usize,
    pub session_ids: Vec<i64>,
    pub gameplay_ms: i64,
    pub avg_fps: Option<f64>,
    /// The game's own frame rate (presented less generated frames), when
    /// any member generated frames.
    pub rendered_fps: Option<f64>,
    pub low_1pct_fps: Option<f64>,
    pub low_01pct_fps: Option<f64>,
    pub p99_frame_ms: Option<f64>,
    pub stutters_per_hour: Option<f64>,
    pub avg_gpu_pct: Option<f64>,
    pub avg_cpu_busy_ms: Option<f64>,
    pub avg_gpu_busy_ms: Option<f64>,
    pub max_vram_mb: Option<f64>,
    pub avg_pc_latency_ms: Option<f64>,
    pub avg_input_latency_ms: Option<f64>,
    pub verdict: Verdict,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub a: GroupStats,
    pub b: GroupStats,
}

struct Row {
    id: i64,
    started_at: i64,
    gameplay_ms: i64,
    avg_fps: f64,
    stutters: i64,
    avg_gpu_pct: Option<f64>,
    avg_cpu_busy_ms: Option<f64>,
    avg_gpu_busy_ms: Option<f64>,
    max_vram_mb: Option<f64>,
    pc_latency_ms: Option<f64>,
    input_latency_ms: Option<f64>,
    tags: Vec<String>,
    version: Option<String>,
    build: Option<String>,
    driver: Option<String>,
    /// Share of the presented frames that were generated.
    generated_share: f64,
    /// Frame generation used (generated frames counted), not used, or None
    /// for sessions from before DLSS Frame Generation was told apart (their
    /// zero proves nothing).
    frame_generation: Option<bool>,
    /// Setup item names and "name version" labels; None when never scanned.
    setup: Option<Vec<crate::setup::Item>>,
    /// Recorded PC state as "Name: value" labels (see pccheck.rs).
    system: Vec<String>,
}

impl Row {
    fn value(&self, kind: &str) -> Option<&str> {
        match kind {
            "version" => self.version.as_deref(),
            "build" => self.build.as_deref(),
            "driver" => self.driver.as_deref(),
            _ => None,
        }
    }

    fn matches(&self, key: &GroupKey) -> bool {
        match key.kind.as_str() {
            "tag" => self.tags.iter().any(|t| t == &key.value) != key.without,
            // Only scanned sessions: an old session is not "without ReShade".
            "setup" => self.setup.as_ref().is_some_and(|items| items.iter().any(|i| i.name == key.value) != key.without),
            "setup_version" => self.setup.as_ref().is_some_and(|items| items.iter().any(|i| i.label() == key.value)),
            "frame_generation" => self.frame_generation.is_some_and(|used| used != key.without),
            "system" => self.system.iter().any(|s| s == &key.value),
            kind => self.value(kind) == Some(key.value.as_str()),
        }
    }
}

fn rows(conn: &Connection, game_id: i64) -> Result<Vec<Row>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, started_at, ended_at - started_at - COALESCE(loading_ms, 0), avg_fps,
                    COALESCE(stutter_count, 0), avg_gpu_pct, avg_cpu_busy_ms, avg_gpu_busy_ms, max_vram_mb,
                    tags, game_version, game_build, gpu_driver,
                    CASE WHEN frames_presented > 0 THEN 1.0 * COALESCE(frames_generated, 0) / frames_presented ELSE 0 END,
                    CASE WHEN COALESCE(frames_generated, 0) > 0 THEN 1
                         WHEN EXISTS (SELECT 1 FROM samples WHERE session_id = sessions.id AND generated IS NOT NULL) THEN 0 END,
                    avg_pc_latency_ms, avg_input_latency_ms
             FROM sessions
             WHERE game_id = ?1 AND ended_at IS NOT NULL AND avg_fps IS NOT NULL
             ORDER BY started_at",
        )
        .map_err(|e| format!("Could not list sessions: {e}"))?;
    let rows = stmt
        .query_map([game_id], |r| {
            let tags: Option<String> = r.get(9)?;
            Ok(Row {
                id: r.get(0)?,
                started_at: r.get(1)?,
                gameplay_ms: r.get::<_, i64>(2)?.max(0),
                avg_fps: r.get(3)?,
                stutters: r.get(4)?,
                avg_gpu_pct: r.get(5)?,
                avg_cpu_busy_ms: r.get(6)?,
                avg_gpu_busy_ms: r.get(7)?,
                max_vram_mb: r.get(8)?,
                tags: tags.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
                version: r.get(10)?,
                build: r.get(11)?,
                driver: r.get(12)?,
                generated_share: r.get(13)?,
                frame_generation: r.get::<_, Option<i64>>(14)?.map(|v| v != 0),
                pc_latency_ms: r.get(15)?,
                input_latency_ms: r.get(16)?,
                setup: None,
                system: Vec::new(),
            })
        })
        .map_err(|e| format!("Could not list sessions: {e}"))?
        .filter_map(Result::ok)
        .collect::<Vec<Row>>();
    let mut rows = rows;
    for row in &mut rows {
        row.setup = crate::games::session_setup(conn, row.id);
        row.system = crate::pccheck::session_labels(conn, row.id);
    }
    Ok(rows)
}

/// The groups a game's sessions can be split into. Tags come with their
/// "without" side; versions, builds and drivers only when there are two or more.
pub fn group_options(conn: &Connection, game_id: i64) -> Result<Vec<GroupOption>, String> {
    let rows = rows(conn, game_id)?;
    let mut out = Vec::new();
    let mut add = |key: GroupKey| {
        let members: Vec<&Row> = rows.iter().filter(|r| r.matches(&key)).collect();
        if let Some(last) = members.iter().map(|r| r.started_at).max() {
            out.push(GroupOption { key, sessions: members.len(), last_played: last });
        }
    };
    let mut tags: Vec<&String> = rows.iter().flat_map(|r| r.tags.iter()).collect();
    tags.sort_by_key(|t| t.to_lowercase());
    tags.dedup();
    for tag in tags {
        add(GroupKey { kind: "tag".into(), value: tag.clone(), without: false });
        add(GroupKey { kind: "tag".into(), value: tag.clone(), without: true });
    }
    // Setup: with / without each item (when both exist), and its versions
    // when a game ran with two or more.
    let mut names: BTreeMap<&str, BTreeMap<String, i64>> = BTreeMap::new();
    for r in &rows {
        for item in r.setup.iter().flatten() {
            let last = names.entry(item.name.as_str()).or_default().entry(item.label()).or_insert(r.started_at);
            *last = (*last).max(r.started_at);
        }
    }
    for (name, labels) in &names {
        let with = GroupKey { kind: "setup".into(), value: name.to_string(), without: false };
        let without = GroupKey { without: true, ..with.clone() };
        if rows.iter().any(|r| r.matches(&without)) {
            add(with);
            add(without);
        }
        if labels.len() >= 2 {
            let mut ordered: Vec<(&String, &i64)> = labels.iter().collect();
            ordered.sort_by_key(|(_, last)| **last);
            for (label, _) in ordered {
                add(GroupKey { kind: "setup_version".into(), value: label.clone(), without: false });
            }
        }
    }
    // Frame generation used against not used (sessions where it can be told).
    let fg = GroupKey { kind: "frame_generation".into(), value: "Frame generation".into(), without: false };
    let no_fg = GroupKey { without: true, ..fg.clone() };
    if rows.iter().any(|r| r.matches(&fg)) && rows.iter().any(|r| r.matches(&no_fg)) {
        add(no_fg);
        add(fg);
    }
    // PC state (Memory Integrity, SMT, driver settings): each value, when a
    // game ran with two or more.
    let mut system: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
    for r in &rows {
        for label in &r.system {
            if let Some((name, _)) = label.split_once(": ") {
                let last = system.entry(name.to_string()).or_default().entry(label.clone()).or_insert(r.started_at);
                *last = (*last).max(r.started_at);
            }
        }
    }
    for labels in system.values().filter(|l| l.len() >= 2) {
        let mut ordered: Vec<(&String, &i64)> = labels.iter().collect();
        ordered.sort_by_key(|(_, last)| **last);
        for (label, _) in ordered {
            add(GroupKey { kind: "system".into(), value: label.clone(), without: false });
        }
    }
    for kind in ["version", "build", "driver"] {
        let mut values: BTreeMap<&str, i64> = BTreeMap::new();
        for r in &rows {
            if let Some(v) = r.value(kind) {
                let last = values.entry(v).or_insert(r.started_at);
                *last = (*last).max(r.started_at);
            }
        }
        if values.len() >= 2 {
            let mut ordered: Vec<(&str, i64)> = values.into_iter().collect();
            ordered.sort_by_key(|(_, last)| *last);
            for (value, _) in ordered {
                add(GroupKey { kind: kind.into(), value: value.into(), without: false });
            }
        }
    }
    Ok(out)
}

fn weighted(members: &[&Row], value: impl Fn(&Row) -> Option<f64>) -> Option<f64> {
    let (sum, weight) = members
        .iter()
        .filter_map(|r| value(r).map(|v| (v * r.gameplay_ms as f64, r.gameplay_ms as f64)))
        .fold((0.0, 0.0), |(s, w), (v, wt)| (s + v, w + wt));
    (weight > 0.0).then(|| sum / weight)
}

fn stats(conn: &Connection, members: &[&Row]) -> GroupStats {
    let mut g = GroupStats {
        sessions: members.len(),
        session_ids: members.iter().map(|r| r.id).collect(),
        gameplay_ms: members.iter().map(|r| r.gameplay_ms).sum(),
        avg_fps: weighted(members, |r| Some(r.avg_fps)),
        rendered_fps: members
            .iter()
            .any(|r| r.generated_share > 0.0)
            .then(|| weighted(members, |r| Some(r.avg_fps * (1.0 - r.generated_share))))
            .flatten(),
        avg_gpu_pct: weighted(members, |r| r.avg_gpu_pct),
        avg_cpu_busy_ms: weighted(members, |r| r.avg_cpu_busy_ms),
        avg_gpu_busy_ms: weighted(members, |r| r.avg_gpu_busy_ms),
        max_vram_mb: members.iter().filter_map(|r| r.max_vram_mb).reduce(f64::max),
        avg_pc_latency_ms: weighted(members, |r| r.pc_latency_ms),
        avg_input_latency_ms: weighted(members, |r| r.input_latency_ms),
        ..Default::default()
    };
    if g.gameplay_ms > 0 {
        let stutters: i64 = members.iter().map(|r| r.stutters).sum();
        g.stutters_per_hour = Some(stutters as f64 * 3_600_000.0 / g.gameplay_ms as f64);
    }
    if members.is_empty() {
        return g;
    }
    let ids = &g.session_ids;
    let marks = vec!["?"; ids.len()].join(",");

    // Merged frame-time histogram.
    let mut merged = Histogram::new();
    if let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT counts, overflow_count, overflow_sum_ms FROM frame_histograms WHERE session_id IN ({marks})"
    )) {
        let parts = stmt.query_map(params_from_iter(ids.iter()), |r| {
            Ok(Histogram::from_blob(&r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?.max(0) as u64, r.get(2)?))
        });
        if let Ok(parts) = parts {
            for h in parts.flatten() {
                merged.merge(&h);
            }
        }
    }
    g.low_1pct_fps = merged.worst_average_ms(0.01).map(|ms| 1000.0 / ms);
    g.low_01pct_fps = merged.worst_average_ms(0.001).map(|ms| 1000.0 / ms);
    g.p99_frame_ms = merged.percentile_ms(0.99);

    // Limit verdict over every gameplay second (the game's own frames with
    // frame generation, as on the session page).
    // Each session's own ceiling (`find_cap`) as on its session page.
    if let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT session_id,
                CASE WHEN generated > 0 AND frames > generated THEN fps * (frames - generated) / frames ELSE fps END,
                CASE WHEN generated > 0 AND frames > generated THEN 1000.0 * frames / (fps * (frames - generated)) ELSE frame_p50_ms END,
                gpu_pct, gpu_busy_ms, cpu_busy_ms, cpu_max_core_pct
         FROM samples WHERE session_id IN ({marks}) AND COALESCE(loading, 0) = 0 ORDER BY session_id"
    )) {
        let seconds = stmt.query_map(params_from_iter(ids.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                Second {
                    fps: r.get(1)?,
                    frame_ms: r.get(2)?,
                    gpu_pct: r.get(3)?,
                    gpu_busy_ms: r.get(4)?,
                    cpu_busy_ms: r.get(5)?,
                    busiest_core_pct: r.get(6)?,
                    cap_fps: None,
                },
            ))
        });
        if let Ok(seconds) = seconds {
            let mut by_session: BTreeMap<i64, Vec<Second>> = BTreeMap::new();
            for (id, s) in seconds.flatten() {
                by_session.entry(id).or_default().push(s);
            }
            let mut limits: Vec<Option<&'static str>> = Vec::new();
            for list in by_session.values() {
                let cap_fps = find_cap(list.iter().filter_map(|s| s.fps));
                limits.extend(list.iter().map(|s| classify(&Second { cap_fps, ..*s })));
            }
            g.verdict = summarize(&limits);
        }
    }
    g
}

/// Two explicit lists of a game's sessions (experiments pick their own).
pub fn compare_sessions(conn: &Connection, game_id: i64, a: &[i64], b: &[i64]) -> Result<Comparison, String> {
    let rows = rows(conn, game_id)?;
    let pick = |ids: &[i64]| rows.iter().filter(|r| ids.contains(&r.id)).collect::<Vec<_>>();
    Ok(Comparison { a: stats(conn, &pick(a)), b: stats(conn, &pick(b)) })
}

pub fn compare(conn: &Connection, game_id: i64, a: &GroupKey, b: &GroupKey) -> Result<Comparison, String> {
    let rows = rows(conn, game_id)?;
    let pick = |key: &GroupKey| rows.iter().filter(|r| r.matches(key)).collect::<Vec<_>>();
    Ok(Comparison { a: stats(conn, &pick(a)), b: stats(conn, &pick(b)) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::framestats::Histogram;
    use rusqlite::params;

    fn session(conn: &Connection, game: i64, id: i64, start: i64, len: i64, fps: f64, stutters: i64, tags: &str, version: &str, frame_ms: f64) {
        conn.execute(
            "INSERT INTO sessions (id, game_id, started_at, ended_at, state, avg_fps, stutter_count, tags, game_version, loading_ms)
             VALUES (?1, ?2, ?3, ?4, 'complete', ?5, ?6, ?7, ?8, 0)",
            params![id, game, start, start + len, fps, stutters, tags, version],
        )
        .unwrap();
        let mut h = Histogram::new();
        for _ in 0..1000 {
            h.add(frame_ms);
        }
        for _ in 0..10 {
            h.add(frame_ms * 4.0);
        }
        conn.execute(
            "INSERT INTO frame_histograms (session_id, bucket_ms, counts, overflow_count, overflow_sum_ms) VALUES (?1, 0.1, ?2, 0, 0)",
            params![id, h.counts_blob()],
        )
        .unwrap();
        for t in 0..20 {
            conn.execute(
                "INSERT INTO samples (session_id, t_ms, fps, frame_p50_ms, gpu_pct) VALUES (?1, ?2, ?3, ?4, 99)",
                params![id, t * 1000, fps, frame_ms],
            )
            .unwrap();
        }
    }

    #[test]
    fn compares_tagged_and_untagged_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("t.db")).unwrap();
        conn.execute("INSERT INTO games (id, name, store, store_id, created_at) VALUES (1, 'G', 'steam', '1', 0)", []).unwrap();
        // Without the tag: 1 h at 60 fps and 1 h at 80 fps; with it: 30 min at 100 fps.
        session(&conn, 1, 1, 0, 3_600_000, 60.0, 10, "[]", "1.0", 16.0);
        session(&conn, 1, 2, 10_000_000, 3_600_000, 80.0, 30, "[\"Mod on\"]", "1.1", 12.0);
        session(&conn, 1, 3, 20_000_000, 1_800_000, 100.0, 5, "[\"Mod on\", \"Ultra\"]", "1.1", 10.0);

        let options = group_options(&conn, 1).unwrap();
        let labels: Vec<(String, bool, usize)> = options.iter().map(|o| (o.key.value.clone(), o.key.without, o.sessions)).collect();
        assert!(labels.contains(&("Mod on".into(), false, 2)));
        assert!(labels.contains(&("Mod on".into(), true, 1)));
        assert!(labels.contains(&("1.0".into(), false, 1)) && labels.contains(&("1.1".into(), false, 2)));

        let with = GroupKey { kind: "tag".into(), value: "Mod on".into(), without: false };
        let without = GroupKey { without: true, ..with.clone() };
        let c = compare(&conn, 1, &without, &with).unwrap();
        assert_eq!(c.a.session_ids, vec![1]);
        assert_eq!(c.b.session_ids, vec![2, 3]);
        // Weighted by play time: (80 * 60 + 100 * 30) / 90.
        assert!((c.b.avg_fps.unwrap() - 86.667).abs() < 0.01);
        assert!((c.b.stutters_per_hour.unwrap() - 35.0 / 1.5).abs() < 0.01);
        // Merged histograms (2020 frames): the slowest 1% (21 frames) are the 4x
        // frames of both sessions (48 and 40 ms) plus one ordinary 12 ms frame;
        // bucket midpoints add 0.05 ms.
        let b_low = (10.0 * 48.05 + 10.0 * 40.05 + 12.05) / 21.0;
        assert!((c.b.low_1pct_fps.unwrap() - 1000.0 / b_low).abs() < 0.01);
        let a_low = (10.0 * 64.05 + 16.05) / 11.0;
        assert!((c.a.low_1pct_fps.unwrap() - 1000.0 / a_low).abs() < 0.01);
        assert_eq!(c.b.verdict.gpu, 40);
        assert_eq!(c.b.verdict.main, Some("gpu"));

        let v = compare(
            &conn,
            1,
            &GroupKey { kind: "version".into(), value: "1.0".into(), without: false },
            &GroupKey { kind: "version".into(), value: "1.1".into(), without: false },
        )
        .unwrap();
        assert_eq!((v.a.sessions, v.b.sessions), (1, 2));

        // Setup: session 1 never scanned; 2 ran DLSS 310.2 + ReShade, 3 DLSS 310.4.
        use crate::setup::Item;
        let item = |n: &str, v: &str| Item { name: n.into(), version: Some(v.into()) };
        crate::games::add_session_setup(&conn, 2, &[item("DLSS", "310.2"), item("ReShade", "6.8.0")]);
        crate::games::add_session_setup(&conn, 3, &[item("DLSS", "310.4")]);
        let options = group_options(&conn, 1).unwrap();
        let keys: Vec<(&str, &str, bool, usize)> =
            options.iter().map(|o| (o.key.kind.as_str(), o.key.value.as_str(), o.key.without, o.sessions)).collect();
        // Unscanned session 1 is on neither side of "ReShade".
        assert!(keys.contains(&("setup", "ReShade", false, 1)) && keys.contains(&("setup", "ReShade", true, 1)));
        // Every scanned session had DLSS: no with/without, but its two versions.
        assert!(!keys.iter().any(|k| k.0 == "setup" && k.1 == "DLSS"));
        assert!(keys.contains(&("setup_version", "DLSS 310.2", false, 1)) && keys.contains(&("setup_version", "DLSS 310.4", false, 1)));
        let r = compare(
            &conn,
            1,
            &GroupKey { kind: "setup".into(), value: "ReShade".into(), without: true },
            &GroupKey { kind: "setup".into(), value: "ReShade".into(), without: false },
        )
        .unwrap();
        assert_eq!((r.a.session_ids.clone(), r.b.session_ids.clone()), (vec![3], vec![2]));

        // Frame generation: session 1 is from before it could be told (no
        // per-second counts): on neither side. 2 generated half its frames,
        // 3 none.
        conn.execute("UPDATE samples SET generated = 0 WHERE session_id IN (2, 3)", []).unwrap();
        conn.execute("UPDATE sessions SET frames_presented = 1000, frames_generated = 500 WHERE id = 2", []).unwrap();
        conn.execute("UPDATE sessions SET frames_presented = 1000, frames_generated = 0 WHERE id = 3", []).unwrap();
        let keys: Vec<(String, bool, usize)> =
            group_options(&conn, 1).unwrap().into_iter().filter(|o| o.key.kind == "frame_generation").map(|o| (o.key.value, o.key.without, o.sessions)).collect();
        assert_eq!(keys, vec![("Frame generation".into(), true, 1), ("Frame generation".into(), false, 1)]);
        let fg = GroupKey { kind: "frame_generation".into(), value: "Frame generation".into(), without: false };
        let f = compare(&conn, 1, &GroupKey { without: true, ..fg.clone() }, &fg).unwrap();
        assert_eq!((f.a.session_ids.clone(), f.b.session_ids.clone()), (vec![3], vec![2]));
        assert_eq!(f.a.rendered_fps, None);
        assert!((f.b.rendered_fps.unwrap() - f.b.avg_fps.unwrap() / 2.0).abs() < 1e-9);
    }
}

#[cfg(test)]
mod real_db {
    /// Compares groups in a copy of a real database: SS_DB=<copy> SS_GAME=<id>.
    #[test]
    #[ignore]
    fn compare_on_a_real_database_copy() {
        let conn = crate::db::open(std::path::Path::new(&std::env::var("SS_DB").unwrap())).unwrap();
        let game: i64 = std::env::var("SS_GAME").unwrap().parse().unwrap();
        let options = super::group_options(&conn, game).unwrap();
        for o in &options {
            eprintln!("option {:?} {} sessions", o.key, o.sessions);
        }
        if options.len() >= 2 {
            let c = super::compare(&conn, game, &options[1].key, &options[0].key).unwrap();
            eprintln!("A {:?}\nB {:?}", c.a, c.b);
        }
    }
}
