//! No ETW and no Performance Log Users on Linux: frame capture comes from
//! the Vulkan layer and needs no rights.

pub fn is_elevated() -> bool {
    false
}

pub fn token_has_group(_sid: &str) -> bool {
    false
}

pub fn join_perf_log_users() -> Result<(), String> {
    Err("Windows only.".into())
}
