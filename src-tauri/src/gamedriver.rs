//! A game's NVIDIA driver settings on its page: the per-program settings the
//! NVIDIA app offers (frame cap, V-Sync, low latency, power, DLSS overrides,
//! texture filtering, Resizable BAR ...), read from and written to the game's
//! driver profile (see nvdrs.rs). Applies to every exe SessionScope knows for
//! the game. Ids and values are NVIDIA's (NvApiDriverSettings.h), except
//! Resizable BAR (the id NVIDIA's own profiles use).

use rusqlite::Connection;
use serde::Serialize;

use crate::nvdrs::{self, Source};

/// One choice of a setting: the values it writes.
struct Opt {
    label: &'static str,
    writes: &'static [(u32, u32)],
}

enum Kind {
    Choice(&'static [Opt]),
    /// A frame rate: `first` is a fixed choice (label, value), then "`set` N fps".
    FrameRate { id: u32, first: (&'static str, u32), set: &'static str },
}

struct Def {
    key: &'static str,
    group: &'static str,
    label: &'static str,
    help: &'static str,
    kind: Kind,
    /// The driver's values when nothing sets them (to tell which choice applies).
    defaults: &'static [(u32, u32)],
    /// An "override on" switch shared with other settings: on while any of
    /// them is set for the game.
    flag: Option<u32>,
}

impl Def {
    fn ids(&self) -> Vec<u32> {
        match &self.kind {
            Kind::FrameRate { id, .. } => vec![*id],
            Kind::Choice(opts) => {
                let mut ids: Vec<u32> = opts.iter().flat_map(|o| o.writes.iter().map(|(id, _)| *id)).collect();
                ids.sort();
                ids.dedup();
                ids
            }
        }
    }
}

const VSYNC: u32 = 0x00A8_79CF;
const PRERENDER: u32 = 0x007B_A09E;
const REFRESH: u32 = 0x0064_B541;
const PSTATE: u32 = 0x1057_EB71;
const SR_OVERRIDE: u32 = 0x10E4_1E01;
const SR_PRESET: u32 = 0x10E4_1DF3;
const SR_MODE: u32 = 0x10AF_B768;
const RR_OVERRIDE: u32 = 0x10E4_1E02;
const RR_PRESET: u32 = 0x10E4_1DF7;
const FG_OVERRIDE: u32 = 0x10E4_1E03;
const FG_COUNT: u32 = 0x104D_6667;
const FG_MODE: u32 = 0x1030_8298;
const FG_DYNAMIC_MAX: u32 = 0x1056_2D0F;
const FG_DYNAMIC_TARGET: u32 = 0x10CF_4125;
const MAX_REFRESH: u32 = 0x0100_0000;
const LATEST: u32 = 0x00FF_FFFF;

const DEFS: &[Def] = &[
    Def {
        key: "frameCap",
        group: "Frame rate and latency",
        label: "Max frame rate",
        help: "Caps the frame rate. A cap a little below what the game usually reaches keeps frame pacing steady; with G-SYNC keep it a few fps under the refresh rate.",
        kind: Kind::FrameRate { id: nvdrs::FRAME_CAP, first: ("Off", 0), set: "Cap at…" },
        defaults: &[(nvdrs::FRAME_CAP, 0)],
        flag: None,
    },
    Def {
        key: "vsync",
        group: "Frame rate and latency",
        label: "Vertical sync",
        help: "On waits for the display (no tearing, more latency). Fast lets the game run ahead and shows the newest whole frame. With G-SYNC, On in the driver and off in the game is the usual choice.",
        kind: Kind::Choice(&[
            Opt { label: "Use the game's setting", writes: &[(VSYNC, 0x6092_5292)] },
            Opt { label: "Off", writes: &[(VSYNC, 0x0841_6747)] },
            Opt { label: "On", writes: &[(VSYNC, 0x4781_4940)] },
            Opt { label: "Fast", writes: &[(VSYNC, 0x1888_8888)] },
        ]),
        defaults: &[(VSYNC, 0x6092_5292)],
        flag: None,
    },
    Def {
        key: "lowLatency",
        group: "Frame rate and latency",
        label: "Low latency mode",
        help: "On lets the CPU prepare only one frame ahead of the GPU, which lowers latency when the GPU is the limit. Games with NVIDIA Reflex do this themselves.",
        kind: Kind::Choice(&[
            Opt { label: "Off", writes: &[(PRERENDER, 0)] },
            Opt { label: "On", writes: &[(PRERENDER, 1)] },
        ]),
        defaults: &[(PRERENDER, 0)],
        flag: None,
    },
    Def {
        key: "refreshRate",
        group: "Frame rate and latency",
        label: "Preferred refresh rate",
        help: "For games in exclusive full screen that ask for a low refresh rate: Highest available runs them at your display's highest.",
        kind: Kind::Choice(&[
            Opt { label: "Game controlled", writes: &[(REFRESH, 0)] },
            Opt { label: "Highest available", writes: &[(REFRESH, 1)] },
        ]),
        defaults: &[(REFRESH, 0)],
        flag: None,
    },
    Def {
        key: "power",
        group: "Frame rate and latency",
        label: "Power management mode",
        help: "Prefer maximum performance keeps the GPU clocks up even when it has little to do, which can steady light or CPU-limited games at the cost of power and heat.",
        kind: Kind::Choice(&[
            Opt { label: "Optimal power", writes: &[(PSTATE, 5)] },
            Opt { label: "Normal", writes: &[(PSTATE, 0)] },
            Opt { label: "Prefer maximum performance", writes: &[(PSTATE, 1)] },
        ]),
        defaults: &[(PSTATE, 5)],
        flag: None,
    },
    Def {
        key: "dlssPreset",
        group: "DLSS overrides",
        label: "DLSS Super Resolution model",
        help: "Replaces the DLSS model the game asks for. Latest uses the newest transformer model the driver has; K is the first transformer model, L and M are tuned for Performance and Ultra Performance. Works in games where the NVIDIA app offers DLSS overrides.",
        kind: Kind::Choice(&[
            Opt { label: "Latest", writes: &[(SR_PRESET, LATEST)] },
            Opt { label: "Preset M (transformer 2)", writes: &[(SR_PRESET, 13)] },
            Opt { label: "Preset L (transformer 2)", writes: &[(SR_PRESET, 12)] },
            Opt { label: "Preset K (transformer 1)", writes: &[(SR_PRESET, 11)] },
            Opt { label: "Preset J (transformer 1)", writes: &[(SR_PRESET, 10)] },
        ]),
        defaults: &[(SR_PRESET, 0)],
        flag: Some(SR_OVERRIDE),
    },
    Def {
        key: "dlssMode",
        group: "DLSS overrides",
        label: "DLSS Super Resolution mode",
        help: "Replaces the game's DLSS quality mode: DLAA renders at full resolution, Performance at half.",
        kind: Kind::Choice(&[
            Opt { label: "DLAA", writes: &[(SR_MODE, 4)] },
            Opt { label: "Quality", writes: &[(SR_MODE, 2)] },
            Opt { label: "Balanced", writes: &[(SR_MODE, 1)] },
            Opt { label: "Performance", writes: &[(SR_MODE, 0)] },
            Opt { label: "Ultra Performance", writes: &[(SR_MODE, 5)] },
        ]),
        defaults: &[(SR_MODE, 3)],
        flag: Some(SR_OVERRIDE),
    },
    Def {
        key: "rrPreset",
        group: "DLSS overrides",
        label: "DLSS Ray Reconstruction model",
        help: "Replaces the Ray Reconstruction model in games that use it. Latest is the newest the driver has; F is the second-generation transformer model, D the first.",
        kind: Kind::Choice(&[
            Opt { label: "Latest", writes: &[(RR_PRESET, LATEST)] },
            Opt { label: "Preset F (transformer 2)", writes: &[(RR_PRESET, 6)] },
            Opt { label: "Preset D (transformer 1)", writes: &[(RR_PRESET, 4)] },
        ]),
        defaults: &[(RR_PRESET, 0)],
        flag: Some(RR_OVERRIDE),
    },
    Def {
        key: "frameGen",
        group: "DLSS overrides",
        label: "DLSS Frame Generation",
        help: "Turns the game's DLSS Frame Generation into Multi Frame Generation: 3x to 6x generate two to five frames per rendered one (GeForce RTX 50 series). Dynamic picks how many as it goes to reach the target frame rate below. The game's frame generation must be on.",
        kind: Kind::Choice(&[
            Opt { label: "Fixed 2x", writes: &[(FG_MODE, 0), (FG_COUNT, 1)] },
            Opt { label: "Fixed 3x", writes: &[(FG_MODE, 0), (FG_COUNT, 2)] },
            Opt { label: "Fixed 4x", writes: &[(FG_MODE, 0), (FG_COUNT, 3)] },
            Opt { label: "Fixed 5x", writes: &[(FG_MODE, 0), (FG_COUNT, 4)] },
            Opt { label: "Fixed 6x", writes: &[(FG_MODE, 0), (FG_COUNT, 5)] },
            Opt { label: "Dynamic, up to 3x", writes: &[(FG_MODE, 4), (FG_DYNAMIC_MAX, 2)] },
            Opt { label: "Dynamic, up to 4x", writes: &[(FG_MODE, 4), (FG_DYNAMIC_MAX, 3)] },
            Opt { label: "Dynamic, up to 5x", writes: &[(FG_MODE, 4), (FG_DYNAMIC_MAX, 4)] },
            Opt { label: "Dynamic, up to 6x", writes: &[(FG_MODE, 4), (FG_DYNAMIC_MAX, 5)] },
        ]),
        defaults: &[(FG_MODE, 0), (FG_COUNT, 0), (FG_DYNAMIC_MAX, 0)],
        flag: Some(FG_OVERRIDE),
    },
    Def {
        key: "frameGenTarget",
        group: "DLSS overrides",
        label: "Dynamic Frame Generation target",
        help: "The frame rate dynamic Multi Frame Generation aims for. Your display's maximum refresh rate is the usual choice; with G-SYNC, a few fps under it.",
        kind: Kind::FrameRate { id: FG_DYNAMIC_TARGET, first: ("Display's max refresh rate", MAX_REFRESH), set: "Target" },
        defaults: &[(FG_DYNAMIC_TARGET, 0)],
        flag: None,
    },
    Def {
        key: "resizableBar",
        group: "Other",
        label: "Resizable BAR",
        help: "Lets the CPU reach all of the GPU's memory at once. NVIDIA turns it on only in games it has tested; others can gain (or lose) a few percent, so try it with an experiment. Needs Resizable BAR on in the BIOS.",
        kind: Kind::Choice(&[
            Opt { label: "Off", writes: &[(nvdrs::RESIZABLE_BAR, 0)] },
            Opt { label: "On", writes: &[(nvdrs::RESIZABLE_BAR, 1)] },
        ]),
        defaults: &[(nvdrs::RESIZABLE_BAR, 0)],
        flag: None,
    },
];

fn def(key: &str) -> Result<&'static Def, String> {
    DEFS.iter().find(|d| d.key == key).ok_or_else(|| format!("Unknown driver setting: {key}"))
}

/// Every id SessionScope may write for a game (the elevated writer's list).
fn game_ids() -> Vec<u32> {
    let mut ids: Vec<u32> = DEFS.iter().flat_map(|d| d.ids().into_iter().chain(d.flag)).collect();
    ids.sort();
    ids.dedup();
    ids
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    pub key: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    /// choice | frameRate
    pub kind: &'static str,
    /// Choices (choice) after "Default".
    pub options: Vec<&'static str>,
    /// 0 = Default (not set for the game), i = options[i - 1], None = a value
    /// set elsewhere that matches no choice.
    pub selected: Option<usize>,
    /// The frame cap, when set for the game.
    pub number: Option<u32>,
    /// What applies by default: "On (global)", "157 fps (NVIDIA)" ...
    pub default_text: String,
    /// game (set for this game) | nvidia (NVIDIA's own for this game) | default
    pub source: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverSettings {
    /// NVAPI available (an NVIDIA GPU and driver).
    pub available: bool,
    /// Why not, when unavailable or the game has no known exe.
    pub reason: Option<String>,
    pub exes: Vec<String>,
    /// The driver profile holding the game, when it has one.
    pub profile: Option<String>,
    /// The profile is NVIDIA's own (changing it needs administrator rights).
    pub nvidia_profile: bool,
    pub controls: Vec<Control>,
}

/// The game's exes: the ones its sessions ran, newest first, then the rest.
pub fn game_exes(conn: &Connection, game_id: i64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if !name.is_empty() && !out.iter().any(|e| e.eq_ignore_ascii_case(&name)) {
            out.push(name);
        }
    };
    if let Ok(mut stmt) = conn.prepare(
        "SELECT exe_name FROM sessions WHERE game_id = ?1 AND exe_name IS NOT NULL
         GROUP BY exe_name COLLATE NOCASE ORDER BY MAX(started_at) DESC",
    ) {
        if let Ok(rows) = stmt.query_map([game_id], |r| r.get::<_, String>(0)) {
            rows.flatten().for_each(&mut add);
        }
    }
    if let Ok(mut stmt) = conn.prepare("SELECT exe_name FROM game_executables WHERE game_id = ?1 ORDER BY id") {
        if let Ok(rows) = stmt.query_map([game_id], |r| r.get::<_, String>(0)) {
            rows.flatten().for_each(&mut add);
        }
    }
    out
}

fn game_name(conn: &Connection, game_id: i64) -> Result<String, String> {
    conn.query_row("SELECT name FROM games WHERE id = ?1", [game_id], |r| r.get(0))
        .map_err(|_| "Unknown game".to_string())
}

/// The choice whose values all match `value_of` (missing = the default).
fn matching(opts: &[Opt], def: &Def, value_of: &dyn Fn(u32) -> Option<u32>) -> Option<usize> {
    let get = |id: u32| value_of(id).or_else(|| def.defaults.iter().find(|(d, _)| *d == id).map(|(_, v)| *v));
    opts.iter().position(|o| o.writes.iter().all(|(id, v)| get(*id) == Some(*v)))
}

#[cfg(windows)]
fn control(drs: &nvdrs::Session, exe: &str, d: &Def) -> Control {
    let ids = d.ids();
    let values: Vec<(u32, Option<nvdrs::Value>)> = ids.iter().map(|id| (*id, drs.game_value(exe, *id))).collect();
    let own = values.iter().any(|(_, v)| v.as_ref().is_some_and(|v| v.source == Source::Game && !v.predefined));
    let nvidia = values.iter().any(|(_, v)| v.as_ref().is_some_and(|v| v.source == Source::Game && v.predefined));
    let effective = |id: u32| values.iter().find(|(i, _)| *i == id).and_then(|(_, v)| v.as_ref().map(|v| v.value));
    // What applies without the user's own value: NVIDIA's for the game, else global.
    let fallback = |id: u32| match values.iter().find(|(i, _)| *i == id).and_then(|(_, v)| v.as_ref()) {
        Some(v) if v.source == Source::Game && !v.predefined => {
            drs.predefined_value(exe, id).or_else(|| drs.global_value(id).map(|g| g.value))
        }
        Some(v) => Some(v.value),
        None => None,
    };
    let fallback_from = if nvidia { "NVIDIA's for this game" } else { "global" };
    match &d.kind {
        Kind::FrameRate { id, first, set } => {
            let text = match fallback(*id).unwrap_or(0) {
                0 => "off".to_string(),
                v if v == first.1 => first.0.to_lowercase(),
                fps => format!("{fps} fps"),
            };
            Control {
                key: d.key,
                group: d.group,
                label: d.label,
                help: d.help,
                kind: "frameRate",
                options: vec![first.0, set],
                selected: Some(match (own, effective(*id)) {
                    (false, _) => 0,
                    (true, Some(v)) if v == first.1 => 1,
                    _ => 2,
                }),
                number: if own { effective(*id) } else { None },
                default_text: format!("{text}, {fallback_from}"),
                source: if own { "game" } else if nvidia { "nvidia" } else { "default" },
            }
        }
        Kind::Choice(opts) => {
            // Nothing set anywhere (overrides): the game decides.
            let untouched = ids.iter().all(|id| {
                let default = d.defaults.iter().find(|(i, _)| i == id).map(|(_, v)| *v);
                fallback(*id).is_none() || fallback(*id) == default
            });
            let fallback_choice = match matching(opts, d, &fallback) {
                Some(i) => opts[i].label,
                None if untouched => "the game's choice",
                None => "other",
            };
            Control {
                key: d.key,
                group: d.group,
                label: d.label,
                help: d.help,
                kind: "choice",
                options: opts.iter().map(|o| o.label).collect(),
                selected: if own { matching(opts, d, &effective).map(|i| i + 1) } else { Some(0) },
                number: None,
                default_text: format!("{fallback_choice}, {fallback_from}"),
                source: if own { "game" } else if nvidia { "nvidia" } else { "default" },
            }
        }
    }
}

pub fn settings(conn: &Connection, game_id: i64) -> DriverSettings {
    let exes = game_exes(conn, game_id);
    let mut out =
        DriverSettings { available: false, reason: None, exes: exes.clone(), profile: None, nvidia_profile: false, controls: Vec::new() };
    let drs = match nvdrs::Session::open() {
        Ok(d) => d,
        Err(e) => {
            out.reason = Some(e);
            return out;
        }
    };
    out.available = true;
    let Some(exe) = exes.first() else {
        out.reason = Some("SessionScope hasn't seen this game's exe yet: play it once.".into());
        return out;
    };
    #[cfg(windows)]
    {
        out.profile = drs.profile_name(exe);
        out.nvidia_profile = drs.profile_is_predefined(exe);
        out.controls = DEFS.iter().map(|d| control(&drs, exe, d)).collect();
    }
    out
}

/// The writes for a control: `choice` 0 = Default (remove the game's own
/// values), i = that option; the frame rate takes `number` (0 = off).
fn writes_for(d: &Def, choice: usize, number: Option<u32>) -> Result<Vec<(u32, Option<u32>)>, String> {
    let ids = d.ids();
    if choice == 0 {
        return Ok(ids.into_iter().map(|id| (id, None)).collect());
    }
    match &d.kind {
        Kind::FrameRate { id, first, .. } => {
            if choice == 1 {
                return Ok(vec![(*id, Some(first.1))]);
            }
            let fps = number.ok_or("Choose a frame rate.")?;
            if !(20..=1023).contains(&fps) {
                return Err("Choose a frame rate from 20 to 1023 fps.".into());
            }
            Ok(vec![(*id, Some(fps))])
        }
        Kind::Choice(opts) => {
            let opt = opts.get(choice - 1).ok_or("Unknown choice")?;
            Ok(ids.into_iter().map(|id| (id, opt.writes.iter().find(|(i, _)| *i == id).map(|(_, v)| *v))).collect())
        }
    }
}

/// A game's exes and name, for `set_target` (read under the database lock;
/// the write may wait for a Windows prompt).
pub struct Target {
    exes: Vec<String>,
    name: String,
}

pub fn target(conn: &Connection, game_id: i64) -> Result<Target, String> {
    Ok(Target { exes: game_exes(conn, game_id), name: game_name(conn, game_id)? })
}

/// Sets a control by its choice (see `writes_for`).
pub fn set_control(target: &Target, key: &str, choice: usize, number: Option<u32>) -> Result<(), String> {
    write(target, &writes_for(def(key)?, choice, number)?)
}

/// Sets (or with `None` removes) the game's frame cap or Resizable BAR
/// value (experiments).
pub fn set(conn: &Connection, game_id: i64, setting: &str, value: Option<u32>) -> Result<(), String> {
    write(&target(conn, game_id)?, &[(setting_id(setting)?, value)])
}

fn setting_id(setting: &str) -> Result<u32, String> {
    match setting {
        "frameCap" => Ok(nvdrs::FRAME_CAP),
        "resizableBar" => Ok(nvdrs::RESIZABLE_BAR),
        other => Err(format!("Unknown driver setting: {other}")),
    }
}

fn write(target: &Target, writes: &[(u32, Option<u32>)]) -> Result<(), String> {
    let (exes, name) = (&target.exes, &target.name);
    if exes.is_empty() {
        return Err("SessionScope hasn't seen this game's exe yet: play it once.".into());
    }
    match apply_for_game(exes, name, writes) {
        // NVIDIA's own profile for the game: Windows asks for permission.
        Err(e) if e.contains(nvdrs::NEEDS_ADMIN) => {
            let mut args = format!("--nvdrs-set --name \"{}\"", arg_safe(name));
            for exe in exes {
                args.push_str(&format!(" --exe \"{}\"", arg_safe(exe)));
            }
            for (id, v) in writes {
                args.push_str(&format!(" --write {id}={}", v.map(|v| v.to_string()).unwrap_or_else(|| "none".into())));
            }
            crate::sensors::run_elevated(std::path::Path::new(""), &args)
        }
        other => other,
    }
}

fn apply_for_game(exes: &[String], name: &str, writes: &[(u32, Option<u32>)]) -> Result<(), String> {
    let drs = nvdrs::Session::open()?;
    for (id, value) in writes {
        drs.set_for_game(exes, name, *id, *value)?;
    }
    // Override switches: on while any of their settings is set for the game.
    #[cfg(windows)]
    {
        let mut flags: Vec<u32> = DEFS.iter().filter_map(|d| d.flag).collect();
        flags.dedup();
        for flag in flags {
            let used = DEFS.iter().filter(|d| d.flag == Some(flag)).flat_map(|d| d.ids()).any(|id| {
                exes.first().and_then(|e| drs.game_value(e, id)).is_some_and(|v| v.source == Source::Game && !v.predefined)
            });
            drs.set_for_game(exes, name, flag, used.then_some(1))?;
        }
    }
    drs.save()
}

fn apply_global(values: &[(u32, u32)]) -> Result<(), String> {
    let drs = nvdrs::Session::open()?;
    for (id, v) in values {
        drs.set_global(*id, *v)?;
    }
    drs.save()
}

/// Global settings (every game), elevated when the driver asks for it.
pub fn set_global(values: &[(u32, u32)]) -> Result<(), String> {
    match apply_global(values) {
        Err(e) if e.contains(nvdrs::NEEDS_ADMIN) => {
            let list: Vec<String> = values.iter().map(|(id, v)| format!("{id}={v}")).collect();
            crate::sensors::run_elevated(std::path::Path::new(""), &format!("--nvdrs-global --values {}", list.join(",")))
        }
        other => other,
    }
}

/// Quotes can't be passed through the command line: game names lose them
/// (they're only the name of a new profile).
fn arg_safe(s: &str) -> String {
    s.replace('"', "'").replace('\\', "/")
}

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn all_args<'a>(args: &'a [String], name: &str) -> Vec<&'a str> {
    args.iter()
        .enumerate()
        .filter(|(_, a)| *a == name)
        .filter_map(|(i, _)| args.get(i + 1).map(String::as_str))
        .collect()
}

/// The elevated writer: `--nvdrs-set --name GAME --exe A [--exe B ...]
/// --write ID=N|none [...]` or `--nvdrs-global --values ID=N,...`; writes
/// "ok" or the error to `--result FILE`. Only the settings on the game page
/// (and the shader cache, globally) are accepted.
pub fn cli(args: &[String]) -> i32 {
    let outcome = (|| -> Result<(), String> {
        match args.first().map(String::as_str) {
            Some("--nvdrs-set") => {
                let allowed = game_ids();
                let mut writes = Vec::new();
                for w in all_args(args, "--write") {
                    let (id, v) = w.split_once('=').ok_or("bad write")?;
                    let id: u32 = id.parse().map_err(|_| "bad write")?;
                    if !allowed.contains(&id) {
                        return Err("setting not allowed".into());
                    }
                    writes.push((id, if v == "none" { None } else { Some(v.parse::<u32>().map_err(|_| "bad write")?) }));
                }
                if writes.is_empty() {
                    return Err("nothing to write".into());
                }
                let name = arg(args, "--name").ok_or("missing name")?;
                let exes: Vec<String> = all_args(args, "--exe")
                    .into_iter()
                    .filter(|e| e.to_lowercase().ends_with(".exe") && !e.contains(['/', '\\']))
                    .map(String::from)
                    .collect();
                if exes.is_empty() {
                    return Err("missing exe".into());
                }
                apply_for_game(&exes, name, &writes)
            }
            Some("--nvdrs-global") => {
                let mut values = Vec::new();
                for pair in arg(args, "--values").ok_or("missing values")?.split(',') {
                    let (id, v) = pair.split_once('=').ok_or("bad values")?;
                    let id: u32 = id.parse().map_err(|_| "bad values")?;
                    if ![nvdrs::SHADER_CACHE, nvdrs::SHADER_CACHE_SIZE].contains(&id) {
                        return Err("setting not allowed".into());
                    }
                    values.push((id, v.parse::<u32>().map_err(|_| "bad values")?));
                }
                apply_global(&values)
            }
            _ => Err("unknown command".into()),
        }
    })();
    let code = if outcome.is_ok() { 0 } else { 1 };
    if let Some(file) = arg(args, "--result") {
        // Runs elevated and the path is in the user's temp folder: only ever
        // create a new file, never follow a link planted there.
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(file) {
            let _ = f.write_all(outcome.err().unwrap_or_else(|| "ok".into()).as_bytes());
        }
    }
    code
}

/// The game's own (user) value of a setting, to put back after an experiment.
pub fn own_value(conn: &Connection, game_id: i64, setting: &str) -> Result<Option<u32>, String> {
    let id = setting_id(setting)?;
    let exes = game_exes(conn, game_id);
    let drs = nvdrs::Session::open()?;
    #[cfg(windows)]
    return Ok(exes
        .first()
        .and_then(|exe| drs.game_value(exe, id))
        .filter(|v| v.source == Source::Game && !v.predefined)
        .map(|v| v.value));
    #[cfg(not(windows))]
    {
        let _ = (exes, drs, id);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_write_every_id_of_their_setting() {
        let cap = def("frameCap").unwrap();
        assert_eq!(writes_for(cap, 1, None).unwrap(), vec![(nvdrs::FRAME_CAP, Some(0))]);
        assert_eq!(writes_for(cap, 2, Some(141)).unwrap(), vec![(nvdrs::FRAME_CAP, Some(141))]);
        assert!(writes_for(cap, 2, Some(5)).is_err());
        let fg = def("frameGen").unwrap();
        // ids sorted: FG_MODE, FG_COUNT, FG_DYNAMIC_MAX
        assert_eq!(writes_for(fg, 3, None).unwrap(), vec![(FG_MODE, Some(0)), (FG_COUNT, Some(3)), (FG_DYNAMIC_MAX, None)]);
        assert_eq!(writes_for(fg, 7, None).unwrap(), vec![(FG_MODE, Some(4)), (FG_COUNT, None), (FG_DYNAMIC_MAX, Some(3))]);
        assert_eq!(writes_for(fg, 0, None).unwrap(), vec![(FG_MODE, None), (FG_COUNT, None), (FG_DYNAMIC_MAX, None)]);
        let target = def("frameGenTarget").unwrap();
        assert_eq!(writes_for(target, 1, None).unwrap(), vec![(FG_DYNAMIC_TARGET, Some(MAX_REFRESH))]);
    }

    #[test]
    fn the_current_choice_is_found_with_defaults() {
        let vsync = def("vsync").unwrap();
        let Kind::Choice(opts) = &vsync.kind else { panic!() };
        assert_eq!(matching(opts, vsync, &|_| None), Some(0));
        assert_eq!(matching(opts, vsync, &|_| Some(0x4781_4940)), Some(2));
    }

    #[test]
    fn the_elevated_writer_refuses_other_settings() {
        let args: Vec<String> =
            ["--nvdrs-set", "--name", "x", "--exe", "a.exe", "--write", "123=1"].iter().map(|s| s.to_string()).collect();
        assert_eq!(cli(&args), 1);
        assert!(game_ids().contains(&SR_OVERRIDE));
    }
}

#[cfg(all(test, windows))]
mod live {
    /// Prints the controls as they read for a game: SS_EXE=Resonance.exe
    /// cargo test driver_controls -- --ignored --nocapture
    #[test]
    #[ignore]
    fn driver_controls_on_this_pc() {
        let exe = std::env::var("SS_EXE").unwrap_or_else(|_| "Resonance.exe".into());
        let drs = crate::nvdrs::Session::open().unwrap();
        println!("profile {:?} nvidia {}", drs.profile_name(&exe), drs.profile_is_predefined(&exe));
        for d in super::DEFS {
            let c = super::control(&drs, &exe, d);
            println!("{:28} sel {:?} num {:?} src {} default {}", c.label, c.selected, c.number, c.source, c.default_text);
        }
    }
}
