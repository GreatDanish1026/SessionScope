//! Start at login: a .desktop file in ~/.config/autostart (the XDG autostart
//! specification), for this user only. An AppImage is registered by its own
//! path ($APPIMAGE): the exe inside it lives in a mount that changes each run.

use std::path::PathBuf;

use crate::shell::autostart::{registered_exe, State};

/// The tray menu's wording.
pub const LABEL: &str = "Start at login";

const FILE: &str = "com.greatdanish.sessionscope.desktop";

fn autostart_file() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("autostart").join(FILE))
}

/// The program to start: the AppImage when running from one, else this exe.
fn program() -> Result<PathBuf, String> {
    if let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Ok(appimage);
    }
    std::env::current_exe().map_err(|e| format!("Could not find SessionScope's program: {e}"))
}

/// An Exec line: the path quoted (escaping what the specification says to), then the arguments.
fn exec_line(program: &str, minimized: bool) -> String {
    let mut quoted = String::from("\"");
    for c in program.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    if minimized {
        quoted.push(' ');
        quoted.push_str(crate::shell::MINIMIZED_ARG);
    }
    quoted
}

/// The value of `key=` in the entry's [Desktop Entry] group.
fn entry_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if in_entry {
            if let Some(value) = line.strip_prefix(key).and_then(|r| r.strip_prefix('=')) {
                return Some(value.trim());
            }
        }
    }
    None
}

fn unescape(path: &str) -> String {
    let mut out = String::new();
    let mut chars = path.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn state() -> State {
    let off = State { enabled: false, minimized: true, other_exe: false, other_exe_missing: false };
    let Some(text) = autostart_file().and_then(|f| std::fs::read_to_string(f).ok()) else { return off };
    if entry_value(&text, "Hidden").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return off;
    }
    let Some(exec) = entry_value(&text, "Exec") else { return off };
    let registered = registered_exe(exec).map(unescape);
    let ours = program().ok().map(|p| p.display().to_string());
    let other_exe = registered.is_some() && registered != ours;
    State {
        enabled: true,
        minimized: exec.contains(crate::shell::MINIMIZED_ARG),
        other_exe,
        other_exe_missing: other_exe && registered.is_some_and(|p| !std::path::Path::new(&p).exists()),
    }
}

pub fn set(enabled: bool, minimized: bool) -> Result<(), String> {
    let file = autostart_file().ok_or("Could not find the autostart folder (no HOME)")?;
    if !enabled {
        return match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Could not remove SessionScope from autostart: {e}")),
        };
    }
    let program = program()?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=SessionScope\nComment=Game performance tracker\nExec={}\nIcon=com.greatdanish.sessionscope\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec_line(&program.display().to_string(), minimized)
    );
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    }
    std::fs::write(&file, entry).map_err(|e| format!("Could not add SessionScope to autostart: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lines_quote_and_read_back() {
        let exec = exec_line("/home/me/Apps/Session Scope $1.AppImage", true);
        assert_eq!(exec, "\"/home/me/Apps/Session Scope \\$1.AppImage\" --minimized");
        assert_eq!(registered_exe(&exec).map(unescape).as_deref(), Some("/home/me/Apps/Session Scope $1.AppImage"));
        let text = format!("[Desktop Entry]\nName=SessionScope\nExec={exec}\n\n[Desktop Action x]\nExec=other\n");
        assert_eq!(entry_value(&text, "Exec"), Some(exec.as_str()));
        assert_eq!(entry_value(&text, "Hidden"), None);
    }
}
