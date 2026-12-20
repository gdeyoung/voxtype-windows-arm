//! Opening the native settings window on Windows.
//!
//! The settings panel is a separate binary that sits next to the daemon, the
//! same way the native OSD overlay does. The `voxtype settings` command and
//! the notification-area icon both come through here, so they open the same
//! window the same way and neither one holds on to the caller's pipes.

use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetHandleInformation, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HWND,
};
use windows::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Where the settings window lives, or `None` when it is not installed.
pub fn settings_binary() -> Option<PathBuf> {
    crate::osd::frontend::packaged_binary("voxtype-settings-win.exe")
        .or_else(|| which::which("voxtype-settings-win.exe").ok())
}

/// Open the settings window, returning the reason when it cannot.
///
/// The window is launched through the shell rather than as a child process.
/// `Command::spawn` creates the child with `bInheritHandles = TRUE`, so every
/// inheritable handle in this process is duplicated into the window --
/// including the caller's pipes. The window then holds them open for as long
/// as it lives, and a caller that reads the command's output waits for the
/// window to close instead of for the command to finish. `ShellExecuteW` goes
/// through the shell, which creates the process without inheriting handles.
/// It also does the right thing for a GUI: no console, the window comes up in
/// the user's session, and it survives this process exiting.
pub fn open() -> Result<(), String> {
    let Some(window) = settings_binary() else {
        return Err(
            "voxtype-settings-win.exe not found next to voxtype.exe. \
             Reinstall Voxtype, or run the settings window directly."
                .into(),
        );
    };

    // Stop the window from inheriting this process's standard handles. The
    // inherit flag only governs what a child inherits, so clearing it costs
    // nothing and the handles still work for this process.
    let mut restore: Vec<(HANDLE, u32)> = Vec::new();
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let Ok(handle) = (unsafe { GetStdHandle(which) }) else {
            continue;
        };
        let mut flags = 0u32;
        if unsafe { GetHandleInformation(handle, &mut flags) }.is_err() {
            continue;
        }
        if flags & HANDLE_FLAG_INHERIT.0 == 0 {
            continue;
        }
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) }.is_ok() {
            restore.push((handle, flags));
        }
    }

    let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let path: Vec<u16> = window
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let result = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };

    for (handle, flags) in restore {
        let _ = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(flags)) };
    }

    // ShellExecuteW returns a value above 32 on success and one of the
    // SE_ERR codes below it on failure.
    if (result.0 as isize) <= 32 {
        return Err(format!(
            "could not open the settings window (ShellExecuteW error {})",
            result.0 as isize
        ));
    }
    Ok(())
}
