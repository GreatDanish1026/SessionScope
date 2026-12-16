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

use crate::applog::AppLog;
use crate::framestats::{parse_row, Columns, SessionFrames};
use crate::games::now_ms;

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
        command.args([
            "--output_stdout",
            "--no_console_stats",
            "--stop_existing_session",
            // Input tracking: keyboard/mouse event times only (never which
            // key), for input-to-photon latency. PC latency needs games with
            // latency markers (NVIDIA Reflex, Intel XeLL).
            "--track_frame_type",
            "--track_pc_latency",
            "--session_name",
            session_name,
        ]);
        for exe in exe_names {
            command.args(["--process_name", exe]);
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start PresentMon: {e}"))?;

        let stdout = child.stdout.take().ok_or("PresentMon has no output")?;
        let stderr = child.stderr.take();
        let name = session_name.to_string();
        let reader = std::thread::Builder::new()
            .name(format!("{session_name}-reader"))
            .spawn(move || {
                if let Some(stderr) = stderr {
                    // Surface PresentMon's own errors (e.g. missing rights) in our log.
                    let log = log.clone();
                    let name = name.clone();
                    std::thread::spawn(move || {
                        for line in BufReader::new(stderr).lines().map_while(Result::ok).take(20) {
                            let line = line.trim();
                            if line.starts_with("error") {
                                log.line(format!("  PresentMon ({name}): {line}"));
                            }
                        }
                    });
                }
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
        })
    }

    /// True while PresentMon is still running.
    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Stops PresentMon and its ETW session (killing the process alone would
    /// leave the trace session running in the kernel).
    pub fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = hidden(&self.presentmon)
            .args(["--terminate_existing_session", "--session_name", &self.session_name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
