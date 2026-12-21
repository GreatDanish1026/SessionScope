//! Opening a link, a folder or a file's folder on the Linux desktop (Settings'
//! links, "Open data folder", "Show log file"). Over D-Bus: links through
//! the desktop portal's OpenURI, folders and files through the file
//! manager's org.freedesktop.FileManager1 (Dolphin, Nautilus and others serve
//! it; the file is selected). `xdg-open` is the fallback, started without the
//! AppImage's own library and data paths, which a host program must not get.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ashpd::zbus;

pub enum Place {
    Url(String),
    Folder(PathBuf),
    /// Show a file in its folder.
    File(PathBuf),
}

/// A `file://` URI: bytes other than unreserved ones and '/' percent-encoded.
fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn by_dbus(place: &Place) -> zbus::Result<()> {
    let conn = zbus::Connection::session().await?;
    match place {
        Place::Url(url) => {
            let options: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
            conn.call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.OpenURI"),
                "OpenURI",
                &("", url.as_str(), options),
            )
            .await?;
        }
        Place::Folder(p) | Place::File(p) => {
            let method = if matches!(place, Place::File(_)) { "ShowItems" } else { "ShowFolders" };
            conn.call_method(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                Some("org.freedesktop.FileManager1"),
                method,
                &(vec![file_uri(p)], ""),
            )
            .await?;
        }
    }
    Ok(())
}

fn xdg_open(target: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(target);
    if let Some(appdir) = std::env::var_os("APPDIR").filter(|a| !a.is_empty()) {
        let appdir = appdir.to_string_lossy().into_owned();
        for (k, v) in std::env::vars_os() {
            if v.to_string_lossy().contains(&appdir) {
                cmd.env_remove(k);
            }
        }
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("Could not open it: {e}"))
}

pub async fn open(place: Place) -> Result<(), String> {
    if by_dbus(&place).await.is_ok() {
        return Ok(());
    }
    match &place {
        Place::Url(url) => xdg_open(url),
        Place::Folder(p) => xdg_open(&p.to_string_lossy()),
        Place::File(p) => xdg_open(&p.parent().unwrap_or(p).to_string_lossy()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn file_uris_are_percent_encoded() {
        let p = std::path::Path::new("/home/me/.local/share/com.greatdanish.sessionscope/my log #1.txt");
        assert_eq!(
            super::file_uri(p),
            "file:///home/me/.local/share/com.greatdanish.sessionscope/my%20log%20%231.txt"
        );
    }
}
