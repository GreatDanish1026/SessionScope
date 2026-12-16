//! No PC checks on Linux yet (CPU governor, GameMode and Proton version can
//! come later); nothing recorded per session.

use rusqlite::Connection;

use crate::pccheck::Check;

pub fn checks(_conn: &Connection) -> Vec<Check> {
    Vec::new()
}

pub fn session_state(_exe: &str) -> Vec<(String, String)> {
    Vec::new()
}
