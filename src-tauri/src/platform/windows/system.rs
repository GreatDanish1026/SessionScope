//! Elevation, group membership and the user's SID (Win32 security API).

/// True when this process runs elevated (needed for PresentMon's ETW session).
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut size = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut _,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

pub fn token_has_group(sid: &str) -> bool {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::{CheckTokenMembership, PSID};

    let wide: Vec<u16> = sid.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut psid: PSID = std::ptr::null_mut();
        if ConvertStringSidToSidW(wide.as_ptr(), &mut psid) == 0 {
            return false;
        }
        let mut member = 0;
        let ok = CheckTokenMembership(std::ptr::null_mut(), psid, &mut member);
        LocalFree(psid as _);
        ok != 0 && member != 0
    }
}

/// The signed-in user's SID as a string (S-1-5-21-...).
pub fn user_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut buffer = vec![0u8; 256];
        let mut size = 0u32;
        let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut size);
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return None;
        }
        let len = (0..).take_while(|i| *text.add(*i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text as _);
        Some(sid)
    }
}

/// Adds the current user to Performance Log Users through one UAC prompt.
/// Takes effect at the next sign-in.
pub fn join_perf_log_users() -> Result<(), String> {
    use crate::system::PERF_LOG_USERS_SID;
    use std::os::windows::process::CommandExt;
    let sid = user_sid().ok_or("Could not read your user account.")?;
    if !sid.starts_with("S-1-") || !sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("Unexpected user account id.".into());
    }
    // Outer (hidden, unelevated) PowerShell asks for elevation for the inner one.
    let inner = format!(
        "try {{ Add-LocalGroupMember -SID {PERF_LOG_USERS_SID} -Member {sid} -ErrorAction Stop; exit 0 }} \
         catch {{ if ($_.FullyQualifiedErrorId -like 'MemberExists*') {{ exit 0 }}; exit 2 }}"
    );
    let outer = format!(
        "try {{ $p = Start-Process (Join-Path $PSHOME 'powershell.exe') -Verb RunAs -Wait -PassThru -WindowStyle Hidden \
         -ArgumentList '-NoProfile','-NonInteractive','-Command','{}'; exit $p.ExitCode }} catch {{ exit 1223 }}",
        inner.replace('\'', "''")
    );
    let status = std::process::Command::new(crate::sensors::system_tool(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", &outer])
        .creation_flags(0x0800_0000)
        .status()
        .map_err(|e| format!("Could not start PowerShell: {e}"))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(1223) => Err("The permission prompt was cancelled.".into()),
        Some(code) => Err(format!("Adding you to Performance Log Users failed (code {code}).")),
        None => Err("Adding you to Performance Log Users was interrupted.".into()),
    }
}
