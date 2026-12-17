//! The overlay hotkey on Windows: Tauri's global shortcut plugin (its handler,
//! set up in lib.rs, toggles the overlay).

use tauri::AppHandle;
use tauri_plugin_global_shortcut::GlobalShortcutExt;

/// SessionScope registers the hotkey itself: Settings edits it.
pub const DESKTOP_OWNED: bool = false;

/// Only where the desktop owns the binding.
pub fn bound() -> Option<String> {
    None
}

/// Only where the desktop owns the binding.
pub fn configure(_app: &AppHandle) -> Result<(), String> {
    Err("the hotkey is set in SessionScope's Settings".into())
}

/// Registers the hotkey at startup.
pub fn start(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    app.global_shortcut().register(hotkey).map_err(|e| e.to_string())
}

/// A changed hotkey: the new one is registered first, so an unusable one
/// (bad text, taken by another app) is refused and the old one kept.
pub fn change(app: &AppHandle, old: &str, new: &str) -> Result<(), String> {
    let shortcuts = app.global_shortcut();
    shortcuts.register(new).map_err(|e| e.to_string())?;
    let _ = shortcuts.unregister(old);
    Ok(())
}

/// A hotkey another program held when SessionScope started (or that was freed
/// since) is taken over once it is free. True when it was registered now.
pub fn reclaim(app: &AppHandle, hotkey: &str) -> bool {
    let shortcuts = app.global_shortcut();
    !shortcuts.is_registered(hotkey) && shortcuts.register(hotkey).is_ok()
}
