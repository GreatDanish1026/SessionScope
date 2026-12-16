//! Process enumeration: a cheap list of every process each tick, full image
//! paths and memory only for processes we have not seen before or that belong
//! to a game (see platform::procs).

pub use crate::platform::procs::{cpu_time, image_path, read_bytes, snapshot, working_set};

#[derive(Debug, Clone)]
pub struct ProcEntry {
    pub pid: u32,
    pub exe: String,
}
