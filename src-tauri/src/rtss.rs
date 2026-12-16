//! Optional output to RivaTuner Statistics Server's on-screen display, for
//! games SessionScope's own overlay cannot cover (exclusive fullscreen).
//! Uses RTSS's documented shared memory ("RTSSSharedMemoryV2"): take a free
//! OSD slot (owner empty), mark it with our owner name, write text, bump the
//! frame counter. Nothing here is needed for SessionScope's own overlay.

pub use crate::platform::rtss::{running, write};

/// One or two OSD lines in RTSS's tag syntax (<C0=RRGGBB> defines a colour,
/// <C0> uses it, <C> resets; <S0=..> sizes).
pub fn format_lines(
    fps: Option<f64>,
    frame_ms: Option<f64>,
    low_1pct: Option<f64>,
    gpu_pct: Option<f64>,
    gpu_temp: Option<f64>,
    cpu_pct: Option<f64>,
) -> String {
    let n = |v: Option<f64>, d: usize| v.map(|v| format!("{v:.d$}")).unwrap_or_else(|| "-".into());
    format!(
        "<C0=3B9CFF><C1=9AA3B5><C2=12B893><C3=F04F95><C4=FF5C5C>\
         <C1>SessionScope <C0>{} <C1>FPS  {} ms  1% {}\n\
         <C2>GPU {}% <C4>{}°C  <C3>CPU {}%<C>",
        n(fps, 0),
        n(frame_ms, 1),
        n(low_1pct, 0),
        n(gpu_pct, 0),
        n(gpu_temp, 0),
        n(cpu_pct, 0)
    )
}
