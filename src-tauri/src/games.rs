//! Games, executables, sessions and settings in the database.

use std::collections::HashSet;
use std::path::PathBuf;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::library::{ScanResult, ScannedGame};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn sql_err(context: &str) -> impl Fn(rusqlite::Error) -> String + '_ {
    move |e| format!("{context}: {e}")
}

// ---------------------------------------------------------------- settings

pub fn get_setting<T: serde::de::DeserializeOwned>(conn: &Connection, key: &str) -> Option<T> {
    let text: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    text.and_then(|t| serde_json::from_str(&t).ok())
}

pub fn set_setting<T: Serialize>(conn: &Connection, key: &str, value: &T) -> Result<(), String> {
    let json = serde_json::to_string(value).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, json],
    )
    .map_err(sql_err("Could not save setting"))?;
    Ok(())
}

pub const LIBRARY_FOLDERS: &str = "library_folders";

pub fn library_folders(conn: &Connection) -> Vec<PathBuf> {
    get_setting::<Vec<String>>(conn, LIBRARY_FOLDERS)
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

// ---------------------------------------------------------------- library sync

/// What the process matcher needs about one game.
#[derive(Debug, Clone)]
pub struct IndexEntry {
    pub game_id: i64,
    pub name: String,
    pub install_dir: String,
    pub ignored: bool,
    pub exe_names: Vec<String>,
}

/// Writes a scan into the database and returns every installed game for the matcher.
pub fn sync_library(conn: &mut Connection, scan: &ScanResult) -> Result<Vec<IndexEntry>, String> {
    let now = now_ms();
    let tx = conn.transaction().map_err(sql_err("Could not start library sync"))?;
    let mut seen: HashSet<i64> = HashSet::new();
    for game in &scan.games {
        let id = upsert_game(&tx, game, now)?;
        seen.insert(id);
        for exe in &game.exe_hints {
            tx.execute(
                "INSERT OR IGNORE INTO game_executables (game_id, exe_name) VALUES (?1, ?2)",
                params![id, exe],
            )
            .map_err(sql_err("Could not save executable"))?;
        }
    }
    // Games no longer found keep their history but stop being matched.
    let all_ids: Vec<i64> = {
        let mut stmt = tx
            .prepare("SELECT id FROM games WHERE installed = 1")
            .map_err(sql_err("Could not list games"))?;
        let ids = stmt
            .query_map([], |r| r.get(0))
            .map_err(sql_err("Could not list games"))?
            .flatten()
            .collect();
        ids
    };
    for id in all_ids.into_iter().filter(|id| !seen.contains(id)) {
        tx.execute("UPDATE games SET installed = 0 WHERE id = ?1", [id])
            .map_err(sql_err("Could not update game"))?;
    }
    tx.commit().map_err(sql_err("Could not commit library sync"))?;
    load_index(conn)
}

fn upsert_game(conn: &Connection, game: &ScannedGame, now: i64) -> Result<i64, String> {
    conn.query_row(
        // `ignored` is only set on first insert: after that it is the user's choice.
        "INSERT INTO games (name, store, store_id, install_dir, created_at, installed, last_seen_at, ignored)
         VALUES (?1, ?2, ?3, ?4, ?5, 1, ?5, ?6)
         ON CONFLICT(store, store_id) DO UPDATE SET
             name = excluded.name,
             install_dir = excluded.install_dir,
             installed = 1,
             last_seen_at = excluded.last_seen_at
         RETURNING id",
        params![
            game.name,
            game.store.as_str(),
            game.store_id,
            game.install_dir.to_string_lossy().trim_end_matches(['\\', '/']),
            now,
            game.ignored_by_default as i64
        ],
        |r| r.get(0),
    )
    .map_err(sql_err("Could not save game"))
}

pub fn load_index(conn: &Connection) -> Result<Vec<IndexEntry>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT g.id, g.name, g.install_dir, g.ignored,
                    (SELECT group_concat(exe_name, '|') FROM game_executables e WHERE e.game_id = g.id)
             FROM games g WHERE g.installed = 1 AND g.install_dir IS NOT NULL",
        )
        .map_err(sql_err("Could not load games"))?;
    let rows = stmt
        .query_map([], |r| {
            let exes: Option<String> = r.get(4)?;
            Ok(IndexEntry {
                game_id: r.get(0)?,
                name: r.get(1)?,
                install_dir: r.get(2)?,
                ignored: r.get::<_, i64>(3)? != 0,
                exe_names: exes
                    .map(|s| s.split('|').map(str::to_string).collect())
                    .unwrap_or_default(),
            })
        })
        .map_err(sql_err("Could not load games"))?;
    Ok(rows.flatten().collect())
}

pub fn set_game_ignored(conn: &Connection, game_id: i64, ignored: bool) -> Result<(), String> {
    conn.execute(
        "UPDATE games SET ignored = ?2 WHERE id = ?1",
        params![game_id, ignored as i64],
    )
    .map_err(sql_err("Could not update game"))?;
    Ok(())
}

pub fn remember_executable(conn: &Connection, game_id: i64, exe: &str, path: Option<&str>) {
    let _ = conn.execute(
        "INSERT INTO game_executables (game_id, exe_name, exe_path) VALUES (?1, ?2, ?3)
         ON CONFLICT(game_id, exe_name) DO UPDATE SET exe_path = COALESCE(excluded.exe_path, exe_path)",
        params![game_id, exe, path],
    );
}

// ---------------------------------------------------------------- sessions

pub fn start_session(
    conn: &Connection,
    game_id: i64,
    started_at: i64,
    exe: &str,
    pid: u32,
) -> Result<i64, String> {
    conn.query_row(
        "INSERT INTO sessions (game_id, started_at, state, exe_name, process_id)
         VALUES (?1, ?2, 'active', ?3, ?4) RETURNING id",
        params![game_id, started_at, exe, pid],
        |r| r.get(0),
    )
    .map_err(sql_err("Could not start session"))
}

pub fn update_session_process(conn: &Connection, session_id: i64, exe: &str, pid: u32) {
    let _ = conn.execute(
        "UPDATE sessions SET exe_name = ?2, process_id = ?3 WHERE id = ?1",
        params![session_id, exe, pid],
    );
}

pub fn end_session(conn: &Connection, session_id: i64, ended_at: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE sessions SET ended_at = ?2, state = 'complete' WHERE id = ?1",
        params![session_id, ended_at],
    )
    .map_err(sql_err("Could not end session"))?;
    Ok(())
}

pub fn insert_samples(
    conn: &Connection,
    session_id: i64,
    samples: &[crate::framestats::SecondSample],
) -> Result<(), String> {
    if samples.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction().map_err(sql_err("Could not save samples"))?;
    {
        // Upsert: Stage 3 fills the hardware columns of the same rows.
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO samples (session_id, t_ms, pid, frames, fps, displayed_fps,
                     frame_p50_ms, frame_p99_ms, frame_max_ms, cpu_busy_ms, gpu_time_ms, stutters)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(session_id, t_ms) DO UPDATE SET
                     pid = excluded.pid, frames = excluded.frames, fps = excluded.fps,
                     displayed_fps = excluded.displayed_fps, frame_p50_ms = excluded.frame_p50_ms,
                     frame_p99_ms = excluded.frame_p99_ms, frame_max_ms = excluded.frame_max_ms,
                     cpu_busy_ms = excluded.cpu_busy_ms, gpu_time_ms = excluded.gpu_time_ms,
                     stutters = excluded.stutters",
            )
            .map_err(sql_err("Could not save samples"))?;
        for s in samples {
            stmt.execute(params![
                session_id,
                s.t_ms,
                s.pid,
                s.frames,
                s.fps,
                s.displayed_fps,
                s.frame_p50_ms,
                s.frame_p99_ms,
                s.frame_max_ms,
                s.cpu_busy_ms,
                s.gpu_time_ms,
                s.stutters
            ])
            .map_err(sql_err("Could not save sample"))?;
        }
    }
    tx.commit().map_err(sql_err("Could not save samples"))
}

pub fn save_frame_summary(
    conn: &Connection,
    session_id: i64,
    summary: &crate::framestats::SessionSummary,
    histogram: &crate::framestats::Histogram,
) -> Result<(), String> {
    conn.execute(
        "UPDATE sessions SET frames_presented = ?2, frames_displayed = ?3, frames_generated = ?4,
             avg_fps = ?5, low_1pct_fps = ?6, low_01pct_fps = ?7, p99_frame_ms = ?8,
             stutter_count = ?9, present_mode = ?10, present_runtime = ?11,
             avg_cpu_busy_ms = ?12, avg_gpu_time_ms = ?13
         WHERE id = ?1",
        params![
            session_id,
            summary.frames_presented as i64,
            summary.frames_displayed as i64,
            summary.frames_generated as i64,
            summary.avg_fps,
            summary.low_1pct_fps,
            summary.low_01pct_fps,
            summary.p99_frame_ms,
            summary.stutter_count as i64,
            summary.present_mode,
            summary.present_runtime,
            summary.avg_cpu_busy_ms,
            summary.avg_gpu_time_ms
        ],
    )
    .map_err(sql_err("Could not save the session summary"))?;
    if histogram.total() > 0 {
        conn.execute(
            "INSERT INTO frame_histograms (session_id, bucket_ms, counts, overflow_count, overflow_sum_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(session_id) DO UPDATE SET counts = excluded.counts,
                 overflow_count = excluded.overflow_count, overflow_sum_ms = excluded.overflow_sum_ms",
            params![
                session_id,
                crate::framestats::BUCKET_MS,
                histogram.counts_blob(),
                histogram.overflow_count as i64,
                histogram.overflow_sum_ms
            ],
        )
        .map_err(sql_err("Could not save the frame-time histogram"))?;
    }
    Ok(())
}

pub fn insert_hw_samples(conn: &Connection, session_id: i64, samples: &[crate::telemetry::HwSample]) -> Result<(), String> {
    if samples.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction().map_err(sql_err("Could not save telemetry"))?;
    {
        // Upsert: frame columns of the same second are written separately.
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO samples (session_id, t_ms, cpu_pct, cpu_max_core_pct, process_cpu_pct,
                     gpu_pct, gpu_clock_mhz, gpu_mem_clock_mhz, gpu_temp_c, gpu_power_w, gpu_fan_pct,
                     gpu_throttle, vram_used_mb, ram_used_mb, process_ram_mb)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT(session_id, t_ms) DO UPDATE SET
                     cpu_pct = excluded.cpu_pct, cpu_max_core_pct = excluded.cpu_max_core_pct,
                     process_cpu_pct = excluded.process_cpu_pct, gpu_pct = excluded.gpu_pct,
                     gpu_clock_mhz = excluded.gpu_clock_mhz, gpu_mem_clock_mhz = excluded.gpu_mem_clock_mhz,
                     gpu_temp_c = excluded.gpu_temp_c, gpu_power_w = excluded.gpu_power_w,
                     gpu_fan_pct = excluded.gpu_fan_pct, gpu_throttle = excluded.gpu_throttle,
                     vram_used_mb = excluded.vram_used_mb, ram_used_mb = excluded.ram_used_mb,
                     process_ram_mb = excluded.process_ram_mb",
            )
            .map_err(sql_err("Could not save telemetry"))?;
        for s in samples {
            let (sys, gpu, p) = (&s.system, &s.system.gpu, &s.process);
            stmt.execute(params![
                session_id,
                s.t_ms,
                sys.cpu_pct,
                sys.cpu_max_core_pct,
                p.cpu_pct,
                gpu.pct,
                gpu.clock_mhz,
                gpu.mem_clock_mhz,
                gpu.temp_c,
                gpu.power_w,
                gpu.fan_pct,
                gpu.throttle.map(|t| t as i64),
                gpu.vram_used_mb,
                sys.ram_used_mb,
                p.ram_mb
            ])
            .map_err(sql_err("Could not save telemetry"))?;
        }
    }
    tx.commit().map_err(sql_err("Could not save telemetry"))
}

/// Session averages / peaks from its per-second samples.
pub fn save_hw_summary(conn: &Connection, session_id: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE sessions SET
             avg_cpu_pct = a.cpu, avg_cpu_max_core_pct = a.core, avg_process_cpu_pct = a.pcpu,
             avg_gpu_pct = a.gpu, avg_gpu_clock_mhz = a.clock, max_gpu_temp_c = a.temp,
             avg_gpu_power_w = a.power, max_vram_mb = a.vram, max_ram_mb = a.ram,
             max_process_ram_mb = a.pram
         FROM (SELECT AVG(cpu_pct) AS cpu, AVG(cpu_max_core_pct) AS core, AVG(process_cpu_pct) AS pcpu,
                      AVG(gpu_pct) AS gpu, AVG(gpu_clock_mhz) AS clock, MAX(gpu_temp_c) AS temp,
                      AVG(gpu_power_w) AS power, MAX(vram_used_mb) AS vram, MAX(ram_used_mb) AS ram,
                      MAX(process_ram_mb) AS pram
               FROM samples WHERE session_id = ?1) AS a
         WHERE id = ?1",
        params![session_id],
    )
    .map(|_| ())
    .map_err(sql_err("Could not save the hardware summary"))
}

pub fn set_session_hardware(conn: &Connection, session_id: i64, gpu: Option<&str>, driver: Option<&str>, cpu: Option<&str>) {
    let _ = conn.execute(
        "UPDATE sessions SET gpu_name = ?2, gpu_driver = ?3, cpu_name = ?4 WHERE id = ?1",
        params![session_id, gpu, driver, cpu],
    );
}

pub fn set_capture_status(conn: &Connection, session_id: i64, status: &str) {
    let _ = conn.execute(
        "UPDATE sessions SET capture_status = ?2 WHERE id = ?1",
        params![session_id, status],
    );
}

/// Sessions left 'active' by a crash or power loss: end them at their last
/// sample (or start) and mark them interrupted. Returns how many were fixed.
pub fn recover_interrupted(conn: &Connection) -> usize {
    let active: Vec<i64> = conn
        .prepare("SELECT id FROM sessions WHERE state = 'active'")
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .unwrap_or_default();
    for id in &active {
        let _ = save_hw_summary(conn, *id);
    }
    conn.execute(
        "UPDATE sessions SET state = 'interrupted',
             ended_at = COALESCE(
                 (SELECT started_at + MAX(t_ms) FROM samples WHERE session_id = sessions.id),
                 started_at)
         WHERE state = 'active'",
        [],
    )
    .unwrap_or(0)
}

// ---------------------------------------------------------------- queries for the UI

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameRow {
    pub id: i64,
    pub name: String,
    pub store: String,
    pub install_dir: Option<String>,
    pub installed: bool,
    pub ignored: bool,
    pub session_count: i64,
    pub total_ms: i64,
    pub last_played: Option<i64>,
}

pub fn list_games(conn: &Connection) -> Result<Vec<GameRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT g.id, g.name, g.store, g.install_dir, g.installed, g.ignored,
                    COUNT(s.id), COALESCE(SUM(s.ended_at - s.started_at), 0), MAX(s.started_at)
             FROM games g
             LEFT JOIN sessions s ON s.game_id = g.id AND s.ended_at IS NOT NULL
             GROUP BY g.id
             HAVING g.installed = 1 OR COUNT(s.id) > 0
             ORDER BY g.name COLLATE NOCASE",
        )
        .map_err(sql_err("Could not list games"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(GameRow {
                id: r.get(0)?,
                name: r.get(1)?,
                store: r.get(2)?,
                install_dir: r.get(3)?,
                installed: r.get::<_, i64>(4)? != 0,
                ignored: r.get::<_, i64>(5)? != 0,
                session_count: r.get(6)?,
                total_ms: r.get(7)?,
                last_played: r.get(8)?,
            })
        })
        .map_err(sql_err("Could not list games"))?;
    Ok(rows.flatten().collect())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub id: i64,
    pub game_id: i64,
    pub game_name: String,
    pub store: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub state: String,
    pub exe_name: Option<String>,
    pub avg_fps: Option<f64>,
    pub low_1pct_fps: Option<f64>,
    pub stutter_count: Option<i64>,
    pub capture_status: Option<String>,
}

pub fn recent_sessions(conn: &Connection, limit: i64) -> Result<Vec<SessionRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.game_id, g.name, g.store, s.started_at, s.ended_at, s.state, s.exe_name,
                    s.avg_fps, s.low_1pct_fps, s.stutter_count, s.capture_status
             FROM sessions s JOIN games g ON g.id = s.game_id
             ORDER BY s.started_at DESC LIMIT ?1",
        )
        .map_err(sql_err("Could not list sessions"))?;
    let rows = stmt
        .query_map([limit], |r| {
            Ok(SessionRow {
                id: r.get(0)?,
                game_id: r.get(1)?,
                game_name: r.get(2)?,
                store: r.get(3)?,
                started_at: r.get(4)?,
                ended_at: r.get(5)?,
                state: r.get(6)?,
                exe_name: r.get(7)?,
                avg_fps: r.get(8)?,
                low_1pct_fps: r.get(9)?,
                stutter_count: r.get(10)?,
                capture_status: r.get(11)?,
            })
        })
        .map_err(sql_err("Could not list sessions"))?;
    Ok(rows.flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::library::{ScanResult, ScannedGame, Store};

    fn scan(games: Vec<ScannedGame>) -> ScanResult {
        ScanResult { games, counts: vec![], merged_duplicates: 0, duration_ms: 0 }
    }

    fn game(id: &str, exe: &str) -> ScannedGame {
        ScannedGame {
            store: Store::Steam,
            store_id: id.into(),
            name: format!("Game {id}"),
            install_dir: PathBuf::from(format!(r"C:\Games\{id}")),
            exe_hints: vec![exe.into()],
            ignored_by_default: false,
        }
    }

    #[test]
    fn sync_upserts_and_marks_missing_games_uninstalled() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let index = sync_library(&mut conn, &scan(vec![game("1", "a.exe"), game("2", "b.exe")])).unwrap();
        assert_eq!(index.len(), 2);
        let first_id = index.iter().find(|g| g.name == "Game 1").unwrap().game_id;

        // Game 2 uninstalled; game 1 keeps its id.
        let index = sync_library(&mut conn, &scan(vec![game("1", "a.exe")])).unwrap();
        assert_eq!(index.len(), 1);
        assert_eq!(index[0].game_id, first_id);
        assert_eq!(index[0].exe_names, vec!["a.exe".to_string()]);
    }

    #[test]
    fn sessions_round_trip_and_crash_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let index = sync_library(&mut conn, &scan(vec![game("1", "a.exe")])).unwrap();
        let gid = index[0].game_id;

        let done = start_session(&conn, gid, 1_000, "a.exe", 10).unwrap();
        end_session(&conn, done, 61_000).unwrap();
        let crashed = start_session(&conn, gid, 100_000, "a.exe", 11).unwrap();
        conn.execute("INSERT INTO samples (session_id, t_ms) VALUES (?1, 30000)", [crashed]).unwrap();

        assert_eq!(recover_interrupted(&conn), 1);
        let rows = recent_sessions(&conn, 10).unwrap();
        assert_eq!(rows[0].state, "interrupted");
        assert_eq!(rows[0].ended_at, Some(130_000));
        let games = list_games(&conn).unwrap();
        assert_eq!(games[0].session_count, 2);
        assert_eq!(games[0].total_ms, 60_000 + 30_000);
    }

    #[test]
    fn default_ignore_applies_once_then_user_choice_sticks() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let mut tool = game("431960", "wallpaper32.exe");
        tool.ignored_by_default = true;
        let index = sync_library(&mut conn, &scan(vec![tool.clone()])).unwrap();
        assert!(index[0].ignored);

        set_game_ignored(&conn, index[0].game_id, false).unwrap();
        let index = sync_library(&mut conn, &scan(vec![tool])).unwrap();
        assert!(!index[0].ignored, "a rescan must not undo the user's choice");
    }

    #[test]
    fn settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("t.db")).unwrap();
        set_setting(&conn, LIBRARY_FOLDERS, &vec![r"E:\Non-Steam Games".to_string()]).unwrap();
        assert_eq!(library_folders(&conn), vec![PathBuf::from(r"E:\Non-Steam Games")]);
    }

    #[test]
    fn telemetry_and_frames_share_rows_and_summarise() {
        use crate::telemetry::{GpuReading, HwSample, ProcessReading, SystemReading};
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let index = sync_library(&mut conn, &scan(vec![game("1", "a.exe")])).unwrap();
        let sid = start_session(&conn, index[0].game_id, 0, "a.exe", 1).unwrap();
        let hw = |t: i64, gpu: f64, temp: f64| HwSample {
            t_ms: t,
            system: SystemReading {
                cpu_pct: Some(20.0),
                cpu_max_core_pct: Some(60.0),
                ram_used_mb: Some(16000.0),
                gpu: GpuReading { pct: Some(gpu), temp_c: Some(temp), ..Default::default() },
            },
            process: ProcessReading { cpu_pct: Some(10.0), ram_mb: Some(3000.0 + t as f64) },
        };
        insert_hw_samples(&conn, sid, &[hw(0, 90.0, 60.0), hw(1000, 98.0, 70.0)]).unwrap();
        let frame = crate::framestats::SecondSample {
            t_ms: 1000,
            pid: 1,
            frames: 120,
            fps: 120.0,
            displayed_fps: None,
            frame_p50_ms: 8.3,
            frame_p99_ms: 9.0,
            frame_max_ms: 10.0,
            cpu_busy_ms: None,
            gpu_time_ms: None,
            stutters: 0,
        };
        insert_samples(&conn, sid, &[frame]).unwrap();
        save_hw_summary(&conn, sid).unwrap();
        let (rows, fps, gpu): (i64, Option<f64>, Option<f64>) = conn
            .query_row(
                "SELECT COUNT(*), MAX(fps), (SELECT gpu_pct FROM samples WHERE t_ms = 1000) FROM samples WHERE session_id = ?1",
                [sid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((rows, fps, gpu), (2, Some(120.0), Some(98.0)));
        let (avg_gpu, max_temp, max_pram): (f64, f64, f64) = conn
            .query_row(
                "SELECT avg_gpu_pct, max_gpu_temp_c, max_process_ram_mb FROM sessions WHERE id = ?1",
                [sid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((avg_gpu, max_temp, max_pram), (94.0, 70.0, 4000.0));
    }
}
