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
];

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
    migrate(&mut conn)?;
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
