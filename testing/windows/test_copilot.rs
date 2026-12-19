// Quick test: log all key events from the WH_KEYBOARD_LL hook
// Run: target/aarch64-pc-windows-msvc/release/voxtype.exe (or a small test binary)
// Press the Copilot key and check what vkCode it sends.

use std::sync::mpsc;
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HANDLE, LPARAM, LRESULT, WPARAM},
        System::Threading::GetCurrentProcessId,
        UI::Input::KeyboardAndMouse::{
            CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, SetWindowsHookExW,
            TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN, MSG,
        },
    },
};

fn main() {
    let (tx, rx) = mpsc::channel::<u16>();

    // Start a thread with a message loop + keyboard hook
    std::thread::spawn(move || {
        unsafe extern "system" fn proc(ncode: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if ncode == 0 {
                let info: KBDLLHOOKSTRUCT = unsafe { *(lparam.0 as *const KBDLLHOOKSTRUCT) };
                let vk = info.vkCode;
                let w = wparam.0 as u32;
                let is_down = w == WM_KEYDOWN || w == WM_SYSKEYDOWN;
                if is_down {
                    eprintln!("KEY DOWN: vk=0x{:02X} ({})", vk, vk);
                    let _ = tx.send(vk);
                }
            }
            unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
        }

        let hook = unsafe {
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(proc),
                None,
                0,
            )
        };
        if hook.is_invalid() {
            eprintln!("Failed to set hook");
            return;
        }

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        unsafe { UnhookWindowsHookEx(hook) };
    });

    eprintln!("Listening... press keys (especially Copilot). Ctrl+C to quit.");
    for vk in rx {
        eprintln!("  received vk=0x{:02X}", vk);
    }
}
