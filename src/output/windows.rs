//! Windows text output using SendInput and the Win32 clipboard.
//!
//! Two paths, in fallback order:
//! 1. **SendInput** — types the text character by character with the
//!    `UNICODE` flag, so any Unicode (including CJK) lands correctly in the
//!    focused window. No external tool needed.
//! 2. **Clipboard + Ctrl+V** — copies the text to the Windows clipboard and
//!    simulates a paste keystroke. The robust path for apps that swallow
//!    synthetic key events.
//!
//! This replaces the Linux wtype/dotool/ydotool chain and the macOS CGEvent
//! path. No Accessibility permission is required for SendInput.

use super::TextOutput;
use crate::error::OutputError;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY,
    VK_CONTROL, VK_RETURN, VK_V,
};

/// Windows text output (SendInput primary, clipboard + Ctrl+V fallback).
pub struct WindowsOutput {
    auto_submit: bool,
    append_text: Option<String>,
    type_delay_ms: u32,
}

impl WindowsOutput {
    pub fn new(
        auto_submit: bool,
        append_text: Option<String>,
        type_delay_ms: u32,
    ) -> Self {
        Self {
            auto_submit,
            append_text,
            type_delay_ms,
        }
    }
}

#[async_trait::async_trait]
impl TextOutput for WindowsOutput {
    async fn output(&self, text: &str) -> Result<(), OutputError> {
        if text.is_empty() {
            return Ok(());
        }
        let full = if let Some(ref append) = self.append_text {
            format!("{}{}", text, append)
        } else {
            text.to_string()
        };

        if let Ok(()) = type_text(&full, self.type_delay_ms as u64) {
            if self.auto_submit {
                send_key(VK_RETURN)?;
            }
            tracing::info!("Text typed via SendInput ({} chars)", full.len());
            return Ok(());
        }
        tracing::warn!("SendInput failed, falling back to clipboard");

        // Clipboard + Ctrl+V
        copy_to_clipboard(&full)?;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        paste_keystroke()?;
        if self.auto_submit {
            send_key(VK_RETURN)?;
        }
        tracing::info!("Text pasted via clipboard + Ctrl+V ({} chars)", full.len());
        Ok(())
    }

    async fn is_available(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        "windows"
    }
}

/// Type `text` with SendInput, one UTF-16 code unit at a time.
///
/// Each unit needs two events: a key-down and a key-up, both flagged
/// `KEYEVENTF_UNICODE` with `wVk = 0` so Windows delivers the character
/// instead of looking for a virtual key. Without the flag, `wVk = 0` means
/// "virtual key 0" and nothing lands in the focused window.
///
/// Characters outside the BMP are sent as their UTF-16 surrogate pair, which
/// is what the window expects to receive.
fn type_text(text: &str, delay_ms: u64) -> Result<(), OutputError> {
    for unit in text.encode_utf16() {
        let mut down = INPUT::default();
        down.r#type = INPUT_KEYBOARD;
        down.Anonymous.ki = KEYBDINPUT {
            wVk: VIRTUAL_KEY(0),
            wScan: unit,
            dwFlags: KEYEVENTF_UNICODE,
            time: 0,
            dwExtraInfo: 0,
        };
        let mut up = down;
        up.Anonymous.ki.dwFlags = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;

        let count = unsafe { SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32) };
        if count != 2 {
            return Err(OutputError::InjectionFailed(format!(
                "SendInput returned {count} for U+{unit:04X}"
            )));
        }
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
    }
    Ok(())
}

/// Send a single key (down + up).
fn send_key(vk: VIRTUAL_KEY) -> Result<(), OutputError> {
    let mut down = INPUT::default();
    down.r#type = INPUT_KEYBOARD;
    down.Anonymous.ki = KEYBDINPUT {
        wVk: vk,
        wScan: 0,
        dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS::default(),
        time: 0,
        dwExtraInfo: 0,
    };
    let mut up = down;
    up.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
    let count = unsafe {
        SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32)
    };
    if count != 2 {
        return Err(OutputError::InjectionFailed(format!("SendInput returned {count} for key")));
    }
    Ok(())
}

/// Ctrl+V paste keystroke.
fn paste_keystroke() -> Result<(), OutputError> {
    let mut events = [INPUT::default(); 4];
    let seq: [(VIRTUAL_KEY, u32); 4] = [
        (VK_CONTROL, 0),
        (VK_V, 0),
        (VK_V, KEYEVENTF_KEYUP.0),
        (VK_CONTROL, KEYEVENTF_KEYUP.0),
    ];
    for (i, (vk, flags)) in seq.iter().enumerate() {
        events[i].r#type = INPUT_KEYBOARD;
        events[i].Anonymous.ki = KEYBDINPUT {
            wVk: *vk,
            wScan: 0,
            dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(*flags),
            time: 0,
            dwExtraInfo: 0,
        };
    }
    let count = unsafe {
        SendInput(&events, std::mem::size_of::<INPUT>() as i32)
    };
    if count != 4 {
        return Err(OutputError::InjectionFailed(format!("SendInput returned {count} for paste")));
    }
    Ok(())
}

/// Copy `text` to the Windows clipboard (CF_UNICODETEXT).
fn copy_to_clipboard(text: &str) -> Result<(), OutputError> {
    let data: Vec<u16> = text.encode_utf16().collect();
    let mut bytes: Vec<u8> = data
        .iter()
        .flat_map(|&c| (c as u32).to_le_bytes())
        .collect();
    bytes.extend_from_slice(&0u32.to_le_bytes()); // NUL-terminate

    let hmem = unsafe {
        GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| {
            OutputError::InjectionFailed(format!("GlobalAlloc failed: {e}"))
        })?
    };
    unsafe {
        let ptr = hmem.0 as *mut u8;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    }

    unsafe {
        OpenClipboard(None).map_err(|e| {
            OutputError::InjectionFailed(format!("OpenClipboard failed: {e}"))
        })?;
        let _ = EmptyClipboard();
        if SetClipboardData(windows::Win32::System::Ole::CF_UNICODETEXT.0 as u32, windows::Win32::Foundation::HANDLE(hmem.0)).is_err() {
            let _ = CloseClipboard();
            return Err(OutputError::InjectionFailed("SetClipboardData failed".into()));
        }
        let _ = CloseClipboard();
    }
    Ok(())
}
