//! Start with Windows: the per-user Run key, no admin, no UAC. Frame capture
//! without admin comes from Performance Log Users membership.

use crate::shell::autostart::{command, registered_exe, State};
use winreg::{enums::HKEY_CURRENT_USER, RegKey};

/// The tray menu's wording.
pub const LABEL: &str = "Start with Windows";

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "SessionScope";

pub fn state() -> State {
    let value: Option<String> = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value(VALUE))
        .ok();
    match value {
        None => State { enabled: false, minimized: true, other_exe: false, other_exe_missing: false },
        Some(v) => {
            let exe = std::env::current_exe().map(|p| p.display().to_string().to_lowercase()).unwrap_or_default();
            let other_exe = !v.to_lowercase().contains(&exe);
            State {
                enabled: true,
                minimized: v.contains(crate::shell::MINIMIZED_ARG),
                other_exe,
                other_exe_missing: other_exe && registered_exe(&v).is_some_and(|p| !std::path::Path::new(p).exists()),
            }
        }
    }
}

pub fn set(enabled: bool, minimized: bool) -> Result<(), String> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(RUN_KEY)
        .map_err(|e| format!("Could not open the Windows startup list: {e}"))?;
    if enabled {
        key.set_value(VALUE, &command(minimized)?)
            .map_err(|e| format!("Could not add SessionScope to startup: {e}"))
    } else {
        match key.delete_value(VALUE) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Could not remove SessionScope from startup: {e}")),
        }
    }
}
