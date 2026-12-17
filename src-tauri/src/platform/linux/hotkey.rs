//! The overlay hotkey on Linux: the XDG GlobalShortcuts portal. Wayland lets no
//! program grab keys for itself (Tauri's plugin grabs them through X11, which
//! only works while an XWayland window has the focus), so the desktop binds the
//! shortcut: SessionScope asks for its hotkey as the preferred trigger, the
//! desktop may ask the user to confirm it, and the user can change it in the
//! desktop's shortcut settings.

use std::sync::OnceLock;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;
use tauri::{AppHandle, Manager};
use tokio::sync::watch;

/// The portal identifies a program that isn't sandboxed by the id it registers.
const APP_ID: &str = "com.greatdanish.sessionscope";
const SHORTCUT_ID: &str = "toggle-overlay";
const DESCRIPTION: &str = "Show or hide the SessionScope overlay";

/// The hotkey the portal task binds; a change makes it bind again.
static WANTED: OnceLock<watch::Sender<String>> = OnceLock::new();

fn log(app: &AppHandle, line: String) {
    if let Some(state) = app.try_state::<crate::AppState>() {
        state.log.line(line);
    }
}

/// Starts the portal task, which binds the hotkey and toggles the overlay when
/// the desktop says it was pressed. Problems are logged as they come.
pub fn start(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    let (tx, rx) = watch::channel(hotkey.to_string());
    WANTED.set(tx).map_err(|_| "the hotkey was already started".to_string())?;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = run(&app, rx).await {
            log(&app, format!("Overlay hotkey: shortcut portal unavailable: {e}"));
        }
    });
    Ok(())
}

/// Binds the new hotkey in place of the old (the desktop may keep a trigger the
/// user chose there; the log says what it bound).
pub fn change(_app: &AppHandle, _old: &str, new: &str) -> Result<(), String> {
    let tx = WANTED.get().ok_or("the hotkey portal isn't running")?;
    tx.send(new.to_string()).map_err(|_| "the hotkey portal stopped".to_string())
}

/// Nothing to take back: the desktop holds the binding.
pub fn reclaim(_app: &AppHandle, _hotkey: &str) -> bool {
    false
}

async fn run(app: &AppHandle, mut wanted: watch::Receiver<String>) -> ashpd::Result<()> {
    match ashpd::AppID::try_from(APP_ID) {
        Ok(id) => {
            if let Err(e) = ashpd::register_host_app(id).await {
                log(app, format!("Overlay hotkey: could not register with the portal as {APP_ID}: {e}"));
            }
        }
        Err(e) => log(app, format!("Overlay hotkey: bad app id {APP_ID}: {e}")),
    }
    let portal = GlobalShortcuts::new().await?;
    let mut activated = portal.receive_activated().await?;
    loop {
        let hotkey = wanted.borrow_and_update().clone();
        let session = portal.create_session().await?;
        let trigger = xdg_trigger(&hotkey);
        let shortcut = NewShortcut::new(SHORTCUT_ID, DESCRIPTION).preferred_trigger(trigger.as_str());
        match portal.bind_shortcuts(&session, &[shortcut], None).await.and_then(|r| r.response()) {
            Ok(bound) => match bound.shortcuts().iter().find(|s| s.id() == SHORTCUT_ID) {
                Some(s) => log(
                    app,
                    format!("Overlay hotkey bound by the desktop: {} (asked for {trigger})", s.trigger_description()),
                ),
                None => log(app, format!("Overlay hotkey {trigger}: the desktop bound nothing")),
            },
            Err(e) => log(app, format!("Overlay hotkey {trigger}: not bound: {e}")),
        }
        loop {
            tokio::select! {
                event = activated.next() => match event {
                    Some(a) if a.shortcut_id() == SHORTCUT_ID => crate::toggle_overlay(app),
                    Some(_) => {}
                    None => return Ok(()),
                },
                changed = wanted.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    break;
                }
            }
        }
        let _ = session.close().await;
    }
}

/// A Tauri accelerator ("Ctrl+Shift+F10") in the shortcuts specification's
/// form ("CTRL+SHIFT+F10"): modifiers CTRL, ALT, SHIFT, LOGO, then an xkb key name.
fn xdg_trigger(accelerator: &str) -> String {
    let mut parts = Vec::new();
    for token in accelerator.split('+').map(str::trim).filter(|t| !t.is_empty()) {
        let upper = token.to_ascii_uppercase();
        let part = match upper.as_str() {
            "CTRL" | "CONTROL" | "CMDORCTRL" | "COMMANDORCONTROL" => "CTRL".to_string(),
            "SHIFT" => "SHIFT".to_string(),
            "ALT" | "OPTION" => "ALT".to_string(),
            "SUPER" | "META" | "CMD" | "COMMAND" | "WIN" => "LOGO".to_string(),
            "SPACE" => "space".to_string(),
            _ => {
                let key = token.strip_prefix("Key").or_else(|| token.strip_prefix("Digit")).unwrap_or(token);
                if key.chars().count() == 1 {
                    key.to_ascii_lowercase()
                } else {
                    key.to_string()
                }
            }
        };
        parts.push(part);
    }
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::xdg_trigger;

    #[test]
    fn accelerators_in_the_shortcuts_form() {
        assert_eq!(xdg_trigger("Ctrl+Shift+F10"), "CTRL+SHIFT+F10");
        assert_eq!(xdg_trigger("CommandOrControl+Alt+O"), "CTRL+ALT+o");
        assert_eq!(xdg_trigger("Super+KeyK"), "LOGO+k");
        assert_eq!(xdg_trigger("Ctrl+Digit5"), "CTRL+5");
        assert_eq!(xdg_trigger("Shift+Space"), "SHIFT+space");
    }
}
