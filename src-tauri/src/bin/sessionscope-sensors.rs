// The elevated CPU-temperature helper (see src/sensors.rs). No console window.
#![windows_subsystem = "windows"]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(sessionscope_lib::sensors::cli(&args));
}
