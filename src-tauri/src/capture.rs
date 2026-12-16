//! Frame capture for one running game, into `SessionFrames`: PresentMon on
//! Windows, the SessionScope Vulkan layer's shared memory on Linux (see
//! platform::capture). `source` says whether capture can run at all;
//! `Capture::start` follows the game's processes by exe name.

pub use crate::platform::capture::{source, Capture, Source};
