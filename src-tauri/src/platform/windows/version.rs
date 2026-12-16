//! A file's version resource (GetFileVersionInfoW).

use crate::version::FileInfo;
use std::path::Path;

pub fn file_info(path: &Path) -> Option<FileInfo> {
    use std::ffi::c_void;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};

    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let file = wide(&path.to_string_lossy());
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(file.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(file.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let query = |sub: &str| -> Option<(*const c_void, u32)> {
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let mut len = 0u32;
            (VerQueryValueW(data.as_ptr().cast(), wide(sub).as_ptr(), &mut ptr, &mut len) != 0 && !ptr.is_null() && len > 0)
                .then_some((ptr as *const c_void, len))
        };
        let read_string = |sub: &str| -> Option<String> {
            let (ptr, len) = query(sub)?;
            let chars = std::slice::from_raw_parts(ptr as *const u16, len as usize);
            let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
            let text = String::from_utf16_lossy(&chars[..end]).trim().to_string();
            (!text.is_empty()).then_some(text)
        };
        // Language/code page pairs; the common US English ones as a fallback.
        let mut tables: Vec<String> = Vec::new();
        if let Some((ptr, len)) = query(r"\VarFileInfo\Translation") {
            let pairs = std::slice::from_raw_parts(ptr as *const u16, len as usize / 2);
            for pair in pairs.chunks(2).filter(|p| p.len() == 2) {
                tables.push(format!("{:04x}{:04x}", pair[0], pair[1]));
            }
        }
        tables.extend(["040904b0".to_string(), "040904e4".to_string(), "000004b0".to_string()]);
        let field = |key: &str| tables.iter().find_map(|t| read_string(&format!(r"\StringFileInfo\{t}\{key}")));
        let mut info = FileInfo {
            product_name: field("ProductName"),
            description: field("FileDescription"),
            product_version: field("ProductVersion"),
            file_version: field("FileVersion"),
            ..Default::default()
        };
        if let Some((ptr, _)) = query(r"\") {
            let fixed = &*(ptr as *const VS_FIXEDFILEINFO);
            let four = |ms: u32, ls: u32| format!("{}.{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF);
            info.fixed_file_version = Some(four(fixed.dwFileVersionMS, fixed.dwFileVersionLS));
            info.fixed_product_version = Some(four(fixed.dwProductVersionMS, fixed.dwProductVersionLS));
        }
        Some(info)
    }
}
