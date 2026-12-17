//! Notifications through the desktop's notification server
//! (org.freedesktop.Notifications, which KDE, GNOME and others serve). A click
//! on one comes back as its "default" action and can open a session, as a
//! Windows toast does.
//!
//! The portal's notifications would need the app id registered, which needs an
//! installed .desktop file; the notification server takes any program.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ashpd::zbus;
use futures_util::StreamExt;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::OnceCell;

use crate::notify::PENDING_OPEN;

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// One connection for calls and signals, made on first use.
static CONNECTION: OnceCell<zbus::Connection> = OnceCell::const_new();
/// The icon file (written by `register`).
static ICON: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Shown notifications that open a session when clicked, by the server's id.
static OPENS: Mutex<Option<HashMap<u32, i64>>> = Mutex::new(None);

async fn proxy() -> zbus::Result<zbus::Proxy<'static>> {
    let conn = CONNECTION.get_or_try_init(zbus::Connection::session).await?.clone();
    zbus::Proxy::new(&conn, SERVICE, PATH, SERVICE).await
}

fn log(app: &AppHandle, line: String) {
    if let Some(state) = app.try_state::<crate::AppState>() {
        state.log.line(line);
    }
}

/// Writes the icon and listens for clicks.
pub fn register(app: &AppHandle, data_dir: &Path) -> Result<(), String> {
    let icon = data_dir.join("notification-icon.png");
    std::fs::write(&icon, include_bytes!("../../../icons/128x128@2x.png"))
        .map_err(|e| format!("Could not write the notification icon: {e}"))?;
    if let Ok(mut i) = ICON.lock() {
        *i = Some(icon);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = listen(&app).await {
            log(&app, format!("Notifications: no clicks from the notification server: {e}"));
        }
    });
    Ok(())
}

async fn listen(app: &AppHandle) -> zbus::Result<()> {
    let proxy = proxy().await?;
    let mut invoked = proxy.receive_signal("ActionInvoked").await?;
    let mut closed = proxy.receive_signal("NotificationClosed").await?;
    loop {
        tokio::select! {
            Some(msg) = invoked.next() => {
                let Ok((id, action)) = msg.body().deserialize::<(u32, String)>() else { continue };
                if action != "default" {
                    continue;
                }
                let session = OPENS.lock().ok().and_then(|mut o| o.as_mut()?.remove(&id));
                if let Some(session) = session {
                    open(app, session);
                }
            }
            Some(msg) = closed.next() => {
                if let Ok((id, _reason)) = msg.body().deserialize::<(u32, u32)>() {
                    if let Ok(mut o) = OPENS.lock() {
                        if let Some(map) = o.as_mut() {
                            map.remove(&id);
                        }
                    }
                }
            }
            else => return Ok(()),
        }
    }
}

fn open(app: &AppHandle, session: i64) {
    if let Ok(mut p) = PENDING_OPEN.lock() {
        *p = Some(session);
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        crate::shell::show_main(&handle);
        let _ = handle.emit("open-session", session);
    });
}

/// Shows a notification; clicking it opens `open_session` in the main window.
pub fn show(app: &AppHandle, title: &str, body: &str, open_session: Option<i64>) -> Result<(), String> {
    let (app, title, body) = (app.clone(), title.to_string(), body.to_string());
    let icon = ICON.lock().ok().and_then(|i| i.clone()).map(|p| p.display().to_string()).unwrap_or_default();
    tauri::async_runtime::spawn(async move {
        let call = async {
            let proxy = proxy().await?;
            // A "default" action: the server calls it when the notification is clicked.
            let actions: Vec<&str> = if open_session.is_some() { vec!["default", "Open"] } else { vec![] };
            let hints: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
            let reply = proxy
                .call_method("Notify", &("SessionScope", 0u32, icon.as_str(), title.as_str(), body.as_str(), actions, hints, -1i32))
                .await?;
            reply.body().deserialize::<u32>()
        };
        match call.await {
            Ok(id) => {
                if let Some(session) = open_session {
                    if let Ok(mut o) = OPENS.lock() {
                        o.get_or_insert_with(HashMap::new).insert(id, session);
                    }
                }
            }
            Err(e) => log(&app, format!("Notifications: the notification server refused: {e}")),
        }
    });
    Ok(())
}
