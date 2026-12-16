//! Windows notifications under SessionScope's own name.
//!
//! A toast names its sender from an AppUserModelID that Windows knows. An
//! installed app gets one from its Start menu shortcut; to work the same in
//! every build (portable, dev, before the shortcut exists) the ID is also
//! registered per user under HKCU\Software\Classes\AppUserModelId with the
//! app's name and icon. No administrator rights needed.

use std::path::Path;

use tauri::{AppHandle, Emitter};

use crate::notify::PENDING_OPEN;

fn app_id(app: &AppHandle) -> String {
    app.config().identifier.clone()
}

/// Registers the app ID with SessionScope's name and icon (idempotent).
pub fn register(app: &AppHandle, data_dir: &Path) -> Result<(), String> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let icon = data_dir.join("notification-icon.png");
    std::fs::write(&icon, include_bytes!("../../../icons/128x128@2x.png"))
        .map_err(|e| format!("Could not write the notification icon: {e}"))?;
    let path = format!(r"Software\Classes\AppUserModelId\{}", app_id(app));
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(&path)
        .map_err(|e| format!("Could not register notifications: {e}"))?;
    key.set_value("DisplayName", &"SessionScope")
        .and_then(|_| key.set_value("IconUri", &icon.display().to_string()))
        .and_then(|_| key.set_value("IconBackgroundColor", &"FF141821"))
        .map_err(|e| format!("Could not register notifications: {e}"))
}

/// Shows a toast; clicking it opens `open_session` in the main window.
pub fn show(app: &AppHandle, title: &str, body: &str, open_session: Option<i64>) -> Result<(), String> {
    use tauri_winrt_notification::{Duration, Sound, Toast};
    let handle = app.clone();
    Toast::new(&app_id(app))
        .title(title)
        .text1(body)
        .sound(Some(Sound::Default))
        .duration(Duration::Short)
        .on_activated(move |_| {
            if let Some(id) = open_session {
                if let Ok(mut p) = PENDING_OPEN.lock() {
                    *p = Some(id);
                }
            }
            let handle2 = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                crate::shell::show_main(&handle2);
                if let Some(id) = open_session {
                    let _ = handle2.emit("open-session", id);
                }
            });
            Ok(())
        })
        .show()
        .map_err(|e| format!("Windows refused the notification: {e}"))
}
