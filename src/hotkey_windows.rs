//! Windows global hotkey support using a low-level keyboard hook
//! (WH_KEYBOARD_LL).
//!
//! The hook sees every key event in the session, so it can detect the
//! configured push-to-talk key (hold to record, release to stop) or a
//! toggle key, plus an optional cancel key. No Accessibility permission is
//! needed for a low-level hook — it runs in the calling thread and Windows
//! delivers events to it.
//!
//! The Copilot key is **not** a single key: most keyboards send
//! LWin (0x5B) + LShift (0xA0) + F23 (0x86) within ~1 ms, and a few send
//! VK_LAUNCH_APP1 (0xB6) directly. The hook detects that sequence and
//! swallows it, then replays it with SendInput if the sequence does not
//! complete — so a genuine Win press still reaches Windows. Any other key
//! Windows reserves can be reached by remapping it to an ordinary scancode
//! with PowerToys; the hook then sees it like any other key. This is the
//! OS-level capture that replaces the pynput layer.

use crate::config::{ActivationMode, HotkeyConfig};
use crate::error::{HotkeyError, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, PeekMessageW, PM_REMOVE,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_SYSKEYDOWN, MSG,
};

/// Marker written into `dwExtraInfo` of the keys we replay with SendInput.
/// The hook ignores events carrying it, so a replayed Win press is not
/// swallowed a second time.
const INJECT_MARKER: usize = 0x564F_5854; // "VOXT"

/// Virtual key the Copilot key uses on keyboards that report it as a
/// single event instead of the LWin+LShift+F23 sequence.
const VK_LAUNCH_APP1: u16 = 0xB6;

/// Sentinel virtual key used to select Copilot mode from the config. The
/// Copilot key never reports 0x64, so it can never collide with a real key.
const COPILOT_SENTINEL_VK: u16 = 0x64;

/// How long to wait for the rest of the Copilot sequence after the first
/// key. Real keyboards deliver all three events within a millisecond or
/// two; 120 ms leaves room for a slow or loaded system without making a
/// genuine Win press feel laggy.
const CHORD_TIMEOUT_MS: u64 = 120;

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

        // The `voxtype record` command, and the notification-area icon, ask
        // the daemon to record by writing a trigger file. On Linux those
        // triggers are signals; on Windows they are files, and nothing read
        // them, so the command did nothing at all. This thread reads them
        // and turns them into the same events the hook produces.
        {
            let tx = tx.clone();
            let running = running.clone();
            let mode = mode.clone();
            std::thread::spawn(move || watch_record_triggers(tx, running, mode));
        }

        let handle = std::thread::spawn(move || {
            eprintln!("[hotkey] Windows hook thread starting");
            // The hook callback must outlive the thread; keep it on the stack.
            let hook_state = std::sync::Mutex::new(HookState {
                pressed: false,
                tx: tx.clone(),
                target_vk,
                cancel_vk,
                mode,
                copilot_chord: target_vk == COPILOT_SENTINEL_VK,
                pending: Vec::new(),
                deadline: None,
                confirmed: false,
            });
            let state_ptr = Arc::new(hook_state);
            static HOOK_STATE: std::sync::OnceLock<Arc<std::sync::Mutex<HookState>>> =
                std::sync::OnceLock::new();
            HOOK_STATE.set(state_ptr.clone()).ok();

            // Watchdog: if the Copilot sequence never completes (a genuine
            // Win press), replay the swallowed keys with SendInput so Windows
            // still sees the press it would normally have seen.
            let watchdog_state = state_ptr.clone();
            let watchdog_running = running.clone();
            std::thread::spawn(move || {
                while watchdog_running.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    let expired = {
                        let Ok(mut st) = watchdog_state.try_lock() else {
                            continue;
                        };
                        if st.confirmed {
                            st.deadline = None;
                            continue;
                        }
                        match st.deadline {
                            Some(deadline) if std::time::Instant::now() > deadline => {
                                st.deadline = None;
                                let events = std::mem::take(&mut st.pending);
                                if events.is_empty() {
                                    None
                                } else {
                                    Some(events)
                                }
                            }
                            _ => None,
                        }
                    };
                    if let Some(events) = expired {
                        replay_keys(&events);
                    }
                }
            });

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

                        // Copilot key detection.
                        //
                        // The Copilot key is not one key: most keyboards send
                        // LWin(0x5B) + LShift(0xA0) + F23(0x86) within ~1 ms;
                        // a few send VK_LAUNCH_APP1(0xB6) alone. We swallow the
                        // sequence so Windows opens neither Start nor Copilot.
                        // If the sequence does not complete within
                        // CHORD_TIMEOUT_MS the watchdog replays the swallowed
                        // keys with SendInput, so a genuine Win press still
                        // reaches Windows unchanged.
                        if st.copilot_chord {
                            const VK_LWIN: u16 = 0x5B;
                            const VK_LSHIFT: u16 = 0xA0;
                            const VK_F23: u16 = 0x86;

                            // Never re-swallow the keys we replayed ourselves.
                            if info.dwExtraInfo as usize == INJECT_MARKER {
                                return unsafe { CallNextHookEx(None, ncode, wparam, lparam) };
                            }

                            let held = |st: &HookState, v: u16| {
                                st.pending.iter().any(|(p, d)| *p == v && *d)
                            };

                            if is_down {
                                match vk {
                                    VK_LAUNCH_APP1 => {
                                        // Single-event variant of the Copilot key.
                                        st.pending.clear();
                                        st.confirmed = true;
                                        st.deadline = None;
                                        if !st.pressed {
                                            st.pressed = true;
                                            let _ = st.tx.blocking_send(HotkeyEvent::Pressed {
                                                model_override: None,
                                                profile_override: None,
                                            });
                                        }
                                        return LRESULT(1);
                                    }
                                    VK_LWIN if !held(&st, VK_LWIN) => {
                                        // First key of a possible Copilot sequence.
                                        st.pending.clear();
                                        st.confirmed = false;
                                        st.pending.push((vk, true));
                                        st.deadline = Some(
                                            std::time::Instant::now()
                                                + std::time::Duration::from_millis(
                                                    CHORD_TIMEOUT_MS,
                                                ),
                                        );
                                        return LRESULT(1);
                                    }
                                    VK_LSHIFT
                                        if !st.confirmed
                                            && held(&st, VK_LWIN)
                                            && !held(&st, VK_LSHIFT) =>
                                    {
                                        st.pending.push((vk, true));
                                        return LRESULT(1);
                                    }
                                    VK_F23 if held(&st, VK_LWIN) && held(&st, VK_LSHIFT) => {
                                        // Sequence complete: this is the Copilot key.
                                        st.pending.push((vk, true));
                                        st.confirmed = true;
                                        st.deadline = None;
                                        if !st.pressed {
                                            st.pressed = true;
                                            let _ = st.tx.blocking_send(HotkeyEvent::Pressed {
                                                model_override: None,
                                                profile_override: None,
                                            });
                                        }
                                        return LRESULT(1);
                                    }
                                    VK_LWIN | VK_LSHIFT | VK_F23 if held(&st, vk) => {
                                        // Auto-repeat of a key we already swallowed.
                                        return LRESULT(1);
                                    }
                                    _ => {}
                                }
                            } else if held(&st, vk) {
                                // Release of a key we swallowed.
                                if st.confirmed {
                                    // The sequence was the Copilot key: drop the
                                    // pending press and swallow the release.
                                    st.pending.retain(|(p, d)| !(*p == vk && *d));
                                    if st.pending.is_empty() {
                                        st.deadline = None;
                                    }
                                } else {
                                    // Not the Copilot key: keep the press and add the
                                    // release so the replay stays balanced.
                                    st.pending.push((vk, false));
                                }
                                if vk == VK_F23 && st.pressed {
                                    st.pressed = false;
                                    let _ = st.tx.blocking_send(HotkeyEvent::Released);
                                }
                                return LRESULT(1);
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

/// Watch the record trigger files and turn them into hotkey events.
///
/// `voxtype record start` writes `start` into the runtime directory and
/// `voxtype record stop` writes `stop`. The daemon has always understood
/// those triggers on Linux, where they are signals. On Windows they are
/// files, and nothing read them, so `voxtype record` did nothing.
///
/// Which event a trigger becomes depends on how the hotkey is configured:
///
/// * Toggle: a press toggles, so both triggers become a press. The daemon
///   starts when it is idle and stops when it is recording.
/// * Push to talk: a press starts and a release stops, so `start` becomes a
///   press and `stop` becomes a release.
fn watch_record_triggers(
    tx: mpsc::Sender<HotkeyEvent>,
    running: Arc<AtomicBool>,
    mode: ActivationMode,
) {
    let runtime_dir = crate::config::Config::runtime_dir();
    let start = runtime_dir.join("start");
    let stop = runtime_dir.join("stop");

    // A trigger left behind by an earlier session would fire on startup.
    let _ = std::fs::remove_file(&start);
    let _ = std::fs::remove_file(&stop);

    while running.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(100));

        let stopping = stop.exists();
        if !start.exists() && !stopping {
            continue;
        }
        // Take the triggers before acting on them, so each one is acted on
        // exactly once.
        let _ = std::fs::remove_file(&start);
        let _ = std::fs::remove_file(&stop);

        let event = match mode {
            // Push to talk stops on the release.
            ActivationMode::PushToTalk if stopping => HotkeyEvent::Released,
            // Push to talk starts on the press, and toggle stops on the next
            // press. Everything else is a press.
            ActivationMode::PushToTalk | ActivationMode::Toggle => HotkeyEvent::Pressed {
                model_override: None,
                profile_override: None,
            },
        };

        // `blocking_send` rather than `send().await`: this is a plain
        // thread, not a task, and it must not block a runtime worker.
        if tx.blocking_send(event).is_err() {
            // The daemon stopped listening.
            break;
        }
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
    // Swallowed key events (vk, is_down) awaiting replay, in order, if the
    // Copilot sequence does not complete within CHORD_TIMEOUT_MS.
    pending: Vec<(u16, bool)>,
    // Deadline for the pending sequence.
    deadline: Option<std::time::Instant>,
    // The Copilot sequence completed: never replay, and swallow the
    // matching key releases so Windows never sees an unbalanced key.
    confirmed: bool,
}

/// Replay key events we swallowed, so a key the user pressed that turned
/// out not to be the Copilot key still reaches Windows.
///
/// The events carry `INJECT_MARKER` in `dwExtraInfo`; the hook ignores
/// those, so the replay is not swallowed a second time.
fn replay_keys(events: &[(u16, bool)]) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY};
    if events.is_empty() {
        return;
    }
    let mut inputs: Vec<INPUT> = Vec::with_capacity(events.len());
    for (vk, is_down) in events {
        let mut flags = KEYBD_EVENT_FLAGS::default();
        if !is_down {
            flags |= KEYEVENTF_KEYUP;
        }
        // Win and the modifiers live on the extended (0xE0) scan-code page.
        if matches!(*vk, 0x5B | 0x5C | 0xA0 | 0xA1 | 0xA2 | 0xA3 | 0xA4 | 0xA5) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        let mut input = INPUT::default();
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki = KEYBDINPUT {
            wVk: VIRTUAL_KEY(*vk),
            wScan: 0,
            dwFlags: flags,
            time: 0,
            dwExtraInfo: INJECT_MARKER,
        };
        inputs.push(input);
    }
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    eprintln!(
        "[hotkey] replayed {} key event(s) — not the Copilot key ({} sent)",
        events.len(),
        sent
    );
    if sent as usize != inputs.len() {
        eprintln!(
            "[hotkey] replay of {} key event(s) partially failed ({sent} sent)",
            inputs.len()
        );
    }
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
        // Copilot key (Windows 11 22H2+). The key is not a single VK: most
        // keyboards send LWin + LShift + F23 in quick succession, a few send
        // VK_LAUNCH_APP1. COPILOT_SENTINEL_VK selects the sequence detector;
        // it is never a real key code, so it cannot collide.
        "COPILOT" | "AI" => Some(COPILOT_SENTINEL_VK),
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
