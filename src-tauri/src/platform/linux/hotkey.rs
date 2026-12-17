//! The overlay hotkey on Linux: the XDG GlobalShortcuts portal. Wayland lets no
//! program grab keys for itself (Tauri's plugin grabs them through X11, which
//! only works while an XWayland window has the focus), so the desktop binds the
//! shortcut: SessionScope asks for its hotkey as the preferred trigger, the
//! desktop may ask the user to confirm it, and the user can change it in the
//! desktop's shortcut settings. The desktop keeps the trigger it bound: asking
//! again with another hotkey doesn't change it (KDE kept Ctrl+Shift+F10 when
//! asked for Ctrl+Shift+F9), so Settings shows the bound trigger and opens the
//! desktop's shortcut settings to change it.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use ashpd::desktop::Session;
use ashpd::zbus;
use futures_util::StreamExt;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;

/// The portal identifies a program that isn't sandboxed by the id it registers.
const APP_ID: &str = "com.greatdanish.sessionscope";
const SHORTCUT_ID: &str = "toggle-overlay";
const DESCRIPTION: &str = "Show or hide the SessionScope overlay";

/// The desktop owns the binding: Settings shows it instead of a hotkey field.
pub const DESKTOP_OWNED: bool = true;

enum Command {
    /// Bind again, with this hotkey as the preferred trigger.
    Bind(String),
    /// Open the desktop's settings for the shortcut.
    Configure,
}

static COMMANDS: OnceLock<mpsc::UnboundedSender<Command>> = OnceLock::new();
/// The trigger the desktop bound, as it describes it ("Ctrl+Shift+F10").
static BOUND: Mutex<Option<String>> = Mutex::new(None);

/// The trigger the desktop bound, once it has.
pub fn bound() -> Option<String> {
    BOUND.lock().ok()?.clone()
}

fn set_bound(app: &AppHandle, trigger: Option<String>) {
    if let Ok(mut b) = BOUND.lock() {
        if *b == trigger {
            return;
        }
        *b = trigger;
    }
    let _ = app.emit("overlay-settings-changed", ());
}

fn log(app: &AppHandle, line: String) {
    if let Some(state) = app.try_state::<crate::AppState>() {
        state.log.line(line);
    }
}

/// Starts the portal task, which binds the hotkey and toggles the overlay when
/// the desktop says it was pressed. Problems are logged as they come.
pub fn start(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    let (tx, rx) = mpsc::unbounded_channel();
    tx.send(Command::Bind(hotkey.to_string())).map_err(|e| e.to_string())?;
    COMMANDS.set(tx).map_err(|_| "the hotkey was already started".to_string())?;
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
    send(Command::Bind(new.to_string()))
}

/// Opens the desktop's settings for the overlay shortcut.
pub fn configure(_app: &AppHandle) -> Result<(), String> {
    send(Command::Configure)
}

fn send(command: Command) -> Result<(), String> {
    let tx = COMMANDS.get().ok_or("the shortcut portal isn't running")?;
    tx.send(command).map_err(|_| "the shortcut portal stopped".to_string())
}

/// Nothing to take back: the desktop holds the binding.
pub fn reclaim(_app: &AppHandle, _hotkey: &str) -> bool {
    false
}

async fn run(app: &AppHandle, mut commands: mpsc::UnboundedReceiver<Command>) -> ashpd::Result<()> {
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
    let mut changed = portal.receive_shortcuts_changed().await?;
    let mut next = commands.recv().await;
    while let Some(command) = next.take() {
        let Command::Bind(hotkey) = command else { continue };
        let session = portal.create_session().await?;
        let trigger = xdg_trigger(&hotkey);
        let shortcut = NewShortcut::new(SHORTCUT_ID, DESCRIPTION).preferred_trigger(trigger.as_str());
        match portal.bind_shortcuts(&session, &[shortcut], None).await.and_then(|r| r.response()) {
            Ok(bound) => match bound.shortcuts().iter().find(|s| s.id() == SHORTCUT_ID) {
                Some(s) => {
                    log(
                        app,
                        format!("Overlay hotkey bound by the desktop: {} (asked for {trigger})", s.trigger_description()),
                    );
                    set_bound(app, Some(s.trigger_description().to_string()));
                }
                None => {
                    log(app, format!("Overlay hotkey {trigger}: the desktop bound nothing"));
                    set_bound(app, None);
                }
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
                event = changed.next() => match event {
                    Some(c) => {
                        if let Some(s) = c.shortcuts().iter().find(|s| s.id() == SHORTCUT_ID) {
                            log(app, format!("Overlay hotkey changed on the desktop: {}", s.trigger_description()));
                            set_bound(app, Some(s.trigger_description().to_string()));
                        }
                    }
                    None => return Ok(()),
                },
                command = commands.recv() => match command {
                    Some(Command::Configure) => configure_now(app, &portal, &session).await,
                    Some(bind) => {
                        next = Some(bind);
                        break;
                    }
                    None => return Ok(()),
                },
            }
        }
        let _ = session.close().await;
    }
    Ok(())
}

/// The portal's ConfigureShortcuts (version 2; ashpd 0.11 doesn't have it), else
/// KDE's shortcut settings. Called through ashpd's proxy: the portal accepts a
/// session only from the connection that made it.
async fn configure_now(app: &AppHandle, portal: &GlobalShortcuts<'_>, session: &Session<'_, GlobalShortcuts<'_>>) {
    let proxy: &zbus::Proxy = portal;
    let call = async {
        let version: u32 = proxy.get_property("version").await.unwrap_or(1);
        if version < 2 {
            return Err(zbus::Error::Unsupported);
        }
        let options: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
        proxy.call_method("ConfigureShortcuts", &(session, "", options)).await.map(|_| ())
    };
    match call.await {
        Ok(()) => log(app, "Overlay hotkey: opened the desktop's shortcut settings".into()),
        Err(e) => match std::process::Command::new("systemsettings").arg("kcm_keys").spawn() {
            Ok(_) => log(app, format!("Overlay hotkey: portal can't configure ({e}); opened KDE's shortcut settings")),
            Err(e2) => log(app, format!("Overlay hotkey: can't open the shortcut settings: {e}; systemsettings: {e2}")),
        },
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
