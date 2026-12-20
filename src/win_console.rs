//! Keeping Windows consoles out of the user's face.
//!
//! `voxtype.exe` is a console program, because the command line has to work.
//! That means Explorer -- which starts the daemon at logon -- gives it a
//! console window, and that window then sits on the desktop for as long as
//! the daemon runs.
//!
//! The console is only hidden when the daemon owns it. When a person runs
//! `voxtype daemon` from a terminal, that terminal is the console they are
//! looking at, and hiding it would be rude.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, ShowWindow, SW_HIDE};

/// Whether this process has a console the user can read.
///
/// A console that exists but is hidden belongs to a daemon nobody is
/// watching: Explorer starts one at logon, and the installer starts one
/// with its window suppressed. Writing the log to that console loses it.
/// A daemon run from a terminal shares that terminal's visible console,
/// and logs there where the person running it can see it.
pub fn has_visible_console() -> bool {
    unsafe {
        let window = GetConsoleWindow();
        !window.is_invalid() && IsWindowVisible(window).as_bool()
    }
}

/// Hide the console window when this process is the only one attached to it.
///
/// A process attached to a console on its own created that console itself,
/// which is what happens when Explorer starts the daemon at logon. A console
/// shared with a shell belongs to that shell, and is left alone.
pub fn hide_own_console() {
    unsafe {
        let mut processes = [0u32; 8];
        let count = GetConsoleProcessList(&mut processes);
        if count != 1 {
            // More than one process shares the console, so a shell owns it.
            // Zero means there is no console at all, which is also fine.
            return;
        }
        let window = GetConsoleWindow();
        if !window.is_invalid() && window != HWND::default() {
            let _ = ShowWindow(window, SW_HIDE);
        }
    }
}
