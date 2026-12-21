//! PC checks: system, BIOS and driver settings with a measurable effect on
//! games, read without administrator (root) rights. Each check says what was
//! found, why it matters and where to change it; SessionScope never changes
//! system settings itself. Some can be tested per game (see experiments.rs):
//! the state is recorded with every session (`session_state`), so sessions
//! with and without a setting can be compared. The checks themselves are per
//! platform (`platform::pccheck`).

use rusqlite::Connection;
use serde::Serialize;

/// System state recorded per session: names (and values) that before/after
/// and experiments compare.
pub const MEMORY_INTEGRITY: &str = "Memory Integrity";
pub const SMT: &str = "SMT";
pub const FRAME_CAP: &str = "Frame cap (driver)";
pub const RESIZABLE_BAR: &str = "Resizable BAR (driver)";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: String,
    pub title: String,
    /// ok | warn | info
    pub state: String,
    /// What was found.
    pub found: String,
    /// Why it matters, the trade-off and what to do.
    pub detail: String,
    /// A place to change it (see `open_settings`), with the button text.
    pub open: Option<(String, String)>,
    /// An action SessionScope can do itself, with the button text.
    pub action: Option<(String, String)>,
    /// A recorded state name that experiments can compare.
    pub experiment: Option<String>,
}

pub(crate) fn check(id: &str, title: &str, state: &str, found: String, detail: &str) -> Check {
    Check {
        id: id.into(),
        title: title.into(),
        state: state.into(),
        found,
        detail: detail.into(),
        open: None,
        action: None,
        experiment: None,
    }
}

impl Check {
    pub(crate) fn open(mut self, target: &str, label: &str) -> Check {
        self.open = Some((target.into(), label.into()));
        self
    }
    pub(crate) fn action(mut self, id: &str, label: &str) -> Check {
        self.action = Some((id.into(), label.into()));
        self
    }
    pub(crate) fn experiment(mut self, name: &str) -> Check {
        self.experiment = Some(name.into());
        self
    }
}

/// Settings pages `open_target` may open (fixed: never a URI from the page).
pub fn settings_uri(target: &str) -> Option<&'static str> {
    Some(match target {
        "core-isolation" => "windowsdefender://coreisolation",
        "graphics" => "ms-settings:display-advancedgraphics",
        "game-mode" => "ms-settings:gaming-gamemode",
        "captures" => "ms-settings:gaming-gamedvr",
        "power" => "ms-settings:powersleep",
        "storage" => "ms-settings:storagesense",
        _ => return None,
    })
}

pub use crate::platform::pccheck::{checks, session_state};

/// SMT is reported for CPUs that have it (Ryzen 5/7/9): off means the BIOS
/// turned it off.
pub(crate) fn smt_capable(cpu: &str) -> bool {
    let c = cpu.to_lowercase();
    c.contains("ryzen 5") || c.contains("ryzen 7") || c.contains("ryzen 9") || c.contains("threadripper")
}

// ------------------------------------------------------------------ checks

pub(crate) fn list(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => format!("{} and {}", names[0], names[1]),
        n => format!("{}, {} and {} more", names[0], names[1], n - 2),
    }
}

/// Sets the NVIDIA shader cache to unlimited (the shader cache check's action).
pub fn shader_cache_unlimited() -> Result<(), String> {
    crate::gamedriver::set_global(&[
        (crate::nvdrs::SHADER_CACHE, 1),
        (crate::nvdrs::SHADER_CACHE_SIZE, u32::MAX),
    ])
}

// ------------------------------------------------------------------ per session

pub fn save_session_state(conn: &Connection, session_id: i64, state: &[(String, String)]) {
    for (name, value) in state {
        let _ = conn.execute(
            "INSERT OR REPLACE INTO session_system (session_id, name, value) VALUES (?1, ?2, ?3)",
            rusqlite::params![session_id, name, value],
        );
    }
}

/// A session's recorded state as "Name: value" labels.
pub fn session_labels(conn: &Connection, session_id: i64) -> Vec<String> {
    let mut stmt = match conn.prepare("SELECT name, value FROM session_system WHERE session_id = ?1 ORDER BY name") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    stmt.query_map([session_id], |r| {
        Ok(format!("{}: {}", r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn smt_is_judged_only_where_cpus_have_it() {
        assert!(super::smt_capable("AMD Ryzen 7 7800X3D 8-Core Processor"));
        assert!(!super::smt_capable("Intel(R) Core(TM) Ultra 9 285K"));
    }

    #[test]
    fn lists_read_naturally() {
        let n = |v: &[&str]| super::list(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(n(&["A"]), "A");
        assert_eq!(n(&["A", "B"]), "A and B");
        assert_eq!(n(&["A", "B", "C", "D"]), "A, B and 2 more");
    }

    #[cfg(windows)]
    #[test]
    #[ignore] // reads this PC: cargo test pc_checks -- --ignored --nocapture
    fn pc_checks_on_this_pc() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        for c in super::checks(&conn) {
            println!("[{}] {}: {}", c.state, c.title, c.found);
        }
        println!("{:?}", super::session_state("Resonance.exe", None));
    }
}
