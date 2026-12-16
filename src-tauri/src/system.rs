//! Facts about the running process and machine.

#[cfg(windows)]
use crate::platform::system::token_has_group;
pub use crate::platform::system::{is_elevated, join_perf_log_users};

/// Performance Log Users (S-1-5-32-559): members may start the ETW session
/// PresentMon needs without elevation.
pub(crate) const PERF_LOG_USERS_SID: &str = "S-1-5-32-559";

/// How frame capture is allowed for this process.
/// "elevated" | "perf-log-users" | "none"
#[cfg(windows)]
pub fn capture_rights() -> &'static str {
    if is_elevated() {
        "elevated"
    } else if token_has_group(PERF_LOG_USERS_SID) {
        "perf-log-users"
    } else {
        "none"
    }
}

/// Linux needs no rights: frames come from the Vulkan layer once installed.
#[cfg(target_os = "linux")]
pub fn capture_rights() -> &'static str {
    if crate::platform::capture::layer_installed() {
        "vulkan-layer"
    } else {
        "none"
    }
}
