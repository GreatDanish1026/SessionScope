//! NVML: stand-in until libnvidia-ml.so.1 is loaded with dlopen (step 3).

use crate::telemetry::GpuReading;
pub struct NvDevice {
    pub name: String,
}
pub struct Nvml {
    pub devices: Vec<NvDevice>,
    pub driver: Option<String>,
}
impl Nvml {
    pub fn load() -> Option<Nvml> {
        None
    }
    pub fn largest(&self) -> usize {
        0
    }
    pub fn find(&self, _: Option<(u32, u32)>, _: &str) -> Option<usize> {
        None
    }
    pub fn read(&self, _: usize) -> GpuReading {
        GpuReading::default()
    }
}
