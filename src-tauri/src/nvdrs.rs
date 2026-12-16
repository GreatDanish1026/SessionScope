//! NVIDIA driver settings (the driver's profile database, "DRS", through
//! NVAPI): what a game's profile sets, and per-game changes SessionScope makes
//! on the user's request (frame-rate cap, Resizable BAR). NVAPI comes with the
//! driver (nvapi64.dll) and is loaded at run time; nothing is installed.
//!
//! Layouts and ids are NVIDIA's open-source NVAPI SDK (nvapi.h,
//! nvapi_interface.h, NvApiDriverSettings.h), checked against a build of the
//! header: NVDRS_SETTING 12320 bytes, NVDRS_APPLICATION_V4 20492,
//! NVDRS_PROFILE 4116. Saving needs no administrator rights.

/// Frame Rate Limiter ("Max Frame Rate"), fps; 0 = off.
pub const FRAME_CAP: u32 = 0x1083_5002;
/// Resizable BAR for this profile (1 = on): the id NVIDIA's own profiles use
/// for the games it enables Resizable BAR in.
pub const RESIZABLE_BAR: u32 = 0x000F_00BA;
/// Shader disk cache on/off (global).
pub const SHADER_CACHE: u32 = 0x0019_8FFF;
/// Shader disk cache maximum size in MB (global); 0xFFFFFFFF = unlimited.
pub const SHADER_CACHE_SIZE: u32 = 0x00AC_8497;

/// NVAPI_INVALID_USER_PRIVILEGE: NVIDIA's own profiles (and the global
/// one) can only be changed with administrator rights.
pub const NEEDS_ADMIN: &str = "(NVAPI -137)";

/// Where a setting's value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// Set in the game's own profile (by NVIDIA, the user or SessionScope).
    Game,
    /// The global (base) profile: applies to every game.
    Global,
    /// The driver's default.
    Default,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Value {
    pub value: u32,
    pub source: Source,
    /// The value is NVIDIA's own for this profile (not a user change).
    pub predefined: bool,
}

/// A session on the driver's profile database (see platform::nvdrs).
pub use crate::platform::nvdrs::Session;
