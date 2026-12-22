//! Games, executables, sessions and settings in the database.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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
    /// Games added by hand: the exact exe (normalized path) they run as.
    /// Matched by that file only, never by their folder.
    pub exact_exe: Option<String>,
    /// Steam games: the app id, which Steam puts in the environment of
    /// everything it starts for the game (`SteamAppId`; read on Linux).
    pub steam_app_id: Option<String>,
}

pub const MANUAL_STORE: &str = "manual";

/// Exe paths the user said are not games ("Track this as a game?" -> No).
pub const NOT_GAMES: &str = "not_games";

/// A name for a game picked by its exe: the folder it is in, skipping
/// generic build folders (bin, Win64, ...); else the exe name.
pub fn guess_game_name(exe: &Path) -> String {
    const GENERIC: &[&str] = &[
        "bin", "bin64", "bin32", "binaries", "win64", "win32", "x64", "x86", "64", "32", "game", "release", "retail",
        "shipping", "build", "builds", "exe", "program", "app",
    ];
    // Split by hand: a Proton game's path is a Windows path on Linux too.
    let text = exe.to_string_lossy();
    let parts = crate::library::path_parts(&text);
    let Some((file, dirs)) = parts.split_last() else { return "Game".into() };
    for name in dirs.iter().rev() {
        if name.ends_with(':') {
            break; // drive root
        }
        if !GENERIC.contains(&name.to_lowercase().as_str()) {
            return name.to_string();
        }
    }
    crate::library::split_ext(file).0.to_string()
}

/// Adds (or brings back) a game that runs as this exe; returns its id.
pub fn add_manual_game(conn: &Connection, exe: &Path, name: &str) -> Result<i64, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the game a name".into());
    }
    if !exe.is_file() {
        return Err(format!("{} does not exist", exe.display()));
    }
    let exe_name = exe.file_name().map(|n| n.to_string_lossy().to_string()).ok_or("Not a file")?;
    if !exe_name.to_lowercase().ends_with(".exe") {
        return Err("Pick the game's .exe file".into());
    }
    let dir = exe.parent().map(|d| d.to_string_lossy().trim_end_matches(['\\', '/']).to_string());
    let key = crate::library::normalize_dir(exe);
    let now = now_ms();
    let id: i64 = conn
        .query_row(
            "INSERT INTO games (name, store, store_id, install_dir, created_at, installed, last_seen_at, ignored)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?5, 0)
             ON CONFLICT(store, store_id) DO UPDATE SET
                 name = excluded.name, install_dir = excluded.install_dir, installed = 1, ignored = 0,
                 last_seen_at = excluded.last_seen_at
             RETURNING id",
            params![name, MANUAL_STORE, key, dir, now],
            |r| r.get(0),
        )
        .map_err(sql_err("Could not add the game"))?;
    remember_executable(conn, id, &exe_name, Some(&exe.to_string_lossy()));
    // Asked "not a game" before: the user changed their mind.
    let mut not_games: Vec<String> = get_setting(conn, NOT_GAMES).unwrap_or_default();
    if not_games.contains(&key) {
        not_games.retain(|k| k != &key);
        set_setting(conn, NOT_GAMES, &not_games)?;
    }
    Ok(id)
}

/// Remembers that this exe is not a game, so it is never offered again.
pub fn mark_not_a_game(conn: &Connection, exe: &Path) -> Result<(), String> {
    let key = crate::library::normalize_dir(exe);
    let mut not_games: Vec<String> = get_setting(conn, NOT_GAMES).unwrap_or_default();
    if !not_games.contains(&key) {
        not_games.push(key);
        set_setting(conn, NOT_GAMES, &not_games)?;
    }
    Ok(())
}

pub fn is_marked_not_a_game(conn: &Connection, exe: &Path) -> bool {
    let key = crate::library::normalize_dir(exe);
    get_setting::<Vec<String>>(conn, NOT_GAMES).unwrap_or_default().contains(&key)
}

/// Renames a game added by hand (store games keep their store's name).
pub fn rename_manual_game(conn: &Connection, game_id: i64, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the game a name".into());
    }
    let n = conn
        .execute("UPDATE games SET name = ?2 WHERE id = ?1 AND store = ?3", params![game_id, name, MANUAL_STORE])
        .map_err(sql_err("Could not rename the game"))?;
    if n == 0 {
        return Err("Only games you added can be renamed".into());
    }
    Ok(())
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
    // Games added by hand are not in any store: they stay while their exe exists.
    // The key is lower-case, which finds the file only where names ignore
    // case (Windows); the paths remembered for the game keep their case.
    let manual: Vec<(i64, String, Option<String>)> = {
        let mut stmt = tx
            .prepare(
                "SELECT g.id, g.store_id,
                        (SELECT group_concat(exe_path, '|') FROM game_executables e
                         WHERE e.game_id = g.id AND e.exe_path IS NOT NULL)
                 FROM games g WHERE g.store = 'manual'",
            )
            .map_err(sql_err("Could not list games"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(sql_err("Could not list games"))?
            .flatten()
            .collect();
        rows
    };
    for (id, exe, paths) in manual {
        let present = Path::new(&exe).is_file()
            || paths.iter().flat_map(|p| p.split('|')).any(|p| {
                let p = Path::new(p);
                crate::library::normalize_dir(p) == exe && p.is_file()
            });
        tx.execute("UPDATE games SET installed = ?2 WHERE id = ?1", params![id, present as i64])
            .map_err(sql_err("Could not update game"))?;
        seen.insert(id);
    }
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
                    (SELECT group_concat(exe_name, '|') FROM game_executables e WHERE e.game_id = g.id),
                    CASE WHEN g.store = 'manual' THEN g.store_id END,
                    CASE WHEN g.store = 'steam' THEN g.store_id END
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
                exact_exe: r.get(5)?,
                steam_app_id: r.get(6)?,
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

/// Highest session number ever handed out (setting): numbers of deleted
/// sessions are never reused, so the log stays unambiguous.
pub const LAST_SESSION_ID: &str = "last_session_id";

pub fn start_session(
    conn: &Connection,
    game_id: i64,
    started_at: i64,
    exe: &str,
    pid: u32,
) -> Result<i64, String> {
    let max: i64 = conn
        .query_row("SELECT COALESCE(MAX(id), 0) FROM sessions", [], |r| r.get(0))
        .map_err(sql_err("Could not start session"))?;
    let id = max.max(get_setting::<i64>(conn, LAST_SESSION_ID).unwrap_or(0)) + 1;
    conn.execute(
        "INSERT INTO sessions (id, game_id, started_at, state, exe_name, process_id)
         VALUES (?1, ?2, ?3, 'active', ?4, ?5)",
        params![id, game_id, started_at, exe, pid],
    )
    .map_err(sql_err("Could not start session"))?;
    set_setting(conn, LAST_SESSION_ID, &id)?;
    Ok(id)
}

/// Raises the session-number floor once, for databases from before it was
/// kept: the activity log names sessions that may since have been deleted.
pub fn seed_session_floor(conn: &Connection, log_files: &[std::path::PathBuf]) {
    if get_setting::<i64>(conn, LAST_SESSION_ID).is_some() {
        return;
    }
    let mut highest: i64 = conn.query_row("SELECT COALESCE(MAX(id), 0) FROM sessions", [], |r| r.get(0)).unwrap_or(0);
    for file in log_files {
        if let Ok(text) = std::fs::read_to_string(file) {
            highest = highest.max(highest_logged_session(&text));
        }
    }
    let _ = set_setting(conn, LAST_SESSION_ID, &highest);
}

/// Highest N in "session N" / "Session N deleted" lines of the activity log.
fn highest_logged_session(text: &str) -> i64 {
    text.to_lowercase()
        .split("session ")
        .skip(1)
        .filter_map(|rest| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse::<i64>().ok())
        .max()
        .unwrap_or(0)
}

/// Something that happened during a session, for the timeline.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEvent {
    /// Seconds from the session start.
    pub t_s: f64,
    /// "restart": the session went back to an exe it already ran (the game
    /// closed and came back within the grace period, possibly through its
    /// launcher); "switch": it moved on to an exe for the first time (a
    /// launcher handing over to the game).
    pub kind: String,
    pub detail: Option<String>,
}

pub fn session_events(conn: &Connection, session_id: i64) -> Vec<SessionEvent> {
    let Ok(mut stmt) = conn.prepare("SELECT t_ms, kind, detail FROM session_events WHERE session_id = ?1 ORDER BY t_ms") else {
        return Vec::new();
    };
    stmt.query_map([session_id], |r| {
        Ok(SessionEvent { t_s: r.get::<_, i64>(0)? as f64 / 1000.0, kind: r.get(1)?, detail: r.get(2)? })
    })
    .map(|rows| rows.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

fn add_session_event(conn: &Connection, session_id: i64, at_ms: i64, kind: &str, exe: &str, from: &str) {
    let _ = conn.execute(
        "INSERT OR IGNORE INTO session_events (session_id, t_ms, kind, detail, from_exe)
         SELECT id, ?2 - started_at, ?3, ?4, ?5 FROM sessions WHERE id = ?1 AND ?2 >= started_at",
        params![session_id, at_ms, kind, exe, from],
    );
}

/// "restart" when `exe` is one the session already ran (`seen`), else "switch".
fn change_kind<'a>(seen: impl IntoIterator<Item = &'a str>, exe: &str) -> &'static str {
    if seen.into_iter().any(|s| s.eq_ignore_ascii_case(exe)) {
        "restart"
    } else {
        "switch"
    }
}

/// The session's game now runs as `exe` / `pid`. Records the event and
/// returns its kind (`SessionEvent::kind`).
pub fn change_session_process(conn: &Connection, session_id: i64, exe: &str, pid: u32, at_ms: i64) -> &'static str {
    let before: String =
        conn.query_row("SELECT exe_name FROM sessions WHERE id = ?1", [session_id], |r| r.get(0)).ok().flatten().unwrap_or_default();
    let mut seen: Vec<String> = vec![before.clone()];
    if let Ok(mut stmt) = conn.prepare("SELECT detail, from_exe FROM session_events WHERE session_id = ?1") {
        if let Ok(rows) = stmt.query_map([session_id], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))) {
            for (a, b) in rows.flatten() {
                seen.extend(a);
                seen.extend(b);
            }
        }
    }
    let kind = change_kind(seen.iter().map(String::as_str), exe);
    add_session_event(conn, session_id, at_ms, kind, exe, &before);
    update_session_process(conn, session_id, exe, pid);
    kind
}

const EVENTS_FROM_LOG: &str = "events_from_log";

/// Restarts and switches of sessions recorded before they were stored, read
/// once from the activity log ("Game started: X (a.exe, pid 1) session 5",
/// "  X now runs as a.exe (pid 2)", "Game ended: X session 5").
pub fn events_from_log(conn: &Connection, log_files: &[std::path::PathBuf]) {
    if get_setting::<bool>(conn, EVENTS_FROM_LOG).is_some() {
        return;
    }
    // Oldest file first: .log.old holds the earlier lines.
    for file in log_files.iter().rev() {
        if let Ok(text) = std::fs::read_to_string(file) {
            for (session_id, at_ms, kind, exe, from) in logged_events(&text) {
                add_session_event(conn, session_id, at_ms, kind, &exe, &from);
            }
        }
    }
    let _ = set_setting(conn, EVENTS_FROM_LOG, &true);
}

fn logged_events(text: &str) -> Vec<(i64, i64, &'static str, String, String)> {
    use chrono::{Local, NaiveDateTime, TimeZone};
    // Game name -> (session, exes run so far, the current one last).
    let mut open: HashMap<String, (i64, Vec<String>)> = HashMap::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let (Some(stamp), Some(rest)) = (line.get(..19), line.get(19..)) else { continue };
        let Some(at_ms) = NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S")
            .ok()
            .and_then(|t| Local.from_local_datetime(&t).single())
            .map(|t| t.timestamp_millis())
        else {
            continue;
        };
        let rest = rest.trim_start();
        if let Some(started) = rest.strip_prefix("Game started: ") {
            // "Vodka (vodka.exe, pid 7308) session 115"
            let (Some(open_paren), Some(session)) = (started.rfind(" ("), started.rsplit(" session ").next()) else { continue };
            let name = &started[..open_paren];
            let exe = started[open_paren + 2..].split(", pid").next().unwrap_or("").to_string();
            if let Ok(id) = session.trim().parse::<i64>() {
                open.insert(name.to_string(), (id, vec![exe]));
            }
        } else if let Some(ended) = rest.strip_prefix("Game ended: ") {
            if let Some(name) = ended.rsplit_once(" session ").map(|(n, _)| n) {
                open.remove(name);
            }
        } else if let Some((name, tail)) = rest.split_once(" now runs as ") {
            let exe = tail.split(" (pid").next().unwrap_or("").to_string();
            if let Some((id, seen)) = open.get_mut(name) {
                let kind = change_kind(seen.iter().map(String::as_str), &exe);
                out.push((*id, at_ms, kind, exe.clone(), seen.last().cloned().unwrap_or_default()));
                seen.push(exe);
            }
        }
    }
    out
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
                     frame_p50_ms, frame_p99_ms, frame_max_ms, cpu_busy_ms, gpu_time_ms, stutters, loading, gpu_busy_ms, generated,
                     pc_latency_ms, input_latency_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                 ON CONFLICT(session_id, t_ms) DO UPDATE SET
                     pid = excluded.pid, frames = excluded.frames, fps = excluded.fps,
                     displayed_fps = excluded.displayed_fps, frame_p50_ms = excluded.frame_p50_ms,
                     frame_p99_ms = excluded.frame_p99_ms, frame_max_ms = excluded.frame_max_ms,
                     cpu_busy_ms = excluded.cpu_busy_ms, gpu_time_ms = excluded.gpu_time_ms,
                     stutters = excluded.stutters, loading = excluded.loading, gpu_busy_ms = excluded.gpu_busy_ms,
                     generated = excluded.generated, pc_latency_ms = excluded.pc_latency_ms,
                     input_latency_ms = excluded.input_latency_ms",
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
                s.stutters,
                s.loading,
                s.gpu_busy_ms,
                s.generated,
                s.pc_latency_ms,
                s.input_latency_ms
            ])
            .map_err(sql_err("Could not save sample"))?;
        }
    }
    tx.commit().map_err(sql_err("Could not save samples"))
}

/// Session latency averages over gameplay seconds (menus, idle and loading
/// left out): run again after `idle::mark`. An average needs 30 seconds with
/// readings; a few mouse clicks in a controller session are no average.
pub fn save_latency_summary(conn: &Connection, session_id: i64) -> Result<(), String> {
    conn.execute(&format!("{LATENCY_SQL} WHERE id = ?1"), [session_id])
        .map(|_| ())
        .map_err(sql_err("Could not save the session latency"))
}

pub const LATENCY_SQL: &str = "UPDATE sessions SET
             avg_pc_latency_ms = (SELECT CASE WHEN COUNT(pc_latency_ms) >= 30 THEN AVG(pc_latency_ms) END
                                  FROM samples WHERE session_id = sessions.id AND COALESCE(loading, 0) = 0),
             avg_input_latency_ms = (SELECT CASE WHEN COUNT(input_latency_ms) >= 30 THEN AVG(input_latency_ms) END
                                     FROM samples WHERE session_id = sessions.id AND COALESCE(loading, 0) = 0)";

/// `summary` with the numbers `idle::mark` re-scored read back from the session.
pub fn rescored_summary(conn: &Connection, session_id: i64, mut summary: crate::framestats::SessionSummary) -> crate::framestats::SessionSummary {
    if let Ok((avg, low1, low01, p99, stutters, loading_ms)) = conn.query_row(
        "SELECT avg_fps, low_1pct_fps, low_01pct_fps, p99_frame_ms, stutter_count, loading_ms FROM sessions WHERE id = ?1",
        [session_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get::<_, Option<i64>>(4)?, r.get::<_, Option<i64>>(5)?)),
    ) {
        summary.avg_fps = avg;
        summary.low_1pct_fps = low1;
        summary.low_01pct_fps = low01;
        summary.p99_frame_ms = p99;
        summary.stutter_count = stutters.unwrap_or(0).max(0) as u64;
        summary.loading_seconds = (loading_ms.unwrap_or(0).max(0) / 1000) as u64;
    }
    summary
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
             avg_cpu_busy_ms = ?12, avg_gpu_time_ms = ?13, loading_ms = ?14, avg_gpu_busy_ms = ?15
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
            summary.avg_gpu_time_ms,
            summary.loading_seconds as i64 * 1000,
            summary.avg_gpu_busy_ms
        ],
    )
    .map_err(sql_err("Could not save the session summary"))?;
    save_latency_summary(conn, session_id)?;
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
                     gpu_throttle, vram_used_mb, ram_used_mb, process_ram_mb, cpu_temp_c, process_read_mbps)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                 ON CONFLICT(session_id, t_ms) DO UPDATE SET
                     cpu_pct = excluded.cpu_pct, cpu_max_core_pct = excluded.cpu_max_core_pct,
                     process_cpu_pct = excluded.process_cpu_pct, gpu_pct = excluded.gpu_pct,
                     gpu_clock_mhz = excluded.gpu_clock_mhz, gpu_mem_clock_mhz = excluded.gpu_mem_clock_mhz,
                     gpu_temp_c = excluded.gpu_temp_c, gpu_power_w = excluded.gpu_power_w,
                     gpu_fan_pct = excluded.gpu_fan_pct, gpu_throttle = excluded.gpu_throttle,
                     vram_used_mb = excluded.vram_used_mb, ram_used_mb = excluded.ram_used_mb,
                     process_ram_mb = excluded.process_ram_mb, cpu_temp_c = excluded.cpu_temp_c,
                     process_read_mbps = excluded.process_read_mbps",
            )
            .map_err(sql_err("Could not save telemetry"))?;
        // Whole numbers where decimals add nothing (MB, W, °C, CPU %): SQLite
        // stores them in 1-3 bytes instead of 8 (migration 15).
        let whole = |v: Option<f64>| v.map(f64::round);
        for s in samples {
            let (sys, gpu, p) = (&s.system, &s.system.gpu, &s.process);
            stmt.execute(params![
                session_id,
                s.t_ms,
                whole(sys.cpu_pct),
                whole(sys.cpu_max_core_pct),
                whole(p.cpu_pct),
                gpu.pct,
                gpu.clock_mhz,
                gpu.mem_clock_mhz,
                gpu.temp_c,
                whole(gpu.power_w),
                gpu.fan_pct,
                gpu.throttle.map(|t| t as i64),
                whole(gpu.vram_used_mb),
                whole(sys.ram_used_mb),
                whole(p.ram_mb),
                whole(sys.cpu_temp_c),
                p.read_mb_s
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
             max_process_ram_mb = a.pram, avg_cpu_temp_c = a.ctemp, max_cpu_temp_c = a.cmax
         FROM (SELECT AVG(cpu_pct) AS cpu, AVG(cpu_max_core_pct) AS core, AVG(process_cpu_pct) AS pcpu,
                      AVG(gpu_pct) AS gpu, AVG(gpu_clock_mhz) AS clock, MAX(gpu_temp_c) AS temp,
                      AVG(gpu_power_w) AS power, MAX(vram_used_mb) AS vram, MAX(ram_used_mb) AS ram,
                      MAX(process_ram_mb) AS pram, AVG(cpu_temp_c) AS ctemp, MAX(cpu_temp_c) AS cmax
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

/// Records the GPU's own memory on a session; older sessions on the same GPU
/// that never had it get it too (they were recorded before 1.3.0).
pub fn set_session_vram_total(conn: &Connection, session_id: i64, gpu: Option<&str>, total_mb: f64) {
    let mb = total_mb.round() as i64;
    let _ = conn.execute("UPDATE sessions SET vram_total_mb = ?2 WHERE id = ?1", params![session_id, mb]);
    if let Some(gpu) = gpu {
        let _ = conn.execute(
            "UPDATE sessions SET vram_total_mb = ?1 WHERE vram_total_mb IS NULL AND gpu_name = ?2",
            params![mb, gpu],
        );
    }
}

/// Records the game's version on a session: the exe's version resource and,
/// for Steam games, the build id from the app manifest. Called at the start
/// and when the game's process changes (a launcher hands over to the game).
pub fn set_session_version(conn: &Connection, session_id: i64, game_id: i64, exe_path: Option<&str>) {
    let exe_version = exe_path.and_then(|p| crate::version::exe_version(Path::new(p)));
    let build = conn
        .query_row(
            "SELECT store, store_id, install_dir FROM games WHERE id = ?1",
            [game_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)),
        )
        .ok()
        .and_then(|(store, id, dir)| match (store.as_str(), id, dir) {
            ("steam", Some(id), Some(dir)) => crate::version::steam_build(Path::new(&dir), &id),
            _ => None,
        });
    let _ = conn.execute(
        "UPDATE sessions SET game_version = COALESCE(?2, game_version), game_build = COALESCE(?3, game_build) WHERE id = ?1",
        params![session_id, exe_version, build],
    );
}

/// Adds what a scan of the game's modules found (items stay once seen).
pub fn add_session_setup(conn: &Connection, session_id: i64, items: &[crate::setup::Item]) {
    for item in items {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO session_setup (session_id, name, version) VALUES (?1, ?2, ?3)",
            params![session_id, item.name, item.version.clone().unwrap_or_default()],
        );
    }
    let _ = conn.execute("UPDATE sessions SET setup_scanned = 1 WHERE id = ?1", [session_id]);
}

/// A session's setup; None when it was never scanned (older sessions,
/// processes Windows would not let us read).
pub fn session_setup(conn: &Connection, session_id: i64) -> Option<Vec<crate::setup::Item>> {
    let scanned: bool = conn
        .query_row("SELECT COALESCE(setup_scanned, 0) FROM sessions WHERE id = ?1", [session_id], |r| r.get(0))
        .unwrap_or(false);
    if !scanned {
        return None;
    }
    let mut stmt = conn
        .prepare("SELECT name, version FROM session_setup WHERE session_id = ?1 ORDER BY name, version")
        .ok()?;
    let items = stmt
        .query_map([session_id], |r| {
            let version: String = r.get(1)?;
            Ok(crate::setup::Item { name: r.get(0)?, version: (!version.is_empty()).then_some(version) })
        })
        .ok()?
        .filter_map(Result::ok)
        .collect();
    Some(items)
}

/// Capture status of a session whose frame data has gaps (the UI warns).
pub const CAPTURE_INCOMPLETE: &str = "incomplete";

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
    pub cover_path: Option<String>,
    pub hero_path: Option<String>,
    pub logo_path: Option<String>,
    /// Changes when art is (re)written; lets the UI bust its image cache.
    pub art_version: Option<i64>,
    /// Average FPS over all captured play time (sessions weighted by length).
    pub avg_fps: Option<f64>,
    /// 1% low, weighted the same way.
    pub low_1pct_fps: Option<f64>,
}

const GAME_SELECT: &str = "
    SELECT g.id, g.name, g.store, g.install_dir, g.installed, g.ignored,
           COUNT(s.id), COALESCE(SUM(s.ended_at - s.started_at), 0), MAX(s.started_at),
           g.cover_path, g.hero_path, g.logo_path, g.art_checked_at,
           SUM(s.avg_fps * (s.ended_at - s.started_at)) / SUM(CASE WHEN s.avg_fps IS NOT NULL THEN s.ended_at - s.started_at END),
           SUM(s.low_1pct_fps * (s.ended_at - s.started_at)) / SUM(CASE WHEN s.low_1pct_fps IS NOT NULL THEN s.ended_at - s.started_at END)
    FROM games g
    LEFT JOIN sessions s ON s.game_id = g.id AND s.ended_at IS NOT NULL";

fn game_row(r: &rusqlite::Row) -> rusqlite::Result<GameRow> {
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
        cover_path: r.get(9)?,
        hero_path: r.get(10)?,
        logo_path: r.get(11)?,
        art_version: r.get(12)?,
        avg_fps: r.get(13)?,
        low_1pct_fps: r.get(14)?,
    })
}

pub fn list_games(conn: &Connection) -> Result<Vec<GameRow>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "{GAME_SELECT}
             GROUP BY g.id
             HAVING g.installed = 1 OR COUNT(s.id) > 0
             ORDER BY g.name COLLATE NOCASE"
        ))
        .map_err(sql_err("Could not list games"))?;
    let rows = stmt.query_map([], game_row).map_err(sql_err("Could not list games"))?;
    Ok(rows.flatten().collect())
}

/// One finished session of a game, for its page.
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameSession {
    pub id: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub duration_ms: i64,
    pub state: String,
    pub avg_fps: Option<f64>,
    pub low_1pct_fps: Option<f64>,
    pub low_01pct_fps: Option<f64>,
    pub p99_frame_ms: Option<f64>,
    pub stutter_count: Option<i64>,
    pub present_mode: Option<String>,
    pub frames_generated: Option<i64>,
    pub gpu_name: Option<String>,
    pub capture_status: Option<String>,
    pub avg_gpu_pct: Option<f64>,
    pub max_gpu_temp_c: Option<f64>,
    pub avg_gpu_power_w: Option<f64>,
    pub avg_cpu_pct: Option<f64>,
    pub max_vram_mb: Option<f64>,
    pub max_cpu_temp_c: Option<f64>,
    /// Play time less loading and menus (the weight of per-day trends).
    pub gameplay_ms: i64,
    pub game_version: Option<String>,
    pub gpu_driver: Option<String>,
    pub avg_pc_latency_ms: Option<f64>,
    /// Setup labels ("DLSS 310.4", "ReShade 6.6"); None when never scanned.
    /// Trends mark where they change.
    pub setup: Option<Vec<String>>,
}

/// Sessions shorter than this are left out of best / worst (menus, crashes).
pub const MIN_RANKED_MS: i64 = 60_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameDetail {
    pub game: GameRow,
    /// Newest first.
    pub sessions: Vec<GameSession>,
    pub first_played: Option<i64>,
    pub longest_ms: i64,
    /// Play time with frame data (the weight behind the averages).
    pub captured_ms: i64,
    pub stutters_per_hour: Option<f64>,
    pub best_session: Option<i64>,
    pub worst_session: Option<i64>,
}

pub fn game_detail(conn: &Connection, game_id: i64) -> Result<GameDetail, String> {
    let game = conn
        .query_row(&format!("{GAME_SELECT} WHERE g.id = ?1 GROUP BY g.id"), [game_id], game_row)
        .map_err(sql_err("Could not load the game"))?;
    let mut stmt = conn
        .prepare(
            "SELECT id, started_at, ended_at, state, avg_fps, low_1pct_fps, low_01pct_fps, p99_frame_ms,
                    stutter_count, present_mode, frames_generated, gpu_name, capture_status,
                    avg_gpu_pct, max_gpu_temp_c, avg_gpu_power_w, avg_cpu_pct, max_vram_mb, max_cpu_temp_c,
                    COALESCE(loading_ms, 0), game_version, gpu_driver, avg_pc_latency_ms
             FROM sessions WHERE game_id = ?1 AND ended_at IS NOT NULL
             ORDER BY started_at DESC",
        )
        .map_err(sql_err("Could not list sessions"))?;
    let sessions: Vec<GameSession> = stmt
        .query_map([game_id], |r| {
            let started_at: i64 = r.get(1)?;
            let ended_at: i64 = r.get(2)?;
            Ok(GameSession {
                id: r.get(0)?,
                started_at,
                ended_at,
                duration_ms: ended_at - started_at,
                state: r.get(3)?,
                avg_fps: r.get(4)?,
                low_1pct_fps: r.get(5)?,
                low_01pct_fps: r.get(6)?,
                p99_frame_ms: r.get(7)?,
                stutter_count: r.get(8)?,
                present_mode: r.get(9)?,
                frames_generated: r.get(10)?,
                gpu_name: r.get(11)?,
                capture_status: r.get(12)?,
                avg_gpu_pct: r.get(13)?,
                max_gpu_temp_c: r.get(14)?,
                avg_gpu_power_w: r.get(15)?,
                avg_cpu_pct: r.get(16)?,
                max_vram_mb: r.get(17)?,
                max_cpu_temp_c: r.get(18)?,
                gameplay_ms: (ended_at - started_at - r.get::<_, i64>(19)?).max(0),
                game_version: r.get(20)?,
                gpu_driver: r.get(21)?,
                avg_pc_latency_ms: r.get(22)?,
                setup: None,
            })
        })
        .map_err(sql_err("Could not list sessions"))?
        .flatten()
        .collect();
    let mut sessions = sessions;
    for s in sessions.iter_mut().filter(|s| s.avg_fps.is_some()) {
        s.setup = session_setup(conn, s.id).map(|items| items.iter().map(|i| i.label()).collect());
    }

    let captured: Vec<&GameSession> = sessions.iter().filter(|s| s.avg_fps.is_some()).collect();
    let captured_ms: i64 = captured.iter().map(|s| s.duration_ms).sum();
    let stutters: i64 = captured.iter().filter_map(|s| s.stutter_count).sum();
    let ranked = captured.iter().filter(|s| s.duration_ms >= MIN_RANKED_MS);
    let by_fps = |a: &&&GameSession, b: &&&GameSession| a.avg_fps.unwrap_or(0.0).total_cmp(&b.avg_fps.unwrap_or(0.0));
    let best_session = ranked.clone().max_by(by_fps).map(|s| s.id);
    let worst_session = ranked.clone().min_by(by_fps).map(|s| s.id).filter(|id| Some(*id) != best_session);
    Ok(GameDetail {
        first_played: sessions.iter().map(|s| s.started_at).min(),
        longest_ms: sessions.iter().map(|s| s.duration_ms).max().unwrap_or(0),
        captured_ms,
        stutters_per_hour: (captured_ms >= MIN_RANKED_MS).then(|| stutters as f64 * 3_600_000.0 / captured_ms as f64),
        best_session,
        worst_session,
        game,
        sessions,
    })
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
    pub tags: Vec<String>,
    pub has_notes: bool,
}

pub fn recent_sessions(conn: &Connection, limit: i64) -> Result<Vec<SessionRow>, String> {
    list_sessions(conn, None, limit)
}

/// Sessions newest first, optionally of one game.
pub fn list_sessions(conn: &Connection, game_id: Option<i64>, limit: i64) -> Result<Vec<SessionRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.game_id, g.name, g.store, s.started_at, s.ended_at, s.state, s.exe_name,
                    s.avg_fps, s.low_1pct_fps, s.stutter_count, s.capture_status, s.tags, s.notes
             FROM sessions s JOIN games g ON g.id = s.game_id
             WHERE ?2 IS NULL OR s.game_id = ?2
             ORDER BY s.started_at DESC LIMIT ?1",
        )
        .map_err(sql_err("Could not list sessions"))?;
    let rows = stmt
        .query_map(params![limit, game_id], |r| {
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
                tags: r
                    .get::<_, Option<String>>(12)?
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or_default(),
                has_notes: r.get::<_, Option<String>>(13)?.is_some(),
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
    fn session_numbers_are_never_reused() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let index = sync_library(&mut conn, &scan(vec![game("1", "a.exe")])).unwrap();
        let g = index[0].game_id;
        let a = start_session(&conn, g, 0, "a.exe", 1).unwrap();
        let b = start_session(&conn, g, 10, "a.exe", 1).unwrap();
        conn.execute("DELETE FROM sessions WHERE id = ?1", [b]).unwrap();
        let c = start_session(&conn, g, 20, "a.exe", 1).unwrap();
        assert_eq!((a, b, c), (1, 2, 3));

        // An older database: the floor comes from the log once.
        conn.execute("DELETE FROM settings WHERE key = ?1", [LAST_SESSION_ID]).unwrap();
        let log = dir.path().join("sessionscope.log");
        std::fs::write(&log, "x  Game started: G (g.exe, pid 1) session 96\nx  Session 109 deleted\nx  Game ended: G session 41\n").unwrap();
        seed_session_floor(&conn, &[log.clone(), dir.path().join("missing.log")]);
        assert_eq!(start_session(&conn, g, 30, "a.exe", 1).unwrap(), 110);
        std::fs::write(&log, "session 500").unwrap();
        seed_session_floor(&conn, &[log]); // already seeded: unchanged
        assert_eq!(start_session(&conn, g, 40, "a.exe", 1).unwrap(), 111);
    }

    #[test]
    fn restarts_are_read_from_the_log() {
        let log = "2026-12-11 11:30:08  Game started: Vodka (vodka.exe, pid 2636) session 114\n\
2026-12-11 11:30:13    Setup: DLSS Frame Generation 310.9.16\n\
2026-12-11 11:38:04    Vodka now runs as vodka.exe (pid 12928)\n\
2026-12-11 11:40:00  Game started: Some Game (2024) (launcher.exe, pid 5) session 115\n\
2026-12-11 11:40:20    Some Game (2024) now runs as game.exe (pid 6)\n\
2026-12-11 12:49:46  Game ended: Vodka session 114\n\
2026-12-11 12:50:00    Vodka now runs as vodka.exe (pid 1)\n";
        let events = logged_events(log);
        assert_eq!(events.len(), 2);
        assert_eq!((events[0].0, events[0].2, events[0].3.as_str()), (114, "restart", "vodka.exe"));
        assert_eq!((events[1].0, events[1].2, events[1].3.as_str()), (115, "switch", "game.exe"));
        assert_eq!(events[0].1 - events[1].1, -(2 * 60 + 16) * 1000);
        // GTA IV relaunched through its launcher: back to the launcher and
        // then the game again are restarts; the first hand-over is a switch.
        let gta = "2026-12-10 12:02:46  Game started: GTA IV (PlayGTAIV.exe, pid 1) session 81\n\
2026-12-10 12:02:48    GTA IV now runs as GTAIV.exe (pid 2)\n\
2026-12-10 12:04:15    GTA IV now runs as PlayGTAIV.exe (pid 1)\n\
2026-12-10 12:04:39    GTA IV now runs as GTAIV.exe (pid 3)\n";
        let kinds: Vec<&str> = logged_events(gta).iter().map(|e| e.2).collect();
        assert_eq!(kinds, vec!["switch", "restart", "restart"]);
    }

    #[test]
    fn sessions_record_the_games_version_and_steam_build() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let steamapps = dir.path().join("steamapps");
        let install = steamapps.join("common").join("Game 7");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(steamapps.join("appmanifest_7.acf"), "\"AppState\"\n{\n\t\"buildid\"\t\t\"555\"\n}").unwrap();
        let mut g = game("7", "notepad.exe");
        g.install_dir = install;
        let index = sync_library(&mut conn, &scan(vec![g])).unwrap();
        let game_id = index[0].game_id;
        let session = start_session(&conn, game_id, 1_000, "notepad.exe", 1).unwrap();
        let notepad = r"C:\Windows\System32\notepad.exe";
        set_session_version(&conn, session, game_id, Some(notepad));
        // A later process without a version resource keeps what was found.
        set_session_version(&conn, session, game_id, Some(r"C:\nowhere\missing.exe"));
        let info = crate::analysis::session_detail(&conn, session).unwrap().session;
        assert_eq!(info.game_build.as_deref(), Some("555"));
        if std::path::Path::new(notepad).exists() {
            assert!(info.game_version.is_some_and(|v| v.starts_with("10.")));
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
    fn games_added_by_hand_survive_scans_while_their_exe_exists() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let exe = dir.path().join("Emulators").join("citron").join("citron.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"MZ").unwrap();
        assert!(add_manual_game(&conn, &dir.path().join("missing.exe"), "X").is_err());
        assert!(add_manual_game(&conn, &exe, "  ").is_err());
        mark_not_a_game(&conn, &exe).unwrap();
        assert!(is_marked_not_a_game(&conn, &exe));
        let id = add_manual_game(&conn, &exe, "Citron").unwrap();
        assert!(!is_marked_not_a_game(&conn, &exe), "adding it takes back 'not a game'");

        let index = sync_library(&mut conn, &scan(vec![game("1", "a.exe")])).unwrap();
        let manual = index.iter().find(|g| g.game_id == id).expect("kept by the scan");
        assert_eq!(manual.exact_exe.as_deref(), Some(crate::library::normalize_dir(&exe).as_str()));
        assert!(index.iter().find(|g| g.name == "Game 1").unwrap().exact_exe.is_none());

        rename_manual_game(&conn, id, "Citron (Switch)").unwrap();
        let store_game = index.iter().find(|g| g.name == "Game 1").unwrap().game_id;
        assert!(rename_manual_game(&conn, store_game, "Nope").is_err());
        // Same exe again: same game, not a duplicate.
        assert_eq!(add_manual_game(&conn, &exe, "Citron").unwrap(), id);

        std::fs::remove_file(&exe).unwrap();
        let index = sync_library(&mut conn, &scan(vec![game("1", "a.exe")])).unwrap();
        assert!(index.iter().all(|g| g.game_id != id), "exe gone: no longer matched");
    }

    #[test]
    fn guesses_names_from_folders() {
        assert_eq!(guess_game_name(Path::new(r"D:\Games\Hades\x64\Hades.exe")), "Hades");
        assert_eq!(guess_game_name(Path::new(r"D:\Odd\My Game\Binaries\Win64\MyGame-Win64-Shipping.exe")), "My Game");
        assert_eq!(guess_game_name(Path::new(r"D:\Emulators\citron\citron.exe")), "citron");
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
    fn game_detail_totals_and_rankings() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        sync_library(&mut conn, &scan(vec![game("1", "a.exe")])).unwrap();
        let gid: i64 = conn.query_row("SELECT id FROM games", [], |r| r.get(0)).unwrap();
        // (start, length, avg fps, 1% low, stutters)
        let rows = [
            (0, 3_600_000, Some(100.0), Some(80.0), 10),
            (10_000_000, 1_800_000, Some(70.0), Some(40.0), 20),
            (20_000_000, 30_000, Some(200.0), Some(150.0), 0), // too short to rank
            (30_000_000, 600_000, None, None, 0),            // no frame capture
        ];
        for (start, len, fps, low, stutters) in rows {
            conn.execute(
                "INSERT INTO sessions (game_id, started_at, ended_at, state, avg_fps, low_1pct_fps, stutter_count)
                 VALUES (?1, ?2, ?3, 'complete', ?4, ?5, ?6)",
                params![gid, start, start + len, fps, low, stutters],
            )
            .unwrap();
        }
        let d = game_detail(&conn, gid).unwrap();
        assert_eq!(d.game.session_count, 4);
        assert_eq!(d.game.total_ms, 3_600_000 + 1_800_000 + 30_000 + 600_000);
        assert_eq!(d.sessions.len(), 4);
        assert_eq!(d.sessions[0].started_at, 30_000_000, "newest first");
        let weighted = (100.0 * 3_600_000.0 + 70.0 * 1_800_000.0 + 200.0 * 30_000.0) / 5_430_000.0;
        assert!((d.game.avg_fps.unwrap() - weighted).abs() < 1e-9);
        assert_eq!(d.captured_ms, 5_430_000);
        assert!((d.stutters_per_hour.unwrap() - 30.0 * 3_600_000.0 / 5_430_000.0).abs() < 1e-9);
        let id_of = |start: i64| d.sessions.iter().find(|s| s.started_at == start).unwrap().id;
        assert_eq!(d.best_session, Some(id_of(0)), "the 30 s session is not ranked");
        assert_eq!(d.worst_session, Some(id_of(10_000_000)));
        assert_eq!(d.longest_ms, 3_600_000);
        assert_eq!(d.first_played, Some(0));
        // The list view agrees with the page.
        let listed = list_games(&conn).unwrap();
        assert_eq!(listed[0].total_ms, d.game.total_ms);
        assert!((listed[0].avg_fps.unwrap() - weighted).abs() < 1e-9);
    }

    #[test]
    fn settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("t.db")).unwrap();
        set_setting(&conn, LIBRARY_FOLDERS, &vec![r"E:\Non-Steam Games".to_string()]).unwrap();
        assert_eq!(library_folders(&conn), vec![PathBuf::from(r"E:\Non-Steam Games")]);
    }

    #[test]
    fn latency_averages_need_30_gameplay_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(&dir.path().join("t.db")).unwrap();
        let index = sync_library(&mut conn, &scan(vec![game("1", "a.exe")])).unwrap();
        let sid = start_session(&conn, index[0].game_id, 0, "a.exe", 1).unwrap();
        // 40 gameplay seconds with PC latency 30 ms, 10 of them with input 50 ms;
        // 20 menu seconds (loading = 2) with PC latency 90 ms and input 10 ms.
        for t in 0..60i64 {
            let menu = t >= 40;
            conn.execute(
                "INSERT INTO samples (session_id, t_ms, fps, loading, pc_latency_ms, input_latency_ms) VALUES (?1, ?2, 60, ?3, ?4, ?5)",
                params![sid, t * 1000, if menu { 2 } else { 0 }, if menu { 90.0 } else { 30.0 }, if menu { Some(10.0) } else if t < 10 { Some(50.0) } else { None }],
            )
            .unwrap();
        }
        save_latency_summary(&conn, sid).unwrap();
        let (pcl, input): (Option<f64>, Option<f64>) = conn
            .query_row("SELECT avg_pc_latency_ms, avg_input_latency_ms FROM sessions WHERE id = ?1", [sid], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(pcl, Some(30.0), "menu seconds left out");
        assert_eq!(input, None, "10 seconds of mouse input is no average");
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
                cpu_temp_c: Some(50.0 + t as f64 / 100.0),
                ram_used_mb: Some(16000.0),
                gpu: GpuReading { pct: Some(gpu), temp_c: Some(temp), ..Default::default() },
                ..Default::default()
            },
            process: ProcessReading { cpu_pct: Some(10.0), ram_mb: Some(3000.0 + t as f64), read_mb_s: Some(2.0) },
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
            gpu_busy_ms: None,
            stutters: 0,
            loading: false,
            generated: 0,
            pc_latency_ms: Some(30.0),
            input_latency_ms: None,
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
        let (avg_cpu_temp, max_cpu_temp): (f64, f64) = conn
            .query_row("SELECT avg_cpu_temp_c, max_cpu_temp_c FROM sessions WHERE id = ?1", [sid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((avg_cpu_temp, max_cpu_temp), (55.0, 60.0));
    }
}
