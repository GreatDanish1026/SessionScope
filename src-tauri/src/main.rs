// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The same exe is the elevated CPU-temperature helper (src/sensors.rs).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a.starts_with("--sensors-")) {
        std::process::exit(sessionscope_lib::sensors::cli(&args));
    }
    // ... and the elevated NVIDIA driver settings writer (src/gamedriver.rs).
    if args.first().is_some_and(|a| a.starts_with("--nvdrs-")) {
        std::process::exit(sessionscope_lib::gamedriver::cli(&args));
    }
    sessionscope_lib::run()
}
