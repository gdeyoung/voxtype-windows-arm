//! Copilot-key detector test.
//!
//! The Copilot key is not one key: most keyboards send LWin (0x5B) +
//! LShift (0xA0) + F23 (0x86) within ~1 ms, a few send VK_LAUNCH_APP1
//! (0xB6) alone. The hook must recognise that sequence, swallow it (so
//! Windows opens neither Start nor Copilot), and leave a genuine Win press
//! working by replaying it.
//!
//! Run:  target/aarch64-pc-windows-msvc/release/test-copilot.exe
//!
//! Note: the "genuine Win press" case replays the Win key to Windows, so the
//! Start menu flashes open once during the run. That is the point of the
//! test — a swallowed Win press that is never replayed would break the key
//! for good.

use std::time::Duration;

use voxtype::config::{ActivationMode, HotkeyConfig};
use voxtype::hotkey_windows::{HotkeyEvent, HotkeyListener, WindowsHotkeyListener};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    SendInput, VIRTUAL_KEY,
};

const VK_LWIN: u16 = 0x5B;
const VK_LSHIFT: u16 = 0xA0;
const VK_F23: u16 = 0x86;

/// Inject a key event. `dwExtraInfo` is left at 0 so the hook treats it as a
/// real key press (the daemon's own replays carry a marker and are ignored).
fn send_key(vk: u16, up: bool) {
    let mut flags = KEYBD_EVENT_FLAGS::default();
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    flags |= KEYEVENTF_EXTENDEDKEY;
    let mut input = INPUT::default();
    input.r#type = INPUT_KEYBOARD;
    input.Anonymous.ki = KEYBDINPUT {
        wVk: VIRTUAL_KEY(vk),
        wScan: 0,
        dwFlags: flags,
        time: 0,
        dwExtraInfo: 0,
    };
    let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
    assert_eq!(sent, 1, "SendInput failed for vk 0x{vk:02X}");
}

fn wait_for(
    rx: &mut tokio::sync::mpsc::Receiver<HotkeyEvent>,
    within: Duration,
    want: fn(&HotkeyEvent) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + within;
    loop {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        match rx.try_recv() {
            Ok(event) => {
                println!("   event: {event:?}");
                if want(&event) {
                    return true;
                }
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return false,
        }
    }
}

fn is_pressed(e: &HotkeyEvent) -> bool {
    matches!(e, HotkeyEvent::Pressed { .. })
}

fn is_released(e: &HotkeyEvent) -> bool {
    matches!(e, HotkeyEvent::Released)
}

fn main() {
    let config = HotkeyConfig {
        key: "COPILOT".to_string(),
        mode: ActivationMode::PushToTalk,
        ..Default::default()
    };
    let mut listener = WindowsHotkeyListener::new(&config).expect("listener");
    let mut rx = listener.start().expect("start");
    // Give the hook a moment to install itself.
    std::thread::sleep(Duration::from_millis(300));

    let mut failures = 0;

    // --- 1. The Copilot sequence must fire the hotkey ---------------------
    println!("[1] LWin + LShift + F23 (the Copilot key)");
    send_key(VK_LWIN, false);
    std::thread::sleep(Duration::from_millis(5));
    send_key(VK_LSHIFT, false);
    std::thread::sleep(Duration::from_millis(5));
    send_key(VK_F23, false);
    let pressed = wait_for(&mut rx, Duration::from_secs(2), is_pressed);
    println!("    pressed: {pressed}");
    if !pressed {
        failures += 1;
    }

    // Release the synthetic chord.
    send_key(VK_F23, true);
    send_key(VK_LSHIFT, true);
    send_key(VK_LWIN, true);
    let released = wait_for(&mut rx, Duration::from_secs(2), is_released);
    println!("    released: {released}");
    if !released {
        failures += 1;
    }
    std::thread::sleep(Duration::from_millis(200));

    // --- 2. A genuine Win press must NOT fire the hotkey ------------------
    println!("[2] lone LWin press (a real Win press, not the Copilot key)");
    send_key(VK_LWIN, false);
    std::thread::sleep(Duration::from_millis(150));
    send_key(VK_LWIN, true);
    let fired = wait_for(&mut rx, Duration::from_millis(600), |_| true);
    println!("    fired the hotkey: {fired} (expected false)");
    if fired {
        failures += 1;
    }
    std::thread::sleep(Duration::from_millis(300));

    // --- 3. The detector must still work after a genuine Win press -------
    println!("[3] Copilot sequence again, after the genuine Win press");
    send_key(VK_LWIN, false);
    std::thread::sleep(Duration::from_millis(5));
    send_key(VK_LSHIFT, false);
    std::thread::sleep(Duration::from_millis(5));
    send_key(VK_F23, false);
    let pressed2 = wait_for(&mut rx, Duration::from_secs(2), is_pressed);
    println!("    pressed: {pressed2}");
    if !pressed2 {
        failures += 1;
    }
    send_key(VK_F23, true);
    send_key(VK_LSHIFT, true);
    send_key(VK_LWIN, true);
    std::thread::sleep(Duration::from_millis(200));

    if failures == 0 {
        println!("\nALL CHECKS PASSED");
    } else {
        println!("\n{failures} CHECK(S) FAILED");
        std::process::exit(1);
    }
}
