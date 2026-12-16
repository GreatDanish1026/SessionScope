//! Everything that talks to the operating system, one folder per OS: the
//! rest of the crate is the same on every platform and calls in here as
//! `crate::platform::<area>::...`. Each OS module offers the same items with
//! the same signatures; where an OS has nothing to offer (NVIDIA driver
//! settings on Linux, say) its module says so through the return values.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("SessionScope runs on Windows and Linux only.");
