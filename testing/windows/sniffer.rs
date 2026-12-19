// Standalone key sniffer — prints every key event with VK + scancode + flags.
// Press the Copilot key (and a normal key for comparison), then Ctrl+C.
use std::time::Duration;
use windows::{
    Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        UI::Input::KeyboardAndMouse::KBDLLHOOKSTRUCT,
        UI::WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetMessageW, PeekMessageW, PM_REMOVE,
            SetWindowsHookExW, TranslateMessage, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, MSG,
        },
    },
};

fn main() {
    eprintln!("=== Key sniffer: press keys, then Ctrl+C to quit ===");
    let hook = unsafe {
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE);
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(proc),
            None,
            0,
        )
    };
    match hook {
        Ok(_) => {
            let mut msg = MSG::default();
            loop {
                let got = unsafe { GetMessageW(&mut msg as *mut MSG, None, 0, 0) };
                if got.0 == -1i32 || got.0 == 0i32 {
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        Err(e) => eprintln!("Failed to install hook: {e}"),
    }

    unsafe extern "system" fn proc(ncode: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if ncode == 0 {
            let info: KBDLLHOOKSTRUCT = unsafe { *(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let vk = info.vkCode;
            let sc = info.scanCode;
            let flags = info.flags;
            let w = wparam.0 as u32;
            let name = if w == WM_KEYDOWN { "DOWN" } else if w == WM_KEYUP { "UP" } else { "?" };
            eprintln!(
                "  [{}] vk=0x{:02X} sc=0x{:03X} flags=0x{:02X}",
                name, vk, sc, flags
            );
        }
        unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
    }
}
