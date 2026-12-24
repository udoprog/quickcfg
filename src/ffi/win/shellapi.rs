use core::mem;

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, TRUE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOW;

use crate::params::encode_params;

/// A handle to a process, closed when dropped.
struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // There is none if what was run did not start a process.
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn wide_string(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect::<Vec<_>>()
}

pub fn runas(command: crate::Command) -> io::Result<i32> {
    let operation: Vec<u16> = OsStr::new("runas\0").encode_wide().collect();

    let file = wide_string(&command.name);
    let params = wide_string(encode_params(&command.args)?);

    let directory = command.working_directory.as_ref().map(wide_string);

    let mut exit_code = 0;

    unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            hwnd: ptr::null_mut(),
            lpVerb: operation.as_ptr(),
            lpFile: file.as_ptr(),
            lpParameters: params.as_ptr(),
            lpDirectory: directory.as_ref().map_or(ptr::null(), |d| d.as_ptr()),
            nShow: SW_SHOW,
            hInstApp: ptr::null_mut(),
            ..SHELLEXECUTEINFOW::default()
        };

        let result = ShellExecuteExW(&mut info);

        if result != TRUE {
            return Err(io::Error::last_os_error());
        }

        let process = Process(info.hProcess);

        match WaitForSingleObject(process.0, INFINITE) {
            WAIT_OBJECT_0 => (),
            WAIT_ABANDONED => return Err(io::Error::other("wait abandoned")),
            WAIT_TIMEOUT => return Err(io::Error::other("wait timed out")),
            _ => return Err(io::Error::last_os_error()),
        }

        let result = GetExitCodeProcess(process.0, &mut exit_code);

        if result != TRUE {
            return Err(io::Error::last_os_error());
        }

        Ok(exit_code as i32)
    }
}
