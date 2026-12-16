//! Start with the session: a .desktop file in ~/.config/autostart (step 3).

use crate::shell::autostart::State;

pub fn state() -> State {
    State { enabled: false, minimized: true, other_exe: false, other_exe_missing: false }
}

pub fn set(_enabled: bool, _minimized: bool) -> Result<(), String> {
    Err("Windows only.".into())
}
