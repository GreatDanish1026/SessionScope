//! SQLite storage: opening the database and applying schema migrations.
//!
//! Migrations are an ordered list; `PRAGMA user_version` records how many
//! have been applied. Never edit a released migration: append a new one.

use std::path::Path;

use rusqlite::Connection;

/// Database file name inside the app's local data folder.
pub const DB_FILE: &str = "sessionscope.db";

const MIGRATIONS: &[&str] = &[
    // 1: initial schema
    r#"
    CREATE TABLE games (
        id           INTEGER PRIMARY KEY,
        name         TEXT    NOT NULL,
        store        TEXT    NOT NULL,              -- steam | epic | gog | xbox | manual
        store_id     TEXT,                          -- appid / catalog id; NULL for manual
        install_dir  TEXT,
        cover_path   TEXT,
        ignored      INTEGER NOT NULL DEFAULT 0,
        created_at   INTEGER NOT NULL,              -- unix ms
        UNIQUE (store, store_id)
    );

    CREATE TABLE game_executables (
        id        INTEGER PRIMARY KEY,
        game_id   INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
        exe_name  TEXT    NOT NULL COLLATE NOCASE,
        exe_path  TEXT,
        UNIQUE (game_id, exe_name)
    );
    CREATE INDEX game_executables_exe ON game_executables(exe_name);

    CREATE TABLE sessions (
        id                INTEGER PRIMARY KEY,
        game_id           INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
        started_at        INTEGER NOT NULL,         -- unix ms
        ended_at          INTEGER,                  -- unix ms; NULL while active
        state             TEXT    NOT NULL DEFAULT 'active', -- active | complete | interrupted
        exe_name          TEXT,
        process_id        INTEGER,
        frames_presented  INTEGER,
        frames_displayed  INTEGER,
        frames_generated  INTEGER,
        avg_fps           REAL,
        low_1pct_fps      REAL,
        low_01pct_fps     REAL,
        p99_frame_ms      REAL,
        stutter_count     INTEGER,
        present_mode      TEXT,
        resolution        TEXT,
        gpu_name          TEXT,
        gpu_driver        TEXT,
        cpu_name          TEXT,
        notes             TEXT
    );
    CREATE INDEX sessions_game_started ON sessions(game_id, started_at);

    -- One row per second of a session.
    CREATE TABLE samples (
        session_id        INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        t_ms              INTEGER NOT NULL,         -- offset from session start
        fps               REAL,
        displayed_fps     REAL,
        frame_p50_ms      REAL,
        frame_p99_ms      REAL,
        frame_max_ms      REAL,
        cpu_pct           REAL,
        cpu_max_core_pct  REAL,
        gpu_pct           REAL,
        gpu_clock_mhz     REAL,
        gpu_mem_clock_mhz REAL,
        gpu_temp_c        REAL,
        gpu_power_w       REAL,
        vram_used_mb      REAL,
        ram_used_mb       REAL,
        process_ram_mb    REAL,
        PRIMARY KEY (session_id, t_ms)
    ) WITHOUT ROWID;

    -- Whole-session frame-time histogram: counts is little-endian u32 per bucket.
    CREATE TABLE frame_histograms (
        session_id  INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
        bucket_ms   REAL    NOT NULL,
        counts      BLOB    NOT NULL
    );

    CREATE TABLE settings (
        key    TEXT PRIMARY KEY,
        value  TEXT NOT NULL
    );
    "#,
    // 2: library state (games stay after uninstall so their history is kept)
    r#"
    ALTER TABLE games ADD COLUMN installed INTEGER NOT NULL DEFAULT 1;
    ALTER TABLE games ADD COLUMN last_seen_at INTEGER;
    CREATE INDEX sessions_started ON sessions(started_at);
    "#,
    // 3: frame capture (PresentMon)
    r#"
    ALTER TABLE samples ADD COLUMN pid INTEGER;
    ALTER TABLE samples ADD COLUMN frames INTEGER;
    ALTER TABLE samples ADD COLUMN cpu_busy_ms REAL;
    ALTER TABLE samples ADD COLUMN gpu_time_ms REAL;
    ALTER TABLE samples ADD COLUMN stutters INTEGER;
    ALTER TABLE sessions ADD COLUMN present_runtime TEXT;
    ALTER TABLE sessions ADD COLUMN avg_cpu_busy_ms REAL;
    ALTER TABLE sessions ADD COLUMN avg_gpu_time_ms REAL;
    ALTER TABLE sessions ADD COLUMN capture_status TEXT;
    ALTER TABLE frame_histograms ADD COLUMN overflow_count INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE frame_histograms ADD COLUMN overflow_sum_ms REAL NOT NULL DEFAULT 0;
    "#,
    // 4: hardware telemetry
    r#"
    ALTER TABLE samples ADD COLUMN process_cpu_pct REAL;
    ALTER TABLE samples ADD COLUMN gpu_fan_pct REAL;
    ALTER TABLE samples ADD COLUMN gpu_throttle INTEGER;
    ALTER TABLE sessions ADD COLUMN avg_cpu_pct REAL;
    ALTER TABLE sessions ADD COLUMN avg_cpu_max_core_pct REAL;
    ALTER TABLE sessions ADD COLUMN avg_process_cpu_pct REAL;
    ALTER TABLE sessions ADD COLUMN avg_gpu_pct REAL;
    ALTER TABLE sessions ADD COLUMN avg_gpu_clock_mhz REAL;
    ALTER TABLE sessions ADD COLUMN max_gpu_temp_c REAL;
    ALTER TABLE sessions ADD COLUMN avg_gpu_power_w REAL;
    ALTER TABLE sessions ADD COLUMN max_vram_mb REAL;
    ALTER TABLE sessions ADD COLUMN max_ram_mb REAL;
    ALTER TABLE sessions ADD COLUMN max_process_ram_mb REAL;
    "#,
    // 5: artwork (cover_path exists since 1)
    r#"
    ALTER TABLE games ADD COLUMN steam_appid INTEGER;
    ALTER TABLE games ADD COLUMN hero_path TEXT;
    ALTER TABLE games ADD COLUMN logo_path TEXT;
    ALTER TABLE games ADD COLUMN art_checked_at INTEGER;
    "#,
    // 6: session tags (JSON array of strings; notes exists since 1)
    r#"
    ALTER TABLE sessions ADD COLUMN tags TEXT;
    "#,
    // 7: loading screens left out of the summary (older sessions are
    // re-scored from their samples by `backfill_loading` after this runs)
    r#"
    ALTER TABLE samples ADD COLUMN loading INTEGER;
    ALTER TABLE sessions ADD COLUMN loading_ms INTEGER;
    "#,
    // 8: data retention (per-second timeline removed, summary kept)
    r#"
    ALTER TABLE sessions ADD COLUMN timeline_pruned INTEGER;
    "#,
    // 9: CPU temperature (through the elevated sensor helper)
    r#"
    ALTER TABLE samples ADD COLUMN cpu_temp_c REAL;
    ALTER TABLE sessions ADD COLUMN avg_cpu_temp_c REAL;
    ALTER TABLE sessions ADD COLUMN max_cpu_temp_c REAL;
    "#,
    // 10: GPU busy time per frame (the limit verdict); older sessions are
    // repaired by `repair_off_screen` after this runs
    r#"
    ALTER TABLE samples ADD COLUMN gpu_busy_ms REAL;
    ALTER TABLE sessions ADD COLUMN avg_gpu_busy_ms REAL;
    "#,
    // 11: the game's own version (exe version resource, Steam build id)
    r#"
    ALTER TABLE sessions ADD COLUMN game_version TEXT;
    ALTER TABLE sessions ADD COLUMN game_build TEXT;
    "#,
    // 12: the game's setup (upscaler / frame generation / mod DLLs it loaded)
    r#"
    CREATE TABLE session_setup (
        session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        name       TEXT NOT NULL,
        version    TEXT NOT NULL DEFAULT '',
        PRIMARY KEY (session_id, name, version)
    ) WITHOUT ROWID;
    ALTER TABLE sessions ADD COLUMN setup_scanned INTEGER;
    "#,
    // 13: data the game read per second (hitch causes: asset streaming)
    r#"
    ALTER TABLE samples ADD COLUMN process_read_mbps REAL;
    "#,
    // 14: menus and idle time left out of the summary (samples.loading = 2;
    // stored sessions are marked by `idle::mark_all` after this runs), and
    // generated frames per second (DLSS Frame Generation told by its pattern),
    // and events in a session (the game restarting or switching process)
    r#"
    ALTER TABLE samples ADD COLUMN generated INTEGER;
    CREATE TABLE session_events (
        session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        t_ms       INTEGER NOT NULL,                -- from the session start
        kind       TEXT    NOT NULL,                -- restart | switch
        detail     TEXT,                            -- the new process name
        from_exe   TEXT,                            -- the one before it
        PRIMARY KEY (session_id, t_ms, kind)
    ) WITHOUT ROWID;
    "#,
    // 15: whole-number readings (MB, W, °C, %, MHz) in INTEGER columns. The
    // bundled SQLite (3.54) keeps a whole number in a REAL column at 8 bytes;
    // an INTEGER column stores it in 1-3 (a value with decimals stays REAL).
    // About 40 % less space per second of play. Compacted after.
    r#"
    CREATE TABLE samples_new (
        session_id        INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        t_ms              INTEGER NOT NULL,
        fps               REAL,
        displayed_fps     REAL,
        frame_p50_ms      REAL,
        frame_p99_ms      REAL,
        frame_max_ms      REAL,
        cpu_pct           INTEGER,
        cpu_max_core_pct  INTEGER,
        gpu_pct           INTEGER,
        gpu_clock_mhz     INTEGER,
        gpu_mem_clock_mhz INTEGER,
        gpu_temp_c        INTEGER,
        gpu_power_w       INTEGER,
        vram_used_mb      INTEGER,
        ram_used_mb       INTEGER,
        process_ram_mb    INTEGER,
        pid               INTEGER,
        frames            INTEGER,
        cpu_busy_ms       REAL,
        gpu_time_ms       REAL,
        stutters          INTEGER,
        process_cpu_pct   INTEGER,
        gpu_fan_pct       INTEGER,
        gpu_throttle      INTEGER,
        loading           INTEGER,
        cpu_temp_c        INTEGER,
        gpu_busy_ms       REAL,
        process_read_mbps REAL,
        generated         INTEGER,
        PRIMARY KEY (session_id, t_ms)
    ) WITHOUT ROWID;
    INSERT INTO samples_new
    SELECT session_id, t_ms, fps, displayed_fps, frame_p50_ms, frame_p99_ms, frame_max_ms,
           ROUND(cpu_pct), ROUND(cpu_max_core_pct), gpu_pct, gpu_clock_mhz, gpu_mem_clock_mhz,
           gpu_temp_c, ROUND(gpu_power_w), ROUND(vram_used_mb), ROUND(ram_used_mb), ROUND(process_ram_mb),
           pid, frames, cpu_busy_ms, gpu_time_ms, stutters, ROUND(process_cpu_pct), gpu_fan_pct,
           gpu_throttle, loading, ROUND(cpu_temp_c), gpu_busy_ms, process_read_mbps, generated
    FROM samples;
    DROP TABLE samples;
    ALTER TABLE samples_new RENAME TO samples;
    -- The GPU's own memory, for "VRAM nearly full" on the session page.
    ALTER TABLE sessions ADD COLUMN vram_total_mb INTEGER;
    "#,
    // 16: latency per second and per session (PresentMon: PC latency from
    // games with Reflex / XeLL markers, keyboard/mouse input to photon)
    r#"
    ALTER TABLE samples ADD COLUMN pc_latency_ms REAL;
    ALTER TABLE samples ADD COLUMN input_latency_ms REAL;
    ALTER TABLE sessions ADD COLUMN avg_pc_latency_ms REAL;
    ALTER TABLE sessions ADD COLUMN avg_input_latency_ms REAL;
    "#,
    // 17: latency averages over gameplay only (16's were saved before menus
    // were marked) and only from 30+ seconds of readings
    r#"
    UPDATE sessions SET
             avg_pc_latency_ms = (SELECT CASE WHEN COUNT(pc_latency_ms) >= 30 THEN AVG(pc_latency_ms) END
                                  FROM samples WHERE session_id = sessions.id AND COALESCE(loading, 0) = 0),
             avg_input_latency_ms = (SELECT CASE WHEN COUNT(input_latency_ms) >= 30 THEN AVG(input_latency_ms) END
                                     FROM samples WHERE session_id = sessions.id AND COALESCE(loading, 0) = 0);
    "#,
    // 18: PC state per session (Memory Integrity, SMT, driver frame cap and
    // Resizable BAR) and experiments that compare sessions by it
    r#"
    CREATE TABLE session_system (
        session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        name       TEXT NOT NULL,
        value      TEXT NOT NULL,
        PRIMARY KEY (session_id, name)
    ) WITHOUT ROWID;
    CREATE TABLE experiments (
        id         INTEGER PRIMARY KEY,
        game_id    INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
        name       TEXT NOT NULL,
        baseline   TEXT NOT NULL,
        trial      TEXT NOT NULL,
        started_at INTEGER NOT NULL,
        ended_at   INTEGER,
        outcome    TEXT,
        restore    INTEGER  -- driver settings: the game's own value before (NULL = none)
    );
    CREATE INDEX experiments_game ON experiments(game_id, started_at);
    "#,
    // 19: DXVK files added to a game's folder. No link to games(id): the
    // record must outlive the game's row, or the files could not be undone.
    r#"
    CREATE TABLE dxvk_installs (
        game_id      INTEGER PRIMARY KEY,
        dir          TEXT NOT NULL,
        exe_name     TEXT NOT NULL,
        version      TEXT NOT NULL,
        installed_at INTEGER NOT NULL,          -- unix ms
        files        TEXT NOT NULL              -- JSON: [[name, sha256], ...]
    );
    "#,
];

const LOADING_MIGRATION: i64 = 7;
const OFF_SCREEN_MIGRATION: i64 = 10;
const IDLE_MIGRATION: i64 = 14;
/// Rewrites most of the samples table: the file is compacted afterwards.
const WHOLE_READINGS_MIGRATION: i64 = 15;

/// Repairs sessions recorded by 1.0.0:
/// - A "frame" over a second long in a second whose previous second was
///   fully covered by presents cannot be a stall: the game kept rendering
///   while nothing reached the screen (another window over it). Its time
///   becomes the second's 99th percentile, its stutter is dropped and the
///   histogram, lows and stutter count are re-scored.
/// - The loading time is recounted from the stored seconds (late frames could
///   count a second twice).
fn repair_off_screen(conn: &Connection) -> rusqlite::Result<()> {
    use crate::framestats::{Histogram, OFF_SCREEN_GAP_MS};
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT DISTINCT session_id FROM samples WHERE frames IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for id in ids {
        type Row = (i64, i64, f64, f64, f64, f64, i64, bool);
        let rows: Vec<Row> = {
            let mut stmt = conn.prepare(
                "SELECT t_ms, frames, fps, frame_p50_ms, frame_p99_ms, frame_max_ms, COALESCE(stutters, 0), COALESCE(loading, 0) != 0
                 FROM samples WHERE session_id = ?1 AND frames > 0 AND fps > 0 AND frame_max_ms IS NOT NULL ORDER BY t_ms",
            )?;
            let rows = stmt.query_map([id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let mut fixed: Vec<(f64, f64)> = Vec::new(); // (old max, new) of gameplay seconds
        let mut stutters_removed = 0i64;
        for pair in rows.windows(2) {
            let (prev, row) = (&pair[0], &pair[1]);
            let (t, _frames, fps, p50, p99, max, stutters, loading) = *row;
            // fps counts presents: the game kept presenting at this pace.
            let present_ms = 1000.0 / fps;
            let prev_covered = prev.0 == t - 1000 && prev.1 as f64 * 1000.0 / prev.2 >= 800.0;
            if max <= OFF_SCREEN_GAP_MS || present_ms >= OFF_SCREEN_GAP_MS || !prev_covered {
                continue;
            }
            // A second holding only the gap (one frame) takes the present pace.
            let fix = |v: f64| if v < OFF_SCREEN_GAP_MS { v } else { present_ms };
            let (p50, new_max) = (fix(p50), fix(p99));
            conn.execute(
                "UPDATE samples SET frame_p50_ms = ?3, frame_p99_ms = ?4, frame_max_ms = ?4, stutters = ?5
                 WHERE session_id = ?1 AND t_ms = ?2",
                rusqlite::params![id, t, p50, new_max, (stutters - 1).max(0)],
            )?;
            if !loading {
                fixed.push((max, new_max));
                if stutters > 0 {
                    stutters_removed += 1;
                }
            }
        }
        let loading_s: i64 =
            conn.query_row("SELECT COUNT(*) FROM samples WHERE session_id = ?1 AND loading = 1", [id], |r| r.get(0))?;
        conn.execute("UPDATE sessions SET loading_ms = ?2 WHERE id = ?1", rusqlite::params![id, loading_s * 1000])?;
        if fixed.is_empty() {
            continue;
        }
        let stored: Option<(Vec<u8>, i64, f64)> = conn
            .query_row(
                "SELECT counts, overflow_count, overflow_sum_ms FROM frame_histograms WHERE session_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        let (low1, low01, p99) = match stored {
            Some((blob, count, sum)) => {
                let mut h = Histogram::from_blob(&blob, count.max(0) as u64, sum);
                for (old, new) in &fixed {
                    h.remove(*old, 1);
                    h.add(*new);
                }
                conn.execute(
                    "UPDATE frame_histograms SET counts = ?2, overflow_count = ?3, overflow_sum_ms = ?4 WHERE session_id = ?1",
                    rusqlite::params![id, h.counts_blob(), h.overflow_count as i64, h.overflow_sum_ms],
                )?;
                (
                    h.worst_average_ms(0.01).map(|v| 1000.0 / v),
                    h.worst_average_ms(0.001).map(|v| 1000.0 / v),
                    h.percentile_ms(0.99),
                )
            }
            None => (None, None, None),
        };
        conn.execute(
            "UPDATE sessions SET stutter_count = MAX(0, stutter_count - ?2),
                 low_1pct_fps = COALESCE(?3, low_1pct_fps), low_01pct_fps = COALESCE(?4, low_01pct_fps),
                 p99_frame_ms = COALESCE(?5, p99_frame_ms)
             WHERE id = ?1",
            rusqlite::params![id, stutters_removed, low1, low01, p99],
        )?;
    }
    Ok(())
}

/// Marks loading seconds in sessions recorded before migration 7 and
/// re-scores their lows, stutters and average without them. Frames of a
/// loading second are taken out of the stored histogram as estimates (the
/// slowest at its max, the rest at its median): the frames themselves were
/// never kept.
fn backfill_loading(conn: &Connection) -> rusqlite::Result<()> {
    use crate::framestats::{loading_flags, Histogram, LOADING_P50_MS};
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT DISTINCT session_id FROM samples WHERE frames IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for id in ids {
        type Row = (i64, i64, f64, f64, f64, i64);
        let rows: Vec<Row> = {
            let mut stmt = conn.prepare(
                "SELECT t_ms, frames, fps, frame_p50_ms, frame_max_ms, COALESCE(stutters, 0) FROM samples
                 WHERE session_id = ?1 AND frames > 0 AND fps > 0 AND frame_p50_ms IS NOT NULL ORDER BY t_ms",
            )?;
            let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        let seconds: Vec<i64> = rows.iter().map(|r| r.0 / 1000).collect();
        let slow: Vec<bool> = rows.iter().map(|r| r.3 >= LOADING_P50_MS).collect();
        let flags = loading_flags(&seconds, &slow);
        for (r, loading) in rows.iter().zip(&flags) {
            conn.execute("UPDATE samples SET loading = ?3 WHERE session_id = ?1 AND t_ms = ?2", rusqlite::params![id, r.0, loading])?;
        }
        if flags.iter().all(|l| *l) {
            continue;
        }
        let (mut frames, mut ms, mut stutters, mut loading_s) = (0i64, 0.0f64, 0i64, 0i64);
        for (r, loading) in rows.iter().zip(&flags) {
            if *loading {
                loading_s += 1;
            } else {
                frames += r.1;
                ms += r.1 as f64 * 1000.0 / r.2;
                stutters += r.5;
            }
        }
        let stored: Option<(Vec<u8>, i64, f64)> = conn
            .query_row(
                "SELECT counts, overflow_count, overflow_sum_ms FROM frame_histograms WHERE session_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        let (low1, low01, p99) = match stored {
            Some((blob, count, sum)) => {
                let mut h = Histogram::from_blob(&blob, count.max(0) as u64, sum);
                for (r, loading) in rows.iter().zip(&flags) {
                    if *loading {
                        h.remove(r.4, 1);
                        h.remove(r.3, (r.1 - 1).max(0) as u64);
                    }
                }
                conn.execute(
                    "UPDATE frame_histograms SET counts = ?2, overflow_count = ?3, overflow_sum_ms = ?4 WHERE session_id = ?1",
                    rusqlite::params![id, h.counts_blob(), h.overflow_count as i64, h.overflow_sum_ms],
                )?;
                (
                    h.worst_average_ms(0.01).map(|v| 1000.0 / v),
                    h.worst_average_ms(0.001).map(|v| 1000.0 / v),
                    h.percentile_ms(0.99),
                )
            }
            None => (None, None, None),
        };
        conn.execute(
            "UPDATE sessions SET avg_fps = ?2, stutter_count = ?3, loading_ms = ?4,
                 low_1pct_fps = COALESCE(?5, low_1pct_fps), low_01pct_fps = COALESCE(?6, low_01pct_fps),
                 p99_frame_ms = COALESCE(?7, p99_frame_ms)
             WHERE id = ?1",
            rusqlite::params![id, 1000.0 * frames as f64 / ms, stutters, loading_s * 1000, low1, low01, p99],
        )?;
    }
    Ok(())
}

/// Number of migrations this build knows about.
pub fn latest_version() -> i64 {
    MIGRATIONS.len() as i64
}

/// Opens (creating if needed) the database at `path` and brings it up to date.
pub fn open(path: &Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create the data folder {}: {e}", parent.display()))?;
    }
    let mut conn = Connection::open(path)
        .map_err(|e| format!("Could not open the database {}: {e}", path.display()))?;
    configure(&conn)?;
    let before = schema_version(&conn)?;
    migrate(&mut conn)?;
    if before > 0 && before < WHOLE_READINGS_MIGRATION {
        crate::retention::compact(&conn);
    }
    Ok(conn)
}

fn configure(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;",
    )
    .map_err(|e| format!("Could not configure the database: {e}"))
}

pub fn schema_version(conn: &Connection) -> Result<i64, String> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| format!("Could not read the schema version: {e}"))
}

fn migrate(conn: &mut Connection) -> Result<(), String> {
    let current = schema_version(conn)?;
    if current > latest_version() {
        return Err(format!(
            "The database was created by a newer SessionScope (schema {current}, this build knows {}).",
            latest_version()
        ));
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let version = index as i64 + 1;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Could not start migration {version}: {e}"))?;
        tx.execute_batch(sql)
            .map_err(|e| format!("Migration {version} failed: {e}"))?;
        if version == LOADING_MIGRATION {
            backfill_loading(&tx).map_err(|e| format!("Re-scoring sessions without loading screens failed: {e}"))?;
        }
        if version == OFF_SCREEN_MIGRATION {
            repair_off_screen(&tx).map_err(|e| format!("Repairing off-screen frame times failed: {e}"))?;
        }
        if version == IDLE_MIGRATION {
            crate::idle::mark_all(&tx).map_err(|e| format!("Leaving menus and idle time out failed: {e}"))?;
        }
        tx.pragma_update(None, "user_version", version)
            .map_err(|e| format!("Could not record migration {version}: {e}"))?;
        tx.commit()
            .map_err(|e| format!("Could not commit migration {version}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_readings_are_stored_as_integers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DB_FILE);
        {
            // A database one migration behind, with readings saved with decimals.
            let mut conn = Connection::open(&path).unwrap();
            configure(&conn).unwrap();
            for (i, sql) in MIGRATIONS.iter().enumerate().take(WHOLE_READINGS_MIGRATION as usize - 1) {
                let tx = conn.transaction().unwrap();
                tx.execute_batch(sql).unwrap();
                tx.pragma_update(None, "user_version", i as i64 + 1).unwrap();
                tx.commit().unwrap();
            }
            conn.execute_batch(
                "INSERT INTO games (id, name, store, created_at) VALUES (1, 'G', 'steam', 0);
                 INSERT INTO sessions (id, game_id, started_at) VALUES (1, 1, 0);
                 INSERT INTO samples (session_id, t_ms, fps, ram_used_mb, cpu_temp_c, gpu_pct, process_read_mbps)
                 VALUES (1, 0, 59.94, 11247.6, 61.4, 97.5, 0.3);",
            )
            .unwrap();
        }
        let conn = open(&path).unwrap();
        let row: (String, i64, String, i64, String, f64, f64) = conn
            .query_row(
                "SELECT typeof(ram_used_mb), ram_used_mb, typeof(cpu_temp_c), cpu_temp_c, typeof(gpu_pct), gpu_pct, fps FROM samples",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .unwrap();
        assert_eq!(row, ("integer".into(), 11248, "integer".into(), 61, "real".into(), 97.5, 59.94));
        // Readers ask for f64: an integer reads back as one.
        let ram: f64 = conn.query_row("SELECT ram_used_mb FROM samples", [], |r| r.get(0)).unwrap();
        assert_eq!(ram, 11248.0);
    }

    #[test]
    fn fresh_database_reaches_latest_version() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join(DB_FILE)).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), latest_version());
        let tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN
                 ('games','game_executables','sessions','samples','frame_histograms','settings')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 6);
    }

    #[test]
    fn reopening_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DB_FILE);
        drop(open(&path).unwrap());
        let conn = open(&path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), latest_version());
    }

    #[test]
    fn newer_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DB_FILE);
        {
            let conn = open(&path).unwrap();
            conn.pragma_update(None, "user_version", latest_version() + 1).unwrap();
        }
        assert!(open(&path).is_err());
    }

    #[test]
    fn deleting_a_game_cascades_to_sessions_and_samples() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join(DB_FILE)).unwrap();
        conn.execute_batch(
            "INSERT INTO games (id, name, store, created_at) VALUES (1, 'Test', 'manual', 0);
             INSERT INTO sessions (id, game_id, started_at) VALUES (1, 1, 0);
             INSERT INTO samples (session_id, t_ms, fps) VALUES (1, 0, 60.0);
             DELETE FROM games WHERE id = 1;",
        )
        .unwrap();
        let left: i64 = conn
            .query_row("SELECT count(*) FROM samples", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }
}
