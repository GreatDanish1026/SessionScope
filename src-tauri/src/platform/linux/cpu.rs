//! CPU load, RAM and the CPU's name: stand-ins until /proc (step 3).

pub struct Cores;
impl Cores {
    pub fn new() -> Self {
        Cores
    }
    pub fn count(&self) -> usize {
        1
    }
    pub fn sample(&mut self) -> Option<(f64, f64)> {
        None
    }
}
pub fn ram_used_mb() -> Option<f64> {
    None
}
pub fn ram_total_mb() -> Option<f64> {
    None
}

pub fn name() -> Option<String> {
    None
}
