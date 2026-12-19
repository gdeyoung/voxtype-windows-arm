//! Windows global hotkey support using a low-level keyboard hook
//! (WH_KEYBOARD_LL).
//!
//! The hook sees every key event in the session, so it can detect the
//! configured push-to-talk key (hold to record, release to stop) or a
//! toggle key, plus an optional cancel key. No Accessibility permission is
//! needed for a low-level hook — it runs in the calling thread and Windows
//! delivers events to it.
//!
//! The Copilot key (and any key Windows reserves) is reached by remapping it
//! to an ordinary scancode with PowerToys; the hook then sees it like any
//! other key. This is the OS-level capture that replaces the pynput layer.

use crate::config::{ActivationMode, HotkeyConfig};
use crate::error::{HotkeyError, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::KEYBDINPUT;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN, MSG,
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
}

impl WindowsHotkeyListener {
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
            // The hook callback must outlive the thread; keep it on the stack.
            let hook_state = std::sync::Mutex::new(HookState {
                pressed: false,
                tx: tx.clone(),
                target_vk,
                cancel_vk,
                mode,
            });
            let state_ptr = Arc::new(hook_state);
            static HOOK_STATE: std::sync::OnceLock<Arc<std::sync::Mutex<HookState>>> =
                std::sync::OnceLock::new();
            HOOK_STATE.set(state_ptr).ok();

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
        "LEFTCTRL" | "CTRL" => Some(VK_CONTROL.0 as u16),
        "RIGHTCTRL" => Some(VK_CONTROL.0 as u16),
        "LEFTALT" | "ALT" => Some(VK_MENU.0 as u16),
        "RIGHTALT" => Some(VK_MENU.0 as u16),
        "LEFTSHIFT" | "SHIFT" => Some(VK_SHIFT.0 as u16),
        "RIGHTSHIFT" => Some(VK_SHIFT.0 as u16),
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
        "F13" => Some(0x6D),
        "F14" => Some(0x6E),
        "F15" => Some(0x6F),
        "F16" => Some(0x70),
        "F17" => Some(0x71),
        "F18" => Some(0x72),
        "F19" => Some(0x73),
        "F20" => Some(0x74),
        "F21" => Some(0x75),
        "F22" => Some(0x76),
        "F23" => Some(0x77),
        "F24" => Some(0x78),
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
