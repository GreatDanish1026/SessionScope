//! DXVK for one game (experimental, Windows): Direct3D 9 / 11 run on Vulkan
//! by DLLs next to the game's exe. It can lift the slow moments of old games
//! that wait on one CPU thread in the driver; where the graphics card is
//! already the limit it only costs speed. So it is offered as an experiment
//! (see experiments.rs), with a hint from the game's own recorded play.
//!
//! Safety: DXVK only goes into a folder where nothing has to be replaced
//! (files are created, never overwritten), what was added is recorded with
//! its hash, and only those exact files are ever removed.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Name of the recorded state and of the experiment.
pub const DXVK: &str = "DXVK";
pub const VERSION: &str = "3.2.1";

/// Exclusive fullscreen like the game's own: without it Windows composes the
/// picture, which held frames back in tests.
const CONF: &str = "# Written by SessionScope for its DXVK experiment.\ndxvk.allowFse = True\n";
const CONF_FILE: &str = "dxvk.conf";

/// Play needed before a hint says anything.
const HINT_SECONDS: usize = 600;
/// Largest exe searched for the Direct3D versions it uses.
const MAX_EXE_BYTES: u64 = 300 << 20;

// ------------------------------------------------------------------ the game

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Api {
    D3d9,
    D3d11,
}

impl Api {
    fn files(self) -> &'static [&'static str] {
        match self {
            Api::D3d9 => &["d3d9.dll"],
            Api::D3d11 => &["d3d11.dll", "dxgi.dll"],
        }
    }
    fn label(self) -> &'static str {
        match self {
            Api::D3d9 => "DirectX 9",
            Api::D3d11 => "DirectX 11",
        }
    }
}

/// What the exe file says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ExeFacts {
    pub x64: bool,
    /// A 32-bit exe that may use 4 GB instead of 2.
    pub large_address: bool,
    pub names_d3d11: bool,
    pub names_d3d12: bool,
}

fn contains_name(bytes: &[u8], name: &str) -> bool {
    let ascii = name.as_bytes();
    let wide: Vec<u8> = ascii.iter().flat_map(|b| [*b, 0]).collect();
    let first = ascii[0].to_ascii_lowercase();
    let is = |at: usize, needle: &[u8]| {
        bytes
            .get(at..at + needle.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(needle))
    };
    (0..bytes.len()).any(|at| bytes[at].to_ascii_lowercase() == first && (is(at, ascii) || is(at, &wide)))
}

pub fn exe_facts(bytes: &[u8]) -> Option<ExeFacts> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let pe = u32::from_le_bytes(bytes.get(60..64)?.try_into().ok()?) as usize;
    if bytes.get(..2)? != b"MZ" || bytes.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let x64 = match u16_at(pe + 4)? {
        0x8664 => true,
        0x014c => false,
        _ => return None,
    };
    Some(ExeFacts {
        x64,
        large_address: u16_at(pe + 22)? & 0x20 != 0,
        names_d3d11: contains_name(bytes, "d3d11.dll"),
        names_d3d12: contains_name(bytes, "d3d12.dll"),
    })
}

/// The Direct3D version the game draws with, when it is clear. `runtime` is
/// what the last session's frames came through (PresentMon). A game that
/// also knows Direct3D 12 could be using either: left out.
pub fn api(runtime: &str, exe: &ExeFacts) -> Option<Api> {
    match runtime {
        "D3D9" => Some(Api::D3d9),
        "DXGI" if exe.names_d3d11 && !exe.names_d3d12 => Some(Api::D3d11),
        _ => None,
    }
}

type FactsCache = HashMap<PathBuf, (Option<SystemTime>, Option<ExeFacts>, Option<&'static str>)>;

/// Exe facts and anti-cheat of a game, remembered until the exe changes.
fn facts(exe: &Path, install_dir: &Path) -> (Option<ExeFacts>, Option<&'static str>) {
    static CACHE: OnceLock<Mutex<FactsCache>> = OnceLock::new();
    let meta = std::fs::metadata(exe).ok();
    let modified = meta.as_ref().and_then(|m| m.modified().ok());
    let cache = CACHE.get_or_init(Default::default);
    if let Some((at, f, a)) = cache.lock().ok().and_then(|c| c.get(exe).copied()) {
        if at == modified {
            return (f, a);
        }
    }
    let read = meta
        .filter(|m| m.len() <= MAX_EXE_BYTES)
        .and_then(|_| std::fs::read(exe).ok())
        .and_then(|b| exe_facts(&b));
    let anti_cheat = crate::ingame::anti_cheat_in_dir(install_dir);
    if let Ok(mut c) = cache.lock() {
        c.insert(exe.to_path_buf(), (modified, read, anti_cheat));
    }
    (read, anti_cheat)
}

/// Why DXVK must stay out of this folder: a file it needs is already there,
/// or ReShade is (it hooks Vulkan too, and crashed DXVK in GTA IV).
fn folder_conflict(dir: &Path, api: Api) -> Option<String> {
    for name in api.files() {
        let path = dir.join(name);
        if path.symlink_metadata().is_ok() {
            let info = crate::version::file_info(&path);
            let what = info
                .and_then(|i| i.product_name.or(i.description))
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty());
            return Some(match what {
                Some(p) if p.to_lowercase().contains("dxvk") => {
                    "This game already has DXVK, not added by SessionScope.".to_string()
                }
                Some(p) => format!("{name} in the game's folder belongs to a mod ({p}), and DXVK needs that place."),
                None => format!("The game's folder already has its own {name}, and DXVK needs that place."),
            });
        }
    }
    if dir.join(CONF_FILE).symlink_metadata().is_ok() {
        return Some("The game's folder already has a dxvk.conf, not written by SessionScope.".into());
    }
    let reshade = std::fs::read_dir(dir).ok()?.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        n == "reshade.ini" || n == "reshade.asi" || n.ends_with(".addon32") || n.ends_with(".addon64")
    });
    reshade.then(|| "ReShade is set up for this game, and the two can crash together.".to_string())
}

/// ReShade's Vulkan layer loads into the programs in its own list.
fn listed_in_reshade(list: &str, exe: &Path) -> bool {
    let exe = exe.to_string_lossy().to_lowercase();
    list.lines()
        .filter_map(|l| l.trim().strip_prefix("Apps="))
        .flat_map(|l| l.split(','))
        .any(|p| p.trim().to_lowercase() == exe)
}

fn reshade_vulkan(exe: &Path) -> bool {
    std::env::var_os("ProgramData")
        .and_then(|d| std::fs::read(Path::new(&d).join("ReShade").join("ReShadeApps.ini")).ok())
        .is_some_and(|b| listed_in_reshade(&String::from_utf8_lossy(&b), exe))
}

struct Game {
    exe: PathBuf,
    dir: PathBuf,
    facts: ExeFacts,
    api: Api,
    anti_cheat: Option<&'static str>,
}

/// The exe DXVK would be added to, the game's folder and how its frames came
/// through in the last session without DXVK.
fn last_run(conn: &Connection, game_id: i64) -> Option<(PathBuf, PathBuf, String)> {
    let install_dir: Option<String> = conn
        .query_row("SELECT install_dir FROM games WHERE id = ?1", [game_id], |r| r.get(0))
        .ok()?;
    let (exe, runtime): (String, String) = conn
        .query_row(
            "SELECT e.exe_path, s.present_runtime FROM sessions s
             JOIN game_executables e ON e.game_id = s.game_id AND e.exe_name = s.exe_name COLLATE NOCASE
             WHERE s.game_id = ?1 AND s.present_runtime IS NOT NULL AND e.exe_path IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM session_system y WHERE y.session_id = s.id AND y.name = ?2 AND y.value = 'on')
             ORDER BY s.started_at DESC LIMIT 1",
            params![game_id, DXVK],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()??;
    let exe = PathBuf::from(exe);
    let root = install_dir
        .map(PathBuf::from)
        .or_else(|| Some(exe.parent()?.to_path_buf()))?;
    matches!(runtime.as_str(), "D3D9" | "DXGI").then_some((exe, root, runtime))
}

/// What `warm` has to read, found with a short look at the database.
pub fn to_read(conn: &Connection, game_id: i64) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(windows) || is_on(conn, game_id) {
        return None;
    }
    last_run(conn, game_id).map(|(exe, root, _)| (exe, root))
}

/// Reads the game's exe and folder ahead of `offer` / `set`, without the
/// database: a large exe takes a moment, and recording must not wait for it.
pub fn warm(paths: Option<(PathBuf, PathBuf)>) {
    if let Some((exe, root)) = paths {
        facts(&exe, &root);
    }
}

fn find_game(conn: &Connection, game_id: i64) -> Option<Game> {
    let (exe, root, runtime) = last_run(conn, game_id)?;
    let dir = exe.parent()?.to_path_buf();
    let (facts, anti_cheat) = facts(&exe, &root);
    let facts = facts?;
    let api = api(&runtime, &facts)?;
    Some(Game {
        exe,
        dir,
        facts,
        api,
        anti_cheat,
    })
}

fn blocked(game: &Game) -> Option<String> {
    if let Some(a) = game.anti_cheat {
        return Some(format!(
            "This game uses {a}: files added to its folder can get your account banned."
        ));
    }
    if !game.facts.x64 && !game.facts.large_address {
        return Some(
            "This is a 32-bit game that can only use 2 GB of memory. DXVK needs more of it than DirectX, so the game would likely crash.".into(),
        );
    }
    if let Some(c) = folder_conflict(&game.dir, game.api) {
        return Some(c);
    }
    reshade_vulkan(&game.exe)
        .then(|| "ReShade is set up for this game through Vulkan, and the two can crash together.".into())
}

// ------------------------------------------------------------------ the hint

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Hint {
    /// try | unclear | no
    pub level: String,
    pub text: String,
}

/// A second of play: its frame rate and the share of it the GPU worked.
#[derive(Debug, Clone, Copy)]
pub struct Play {
    pub fps: f64,
    pub gpu: Option<f64>,
    /// The frame-rate ceiling of its session, if it had one.
    pub cap: Option<f64>,
}

/// Would DXVK help? Judged by the slowest tenth of play, not the average:
/// that is where a CPU-limited game drops, and a frame cap hides the rest.
pub fn hint(play: &[Play]) -> Hint {
    let say = |level: &str, text: String| Hint {
        level: level.into(),
        text,
    };
    if play.len() < HINT_SECONDS {
        let left = (HINT_SECONDS - play.len()).div_ceil(60);
        return say(
            "unclear",
            format!("Play about {left} more minutes and SessionScope can tell whether it is likely to help."),
        );
    }
    let below = play.iter().filter(|p| p.cap.is_none_or(|c| p.fps < c * 0.97)).count();
    if below * 100 < play.len() {
        return say(
            "no",
            "Not needed: this game already holds its frame-rate limit nearly all the time.".into(),
        );
    }
    let mut slow: Vec<Play> = play.to_vec();
    slow.sort_by(|a, b| a.fps.total_cmp(&b.fps));
    slow.truncate(play.len() / 10);
    let fps = slow.iter().map(|p| p.fps).sum::<f64>() / slow.len() as f64;
    let known: Vec<f64> = slow.iter().filter_map(|p| p.gpu).collect();
    if known.len() * 2 < slow.len() {
        return say(
            "unclear",
            "Hard to say: the graphics card's load is missing from most of your sessions.".into(),
        );
    }
    let gpu = 100.0 * known.iter().sum::<f64>() / known.len() as f64;
    let seen = format!("In the slowest tenth of your play ({fps:.0} fps) the graphics card was {gpu:.0} % busy");
    if gpu >= 90.0 {
        say(
            "no",
            format!("Unlikely to help. {seen}: it is the limit, and DXVK gives it more work."),
        )
    } else if gpu <= 80.0 {
        say(
            "try",
            format!(
                "Worth a try. {seen}, so something else holds the game back. DXVK can help when that is the processor."
            ),
        )
    } else {
        say("unclear", format!("Could go either way. {seen}."))
    }
}

/// The newest sessions' play without DXVK, loading and menus left out.
fn recent_play(conn: &Connection, game_id: i64) -> Vec<Play> {
    let ids: Vec<i64> = conn
        .prepare(
            "SELECT s.id FROM sessions s WHERE s.game_id = ?1 AND s.ended_at IS NOT NULL
               AND COALESCE(s.capture_status, '') != 'incomplete'
               AND NOT EXISTS (SELECT 1 FROM session_system y WHERE y.session_id = s.id AND y.name = ?2 AND y.value = 'on')
             ORDER BY s.started_at DESC LIMIT 10",
        )
        .and_then(|mut q| q.query_map(params![game_id, DXVK], |r| r.get(0))?.collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for id in ids {
        let rows: Vec<(f64, Option<f64>, Option<f64>)> = conn
            .prepare(
                "SELECT fps, gpu_busy_ms, gpu_pct FROM samples
                 WHERE session_id = ?1 AND fps >= 5 AND COALESCE(loading, 0) = 0",
            )
            .and_then(|mut q| q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
            .unwrap_or_default();
        let cap = crate::analysis::find_cap(rows.iter().map(|r| r.0));
        out.extend(rows.iter().map(|(fps, busy, pct)| Play {
            fps: *fps,
            gpu: busy.map(|b| (b * fps / 1000.0).min(1.0)).or(pct.map(|p| p / 100.0)),
            cap,
        }));
    }
    out
}

// ------------------------------------------------------------------ install and undo

static SOURCE: OnceLock<PathBuf> = OnceLock::new();

/// Remembers where the bundled DXVK files are.
pub fn init(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Ok(dir) = app.path().resource_dir() {
        let _ = SOURCE.set(dir.join("resources").join("dxvk"));
    }
}

fn source() -> Option<PathBuf> {
    let mut list: Vec<PathBuf> = SOURCE.get().cloned().into_iter().collect();
    #[cfg(debug_assertions)]
    list.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources").join("dxvk"));
    list.into_iter().find(|p| p.is_dir())
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

struct Installed {
    dir: PathBuf,
    exe: String,
    installed_at: i64,
    /// (file name, SHA-256)
    files: Vec<(String, String)>,
}

fn installed(conn: &Connection, game_id: i64) -> Option<Installed> {
    let (dir, exe, installed_at, files): (String, String, i64, String) = conn
        .query_row(
            "SELECT dir, exe_name, installed_at, files FROM dxvk_installs WHERE game_id = ?1",
            [game_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok()?;
    Some(Installed {
        dir: dir.into(),
        exe,
        installed_at,
        files: serde_json::from_str(&files).ok()?,
    })
}

/// Creates the files; takes back what it created when one of them fails.
fn create_all(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    let mut made: Vec<PathBuf> = Vec::new();
    for (name, bytes) in files {
        let path = dir.join(name);
        // create_new: fails if anything is there, so nothing is ever overwritten.
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut f| {
                made.push(path.clone());
                f.write_all(bytes)?;
                f.sync_all()
            });
        if let Err(e) = result {
            for p in &made {
                let _ = std::fs::remove_file(p);
            }
            return Err(format!(
                "Could not add {name} to the game's folder: {e}. Nothing was changed."
            ));
        }
    }
    Ok(())
}

fn install(conn: &Connection, game_id: i64, exe: &Path, api: Api, x64: bool, source: &Path) -> Result<(), String> {
    let dir = exe.parent().ok_or("The game's folder is unknown.")?;
    let from = source.join(if x64 { "x64" } else { "x32" });
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for name in api.files() {
        let bytes = std::fs::read(from.join(name))
            .map_err(|e| format!("SessionScope's copy of DXVK is missing ({name}): {e}"))?;
        files.push((name.to_string(), bytes));
    }
    files.push((CONF_FILE.to_string(), CONF.as_bytes().to_vec()));
    let record: Vec<(String, String)> = files.iter().map(|(n, b)| (n.clone(), sha(b))).collect();
    // Recorded first: if the app stops halfway, the files can still be undone.
    conn.execute(
        "INSERT INTO dxvk_installs (game_id, dir, exe_name, version, installed_at, files) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            game_id,
            dir.to_string_lossy(),
            exe.file_name().unwrap_or_default().to_string_lossy(),
            VERSION,
            crate::games::now_ms(),
            serde_json::to_string(&record).map_err(|e| e.to_string())?
        ],
    )
    .map_err(|e| format!("Could not record the change, so nothing was changed: {e}"))?;
    create_all(dir, &files).inspect_err(|_| {
        let _ = conn.execute("DELETE FROM dxvk_installs WHERE game_id = ?1", [game_id]);
    })
}

/// Removes exactly the files that were added. One that has changed since is
/// someone else's now (another mod, a game update) and stays.
fn uninstall(conn: &Connection, game_id: i64) -> Result<(), String> {
    let Some(i) = installed(conn, game_id) else {
        return Ok(());
    };
    if !i.dir.is_dir() && i.dir.ancestors().last().is_some_and(|root| !root.exists()) {
        return Err(format!("The game's drive isn't connected ({}).", i.dir.display()));
    }
    for (name, hash) in &i.files {
        let path = i.dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) if sha(&bytes) == *hash => std::fs::remove_file(&path).map_err(|e| {
                format!("Could not remove {name} from the game's folder: {e}. Close the game and try again.")
            })?,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Could not read {name} in the game's folder: {e}")),
        }
    }
    // DXVK's own logs from these runs.
    let stem = Path::new(&i.exe)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    for (name, _) in i.files.iter().filter(|(n, _)| n.ends_with(".dll")) {
        let log = i.dir.join(format!("{stem}_{}.log", name.trim_end_matches(".dll")));
        let ours = std::fs::metadata(&log)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .is_some_and(|t| t.as_millis() as i64 >= i.installed_at);
        if ours {
            let _ = std::fs::remove_file(log);
        }
    }
    conn.execute("DELETE FROM dxvk_installs WHERE game_id = ?1", [game_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// on: added by SessionScope and still all there.
pub fn is_on(conn: &Connection, game_id: i64) -> bool {
    installed(conn, game_id).is_some_and(|i| {
        i.files
            .iter()
            .filter(|(n, _)| n.ends_with(".dll"))
            .all(|(n, hash)| std::fs::read(i.dir.join(n)).is_ok_and(|b| sha(&b) == *hash))
    })
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// The state recorded with a session: only for games DXVK was tried in.
pub fn session_state(conn: &Connection, game_id: i64) -> Option<(String, String)> {
    let tried = installed(conn, game_id).is_some()
        || conn
            .query_row(
                "SELECT 1 FROM experiments WHERE game_id = ?1 AND name = ?2 LIMIT 1",
                params![game_id, DXVK],
                |_| Ok(()),
            )
            .is_ok();
    tried.then(|| (DXVK.to_string(), on_off(is_on(conn, game_id)).to_string()))
}

/// What to tell the player while DXVK is being tried: its files are gone, or
/// the last session with it was over so soon that the game may have crashed.
pub fn trouble(conn: &Connection, game_id: i64, since: i64) -> Option<String> {
    if !is_on(conn, game_id) {
        return Some("DXVK's files are no longer all in the game's folder (a game update, a mod or antivirus software may have changed them). Undo it, then try again if you like.".into());
    }
    let ms: i64 = conn
        .query_row(
            "SELECT s.ended_at - s.started_at FROM sessions s
             JOIN session_system y ON y.session_id = s.id AND y.name = ?2 AND y.value = 'on'
             WHERE s.game_id = ?1 AND s.started_at >= ?3 AND s.ended_at IS NOT NULL
             ORDER BY s.started_at DESC LIMIT 1",
            params![game_id, DXVK, since],
            |r| r.get(0),
        )
        .ok()?;
    (ms < 120_000).then(|| {
        "The last session with DXVK ended within two minutes. If the game crashed or didn't start, undo it.".into()
    })
}

/// Turns DXVK on or off for a game that isn't running.
pub fn set(conn: &Connection, game_id: i64, on: bool) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("DXVK can only be added on Windows: Proton already uses it.".into());
    }
    let running = |exe: &str| crate::procs::snapshot().iter().any(|p| p.exe.eq_ignore_ascii_case(exe));
    if let Some(i) = installed(conn, game_id) {
        if on && is_on(conn, game_id) {
            return Ok(());
        }
        if running(&i.exe) {
            return Err("Close the game first.".into());
        }
        uninstall(conn, game_id)?;
    }
    if !on {
        return Ok(());
    }
    let game = find_game(conn, game_id).ok_or("SessionScope can't tell which DirectX version this game uses.")?;
    if let Some(why) = blocked(&game) {
        return Err(why);
    }
    if running(&game.exe.file_name().unwrap_or_default().to_string_lossy()) {
        return Err("Close the game first.".into());
    }
    let source = source().ok_or("SessionScope's copy of DXVK is missing. Reinstall SessionScope.")?;
    install(conn, game_id, &game.exe, game.api, game.facts.x64, &source)
}

/// What the game's page offers: current state, why it can't be used, a hint.
pub struct Offer {
    pub on: bool,
    pub api: Option<&'static str>,
    pub blocked: Option<String>,
    pub hint: Option<Hint>,
}

pub fn offer(conn: &Connection, game_id: i64) -> Option<Offer> {
    if !cfg!(windows) {
        return None;
    }
    if is_on(conn, game_id) {
        return Some(Offer {
            on: true,
            api: None,
            blocked: None,
            hint: None,
        });
    }
    let game = find_game(conn, game_id)?;
    let blocked = blocked(&game);
    let hint = blocked.is_none().then(|| hint(&recent_play(conn, game_id)));
    Some(Offer {
        on: false,
        api: Some(game.api.label()),
        blocked,
        hint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe(machine: u16, flags: u16, text: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 256];
        b[..2].copy_from_slice(b"MZ");
        b[60] = 128;
        b[128..132].copy_from_slice(b"PE\0\0");
        b[132..134].copy_from_slice(&machine.to_le_bytes());
        b[150..152].copy_from_slice(&flags.to_le_bytes());
        b.extend_from_slice(text);
        b
    }

    #[test]
    fn exe_facts_are_read() {
        let f = exe_facts(&exe(0x014c, 0x0102, b"..D3D9.dll..")).unwrap();
        assert_eq!(f, ExeFacts::default());
        let f = exe_facts(&exe(0x014c, 0x0122, b"d\x003\x00d\x001\x001\x00.\x00d\x00l\x00l\x00")).unwrap();
        assert!(!f.x64 && f.large_address && f.names_d3d11 && !f.names_d3d12);
        assert!(exe_facts(&exe(0x8664, 0x22, b"D3D12.dll")).unwrap().names_d3d12);
        assert_eq!(exe_facts(b"MZ"), None);
        assert_eq!(exe_facts(&exe(0xaa64, 0, b"")), None);
    }

    #[test]
    fn only_a_clear_direct3d_version_counts() {
        let d11 = ExeFacts {
            names_d3d11: true,
            ..Default::default()
        };
        let both = ExeFacts {
            names_d3d12: true,
            ..d11
        };
        assert_eq!(api("D3D9", &both), Some(Api::D3d9));
        assert_eq!(api("DXGI", &d11), Some(Api::D3d11));
        assert_eq!(api("DXGI", &both), None);
        assert_eq!(api("Other", &d11), None);
    }

    /// `slow` seconds at 80 fps with the GPU this busy, the rest at the cap.
    fn play(total: usize, slow: usize, gpu: f64) -> Vec<Play> {
        (0..total)
            .map(|i| {
                if i < slow {
                    Play {
                        fps: 80.0,
                        gpu: Some(gpu),
                        cap: Some(157.0),
                    }
                } else {
                    Play {
                        fps: 157.0,
                        gpu: Some(0.7),
                        cap: Some(157.0),
                    }
                }
            })
            .collect()
    }

    #[test]
    fn the_hint_follows_the_slowest_play() {
        assert_eq!(hint(&play(1000, 150, 0.45)).level, "try");
        assert_eq!(hint(&play(1000, 150, 0.97)).level, "no");
        assert_eq!(hint(&play(1000, 150, 0.85)).level, "unclear");
        let held = hint(&play(1000, 5, 0.45));
        assert!(held.level == "no" && held.text.contains("already holds"), "{held:?}");
        let short = hint(&play(300, 100, 0.45));
        assert!(
            short.level == "unclear" && short.text.contains("5 more minutes"),
            "{short:?}"
        );
        let blind: Vec<Play> = play(1000, 150, 0.4)
            .into_iter()
            .map(|p| Play { gpu: None, ..p })
            .collect();
        assert_eq!(hint(&blind).level, "unclear");
    }

    #[test]
    fn reshade_list_is_matched_by_whole_path() {
        let list = "Apps=C:\\Games\\A\\a.exe,E:\\B\\Game.exe\n";
        assert!(listed_in_reshade(list, Path::new("e:\\b\\game.exe")));
        assert!(!listed_in_reshade(list, Path::new("e:\\b\\other.exe")));
    }

    struct Setup {
        _tmp: tempfile::TempDir,
        conn: Connection,
        game: PathBuf,
        source: PathBuf,
    }

    fn setup() -> Setup {
        let tmp = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&tmp.path().join("t.db")).unwrap();
        conn.execute(
            "INSERT INTO games (id, name, store, created_at) VALUES (1, 'Old Game', 'manual', 0)",
            [],
        )
        .unwrap();
        let game = tmp.path().join("game");
        let source = tmp.path().join("dxvk");
        std::fs::create_dir_all(&game).unwrap();
        for arch in ["x32", "x64"] {
            std::fs::create_dir_all(source.join(arch)).unwrap();
            for f in ["d3d9.dll", "d3d11.dll", "dxgi.dll"] {
                std::fs::write(source.join(arch).join(f), format!("{arch} {f}")).unwrap();
            }
        }
        std::fs::write(game.join("game.exe"), "exe").unwrap();
        Setup {
            _tmp: tmp,
            conn,
            game,
            source,
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn install_and_undo_leave_the_folder_as_it_was() {
        let s = setup();
        let exe = s.game.join("game.exe");
        assert_eq!(session_state(&s.conn, 1), None);
        install(&s.conn, 1, &exe, Api::D3d11, false, &s.source).unwrap();
        assert_eq!(names(&s.game), ["d3d11.dll", "dxgi.dll", "dxvk.conf", "game.exe"]);
        assert_eq!(
            std::fs::read_to_string(s.game.join("d3d11.dll")).unwrap(),
            "x32 d3d11.dll"
        );
        assert_eq!(session_state(&s.conn, 1), Some(("DXVK".into(), "on".into())));
        std::fs::write(s.game.join("game_d3d11.log"), "info").unwrap();
        std::fs::write(s.game.join("save.log"), "mine").unwrap();
        uninstall(&s.conn, 1).unwrap();
        assert_eq!(names(&s.game), ["game.exe", "save.log"]);
        assert!(installed(&s.conn, 1).is_none());
        uninstall(&s.conn, 1).unwrap();
    }

    #[test]
    fn nothing_is_overwritten_and_a_failure_changes_nothing() {
        let s = setup();
        std::fs::write(s.game.join("dxgi.dll"), "a mod").unwrap();
        let e = install(&s.conn, 1, &s.game.join("game.exe"), Api::D3d11, true, &s.source).unwrap_err();
        assert!(e.contains("Nothing was changed"), "{e}");
        assert_eq!(names(&s.game), ["dxgi.dll", "game.exe"]);
        assert_eq!(std::fs::read_to_string(s.game.join("dxgi.dll")).unwrap(), "a mod");
        assert!(installed(&s.conn, 1).is_none());
    }

    #[test]
    fn a_file_changed_since_is_left_alone() {
        let s = setup();
        install(&s.conn, 1, &s.game.join("game.exe"), Api::D3d9, false, &s.source).unwrap();
        std::fs::write(s.game.join("d3d9.dll"), "now a mod").unwrap();
        assert!(!is_on(&s.conn, 1));
        uninstall(&s.conn, 1).unwrap();
        assert_eq!(names(&s.game), ["d3d9.dll", "game.exe"]);
    }

    #[test]
    fn folders_with_mods_are_refused() {
        let s = setup();
        assert_eq!(folder_conflict(&s.game, Api::D3d9), None);
        std::fs::write(s.game.join("ReShade.ini"), "").unwrap();
        assert!(folder_conflict(&s.game, Api::D3d9).unwrap().contains("ReShade"));
        std::fs::remove_file(s.game.join("ReShade.ini")).unwrap();
        std::fs::write(s.game.join("d3d9.dll"), "x").unwrap();
        assert!(folder_conflict(&s.game, Api::D3d9).unwrap().contains("d3d9.dll"));
        // A Direct3D 11 game doesn't use that place.
        assert_eq!(folder_conflict(&s.game, Api::D3d11), None);
    }

    #[test]
    fn two_gigabyte_games_and_anti_cheat_are_refused() {
        let s = setup();
        let game = |large_address, anti_cheat| Game {
            exe: s.game.join("game.exe"),
            dir: s.game.clone(),
            facts: ExeFacts {
                large_address,
                ..Default::default()
            },
            api: Api::D3d9,
            anti_cheat,
        };
        assert!(blocked(&game(false, None)).unwrap().contains("2 GB"));
        assert!(blocked(&game(true, Some("BattlEye"))).unwrap().contains("BattlEye"));
        assert_eq!(blocked(&game(true, None)), None);
    }

    #[test]
    fn a_short_session_or_missing_files_are_told() {
        let s = setup();
        install(&s.conn, 1, &s.game.join("game.exe"), Api::D3d9, false, &s.source).unwrap();
        assert_eq!(trouble(&s.conn, 1, 0), None);
        let session = |id: i64, start: i64, end: i64| {
            s.conn
                .execute(
                    "INSERT INTO sessions (id, game_id, started_at, ended_at) VALUES (?1, 1, ?2, ?3)",
                    [id, start, end],
                )
                .unwrap();
            s.conn
                .execute("INSERT INTO session_system VALUES (?1, 'DXVK', 'on')", [id])
                .unwrap();
        };
        session(1, 1_000, 30_000);
        assert!(trouble(&s.conn, 1, 0).unwrap().contains("two minutes"));
        assert_eq!(trouble(&s.conn, 1, 2_000), None); // before this experiment
        session(2, 40_000, 640_000);
        assert_eq!(trouble(&s.conn, 1, 0), None);
        std::fs::remove_file(s.game.join("d3d9.dll")).unwrap();
        assert!(trouble(&s.conn, 1, 0).unwrap().contains("no longer"));
    }

    /// The whole way through the experiment, with the real files.
    #[cfg(windows)]
    #[test]
    fn an_experiment_adds_dxvk_and_undo_takes_it_out() {
        if source().is_none() {
            return; // fetched by build.ps1
        }
        let s = setup();
        let path = s.game.join("game.exe");
        std::fs::write(&path, exe(0x014c, 0x0122, b"d3d9.dll")).unwrap();
        s.conn
            .execute("UPDATE games SET install_dir = ?1", [s.game.to_string_lossy()])
            .unwrap();
        let add_exe = |name: &str, path: &Path, at: i64| {
            s.conn
                .execute(
                    "INSERT INTO game_executables (game_id, exe_name, exe_path) VALUES (1, ?1, ?2)",
                    params![name, path.to_string_lossy()],
                )
                .unwrap();
            s.conn
                .execute("INSERT INTO sessions (game_id, started_at, ended_at, exe_name, present_runtime) VALUES (1, ?1, ?1 + 1, ?2, 'D3D9')", params![at, name])
                .unwrap();
        };
        add_exe("game.exe", &path, 1);
        let o = offer(&s.conn, 1).unwrap();
        assert_eq!((o.on, o.api, o.blocked), (false, Some("DirectX 9"), None));
        let id = crate::experiments::start(&s.conn, 1, DXVK, None).unwrap();
        assert_eq!(names(&s.game), ["d3d9.dll", "dxvk.conf", "game.exe"]);
        assert!(offer(&s.conn, 1).unwrap().on);
        let e = &crate::experiments::list(&s.conn, 1)[0];
        assert_eq!((e.trial.as_str(), e.applied_by_app, &e.to_do), ("on", true, &None));
        crate::experiments::finish(&s.conn, id, false).unwrap();
        assert_eq!(names(&s.game), ["game.exe"]);
        assert_eq!(session_state(&s.conn, 1), Some(("DXVK".into(), "off".into())));

        // A game that is running (this test's own process) is left alone.
        let me = std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let running = s.game.join(&me);
        std::fs::copy(&path, &running).unwrap();
        add_exe(&me, &running, 2);
        assert!(crate::experiments::start(&s.conn, 1, DXVK, None)
            .unwrap_err()
            .contains("Close the game"));
        assert!(!s.game.join("d3d9.dll").exists());
    }

    /// The real files, when build.ps1 has put them in place.
    #[test]
    fn bundled_files_are_dxvk_of_the_right_kind() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join("dxvk");
        for (arch, x64) in [("x32", false), ("x64", true)] {
            for api in [Api::D3d9, Api::D3d11] {
                for f in api.files() {
                    if let Ok(bytes) = std::fs::read(dir.join(arch).join(f)) {
                        assert_eq!(exe_facts(&bytes).unwrap().x64, x64, "{arch} {f}");
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore] // reads a copy of the database, changes nothing: SS_DB=<copy> cargo test dxvk_offers -- --ignored --nocapture
    fn dxvk_offers_on_copy() {
        let conn = crate::db::open(Path::new(&std::env::var("SS_DB").unwrap())).unwrap();
        let games: Vec<(i64, String)> = conn
            .prepare("SELECT id, name FROM games WHERE installed = 1 ORDER BY name")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .flatten()
            .collect();
        for (id, name) in games {
            if let Some(o) = offer(&conn, id) {
                println!(
                    "{name} [{}]: {}",
                    o.api.unwrap_or("on"),
                    o.blocked
                        .or(o.hint.map(|h| format!("{}: {}", h.level, h.text)))
                        .unwrap_or_default()
                );
            }
        }
    }
}
