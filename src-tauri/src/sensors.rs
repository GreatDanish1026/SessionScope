//! CPU temperature through the PawnIO driver.
//!
//! PawnIO only accepts administrators, so the reading happens in a helper
//! (SessionScope's own exe started with `--sensors-helper`) run elevated by a
//! scheduled task that the one-time setup registers (one UAC prompt). Setup
//! copies the exe (as `sessionscope-sensors.exe`) and the signed PawnIO
//! modules into Program Files first: an elevated task must never run a file
//! that an unelevated program could replace.
//!
//! The helper publishes readings once a second in a small shared memory
//! block that the app (unelevated) reads, and exits when SessionScope is no
//! longer running. It takes no input from the app.

use std::path::{Path, PathBuf};

pub const TASK_NAME: &str = "SessionScope Sensors";
pub const HELPER_EXE: &str = "sessionscope-sensors.exe";
pub const PROTOCOL: u32 = 1;

use crate::platform::sensors::program_files;
pub use crate::platform::sensors::{helper_main, hold_app_mutex, run_elevated, system_tool, windows_dir, Reader};

/// What the helper reports besides the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum HelperStatus {
    Ok = 0,
    PawnIoMissing = 1,
    ModuleMissing = 2,
    UnsupportedCpu = 3,
    DriverError = 4,
}

/// A reading the app can use.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub status: HelperStatus,
    pub cpu_c: Option<f64>,
    pub ccd_c: Vec<f64>,
    pub age_ms: i64,
}

/// Where setup puts the helper (admin-only folder).
pub fn installed_dir() -> PathBuf {
    program_files().join("SessionScope").join("Sensors")
}

pub fn pawnio_installed() -> bool {
    pawnio_lib_path().is_file()
}

pub(crate) fn pawnio_lib_path() -> PathBuf {
    program_files().join("PawnIO").join("PawnIOLib.dll")
}

// ------------------------------------------------------------------ CPU id

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cpu {
    /// AMD Zen (family 17h and later): Tctl through SMN, CCD temperatures.
    AmdZen { family: u32, model: u32 },
    /// Intel Core: package temperature through MSRs.
    Intel,
    Other,
}

pub fn detect_cpu() -> Cpu {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let v = __cpuid(0);
        let mut vendor = [0u8; 12];
        vendor[0..4].copy_from_slice(&v.ebx.to_le_bytes());
        vendor[4..8].copy_from_slice(&v.edx.to_le_bytes());
        vendor[8..12].copy_from_slice(&v.ecx.to_le_bytes());
        let sig = __cpuid(1).eax;
        let base_family = (sig >> 8) & 0xF;
        let family = if base_family == 0xF { base_family + ((sig >> 20) & 0xFF) } else { base_family };
        let model = ((sig >> 4) & 0xF) | (((sig >> 16) & 0xF) << 4);
        match &vendor {
            b"AuthenticAMD" if family >= 0x17 => Cpu::AmdZen { family, model },
            b"GenuineIntel" => Cpu::Intel,
            _ => Cpu::Other,
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    Cpu::Other
}

/// SMN address of the first CCD temperature register, if the chip has CCDs.
pub(crate) fn ccd_base(cpu: Cpu) -> Option<u32> {
    match cpu {
        // Zen 4 desktop (Raphael), Zen 5 desktop (Granite Ridge)
        Cpu::AmdZen { family: 0x19, model: 0x60..=0x6F } | Cpu::AmdZen { family: 0x1A, model: 0x40..=0x4F } => Some(0x0005_9B08),
        // Zen 2 / Zen 3 desktop and server (Matisse, Vermeer, Rome, Milan)
        Cpu::AmdZen { family: 0x17, model: 0x31 | 0x71 } | Cpu::AmdZen { family: 0x19, model: 0x01 | 0x21 } => {
            Some(0x0005_9954)
        }
        _ => None,
    }
}

/// Tctl from the THM_TCON_CUR_TMP register.
pub fn amd_tctl(raw: u32) -> f64 {
    let mut t = ((raw >> 21) & 0x7FF) as f64 * 0.125;
    if raw & 0x80000 != 0 {
        t -= 49.0;
    }
    t
}

/// One CCD temperature register; None when the CCD is absent.
pub fn amd_ccd(raw: u32) -> Option<f64> {
    (raw & 0x800 != 0).then(|| (raw & 0x7FF) as f64 * 0.125 - 49.0)
}

/// Intel package temperature from IA32_TEMPERATURE_TARGET and
/// IA32_PACKAGE_THERM_STATUS.
pub fn intel_package(target: u64, status: u64) -> Option<f64> {
    let tjmax = ((target >> 16) & 0xFF) as f64;
    let below = ((status >> 16) & 0x7F) as f64;
    (status & 0x8000_0000 != 0 && tjmax > 0.0).then(|| tjmax - below)
}

/// A plausible temperature (rejects garbage reads).
pub(crate) fn plausible(t: f64) -> Option<f64> {
    (5.0..=125.0).contains(&t).then_some(t)
}

// ------------------------------------------------------------------ Windows

// ------------------------------------------------------------------ setup

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

/// Helper command lines of SessionScope's exe:
/// - `--sensors-helper`: run as the helper (what the scheduled task starts);
/// - `--sensors-install --source DIR --user NAME --result FILE`: elevated
///   setup (copy into Program Files, register the task);
/// - `--sensors-uninstall [--result FILE]`: elevated removal (also run by the
///   uninstaller).
pub fn cli(args: &[String]) -> i32 {
    let result_file = arg(args, "--result").map(PathBuf::from);
    let outcome = match args.first().map(String::as_str) {
        Some("--sensors-install") => match (arg(args, "--source"), arg(args, "--user")) {
            (Some(source), Some(user)) => install(Path::new(source), user),
            _ => Err("missing arguments".into()),
        },
        Some("--sensors-uninstall") => uninstall(),
        Some("--sensors-helper") => return helper_main(),
        _ => Err("unknown command".into()),
    };
    let code = if outcome.is_ok() { 0 } else { 1 };
    if let Some(file) = result_file {
        // Runs elevated and the path is in the user's temp folder: only ever
        // create a new file, never follow a link planted there.
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(file) {
            let _ = f.write_all(outcome.err().unwrap_or_else(|| "ok".into()).as_bytes());
        }
    }
    code
}

fn run_quiet(program: &str, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = std::process::Command::new(system_tool(program));
    cmd.args(args);
    crate::platform::procs::no_console_window(&mut cmd);
    cmd.output().map_err(|e| format!("{program}: {e}"))
}

fn stop_running_helpers() {
    let me = format!("PID ne {}", std::process::id());
    let _ = run_quiet("taskkill.exe", &["/f", "/fi", &me, "/im", HELPER_EXE]);
}

/// The PawnIO modules, built into the exe: the elevated setup never reads
/// them from the user's (writable) app folder.
pub(crate) const MODULES: &[(&str, &[u8])] = &[
    ("AMDFamily17.bin", include_bytes!("../pawnio/AMDFamily17.bin")),
    ("IntelMSR.bin", include_bytes!("../pawnio/IntelMSR.bin")),
];

/// Opens this exe so that nothing can rename, replace or write it while the
/// handle is open: the elevated setup copies exactly the file it runs from,
/// not one swapped in at the same path after the UAC prompt.
fn open_self_locked() -> Result<std::fs::File, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    crate::platform::procs::share_read_only(&mut options);
    options.open(&me).map_err(|e| format!("Could not read the helper: {e}"))
}

/// Elevated: copies the helper and modules into Program Files and registers
/// the scheduled task for `user`. `_source` (the app folder) is no longer
/// read: everything comes from this exe.
fn install(_source: &Path, user: &str) -> Result<(), String> {
    let mut me = open_self_locked()?;
    let dest = installed_dir();
    stop_running_helpers();
    std::fs::create_dir_all(dest.join("pawnio")).map_err(|e| format!("Could not create {}: {e}", dest.display()))?;
    let helper = dest.join(HELPER_EXE);
    let mut out = std::fs::File::create(&helper).map_err(|e| format!("Could not copy the helper: {e}"))?;
    std::io::copy(&mut me, &mut out).map_err(|e| format!("Could not copy the helper: {e}"))?;
    drop(out);
    for (name, bytes) in MODULES {
        std::fs::write(dest.join("pawnio").join(name), bytes).map_err(|e| format!("Could not write {name}: {e}"))?;
    }
    std::fs::write(dest.join("version.txt"), PROTOCOL.to_string()).map_err(|e| e.to_string())?;
    // Task Scheduler reads UTF-16 XML.
    let xml_path = dest.join("task.xml");
    let mut bytes = vec![0xFF, 0xFE];
    for unit in task_xml(user, &helper).encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(&xml_path, bytes).map_err(|e| e.to_string())?;
    let out = run_quiet("schtasks.exe", &["/create", "/tn", TASK_NAME, "/xml", &xml_path.display().to_string(), "/f"]);
    let _ = std::fs::remove_file(&xml_path);
    let out = out?;
    if !out.status.success() {
        return Err(format!("schtasks: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// Elevated: removes the task and the Program Files copy.
fn uninstall() -> Result<(), String> {
    stop_running_helpers();
    let _ = run_quiet("schtasks.exe", &["/delete", "/tn", TASK_NAME, "/f"]);
    let dest = installed_dir();
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| format!("Could not remove {}: {e}", dest.display()))?;
    }
    if let Some(parent) = dest.parent() {
        let _ = std::fs::remove_dir(parent); // only if empty
    }
    Ok(())
}

/// Shared-memory protocol of the helper copy in Program Files, if set up. The
/// copy only needs replacing (one more prompt) when the protocol changes, not
/// with every app update.
pub fn installed_version() -> Option<String> {
    let dir = installed_dir();
    if !dir.join(HELPER_EXE).is_file() {
        return None;
    }
    std::fs::read_to_string(dir.join("version.txt")).ok().map(|v| v.trim().to_string())
}

/// Starts the helper through its task (no prompt: the task already has the
/// rights).
pub fn start_helper() -> Result<(), String> {
    let out = run_quiet("schtasks.exe", &["/run", "/tn", TASK_NAME])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("Could not start the sensor helper: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Task Scheduler XML for the helper: on demand only, highest privileges,
/// the signed-in user's own session, no battery or time limits.
pub fn task_xml(user: &str, helper: &Path) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>SessionScope</Author>
    <Description>Reads the CPU temperature for SessionScope while it runs. Started by SessionScope; exits when it closes.</Description>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{helper}"</Command>
      <Arguments>--sensors-helper</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        user = esc(user),
        helper = esc(&helper.display().to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amd_registers_decode() {
        // 45.5 °C, no range select
        assert_eq!(amd_tctl((364 << 21) as u32), 45.5);
        // range select subtracts 49
        assert_eq!(amd_tctl(((800u32) << 21) | 0x80000), 51.0);
        assert_eq!(amd_ccd(0x800 | 760), Some(46.0));
        assert_eq!(amd_ccd(760), None);
    }

    #[test]
    fn intel_package_decodes() {
        let target = 100u64 << 16;
        let status = 0x8000_0000u64 | (38 << 16);
        assert_eq!(intel_package(target, status), Some(62.0));
        assert_eq!(intel_package(target, 38 << 16), None);
    }

    #[test]
    fn zen4_desktop_has_ccds() {
        assert_eq!(ccd_base(Cpu::AmdZen { family: 0x19, model: 0x61 }), Some(0x59B08));
        assert_eq!(ccd_base(Cpu::AmdZen { family: 0x19, model: 0x21 }), Some(0x59954));
        assert_eq!(ccd_base(Cpu::AmdZen { family: 0x19, model: 0x74 }), None);
    }

    #[test]
    fn task_xml_escapes() {
        let xml = task_xml("PC\\A&B", Path::new(r"C:\Program Files\SessionScope\Sensors\sessionscope-sensors.exe"));
        assert!(xml.contains("<UserId>PC\\A&amp;B</UserId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains(r#"<Command>"C:\Program Files\SessionScope\Sensors\sessionscope-sensors.exe"</Command>"#));
    }
}
