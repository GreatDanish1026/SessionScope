//! GPU readings: stand-ins until NVML and amdgpu sysfs (step 3).

use crate::gpu::{Adapter, Perf};

pub fn adapters() -> Vec<Adapter> {
    Vec::new()
}
pub fn close(_: &[Adapter]) {}
pub fn perf(_: &Adapter) -> Perf {
    Perf::default()
}
pub struct Counters;
impl Counters {
    pub fn open() -> Option<Counters> {
        None
    }
    pub fn collect(&mut self) {}
    pub fn engines(&self) -> Vec<(String, f64)> {
        Vec::new()
    }
    pub fn adapter_memory(&self) -> Vec<(String, f64)> {
        Vec::new()
    }
    pub fn shared_memory(&self) -> Vec<(String, f64)> {
        Vec::new()
    }
}
