//! "What's new": the running version's section of CHANGELOG.md (built in),
//! shown once after an update. Fresh installs skip it (the setup page greets).

use rusqlite::Connection;
use serde::Serialize;

use crate::games;

const CHANGELOG: &str = include_str!("../../CHANGELOG.md");
/// The newest version whose notes were shown or skipped (setting).
pub const SEEN: &str = "whats_new_seen";

#[derive(Debug, Serialize, PartialEq)]
pub struct WhatsNew {
    pub version: String,
    /// Markdown: "- **Title:** text" bullets.
    pub notes: String,
}

/// The `## <version>` section of a changelog, without its heading.
fn section(changelog: &str, version: &str) -> Option<String> {
    let heading = format!("## {version}");
    let start = changelog.lines().position(|l| l.trim() == heading)?;
    let body: Vec<&str> = changelog
        .lines()
        .skip(start + 1)
        .take_while(|l| !l.starts_with("## "))
        .collect();
    let text = body.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// This version's notes.
pub fn notes(version: &str) -> Option<WhatsNew> {
    section(CHANGELOG, version).map(|notes| WhatsNew { version: version.into(), notes })
}

/// The notes when this version's have not been shown yet. `setup_done` is
/// false on a fresh install: nothing to tell, the version is marked seen.
pub fn pending(conn: &Connection, version: &str, setup_done: bool) -> Option<WhatsNew> {
    let seen: Option<String> = games::get_setting(conn, SEEN);
    if seen.as_deref() == Some(version) {
        return None;
    }
    if !setup_done {
        mark_seen(conn, version);
        return None;
    }
    let found = notes(version);
    if found.is_none() {
        mark_seen(conn, version);
    }
    found
}

pub fn mark_seen(conn: &Connection, version: &str) {
    let _ = games::set_setting(conn, SEEN, &version);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[test]
    fn finds_a_versions_section() {
        let log = "# Changelog\n\nintro\n\n## 1.2.0\n\n- **A:** one\n- **B:** two\n\n## 1.1.0\n\n- old\n";
        assert_eq!(section(log, "1.2.0").as_deref(), Some("- **A:** one\n- **B:** two"));
        assert_eq!(section(log, "1.1.0").as_deref(), Some("- old"));
        assert_eq!(section(log, "1.1"), None);
        assert_eq!(section(log, "9.9.9"), None);
        // The shipped changelog has this build's notes.
        assert!(notes(env!("CARGO_PKG_VERSION")).is_some(), "CHANGELOG.md has no section for this version");
    }

    #[test]
    fn shows_once_after_an_update_and_never_on_a_fresh_install() {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("t.db")).unwrap();
        // Fresh install: setup not done yet -> nothing, and marked seen.
        assert_eq!(pending(&conn, "1.1.0", false), None);
        assert_eq!(pending(&conn, "1.1.0", true), None);
        // Updated to a version with notes: shown until dismissed.
        assert!(pending(&conn, "1.2.0", true).is_some());
        assert!(pending(&conn, "1.2.0", true).is_some());
        mark_seen(&conn, "1.2.0");
        assert_eq!(pending(&conn, "1.2.0", true), None);
        // A version without a section is skipped quietly.
        assert_eq!(pending(&conn, "7.0.0", true), None);
        assert_eq!(games::get_setting::<String>(&conn, SEEN).as_deref(), Some("7.0.0"));
    }
}
