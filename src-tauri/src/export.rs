//! CSV / JSON export: one session (summary + every second + frame-time
//! histogram) or every session's summary. The format follows the file's
//! extension.

use std::path::Path;

use rusqlite::types::ValueRef;
use rusqlite::Connection;
use serde_json::{Map, Value};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Csv,
    Json,
}

impl Format {
    pub fn from_path(path: &Path) -> Result<Format, String> {
        match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
            Some("csv") => Ok(Format::Csv),
            Some("json") => Ok(Format::Json),
            _ => Err("Pick a file ending in .csv or .json.".into()),
        }
    }
}

const SESSION_COLUMNS: &str = "
    s.id AS session_id, g.name AS game, g.store,
    datetime(s.started_at / 1000, 'unixepoch', 'localtime') AS started,
    datetime(s.ended_at / 1000, 'unixepoch', 'localtime') AS ended,
    ROUND((COALESCE(s.ended_at, s.started_at) - s.started_at) / 1000.0, 1) AS duration_s,
    s.state, s.exe_name, s.game_version, s.game_build AS steam_build,
    (SELECT group_concat(name || CASE WHEN version = '' THEN '' ELSE ' ' || version END, '; ')
       FROM session_setup WHERE session_id = s.id) AS setup,
    ROUND(s.avg_fps, 2) AS avg_fps, ROUND(s.low_1pct_fps, 2) AS low_1pct_fps,
    ROUND(s.low_01pct_fps, 2) AS low_01pct_fps, ROUND(s.p99_frame_ms, 2) AS p99_frame_ms,
    s.stutter_count, ROUND(COALESCE(s.loading_ms, 0) / 1000.0, 1) AS loading_s,
    s.frames_presented, s.frames_displayed, s.frames_generated,
    s.present_mode, s.present_runtime, s.capture_status,
    s.gpu_name, s.gpu_driver, s.cpu_name,
    ROUND(s.avg_gpu_pct, 1) AS avg_gpu_pct, ROUND(s.avg_gpu_clock_mhz) AS avg_gpu_clock_mhz,
    ROUND(s.max_gpu_temp_c, 1) AS max_gpu_temp_c, ROUND(s.avg_gpu_power_w, 1) AS avg_gpu_power_w,
    ROUND(s.avg_cpu_pct, 1) AS avg_cpu_pct, ROUND(s.avg_cpu_max_core_pct, 1) AS avg_busiest_core_pct,
    ROUND(s.avg_process_cpu_pct, 1) AS avg_game_cpu_pct,
    ROUND(s.avg_cpu_temp_c, 1) AS avg_cpu_temp_c, ROUND(s.max_cpu_temp_c, 1) AS max_cpu_temp_c,
    ROUND(s.avg_cpu_busy_ms, 2) AS avg_cpu_busy_ms, ROUND(s.avg_gpu_time_ms, 2) AS avg_gpu_time_ms, ROUND(s.avg_gpu_busy_ms, 2) AS avg_gpu_busy_ms,
    ROUND(s.avg_pc_latency_ms, 1) AS avg_pc_latency_ms, ROUND(s.avg_input_latency_ms, 1) AS avg_input_latency_ms,
    ROUND(s.max_vram_mb) AS max_vram_mb, ROUND(s.max_ram_mb) AS max_ram_mb,
    ROUND(s.max_process_ram_mb) AS max_game_ram_mb,
    s.tags, s.notes";

/// Rows of a query as column names + JSON values.
fn rows(conn: &Connection, sql: &str, param: Option<i64>) -> Result<(Vec<String>, Vec<Vec<Value>>), String> {
    let mut stmt = conn.prepare(sql).map_err(|e| format!("Could not read the data: {e}"))?;
    let names: Vec<String> = stmt.column_names().map(|s| s.to_string()).collect();
    let n = names.len();
    let map = |r: &rusqlite::Row| {
        (0..n)
            .map(|i| {
                Ok(match r.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(v) => Value::from(v),
                    ValueRef::Real(v) => serde_json::Number::from_f64(v).map(Value::Number).unwrap_or(Value::Null),
                    ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
                    ValueRef::Blob(_) => Value::Null,
                })
            })
            .collect::<rusqlite::Result<Vec<Value>>>()
    };
    let out = match param {
        Some(p) => stmt.query_map([p], map),
        None => stmt.query_map([], map),
    }
    .map_err(|e| format!("Could not read the data: {e}"))?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(|e| format!("Could not read the data: {e}"))?;
    Ok((names, out))
}

fn csv_field(v: &Value) -> String {
    let s = match v {
        Value::Null => return String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

fn to_csv(names: &[String], rows: &[Vec<Value>]) -> String {
    let mut out = names.join(",");
    out.push_str("\r\n");
    for row in rows {
        out.push_str(&row.iter().map(csv_field).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

fn to_objects(names: &[String], rows: Vec<Vec<Value>>) -> Vec<Value> {
    rows.into_iter()
        .map(|row| Value::Object(names.iter().cloned().zip(row).collect::<Map<String, Value>>()))
        .collect()
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    // A BOM lets Excel read names with accents correctly.
    let bom = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")) { "\u{feff}" } else { "" };
    std::fs::write(path, format!("{bom}{text}")).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

const SAMPLES_SQL: &str = "
    SELECT ROUND(t_ms / 1000.0, 1) AS t_s, ROUND(fps, 2) AS fps, ROUND(displayed_fps, 2) AS displayed_fps, ROUND(frame_p50_ms, 2) AS frame_p50_ms, ROUND(frame_p99_ms, 2) AS frame_p99_ms, ROUND(frame_max_ms, 2) AS frame_max_ms,
           frames, stutters, COALESCE(loading, 0) AS loading, ROUND(cpu_busy_ms, 2) AS cpu_busy_ms, ROUND(gpu_time_ms, 2) AS gpu_time_ms, ROUND(gpu_busy_ms, 2) AS gpu_busy_ms,
           ROUND(cpu_pct, 1) AS cpu_pct, ROUND(cpu_max_core_pct, 1) AS cpu_max_core_pct, ROUND(process_cpu_pct, 1) AS process_cpu_pct, ROUND(gpu_pct, 1) AS gpu_pct, ROUND(gpu_clock_mhz) AS gpu_clock_mhz, ROUND(gpu_mem_clock_mhz) AS gpu_mem_clock_mhz,
           ROUND(gpu_temp_c, 1) AS gpu_temp_c, ROUND(gpu_power_w, 1) AS gpu_power_w, ROUND(gpu_fan_pct, 1) AS gpu_fan_pct, gpu_throttle, ROUND(vram_used_mb) AS vram_used_mb, ROUND(ram_used_mb) AS ram_used_mb, ROUND(process_ram_mb) AS process_ram_mb, ROUND(cpu_temp_c, 1) AS cpu_temp_c, ROUND(process_read_mbps, 1) AS process_read_mb_s,
           ROUND(pc_latency_ms, 1) AS pc_latency_ms, ROUND(input_latency_ms, 1) AS input_latency_ms
    FROM samples WHERE session_id = ?1 ORDER BY t_ms";

/// One session. CSV: one row per second. JSON: summary, seconds and the
/// frame-time histogram.
pub fn session(conn: &Connection, session_id: i64, path: &Path) -> Result<usize, String> {
    let format = Format::from_path(path)?;
    let (s_names, mut s_rows) = rows(
        conn,
        &format!("SELECT {SESSION_COLUMNS} FROM sessions s JOIN games g ON g.id = s.game_id WHERE s.id = ?1"),
        Some(session_id),
    )?;
    let summary = s_rows.pop().ok_or("That session no longer exists.")?;
    let (names, samples) = rows(conn, SAMPLES_SQL, Some(session_id))?;
    let count = samples.len();
    match format {
        Format::Csv => write(path, &to_csv(&names, &samples))?,
        Format::Json => {
            let histogram = crate::analysis::session_detail(conn, session_id)
                .ok()
                .and_then(|d| serde_json::to_value(d.histogram).ok())
                .unwrap_or(Value::Null);
            let mut summary = to_objects(&s_names, vec![summary]).pop().unwrap_or(Value::Null);
            if let Value::Object(m) = &mut summary {
                if let Some(Value::String(tags)) = m.get("tags").cloned() {
                    m.insert("tags".into(), serde_json::from_str(&tags).unwrap_or(Value::Null));
                }
            }
            let doc = serde_json::json!({
                "exportedBy": "SessionScope",
                "session": summary,
                "seconds": to_objects(&names, samples),
                "frameTimeHistogram": histogram,
            });
            write(path, &serde_json::to_string_pretty(&doc).unwrap_or_default())?;
        }
    }
    Ok(count)
}

/// Every session's summary, newest first.
pub fn all_sessions(conn: &Connection, path: &Path) -> Result<usize, String> {
    let format = Format::from_path(path)?;
    let (names, data) = rows(
        conn,
        &format!("SELECT {SESSION_COLUMNS} FROM sessions s JOIN games g ON g.id = s.game_id ORDER BY s.started_at DESC"),
        None,
    )?;
    let count = data.len();
    match format {
        Format::Csv => write(path, &to_csv(&names, &data))?,
        Format::Json => write(
            path,
            &serde_json::to_string_pretty(&serde_json::json!({
                "exportedBy": "SessionScope",
                "sessions": to_objects(&names, data),
            }))
            .unwrap_or_default(),
        )?,
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_only_when_needed() {
        assert_eq!(csv_field(&Value::from("plain")), "plain");
        assert_eq!(csv_field(&Value::from("a, b")), "\"a, b\"");
        assert_eq!(csv_field(&Value::from("say \"hi\"\nok")), "\"say \"\"hi\"\"\nok\"");
        assert_eq!(csv_field(&Value::Null), "");
        assert_eq!(csv_field(&Value::from(1.5)), "1.5");
    }

    #[test]
    fn format_follows_the_extension() {
        assert_eq!(Format::from_path(Path::new("a.CSV")).unwrap(), Format::Csv);
        assert_eq!(Format::from_path(Path::new("a.json")).unwrap(), Format::Json);
        assert!(Format::from_path(Path::new("a.txt")).is_err());
    }

    #[test]
    fn exports_every_session_column_from_a_real_schema() {
        let dir = std::env::temp_dir().join(format!("ss-exp-{}", std::process::id()));
        // A process id can repeat: never reuse an earlier run's database.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::db::open(&dir.join("t.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO games (id, store, store_id, name, created_at) VALUES (1, 'steam', '1', 'Game, The', 0);
             INSERT INTO sessions (id, game_id, started_at, ended_at, state, avg_fps, notes, tags)
               VALUES (1, 1, 1000000, 1060000, 'complete', 60.123, 'line one\nline two', '[\"a\"]');
             INSERT INTO samples (session_id, t_ms, fps) VALUES (1, 0, 59.5), (1, 1000, 60.5);",
        )
        .unwrap();
        let csv = dir.join("s.csv");
        assert_eq!(session(&conn, 1, &csv).unwrap(), 2);
        let text = std::fs::read_to_string(&csv).unwrap();
        assert!(text.trim_start_matches('\u{feff}').starts_with("t_s,fps,"));
        assert_eq!(text.lines().count(), 3);
        let json = dir.join("s.json");
        session(&conn, 1, &json).unwrap();
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
        assert_eq!(doc["session"]["game"], "Game, The");
        assert_eq!(doc["session"]["duration_s"], 60.0);
        assert_eq!(doc["session"]["tags"][0], "a");
        assert_eq!(doc["seconds"].as_array().unwrap().len(), 2);
        let all = dir.join("all.csv");
        assert_eq!(all_sessions(&conn, &all).unwrap(), 1);
        assert!(std::fs::read_to_string(&all).unwrap().contains("\"Game, The\""));
        assert!(session(&conn, 9, &csv).is_err());
    }
}
