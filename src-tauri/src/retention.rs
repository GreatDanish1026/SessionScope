//! Deleting sessions and the data retention cleanup.
//!
//! Two retention limits: whole sessions older than `keep_sessions_days` go,
//! and per-second timelines (the bulk of the database) of sessions older than
//! `keep_timelines_days` go while their summary stays, so game trends keep
//! working. A running session is never touched.

use rusqlite::Connection;

const DAY_MS: i64 = 86_400_000;

fn sql_err(what: &'static str) -> impl Fn(rusqlite::Error) -> String {
    move |e| format!("{what}: {e}")
}

/// Deletes one finished session (samples and histogram cascade).
pub fn delete_session(conn: &Connection, session_id: i64) -> Result<(), String> {
    let ended: Option<Option<i64>> = conn
        .query_row("SELECT ended_at FROM sessions WHERE id = ?1", [session_id], |r| r.get(0))
        .map(Some)
        .or_else(|e| if e == rusqlite::Error::QueryReturnedNoRows { Ok(None) } else { Err(e) })
        .map_err(sql_err("Could not find the session"))?;
    match ended {
        None => Err("That session no longer exists.".into()),
        Some(None) => Err("This session is still running: it can be deleted once the game closes.".into()),
        Some(Some(_)) => {
            conn.execute("DELETE FROM sessions WHERE id = ?1", [session_id])
                .map_err(sql_err("Could not delete the session"))?;
            Ok(())
        }
    }
}

/// Deletes every finished session of a game; the game stays in the library
/// (an uninstalled game without sessions drops out of the list by itself).
pub fn delete_game_history(conn: &Connection, game_id: i64) -> Result<usize, String> {
    conn.execute("DELETE FROM sessions WHERE game_id = ?1 AND ended_at IS NOT NULL", [game_id])
        .map_err(sql_err("Could not delete the game's sessions"))
}

#[derive(Debug, Default, PartialEq)]
pub struct Cleanup {
    pub sessions: usize,
    pub timelines: usize,
}

/// Applies the retention limits (`None` keeps everything) as of `now`.
pub fn apply(conn: &Connection, keep_sessions_days: Option<u32>, keep_timelines_days: Option<u32>, now: i64) -> Result<Cleanup, String> {
    let mut done = Cleanup::default();
    if let Some(days) = keep_sessions_days {
        let cutoff = now - days as i64 * DAY_MS;
        done.sessions = conn
            .execute("DELETE FROM sessions WHERE ended_at IS NOT NULL AND ended_at < ?1", [cutoff])
            .map_err(sql_err("Could not remove old sessions"))?;
    }
    if let Some(days) = keep_timelines_days {
        let cutoff = now - days as i64 * DAY_MS;
        let tx = conn.unchecked_transaction().map_err(sql_err("Could not remove old timelines"))?;
        tx.execute(
            "DELETE FROM samples WHERE session_id IN
               (SELECT id FROM sessions WHERE ended_at IS NOT NULL AND ended_at < ?1 AND COALESCE(timeline_pruned, 0) = 0)",
            [cutoff],
        )
        .map_err(sql_err("Could not remove old timelines"))?;
        done.timelines = tx
            .execute(
                "UPDATE sessions SET timeline_pruned = 1
                 WHERE ended_at IS NOT NULL AND ended_at < ?1 AND COALESCE(timeline_pruned, 0) = 0",
                [cutoff],
            )
            .map_err(sql_err("Could not remove old timelines"))?;
        tx.commit().map_err(sql_err("Could not remove old timelines"))?;
    }
    Ok(done)
}

/// Database size on disk in bytes (pages in use + free pages).
pub fn database_bytes(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
        [],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// Gives freed pages back to the disk. Best effort: skipped while another
/// connection is writing.
pub fn compact(conn: &Connection) {
    let _ = conn.execute_batch("VACUUM");
}

/// Compacts when deleted data left a fifth of the file (and 1 MB or more)
/// unused: deleting a session frees its pages but keeps the file size.
pub fn compact_if_worth_it(conn: &Connection) -> bool {
    let (pages, free, size): (i64, i64, i64) = conn
        .query_row(
            "SELECT page_count, freelist_count, page_size FROM pragma_page_count(), pragma_freelist_count(), pragma_page_size()",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((0, 0, 0));
    if free * 5 >= pages && free * size >= 1 << 20 {
        compact(conn);
        true
    } else {
        false
    }
}

/// Hours of per-second timelines kept, for the growth estimate in Settings.
pub fn timeline_hours(conn: &Connection) -> f64 {
    conn.query_row("SELECT COUNT(*) FROM samples", [], |r| r.get::<_, i64>(0)).unwrap_or(0) as f64 / 3600.0
}

/// Sessions and their oldest start, for the Settings page.
pub fn session_count_and_oldest(conn: &Connection) -> (i64, Option<i64>) {
    conn.query_row("SELECT COUNT(*), MIN(started_at) FROM sessions", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap_or((0, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use rusqlite::params;

    fn setup() -> Connection {
        let dir = std::env::temp_dir().join(format!("ss-ret-{}-{}", std::process::id(), rand_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = db::open(&dir.join("t.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO games (id, store, store_id, name, created_at) VALUES (1, 'steam', '1', 'A', 0);
             INSERT INTO games (id, store, store_id, name, created_at) VALUES (2, 'steam', '2', 'B', 0);",
        )
        .unwrap();
        conn
    }

    fn rand_suffix() -> u128 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    }

    fn session(conn: &Connection, id: i64, game: i64, ended: Option<i64>) {
        conn.execute(
            "INSERT INTO sessions (id, game_id, started_at, ended_at, state) VALUES (?1, ?2, ?3, ?4, 'ended')",
            params![id, game, ended.unwrap_or(1_000_000_000_000) - 3_600_000, ended],
        )
        .unwrap();
        for t in 0..3 {
            conn.execute("INSERT INTO samples (session_id, t_ms, fps) VALUES (?1, ?2, 60)", params![id, t * 1000]).unwrap();
        }
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn deleting_a_session_takes_its_samples_and_spares_running_ones() {
        let conn = setup();
        session(&conn, 1, 1, Some(1_000_000_000_000));
        session(&conn, 2, 1, None);
        delete_session(&conn, 1).unwrap();
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM samples WHERE session_id = 1"), 0);
        assert!(delete_session(&conn, 2).unwrap_err().contains("still running"));
        assert!(delete_session(&conn, 99).is_err());
    }

    #[test]
    fn game_history_keeps_other_games_and_the_running_session() {
        let conn = setup();
        session(&conn, 1, 1, Some(1_000_000_000_000));
        session(&conn, 2, 1, None);
        session(&conn, 3, 2, Some(1_000_000_000_000));
        assert_eq!(delete_game_history(&conn, 1).unwrap(), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM sessions"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM games"), 2);
    }

    #[test]
    fn retention_prunes_timelines_then_sessions() {
        let conn = setup();
        let now = 2_000_000_000_000;
        session(&conn, 1, 1, Some(now - 400 * DAY_MS)); // older than a year
        session(&conn, 2, 1, Some(now - 100 * DAY_MS)); // older than 90 days
        session(&conn, 3, 1, Some(now - DAY_MS)); // recent
        session(&conn, 4, 2, None); // running
        let done = apply(&conn, Some(365), Some(90), now).unwrap();
        assert_eq!(done, Cleanup { sessions: 1, timelines: 1 });
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM sessions"), 3);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM samples WHERE session_id = 2"), 0);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM samples WHERE session_id = 3"), 3);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM samples WHERE session_id = 4"), 3);
        assert_eq!(count(&conn, "SELECT timeline_pruned FROM sessions WHERE id = 2"), 1);
        // A second pass has nothing left to do.
        assert_eq!(apply(&conn, Some(365), Some(90), now).unwrap(), Cleanup::default());
        assert_eq!(apply(&conn, None, None, now).unwrap(), Cleanup::default());
    }
}
