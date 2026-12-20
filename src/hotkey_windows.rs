//! Windows global hotkey support using a low-level keyboard hook
//! (WH_KEYBOARD_LL).
//!
//! The hook sees every key event in the session, so it can detect the
//! configured push-to-talk key (hold to record, release to stop) or a
//! toggle key, plus an optional cancel key. No Accessibility permission is
//! needed for a low-level hook — it runs in the calling thread and Windows
//! delivers events to it.
//!
//! The Copilot key (VK 0x64) is seen directly by the hook — no PowerToys
//! remap needed. Any other key Windows reserves can still be reached by
//! remapping it to an ordinary scancode with PowerToys; the hook then sees
//! it like any other key. This is the OS-level capture that replaces the pynput layer.

use crate::config::{ActivationMode, HotkeyConfig};
use crate::error::{HotkeyError, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::KEYBDINPUT;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, PeekMessageW, PM_REMOVE,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_SYSKEYDOWN, MSG,
};

/// Hotkey events the Windows listener emits. Matches the Linux/macOS variant
/// so the daemon's match arms stay platform-agnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed {
        model_override: Option<String>,
        profile_override: Option<String>,
    },
    Released,
    Cancel,
    PasteLast,
}

/// Hotkey listener trait (Windows). Mirrors the Linux/macOS trait.
pub trait HotkeyListener: Send {
    fn start(&mut self) -> Result<mpsc::Receiver<HotkeyEvent>>;
    fn stop(&mut self) -> Result<()>;
}

/// Low-level-hook hotkey listener for Windows.
pub struct WindowsHotkeyListener {
    target_vk: u16,
    cancel_vk: Option<u16>,
    mode: ActivationMode,
    running: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    secondary_model: Option<String>,
}

impl WindowsHotkeyListener {
    pub fn set_secondary_model(&mut self, model: Option<String>) {
        self.secondary_model = model;
    }
    pub fn new(config: &HotkeyConfig) -> Result<Self> {
        let target_vk = parse_vk(&config.key)
            .ok_or_else(|| HotkeyError::UnknownKey(config.key.clone()))?;
        let cancel_vk = config.cancel_key.as_ref().and_then(|k| parse_vk(k));
        Ok(Self {
            target_vk,
            cancel_vk,
            mode: config.mode.clone(),
            running: Arc::new(AtomicBool::new(true)),
            thread: None,
            secondary_model: None, // Set later via set_secondary_model
        })
    }
}

impl HotkeyListener for WindowsHotkeyListener {
    fn start(&mut self) -> Result<mpsc::Receiver<HotkeyEvent>> {
        let (tx, rx) = mpsc::channel(16);
        let running = self.running.clone();
        let target_vk = self.target_vk;
        let cancel_vk = self.cancel_vk;
        let mode = self.mode.clone();

        let handle = std::thread::spawn(move || {
            eprintln!("[hotkey] Windows hook thread starting");
            // The hook callback must outlive the thread; keep it on the stack.
            let hook_state = std::sync::Mutex::new(HookState {
                pressed: false,
                tx: tx.clone(),
                target_vk,
                cancel_vk,
                mode,
                copilot_chord: target_vk == 0x64, // true if target is Copilot
                chord_lwin: false,
                chord_lshift: false,
                chord_f23: false,
                chord_timer: None,
            });
            let state_ptr = Arc::new(hook_state);
            static HOOK_STATE: std::sync::OnceLock<Arc<std::sync::Mutex<HookState>>> =
                std::sync::OnceLock::new();
            HOOK_STATE.set(state_ptr).ok();

            // Set VOXTYPE_HOTKEY_DEBUG=1 to log every key event from the hook.
            // WH_KEYBOARD_LL is global, so unconditional logging spams the
            // daemon log with unrelated system typing.
            static DEBUG_KEYS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

            unsafe extern "system" fn proc(
                ncode: i32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                if ncode == 0 {
                    let state = HOOK_STATE.get().unwrap();
                    if let Ok(mut st) = state.try_lock() {
                        let info: KBDLLHOOKSTRUCT =
                            unsafe { *(lparam.0 as *const KBDLLHOOKSTRUCT) };
                        let vk = info.vkCode as u16;
                        let w = wparam.0 as u32;
                        let is_down = w == WM_KEYDOWN || w == WM_SYSKEYDOWN;

                        // DEBUG: log key down AND up. The old down-only logging
                        // made "missing key-up" reports unfalsifiable.
                        let debug_keys = *DEBUG_KEYS
                            .get_or_init(|| std::env::var_os("VOXTYPE_HOTKEY_DEBUG").is_some());
                        if debug_keys {
                            eprintln!(
                                "[hotkey] key {}: vk=0x{:02X}",
                                if is_down { "down" } else { "up" },
                                vk
                            );
                        }

                        // Copilot chord detection: LWin(0x5B) + LShift(0xA0) + F23(0x86)
                        // The Copilot key sends these 3 events in rapid succession (~1ms apart).
                        // We hold LWin for ~50ms; if F23 follows, the whole chord is consumed.
                        if st.copilot_chord {
                            const VK_LWIN: u16 = 0x5B;
                            const VK_LSHIFT: u16 = 0xA0;
                            const VK_F23: u16 = 0x86;
                            const CHORD_TIMEOUT_MS: u128 = 50;

                            if is_down {
                                if vk == VK_LWIN && !st.chord_lwin {
                                    st.chord_lwin = true;
                                    st.chord_timer = Some(std::time::Instant::now());
                                } else if vk == VK_LSHIFT && st.chord_lwin && !st.chord_lshift {
                                    st.chord_lshift = true;
                                } else if vk == VK_F23 && st.chord_lwin && st.chord_lshift {
                                    // Chord complete! Fire the hotkey.
                                    st.chord_f23 = true;
                                    match st.mode {
                                        ActivationMode::PushToTalk | ActivationMode::Toggle => {
                                            if !st.pressed {
                                                st.pressed = true;
                                                let _ = st.tx.blocking_send(HotkeyEvent::Pressed {
                                                    model_override: None,
                                                    profile_override: None,
                                                });
                                            }
                                        }
                                    }
                                }
                            } else {
                                // Key up
                                if vk == VK_F23 && st.chord_f23 {
                                    // F23 released: fire Released
                                    st.chord_f23 = false;
                                    st.chord_lwin = false;
                                    st.chord_lshift = false;
                                    st.chord_timer = None;
                                    if st.pressed {
                                        st.pressed = false;
                                        let _ = st.tx.blocking_send(HotkeyEvent::Released);
                                    }
                                }
                            }

                            // Timeout: if LWin was held but F23 didn't arrive within 50ms,
                            // reset the chord state (it was a genuine Win press).
                            if let Some(t) = st.chord_timer {
                                if !st.chord_f23 && t.elapsed().as_millis() > CHORD_TIMEOUT_MS {
                                    st.chord_lwin = false;
                                    st.chord_lshift = false;
                                    st.chord_timer = None;
                                }
                            }
                        }

                        if let Some(cx) = st.cancel_vk {
                            if vk == cx && is_down {
                                let _ = st.tx.blocking_send(HotkeyEvent::Cancel);
                            }
                        }
                        if vk == st.target_vk {
                            match st.mode {
                                ActivationMode::PushToTalk => {
                                    if is_down && !st.pressed {
                                        st.pressed = true;
                                        let _ = st
                                            .tx
                                            .blocking_send(HotkeyEvent::Pressed {
                                                model_override: None,
                                                profile_override: None,
                                            });
                                    } else if !is_down && st.pressed {
                                        st.pressed = false;
                                        let _ = st.tx.blocking_send(HotkeyEvent::Released);
                                    }
                                }
                                ActivationMode::Toggle => {
                                    if is_down && !st.pressed {
                                        st.pressed = true;
                                        let _ = st
                                            .tx
                                            .blocking_send(HotkeyEvent::Pressed {
                                                model_override: None,
                                                profile_override: None,
                                            });
                                    } else if !is_down && st.pressed {
                                        st.pressed = false;
                                        let _ = st.tx.blocking_send(HotkeyEvent::Released);
                                    }
                                }
                            }
                        }
                        // Swallow the Copilot chord events (LWin, LShift, F23) so Copilot
                        // doesn't also open. Return 1 to consume the event.
                        // Only swallow when the chord is ACTIVE (LWin or LShift or F23 is held).
                        if st.copilot_chord {
                            const VK_LWIN: u16 = 0x5B;
                            const VK_LSHIFT: u16 = 0xA0;
                            const VK_F23: u16 = 0x86;
                            let is_chord_key = (vk == VK_LWIN && st.chord_lwin)
                                || (vk == VK_LSHIFT && st.chord_lshift)
                                || (vk == VK_F23 && st.chord_f23);
                            if is_chord_key {
                                return LRESULT(1);
                            }
                        }
                    }
                }
                unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
            }

            let hook = unsafe {
                // Create a message queue for this thread (required for WH_KEYBOARD_LL)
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
                Ok(_h) => {
                    let _ = state_ptr; // keep alive
                    let mut msg = MSG::default();
                    while running.load(Ordering::SeqCst) {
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
                Err(e) => {
                    eprintln!("Failed to install keyboard hook: {e}");
                }
            }
        });
        self.thread = Some(handle);
        Ok(rx)
    }

    fn stop(&mut self) -> Result<()> {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        Ok(())
    }
}

struct HookState {
    pressed: bool,
    tx: mpsc::Sender<HotkeyEvent>,
    target_vk: u16,
    cancel_vk: Option<u16>,
    mode: ActivationMode,
    // Copilot chord detection: LWin(0x5B) + LShift(0xA0) + F23(0x86)
    copilot_chord: bool,
    chord_lwin: bool,
    chord_lshift: bool,
    chord_f23: bool,
    chord_timer: Option<std::time::Instant>,
}

/// Create a hotkey listener for Windows.
pub fn create_listener(
    config: &HotkeyConfig,
    _secondary_model: Option<String>,
) -> Result<Box<dyn HotkeyListener>> {
    Ok(Box::new(WindowsHotkeyListener::new(config)?))
}

/// Map a key name (evdev-style, e.g. "SCROLLLOCK", "RIGHTALT", "F9", "V")
/// to a Windows virtual-key code.
fn parse_vk(name: &str) -> Option<u16> {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    match name.to_uppercase().as_str() {
        "ESC" => Some(VK_ESCAPE.0 as u16),
        "TAB" => Some(VK_TAB.0 as u16),
        "SPACE" | "SPACEBAR" => Some(VK_SPACE.0 as u16),
        "BACKSPACE" => Some(VK_BACK.0 as u16),
        "ENTER" => Some(VK_RETURN.0 as u16),
        "SCROLLLOCK" => Some(VK_SCROLL.0 as u16),
        "PAUSE" => Some(VK_PAUSE.0 as u16),
        "LEFTCTRL" | "CTRL" => Some(VK_LCONTROL.0 as u16),
        "RIGHTCTRL" => Some(VK_RCONTROL.0 as u16),
        // The generic VK_MENU (0x12) / VK_CONTROL (0xA2) / VK_SHIFT (0xA0)
        // constants are menu-accelerator values — the keyboard hook reports
        // the hardware VKs (0xA4/0xA5, 0xA1/0xA3, 0xA0/0xA1), so match those.
        "LEFTALT" | "ALT" => Some(VK_LMENU.0 as u16),
        "RIGHTALT" => Some(VK_RMENU.0 as u16),
        "LEFTSHIFT" | "SHIFT" => Some(VK_LSHIFT.0 as u16),
        "RIGHTSHIFT" => Some(VK_RSHIFT.0 as u16),
        "LEFTWIN" | "SUPER" | "WIN" => Some(VK_LWIN.0 as u16),
        "RIGHTWIN" => Some(VK_RWIN.0 as u16),
        "CAPSLOCK" => Some(VK_CAPITAL.0 as u16),
        "NUMLOCK" => Some(VK_NUMLOCK.0 as u16),
        "F1" => Some(VK_F1.0 as u16),
        "F2" => Some(VK_F2.0 as u16),
        "F3" => Some(VK_F3.0 as u16),
        "F4" => Some(VK_F4.0 as u16),
        "F5" => Some(VK_F5.0 as u16),
        "F6" => Some(VK_F6.0 as u16),
        "F7" => Some(VK_F7.0 as u16),
        "F8" => Some(VK_F8.0 as u16),
        "F9" => Some(VK_F9.0 as u16),
        "F10" => Some(VK_F10.0 as u16),
        "F11" => Some(VK_F11.0 as u16),
        "F12" => Some(VK_F12.0 as u16),
        // Hardware VKs for F13-F24 are 0x7C-0x87 (the old 0x6D-0x78 values
        // were ASCII 'm'-'x' — keys never reported them). Numeric literals:
        // the windows crate lacks VK_F24 in some versions.
        "F13" => Some(0x7C),
        "F14" => Some(0x7D),
        "F15" => Some(0x7E),
        "F16" => Some(0x7F),
        "F17" => Some(0x80),
        "F18" => Some(0x81),
        "F19" => Some(0x82),
        "F20" => Some(0x83),
        "F21" => Some(0x84),
        "F22" => Some(0x85),
        "F23" => Some(0x86),
        "F24" => Some(0x87),
        // Copilot key (Windows 11 22H2+). VK 0x64 is the "Copilot" virtual
        // key. The WH_KEYBOARD_LL hook sees it directly — no PowerToys
        // remap needed.
        "COPILOT" | "AI" => Some(0x64),
        _ => {
            // Single letter or digit: 'A'..'Z' -> 0x41.., '0'..'9' -> 0x30..
            let c = name.chars().next()?.to_ascii_uppercase();
            if ('A'..='Z').contains(&c) {
                Some(c as u16)
            } else if ('0'..='9').contains(&c) {
                Some(c as u16)
            } else {
                None
            }
        }
    }
}
