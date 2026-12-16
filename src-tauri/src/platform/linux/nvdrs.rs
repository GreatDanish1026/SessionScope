//! NVIDIA driver profile settings are NVAPI, Windows only: `open` fails, so
//! the other methods are never reached. They exist so the callers need no cfg.

use crate::nvdrs::Value;

pub struct Session;

impl Session {
    pub fn open() -> Result<Session, String> {
        Err("NVIDIA driver settings are Windows only.".into())
    }
    pub fn save(&self) -> Result<(), String> {
        Err("NVIDIA driver settings are Windows only.".into())
    }
    pub fn profile_name(&self, _exe: &str) -> Option<String> {
        None
    }
    pub fn profile_is_predefined(&self, _exe: &str) -> bool {
        false
    }
    pub fn predefined_value(&self, _exe: &str, _id: u32) -> Option<u32> {
        None
    }
    pub fn game_value(&self, _exe: &str, _id: u32) -> Option<Value> {
        None
    }
    pub fn global_value(&self, _id: u32) -> Option<Value> {
        None
    }
    pub fn set_for_game(&self, _exes: &[String], _game_name: &str, _id: u32, _value: Option<u32>) -> Result<(), String> {
        Err("NVIDIA driver settings are Windows only.".into())
    }
    pub fn set_global(&self, _id: u32, _value: u32) -> Result<(), String> {
        Err("NVIDIA driver settings are Windows only.".into())
    }
}
