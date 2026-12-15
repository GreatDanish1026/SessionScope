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

#[cfg(windows)]
mod imp {
    use super::{Source, Value};
    use std::ffi::c_void;

    const STRING_CHARS: usize = 2048;
    const SETTING_SIZE: usize = 12320;
    const SETTING_VER: u32 = 0x0001_3020;
    const APP_SIZE: usize = 20492;
    const APP_VER: u32 = 0x0004_500C;
    const PROFILE_SIZE: usize = 4116;
    const PROFILE_VER: u32 = 0x0001_1014;
    const OK: i32 = 0;
    const SETTING_NOT_FOUND: i32 = -160;
    const PROFILE_NAME_IN_USE: i32 = -164;

    type H = *mut c_void;
    type Status = i32;
    type QueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;

    struct Fns {
        create: unsafe extern "C" fn(*mut H) -> Status,
        destroy: unsafe extern "C" fn(H) -> Status,
        load: unsafe extern "C" fn(H) -> Status,
        save: unsafe extern "C" fn(H) -> Status,
        base: unsafe extern "C" fn(H, *mut H) -> Status,
        find_app: unsafe extern "C" fn(H, *const u16, *mut H, *mut u8) -> Status,
        get: unsafe extern "C" fn(H, H, u32, *mut u8) -> Status,
        set: unsafe extern "C" fn(H, H, *mut u8) -> Status,
        delete_setting: unsafe extern "C" fn(H, H, u32) -> Status,
        create_profile: unsafe extern "C" fn(H, *mut u8, *mut H) -> Status,
        find_profile: unsafe extern "C" fn(H, *const u16, *mut H) -> Status,
        create_app: unsafe extern "C" fn(H, H, *mut u8) -> Status,
        profile_info: unsafe extern "C" fn(H, H, *mut u8) -> Status,
    }

    fn fns() -> Option<&'static Fns> {
        static FNS: std::sync::OnceLock<Option<Fns>> = std::sync::OnceLock::new();
        FNS.get_or_init(|| unsafe {
            use windows_sys::Win32::System::LibraryLoader::{
                GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
            };
            let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
            let module = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module.is_null() {
                return None;
            }
            let qi: QueryInterface = std::mem::transmute(GetProcAddress(module, b"nvapi_QueryInterface\0".as_ptr())?);
            let f = |id: u32| -> Option<*mut c_void> {
                let p = qi(id);
                (!p.is_null()).then_some(p)
            };
            let init: unsafe extern "C" fn() -> Status = std::mem::transmute(f(0x0150_E828)?);
            if init() != OK {
                return None;
            }
            Some(Fns {
                create: std::mem::transmute(f(0x0694_D52E)?),
                destroy: std::mem::transmute(f(0xDAD9_CFF8)?),
                load: std::mem::transmute(f(0x375D_BD6B)?),
                save: std::mem::transmute(f(0xFCBC_7E14)?),
                base: std::mem::transmute(f(0xDA84_66A0)?),
                find_app: std::mem::transmute(f(0xEEE5_66B2)?),
                get: std::mem::transmute(f(0x73BF_8338)?),
                set: std::mem::transmute(f(0x577D_D202)?),
                delete_setting: std::mem::transmute(f(0xE4A2_6362)?),
                create_profile: std::mem::transmute(f(0xCC17_6068)?),
                find_profile: std::mem::transmute(f(0x7E4A_9A0B)?),
                create_app: std::mem::transmute(f(0x4347_A9DE)?),
                profile_info: std::mem::transmute(f(0x61CD_6FD6)?),
            })
        })
        .as_ref()
    }

    fn put_u32(buf: &mut [u8], at: usize, v: u32) {
        buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn get_u32(buf: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(buf[at..at + 4].try_into().unwrap())
    }
    fn put_str(buf: &mut [u8], at: usize, s: &str) {
        for (i, c) in s.encode_utf16().take(STRING_CHARS - 1).enumerate() {
            buf[at + i * 2..at + i * 2 + 2].copy_from_slice(&c.to_le_bytes());
        }
    }
    fn get_str(buf: &[u8], at: usize) -> String {
        let units: Vec<u16> = (0..STRING_CHARS)
            .map(|i| u16::from_le_bytes([buf[at + i * 2], buf[at + i * 2 + 1]]))
            .take_while(|&c| c != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }
    fn wide(s: &str) -> Vec<u16> {
        let mut w = vec![0u16; STRING_CHARS];
        for (i, c) in s.encode_utf16().take(STRING_CHARS - 1).enumerate() {
            w[i] = c;
        }
        w
    }

    /// A loaded copy of the driver's settings; changes are written by `save`.
    pub struct Session {
        f: &'static Fns,
        h: H,
    }

    impl Drop for Session {
        fn drop(&mut self) {
            unsafe { (self.f.destroy)(self.h) };
        }
    }

    impl Session {
        pub fn open() -> Result<Session, String> {
            let f = fns().ok_or("NVIDIA's driver interface (NVAPI) is not available.")?;
            let mut h: H = std::ptr::null_mut();
            unsafe {
                if (f.create)(&mut h) != OK {
                    return Err("Could not open the NVIDIA driver settings.".into());
                }
                let s = Session { f, h };
                if (f.load)(h) != OK {
                    return Err("Could not read the NVIDIA driver settings.".into());
                }
                Ok(s)
            }
        }

        pub fn save(&self) -> Result<(), String> {
            match unsafe { (self.f.save)(self.h) } {
                OK => Ok(()),
                code => Err(format!("The NVIDIA driver did not save the change (NVAPI {code}).")),
            }
        }

        fn base(&self) -> Option<H> {
            let mut p: H = std::ptr::null_mut();
            (unsafe { (self.f.base)(self.h, &mut p) } == OK).then_some(p)
        }

        /// The profile that holds `exe` (NVIDIA's own or a user profile).
        fn app_profile(&self, exe: &str) -> Option<H> {
            let name = wide(&exe.to_lowercase());
            let mut app = vec![0u8; APP_SIZE];
            put_u32(&mut app, 0, APP_VER);
            let mut p: H = std::ptr::null_mut();
            (unsafe { (self.f.find_app)(self.h, name.as_ptr(), &mut p, app.as_mut_ptr()) } == OK).then_some(p)
        }

        pub fn profile_name(&self, exe: &str) -> Option<String> {
            let p = self.app_profile(exe)?;
            let mut info = vec![0u8; PROFILE_SIZE];
            put_u32(&mut info, 0, PROFILE_VER);
            (unsafe { (self.f.profile_info)(self.h, p, info.as_mut_ptr()) } == OK).then(|| get_str(&info, 4))
        }

        /// The game's profile is one NVIDIA made (not the user's or ours).
        pub fn profile_is_predefined(&self, exe: &str) -> bool {
            let Some(p) = self.app_profile(exe) else { return false };
            let mut info = vec![0u8; PROFILE_SIZE];
            put_u32(&mut info, 0, PROFILE_VER);
            (unsafe { (self.f.profile_info)(self.h, p, info.as_mut_ptr()) } == OK) && get_u32(&info, 4104) != 0
        }

        /// NVIDIA's own value of a setting in the game's profile, when it has one.
        pub fn predefined_value(&self, exe: &str, id: u32) -> Option<u32> {
            let p = self.app_profile(exe)?;
            let mut s = vec![0u8; SETTING_SIZE];
            put_u32(&mut s, 0, SETTING_VER);
            if unsafe { (self.f.get)(self.h, p, id, s.as_mut_ptr()) } != OK {
                return None;
            }
            (get_u32(&s, 4116) != 0).then(|| get_u32(&s, 4120))
        }

        fn read(&self, profile: H, id: u32) -> Option<Value> {
            let mut s = vec![0u8; SETTING_SIZE];
            put_u32(&mut s, 0, SETTING_VER);
            match unsafe { (self.f.get)(self.h, profile, id, s.as_mut_ptr()) } {
                OK => Some(Value {
                    value: get_u32(&s, 8220),
                    source: match get_u32(&s, 4108) {
                        0 => Source::Game,
                        1 | 2 => Source::Global,
                        _ => Source::Default,
                    },
                    predefined: get_u32(&s, 4112) != 0,
                }),
                _ => None,
            }
        }

        /// A setting as it applies to `exe`: its profile's, else the global one.
        pub fn game_value(&self, exe: &str, id: u32) -> Option<Value> {
            match self.app_profile(exe) {
                Some(p) => self.read(p, id),
                None => self.global_value(id),
            }
        }

        pub fn global_value(&self, id: u32) -> Option<Value> {
            self.read(self.base()?, id)
        }

        fn write(&self, profile: H, id: u32, value: u32) -> Result<(), String> {
            let mut s = vec![0u8; SETTING_SIZE];
            put_u32(&mut s, 0, SETTING_VER);
            put_u32(&mut s, 4100, id);
            put_u32(&mut s, 4104, 0); // NVDRS_DWORD_TYPE
            put_u32(&mut s, 8220, value);
            match unsafe { (self.f.set)(self.h, profile, s.as_mut_ptr()) } {
                OK => Ok(()),
                code => Err(format!("The NVIDIA driver refused the setting (NVAPI {code}).")),
            }
        }

        /// The profile for `exe`, made when NVIDIA has none: "SessionScope:
        /// <game>" holding the exe.
        fn profile_for(&self, exe: &str, game_name: &str) -> Result<H, String> {
            if let Some(p) = self.app_profile(exe) {
                return Ok(p);
            }
            let name = format!("SessionScope: {game_name}");
            let mut p: H = std::ptr::null_mut();
            let wname = wide(&name);
            if unsafe { (self.f.find_profile)(self.h, wname.as_ptr(), &mut p) } != OK {
                let mut info = vec![0u8; PROFILE_SIZE];
                put_u32(&mut info, 0, PROFILE_VER);
                put_str(&mut info, 4, &name);
                match unsafe { (self.f.create_profile)(self.h, info.as_mut_ptr(), &mut p) } {
                    OK => {}
                    PROFILE_NAME_IN_USE => {
                        return Err(format!("A driver profile named \"{name}\" exists but can't be opened."))
                    }
                    code => return Err(format!("Could not make a driver profile for the game (NVAPI {code}).")),
                }
            }
            let mut app = vec![0u8; APP_SIZE];
            put_u32(&mut app, 0, APP_VER);
            put_str(&mut app, 8, &exe.to_lowercase());
            put_str(&mut app, 4104, game_name);
            match unsafe { (self.f.create_app)(self.h, p, app.as_mut_ptr()) } {
                OK => Ok(p),
                code => Err(format!("Could not add the game to its driver profile (NVAPI {code}).")),
            }
        }

        /// Sets `id` for each of a game's exes; `None` removes the game's own
        /// value (back to NVIDIA's for that game, or the global setting).
        pub fn set_for_game(
            &self,
            exes: &[String],
            game_name: &str,
            id: u32,
            value: Option<u32>,
        ) -> Result<(), String> {
            for exe in exes {
                match value {
                    Some(v) => self.write(self.profile_for(exe, game_name)?, id, v)?,
                    None => {
                        if let Some(p) = self.app_profile(exe) {
                            match unsafe { (self.f.delete_setting)(self.h, p, id) } {
                                OK | SETTING_NOT_FOUND => {}
                                code => return Err(format!("Could not undo the setting (NVAPI {code}).")),
                            }
                        }
                    }
                }
            }
            Ok(())
        }

        pub fn set_global(&self, id: u32, value: u32) -> Result<(), String> {
            self.write(self.base().ok_or("No global driver profile.")?, id, value)
        }
    }
}

#[cfg(windows)]
pub use imp::Session;

#[cfg(not(windows))]
pub struct Session;

#[cfg(not(windows))]
impl Session {
    pub fn open() -> Result<Session, String> {
        Err("Windows only".into())
    }
}
