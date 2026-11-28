// SPDX-License-Identifier: GPL-3.0-or-later

//! Console plumbing for GUI-subsystem Windows binaries.
//!
//! The standalone binaries are linked as `windows_subsystem = "windows"` so
//! launching them from Explorer never flashes a console window. That also means
//! `stdout`/`stderr` have no console when the app is started from a terminal, so
//! `--headless`/`--print-status` output would disappear.
//!
//! [`attach_parent_console`] attaches the process to the *parent's* existing
//! console (never creating a new one) and points the standard handles at
//! `CONOUT$`. When the parent has no console (Explorer, Task Scheduler) it does
//! nothing; when stdout is already redirected to a pipe (CI), the existing
//! handle is kept and output keeps flowing through the pipe.

#[cfg(windows)]
pub(crate) fn attach_parent_console() {
    use std::ffi::c_void;
    use std::ptr;

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5; // (DWORD)-11
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4; // (DWORD)-12
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const OPEN_EXISTING: u32 = 3;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(std_handle: u32) -> *mut c_void;
        fn SetStdHandle(std_handle: u32, handle: *mut c_void) -> i32;
        fn AttachConsole(process_id: u32) -> i32;
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *mut c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: *mut c_void,
        ) -> *mut c_void;
    }

    // SAFETY: the Win32 calls below only read the process's standard handles and
    // attach to the parent's existing console. All pointers are either null or
    // point at a null-terminated UTF-16 buffer that outlives the call.
    unsafe {
        let invalid = -1isize as *mut c_void;
        let current = GetStdHandle(STD_OUTPUT_HANDLE);
        if !current.is_null() && current != invalid {
            // A console or a redirected pipe already owns stdout: keep it.
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        let mut name: Vec<u16> = "CONOUT$".encode_utf16().collect();
        name.push(0);
        let handle = CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null_mut(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        );
        if !handle.is_null() && handle != invalid {
            SetStdHandle(STD_OUTPUT_HANDLE, handle);
            SetStdHandle(STD_ERROR_HANDLE, handle);
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn attach_parent_console() {}
