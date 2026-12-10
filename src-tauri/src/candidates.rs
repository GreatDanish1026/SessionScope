//! "Track this as a game?": an app the library does not know that stays full
//! screen in the foreground for 30 s while keeping its GPU's 3D engine busy.
//! The GPU test leaves out full-screen video, slideshows and the desktop.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// How long the app must stay full screen in front.
pub const NEEDED_MS: i64 = 30_000;
/// Average 3D-engine use of the app's process over that time.
pub const MIN_GPU_3D_PCT: f64 = 5.0;

/// Apps that go full screen but are not games (lower-case exe names).
const NOT_GAMES: &[&str] = &[
    "explorer.exe",
    "applicationframehost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "lockapp.exe",
    "textinputhost.exe",
    "dwm.exe",
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "opera_gx.exe",
    "vivaldi.exe",
    "arc.exe",
    "vlc.exe",
    "mpc-hc64.exe",
    "mpc-hc.exe",
    "mpc-be64.exe",
    "potplayermini64.exe",
    "mpv.exe",
    "wmplayer.exe",
    "video.ui.exe",
    "photos.exe",
    "microsoft.media.player.exe",
    "plex.exe",
    "kodi.exe",
    "obs64.exe",
    "discord.exe",
    "steam.exe",
    "steamwebhelper.exe",
    "epicgameslauncher.exe",
    "galaxyclient.exe",
    "eadesktop.exe",
    "upc.exe",
    "ubisoftconnect.exe",
    "battle.net.exe",
    "powerpnt.exe",
    "winword.exe",
    "excel.exe",
    "acrobat.exe",
    "code.exe",
    "devenv.exe",
    "windowsterminal.exe",
    "claude.exe",
    "sessionscope.exe",
    "lossless scaling.exe",
    "wallpaper32.exe",
    "wallpaper64.exe",
];

/// An app offered as a game.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub pid: u32,
    pub exe: String,
    pub path: String,
    /// Suggested game name (editable before tracking).
    pub name: String,
}

/// What is in front right now.
pub struct Foreground {
    pub pid: u32,
    pub exe: String,
    pub path: Option<PathBuf>,
    pub fullscreen: bool,
}

/// Apps that can never be offered, whatever they do.
pub fn eligible(exe: &str, path: &Path) -> bool {
    let lower = exe.to_lowercase();
    if crate::matcher::is_helper(&lower) || NOT_GAMES.contains(&lower.as_str()) || !lower.ends_with(".exe") {
        return false;
    }
    let full = crate::library::normalize_dir(path);
    let windows = std::env::var("SystemRoot").map(|w| crate::library::normalize_dir(Path::new(&w))).unwrap_or_else(|_| r"c:\windows".into());
    // Windows itself; Store apps (Xbox games are found by the library scan).
    !(full.starts_with(&format!("{windows}\\")) || full.contains(r"\windowsapps\"))
}

#[derive(Default)]
pub struct Detector {
    /// (pid, since, 3D-engine readings) of the app being watched.
    watching: Option<(u32, i64, Vec<f64>)>,
    /// Exe paths offered this run (asked once per run, answered or not).
    offered: HashSet<String>,
}

impl Detector {
    /// One tick. `gpu_3d` is the app's 3D-engine use this second, if known.
    /// Returns the app once it qualifies (once per exe per run).
    pub fn tick(&mut self, now: i64, fg: Option<&Foreground>, gpu_3d: Option<f64>) -> Option<Candidate> {
        let Some(fg) = fg.filter(|f| f.fullscreen) else {
            self.watching = None;
            return None;
        };
        let path = fg.path.as_ref()?;
        let key = crate::library::normalize_dir(path);
        if self.offered.contains(&key) || !eligible(&fg.exe, path) {
            self.watching = None;
            return None;
        }
        match &mut self.watching {
            Some((pid, _, readings)) if *pid == fg.pid => readings.extend(gpu_3d),
            _ => self.watching = Some((fg.pid, now, gpu_3d.into_iter().collect())),
        }
        let (_, since, readings) = self.watching.as_ref()?;
        if now - since < NEEDED_MS || readings.len() < 5 {
            return None;
        }
        let average = readings.iter().sum::<f64>() / readings.len() as f64;
        if average < MIN_GPU_3D_PCT {
            return None;
        }
        self.offered.insert(key);
        self.watching = None;
        Some(Candidate {
            pid: fg.pid,
            exe: fg.exe.clone(),
            path: path.to_string_lossy().to_string(),
            name: crate::games::guess_game_name(path),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fg(pid: u32, exe: &str, path: &str, fullscreen: bool) -> Foreground {
        Foreground { pid, exe: exe.into(), path: Some(PathBuf::from(path)), fullscreen }
    }

    #[test]
    fn offers_a_busy_fullscreen_app_after_30_seconds_once() {
        let mut d = Detector::default();
        let game = fg(10, "Game.exe", r"D:\Odd Games\Some Game\Binaries\Win64\Game.exe", true);
        let mut offered = None;
        for s in 0..=31 {
            if let Some(c) = d.tick(s * 1000, Some(&game), Some(60.0)) {
                offered = Some((s, c));
            }
        }
        let (at, c) = offered.expect("offered");
        assert_eq!(at, 30);
        assert_eq!(c.name, "Some Game"); // Binaries\Win64 skipped
        // Never twice in one run.
        for s in 32..100 {
            assert_eq!(d.tick(s * 1000, Some(&game), Some(60.0)), None);
        }
    }

    #[test]
    fn video_windows_and_known_apps_are_not_offered() {
        let mut d = Detector::default();
        // Full screen but the GPU's 3D engine stays idle (video, slideshow).
        let video = fg(11, "Player.exe", r"D:\Apps\Player\Player.exe", true);
        // A known non-game.
        let browser = fg(12, "chrome.exe", r"C:\Program Files\Google\Chrome\Application\chrome.exe", true);
        // Windowed.
        let windowed = fg(13, "Tool.exe", r"D:\Apps\Tool\Tool.exe", false);
        for s in 0..60 {
            assert_eq!(d.tick(s * 1000, Some(&video), Some(1.0)), None);
        }
        for s in 0..60 {
            assert_eq!(d.tick(s * 1000, Some(&browser), Some(90.0)), None);
            assert_eq!(d.tick(s * 1000, Some(&windowed), Some(90.0)), None);
        }
        assert!(!eligible("notepad.exe", Path::new(r"C:\Windows\System32\notepad.exe")));
        assert!(!eligible("App.exe", Path::new(r"C:\Program Files\WindowsApps\Pkg_1.0\App.exe")));
        assert!(!eligible("UnityCrashHandler64.exe", Path::new(r"D:\G\UnityCrashHandler64.exe")));
    }

    #[test]
    fn leaving_full_screen_starts_the_count_again() {
        let mut d = Detector::default();
        let game = fg(10, "Game.exe", r"D:\G\Game.exe", true);
        let alt_tabbed = fg(20, "explorer.exe", r"C:\Windows\explorer.exe", true);
        for s in 0..20 {
            assert_eq!(d.tick(s * 1000, Some(&game), Some(50.0)), None);
        }
        d.tick(20_000, Some(&alt_tabbed), None);
        for s in 21..50 {
            assert_eq!(d.tick(s * 1000, Some(&game), Some(50.0)), None, "second {s}");
        }
        assert!(d.tick(51_000, Some(&game), Some(50.0)).is_some());
    }
}
