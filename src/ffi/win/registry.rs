use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, LPARAM};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_EXPAND_SZ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};

/// How long to wait for each window to take a setting change.
const BROADCAST_TIMEOUT_MS: u32 = 5000;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Read a string value under `HKEY_CURRENT_USER`, leaving `%VARIABLES%`
/// unexpanded, or `None` if there is no such value.
pub fn get_user_string(key: &str, name: &str) -> io::Result<Option<String>> {
    let key = wide(key);
    let name = wide(name);
    let mut buf = vec![0u16; 1024];

    loop {
        let mut size = u32::try_from(buf.len() * 2).map_err(io::Error::other)?;

        let out = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
                ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };

        match out {
            0 => {
                let len = (size as usize / 2).min(buf.len());
                let value = buf.get(..len).ok_or(io::ErrorKind::InvalidData)?;
                let end = value.iter().position(|&c| c == 0).unwrap_or(value.len());
                let value = value.get(..end).ok_or(io::ErrorKind::InvalidData)?;
                let value = String::from_utf16(value).map_err(io::Error::other)?;
                return Ok(Some(value));
            }
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA => {
                // The value may grow between calls, so leave room to spare.
                let len = (size as usize).div_ceil(2) + 256;
                buf.resize(len.max(buf.len() * 2), 0);
            }
            errno => return Err(io::Error::from_raw_os_error(errno as i32)),
        }
    }
}

/// Write a `REG_EXPAND_SZ` value under `HKEY_CURRENT_USER`.
pub fn set_user_expand_string(key: &str, name: &str, value: &str) -> io::Result<()> {
    let key = wide(key);
    let name = wide(name);
    let value = wide(value);
    let size = u32::try_from(value.len() * 2).map_err(io::Error::other)?;

    let out = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_EXPAND_SZ,
            value.as_ptr().cast(),
            size,
        )
    };

    match out {
        0 => Ok(()),
        errno => Err(io::Error::from_raw_os_error(errno as i32)),
    }
}

/// Broadcast `WM_SETTINGCHANGE` for `area` to every top-level window.
pub fn broadcast_setting_change(area: &str) -> io::Result<()> {
    let area = wide(area);
    let mut result = 0;

    let out = unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            area.as_ptr() as LPARAM,
            SMTO_ABORTIFHUNG,
            BROADCAST_TIMEOUT_MS,
            &mut result,
        )
    };

    if out == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}
