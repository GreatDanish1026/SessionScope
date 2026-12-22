//! Windows: runs PresentMon for one game and streams its CSV into
//! `SessionFrames`.
//!
//! One PresentMon per game, filtered to that game's exe names, with its own
//! ETW session name ("SessionScope-<game id>") so several games or a stale
//! session from a crash never collide (`--stop_existing_session`).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::applog::AppLog;
use crate::framestats::{parse_row, Columns, SessionFrames};
use crate::games::now_ms;

/// Presents PresentMon can follow at once (a power of 2). Its default of 2048
/// overflows in games with very many present events: GTA IV at 290 fps was
/// recorded as 30 fps with stutter.
const PRESENT_RING_SIZE: &str = "65536";

/// How long PresentMon gets to finish by itself once its trace session ended.
const EXIT_WAIT: Duration = Duration::from_secs(3);

/// PresentMon messages logged per capture, at most.
const MESSAGES_MAX: usize = 20;

fn arguments(session_name: &str, exe_names: &[String]) -> Vec<String> {
    let mut args: Vec<String> = [
        "--output_stdout",
        "--no_console_stats",
        "--stop_existing_session",
        // Input tracking: keyboard/mouse event times only (never which
        // key), for input-to-photon latency. PC latency needs games with
        // latency markers (NVIDIA Reflex, Intel XeLL).
        "--track_frame_type",
        "--track_pc_latency",
        "--set_circular_buffer_size",
        PRESENT_RING_SIZE,
        "--session_name",
        session_name,
    ]
    .map(String::from)
    .to_vec();
    for exe in exe_names {
        args.extend(["--process_name".to_string(), exe.clone()]);
    }
    args
}

/// A line PresentMon wrote to stderr that matters for the frame data.
#[derive(Debug, PartialEq)]
enum Message {
    Error,
    /// "N ETW buffers / events were lost."
    EventsLost,
    /// "N overflowed present events detected.": frames are missing.
    Overflow(u64),
}

/// None for the rest (the standing notice about elevated rights, say).
fn message(line: &str) -> Option<Message> {
    if line.starts_with("error") {
        return Some(Message::Error);
    }
    let (count, what) = line.strip_prefix("warning: ")?.split_once(' ')?;
    let count: u64 = count.parse().ok()?;
    if what.starts_with("overflowed present events") {
        Some(Message::Overflow(count))
    } else if what.starts_with("ETW ") && what.contains(" lost") {
        Some(Message::EventsLost)
    } else {
        None
    }
}

fn hidden(program: &Path) -> Command {
    let mut command = Command::new(program);
    crate::platform::procs::no_console_window(&mut command);
    command
}

/// What a capture needs: the verified PresentMon.
pub type Source = PathBuf;

pub fn source(app: &tauri::AppHandle) -> Result<Source, String> {
    crate::presentmon::verified_path(app)
}

pub struct Capture {
    child: Child,
    presentmon: PathBuf,
    session_name: String,
    reader: Option<JoinHandle<()>>,
    messages: Option<JoinHandle<()>>,
}

impl Capture {
    pub fn start(
        presentmon: &Path,
        session_name: &str,
        exe_names: &[String],
        frames: Arc<Mutex<SessionFrames>>,
        log: AppLog,
    ) -> Result<Capture, String> {
        let mut command = hidden(presentmon);
        let mut child = command
            .args(arguments(session_name, exe_names))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start PresentMon: {e}"))?;

        let stdout = child.stdout.take().ok_or("PresentMon has no output")?;
        // PresentMon's own errors (e.g. missing rights) and lost data go to our
        // log. Read to the end: it reports lost data when it exits.
        let messages = child.stderr.take().map(|stderr| {
            let name = session_name.to_string();
            let frames = frames.clone();
            std::thread::spawn(move || {
                let mut logged = 0;
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let line = line.trim();
                    let Some(kind) = message(line) else { continue };
                    if let Message::Overflow(count) = kind {
                        if let Ok(mut f) = frames.lock() {
                            f.add_overflowed(count);
                        }
                    }
                    if logged < MESSAGES_MAX || kind != Message::Error {
                        logged += 1;
                        log.line(format!("  PresentMon ({name}): {line}"));
                    }
                }
            })
        });
        let reader = std::thread::Builder::new()
            .name(format!("{session_name}-reader"))
            .spawn(move || {
                frames.lock().map(|mut f| f.new_stream()).ok();
                let mut columns: Option<Columns> = None;
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if line.starts_with("Application,") {
                        columns = Columns::from_header(&line);
                        continue;
                    }
                    let Some(cols) = &columns else { continue };
                    if let Some(frame) = parse_row(cols, &line) {
                        if let Ok(mut f) = frames.lock() {
                            f.push(frame, now_ms());
                        }
                    }
                }
            })
            .map_err(|e| format!("Could not start the PresentMon reader: {e}"))?;

        Ok(Capture {
            child,
            presentmon: presentmon.to_path_buf(),
            session_name: session_name.to_string(),
            reader: Some(reader),
            messages,
        })
    }

    /// True while PresentMon is still running.
    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Stops PresentMon by ending its ETW session: it then writes its last
    /// frames, reports lost data and exits. Killed only if it doesn't (killing
    /// alone would also leave the trace session running in the kernel).
    pub fn stop(mut self) {
        let _ = hidden(&self.presentmon)
            .args(["--terminate_existing_session", "--session_name", &self.session_name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let until = Instant::now() + EXIT_WAIT;
        while self.is_running() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill(); // no effect once it has exited
        let _ = self.child.wait();
        for thread in [self.reader.take(), self.messages.take()].into_iter().flatten() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_set_a_larger_ring_and_every_exe() {
        let args = arguments("SessionScope-7", &["Launcher.exe".into(), "GTAIV.exe".into()]);
        let value = |name: &str| {
            let i = args.iter().position(|a| a == name).expect(name);
            args[i + 1].as_str()
        };
        // PresentMon refuses to start when the size is not a power of 2.
        let ring: u32 = value("--set_circular_buffer_size").parse().unwrap();
        assert!(ring.is_power_of_two() && ring > 2048);
        assert_eq!(value("--session_name"), "SessionScope-7");
        let exes: Vec<&str> = args.windows(2).filter(|w| w[0] == "--process_name").map(|w| w[1].as_str()).collect();
        assert_eq!(exes, ["Launcher.exe", "GTAIV.exe"]);
    }

    #[test]
    fn recognises_errors_and_lost_data() {
        assert_eq!(
            message("warning: 11812345 overflowed present events detected. This could be due to a high-fps application."),
            Some(Message::Overflow(11_812_345))
        );
        assert_eq!(message("warning: 12 ETW events were lost."), Some(Message::EventsLost));
        assert_eq!(message("warning: 3 ETW buffers were lost."), Some(Message::EventsLost));
        assert_eq!(message("error: failed to start trace session: access denied."), Some(Message::Error));
        // Every unelevated start says this; the rest of the overflow warning is advice.
        assert_eq!(message("warning: PresentMon requires elevated privilege in order to query processes that are"), None);
        assert_eq!(message("Consider increasing the present event circular buffer size to a value larger"), None);
        assert_eq!(message(""), None);
    }

    /// Records a running program with the bundled PresentMon (its window must be
    /// visible: PresentMon holds back frames that never reach the screen):
    /// `SS_EXE=GTAIV.exe SS_SECONDS=20 cargo test --lib records_a_running_program -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a running game or test program"]
    fn records_a_running_program() {
        let exe = std::env::var("SS_EXE").expect("SS_EXE");
        let seconds = std::env::var("SS_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(10);
        let presentmon = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/tools")
            .join(crate::presentmon::PROVIDER_FILE);
        let dir = tempfile::tempdir().unwrap();
        let log = AppLog::new(dir.path().join("test.log"));
        let frames = Arc::new(Mutex::new(SessionFrames::new(now_ms())));
        let session = format!("SessionScope-test-{}", std::process::id());
        let mut capture = Capture::start(&presentmon, &session, &[exe], frames.clone(), log).unwrap();
        std::thread::sleep(Duration::from_secs(seconds));
        assert!(capture.is_running(), "PresentMon exited early");
        let stopping = Instant::now();
        capture.stop();
        println!("stopped in {} ms", stopping.elapsed().as_millis());
        println!("log: {}", std::fs::read_to_string(dir.path().join("test.log")).unwrap_or_default());
        let mut frames = frames.lock().unwrap();
        frames.close_all();
        let summary = frames.summary();
        println!("{summary:#?}");
        assert!(summary.frames_presented > 0, "no frames recorded");
        assert_eq!(summary.overflowed, 0, "PresentMon's present ring overflowed");
    }
}
