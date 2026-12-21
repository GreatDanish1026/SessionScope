//! Linux. Most areas are stand-ins for now (step 2 of the Linux plan in
//! CLAUDE.md); the Linux back ends replace them in step 3.

pub mod nvdrs;
pub mod procs;
pub mod system;
pub mod version;
pub mod autostart;
pub mod notify;
pub mod gpu;
pub mod rtss;
pub mod cpu;
pub mod nvml;
pub mod pccheck;
pub mod window;
pub mod ingame;
pub mod sensors;
pub mod capture;
pub mod hotkey;
pub mod install;
pub mod open;
