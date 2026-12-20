//! What the tray is showing, shared by the Linux StatusNotifierItem tray and
//! the Windows notification-area icon.
//!
//! The two platforms draw the same five states differently, but they agree on
//! what each one means, so the daemon reports the same state to both.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Idle,
    Recording,
    Transcribing,
    Error,
    Stopped,
}

impl TrayState {
    /// Map the daemon's state name onto a tray state.
    pub fn from_state_name(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "idle" => Self::Idle,
            "recording" | "streaming" => Self::Recording,
            "transcribing" | "outputting" | "loading" => Self::Transcribing,
            "error" => Self::Error,
            "stopped" => Self::Stopped,
            other => {
                tracing::debug!(state = other, "Unknown tray state; showing ready");
                Self::Idle
            }
        }
    }

    /// The line the tooltip shows underneath the app name.
    pub fn tooltip_body(self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::Recording => "Recording...",
            Self::Transcribing => "Transcribing...",
            Self::Error => "Dictation failed. Check the Voxtype logs; you can try recording again.",
            Self::Stopped => "Daemon not running",
        }
    }
}
