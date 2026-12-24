//! The few libc names the shared modules use, under the Mac's spelling.
#[cfg(target_os = "linux")]
mod os {
    pub use ::libc::*;
    /// # Safety
    /// As `__errno_location`: valid on this thread only
    pub unsafe fn __error() -> *mut c_int { unsafe { __errno_location() } }
}

/// Windows has no signals: SIGTERM and SIGKILL both end the process at once, there is no way to
/// ask a program with no window to stop. SIGHUP does nothing, so its button is hidden.
#[cfg(windows)]
#[allow(clippy::missing_safety_doc)]
mod os {
    use windows_sys::Win32::Foundation::{CloseHandle, SetLastError, ERROR_NOT_SUPPORTED, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};

    pub const EPERM: i32 = 1;
    pub const SIGHUP: i32 = 1;
    pub const SIGKILL: i32 = 9;
    pub const SIGTERM: i32 = 15;

    /// procs.rs gives a process owned by the signed-in user this uid, and every other one 0
    pub unsafe fn getuid() -> u32 { crate::procs::ME }

    /// 0 when it worked, like kill(2). Signal 0 only asks whether the process is there.
    pub unsafe fn kill(pid: i32, sig: i32) -> i32 {
        let access = match sig { 0 => PROCESS_SYNCHRONIZE, SIGKILL | SIGTERM => PROCESS_TERMINATE, _ => { unsafe { SetLastError(ERROR_NOT_SUPPORTED) }; return -1; } };
        unsafe {
            let h = OpenProcess(access, 0, pid as u32);
            if h.is_null() { return -1; }
            let ok = if sig == 0 { WaitForSingleObject(h, 0) == WAIT_TIMEOUT } else { TerminateProcess(h, 1) != 0 };
            // CloseHandle may change the last error, which the caller reports
            let err = windows_sys::Win32::Foundation::GetLastError();
            CloseHandle(h);
            SetLastError(err);
            if ok { 0 } else { -1 }
        }
    }

    /// Never EPERM: a process we may not open isn't one of the user's own
    pub unsafe fn __error() -> *const i32 { static E: i32 = 0; &E }
}

pub use os::*;
