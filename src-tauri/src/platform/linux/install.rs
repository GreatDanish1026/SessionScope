//! What the Linux app puts in the user's home at startup, so an AppImage works
//! without `make install` or root:
//!
//! - the Vulkan layer (bundled as resources `layer/`): the library in
//!   ~/.local/share/sessionscope/lib64 and its manifest in
//!   ~/.local/share/vulkan/implicit_layer.d, as linux-layer's `make install` does;
//! - when running from an AppImage, a desktop entry with SessionScope's app id
//!   (the shortcut portal needs it to register the app) and its icon.
//!
//! Files are only written when they changed, through a temporary file and a
//! rename: a game with the old layer loaded keeps the old file.

use std::path::{Path, PathBuf};

use tauri::{path::BaseDirectory, AppHandle, Manager};

const APP_ID: &str = "com.greatdanish.sessionscope";

fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

/// Writes `bytes` to `path` unless it already holds them. True when written.
fn write_if_changed(path: &Path, bytes: &[u8], mode: u32) -> Result<bool, String> {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(".{}.new", path.file_name().and_then(|n| n.to_str()).unwrap_or("file")));
    std::fs::write(&tmp, bytes).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
    std::fs::rename(&tmp, path).map_err(|e| format!("could not replace {}: {e}", path.display()))?;
    Ok(true)
}

/// Installs or updates the Vulkan layer from the app's resources. Returns what it did, for the log.
pub fn layer(app: &AppHandle) -> Result<String, String> {
    let resource = |name: &str| {
        app.path()
            .resolve(format!("layer/{name}"), BaseDirectory::Resource)
            .map_err(|e| format!("no resource {name}: {e}"))
            .and_then(|p| std::fs::read(&p).map_err(|e| format!("could not read {}: {e}", p.display())))
    };
    let library = resource("libSessionScopeLayer.so")?;
    let template = String::from_utf8(resource("sessionscope_layer.json.in")?).map_err(|e| e.to_string())?;
    let data = data_home().ok_or("no HOME")?;
    let prefix = data.join("sessionscope");
    // $LIB is left for the loader (lib64 for 64-bit games), as `make install` writes it.
    let manifest = template.replace("@LIBRARY@", &format!("{}/$LIB/libSessionScopeLayer.so", prefix.display()));
    let lib_written = write_if_changed(&prefix.join("lib64/libSessionScopeLayer.so"), &library, 0o755)?;
    let json_written = write_if_changed(
        &data.join("vulkan/implicit_layer.d/sessionscope_layer.json"),
        manifest.as_bytes(),
        0o644,
    )?;
    Ok(match (lib_written, json_written) {
        (false, false) => "up to date".into(),
        (true, false) => "library updated".into(),
        (false, true) => "manifest written".into(),
        (true, true) => "installed".into(),
    })
}

/// From an AppImage: a desktop entry and icon under SessionScope's app id, so the
/// desktop knows the app (shortcut portal, menu, notifications). None otherwise.
pub fn desktop_entry() -> Result<Option<String>, String> {
    let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) else {
        return Ok(None);
    };
    let data = data_home().ok_or("no HOME")?;
    let mut exec = String::from("\"");
    for c in appimage.display().to_string().chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            exec.push('\\');
        }
        exec.push(c);
    }
    exec.push('"');
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=SessionScope\nGenericName=Game performance tracker\nComment=Records frame times, CPU, GPU and temperatures while you play\nExec={exec}\nIcon={APP_ID}\nTerminal=false\nCategories=Game;\nStartupWMClass=sessionscope\n"
    );
    let icon = include_bytes!("../../../icons/128x128@2x.png");
    let wrote_entry = write_if_changed(&data.join(format!("applications/{APP_ID}.desktop")), entry.as_bytes(), 0o644)?;
    let wrote_icon = write_if_changed(&data.join(format!("icons/hicolor/256x256/apps/{APP_ID}.png")), icon, 0o644)?;
    Ok(Some(if wrote_entry || wrote_icon { format!("written for {}", appimage.display()) } else { "up to date".into() }))
}
