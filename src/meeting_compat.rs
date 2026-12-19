//! Cross-platform stubs for meeting items referenced by non-meeting modules.
//! On non-Windows these re-export the real values from the `meeting` module;
//! on Windows (where `meeting` is gated off) they provide fallbacks so the
//! config schema, audio metering, and CLI still compile.

/// Delivery context for history recording. On non-Windows this is the real
/// type from `history::recorder`; on Windows it's an empty stub (history is
/// gated off, so `history_context()` returns `None`).
#[cfg(not(target_os = "windows"))]
pub use crate::history::recorder::DeliveryContext;
#[cfg(target_os = "windows")]
#[derive(Debug, Default, Clone)]
pub struct DeliveryContext;
#[cfg(target_os = "windows")]
impl DeliveryContext {
    /// Windows stub — no-op capture (history is gated off).
    pub fn capture(&self) -> impl std::future::Future<Output = ()> {
        std::future::ready(())
    }
}

/// Meeting event type. On non-Windows this is the real type from `meeting`;
/// on Windows it's an empty stub (meeting is gated off).
#[cfg(not(target_os = "windows"))]
pub use crate::meeting::MeetingEvent;
#[cfg(target_os = "windows")]
#[derive(Debug, Clone)]
pub enum MeetingEvent {
    /// Placeholder variant (never constructed on Windows).
    _Phantom,
    ChunkProcessed { chunk_id: u32, segments: Vec<MeetingSegment> },
    SpeakerRenamed { from: String, to: String },
    SegmentUpdated { segment: MeetingSegment },
    SegmentDeleted { segment_id: u32 },
    SummaryUpdated { meeting_id: String },
    Started { meeting_id: String },
    Paused,
    Resumed,
    Stopped { meeting_id: String },
    Error(String),
}

/// Meeting segment type. On non-Windows this is the real type from `meeting`;
/// on Windows it's an empty stub.
#[cfg(not(target_os = "windows"))]
pub use crate::meeting::MeetingSegment;
#[cfg(target_os = "windows")]
#[derive(Debug, Clone)]
pub struct MeetingSegment;

/// Windows stubs for meeting types used by ungated struct fields.
#[cfg(target_os = "windows")]
#[derive(Debug, Default, Clone)]
pub struct MeetingEventHub;
#[cfg(target_os = "windows")]
impl MeetingEventHub {
    pub fn publish_summary_updated(&self, _id: &str) {}
    pub fn publish_segment_updated(&self, _seg: &MeetingSegment) {}
    pub fn publish_segment_deleted(&self, _id: u32) {}
    pub fn publish_meeting_rename(&self, _from: &str, _to: &str) {}
    pub fn publish_chunk(&self, _id: u32, _segs: Vec<MeetingSegment>) {}
    pub fn update_snapshot(&self, _hud: &MeetingHudState) {}
    pub fn publish_error(&self, _msg: &str) {}
}
#[cfg(target_os = "windows")]
#[derive(Debug, Default, Clone)]
pub struct MeetingHudState;
#[cfg(target_os = "windows")]
impl MeetingHudState {
    pub fn rename_speaker(&mut self, _from: &str, _to: &str) {}
    pub fn remove_segment(&mut self, _id: u32) {}
    pub fn set_title(&mut self, _title: &str) {}
    pub fn set_status(&mut self, _status: &str) {}
    pub fn add_segment(&mut self, _seg: MeetingSegment) {}
}
#[cfg(target_os = "windows")]
#[derive(Debug, Default, Clone)]
pub struct MeetingEventReceiver;
#[cfg(target_os = "windows")]
impl MeetingEventReceiver {
    pub async fn recv(&mut self) -> Option<MeetingEvent> { None }
}
#[cfg(target_os = "windows")]
pub mod announce {
    #[derive(Debug, Default, Clone)]
    pub struct Update;
    #[derive(Debug, Default, Clone)]
    pub struct Status;
}
/// Windows stub for the meeting daemon (meeting is gated off).
#[cfg(target_os = "windows")]
#[derive(Debug, Default)]
pub struct MeetingDaemon;
#[cfg(target_os = "windows")]
impl MeetingDaemon {
    pub fn take_track_changes(&mut self) -> Vec<MeetingSegment> { Vec::new() }
    pub fn state(&self) -> MeetingState { MeetingState }
    pub fn cleanup(&self) {}
}
/// Windows stub for the meeting daemon's state (meeting is gated off).
#[cfg(target_os = "windows")]
#[derive(Debug, Default, Clone)]
pub struct MeetingState;
#[cfg(target_os = "windows")]
impl MeetingState {
    pub fn is_active(&self) -> bool { false }
}
/// Windows stub for the sound check (meeting is gated off).
#[cfg(target_os = "windows")]
#[derive(Debug, Default)]
pub struct Soundcheck;

pub mod levels {
    #[cfg(not(target_os = "windows"))]
    pub use crate::meeting::levels::*;

    #[cfg(target_os = "windows")]
    mod stubs {
        use std::sync::{Arc, RwLock};

        /// RMS peak meter for one audio track (Windows stub — no-op metering).
        #[derive(Debug, Default)]
        pub struct TrackMeter {
            peak: RwLock<f32>,
        }

        impl TrackMeter {
            pub fn new() -> Arc<Self> {
                Arc::new(Self::default())
            }
            pub fn feed(&self, _samples: &[f32]) {}
            pub fn peak(&self) -> f32 {
                *self.peak.read().unwrap()
            }
            pub fn reset(&self) {
                *self.peak.write().unwrap() = 0.0;
            }
        }

        /// Per-track meters for a meeting (Windows stub).
        #[derive(Debug, Default)]
        pub struct MeetingMeters {
            pub mic: Arc<TrackMeter>,
            pub loopback: Option<Arc<TrackMeter>>,
        }

        impl MeetingMeters {
            pub fn new(_with_loopback: bool) -> Self {
                Self {
                    mic: TrackMeter::new(),
                    loopback: None,
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    pub use stubs::*;
}

#[cfg(not(target_os = "windows"))]
pub use crate::meeting::status_notice::STATUS_MODES;
#[cfg(target_os = "windows")]
pub static STATUS_MODES: &[&str] = &[];

#[cfg(not(target_os = "windows"))]
pub use crate::meeting::view::frontend::VIEW_CHOICES;
#[cfg(target_os = "windows")]
pub static VIEW_CHOICES: &[&str] = &[];

#[cfg(not(target_os = "windows"))]
pub use crate::meeting::announce::VOICES;
#[cfg(target_os = "windows")]
pub static VOICES: &[&str] = &[];

#[cfg(not(target_os = "windows"))]
pub use crate::meeting::announce::{parse_volume, DEFAULT_VOLUME};
#[cfg(target_os = "windows")]
pub fn parse_volume(s: &str) -> Result<f32, String> {
    s.parse::<f32>().map_err(|e| e.to_string())
}
#[cfg(target_os = "windows")]
pub const DEFAULT_VOLUME: f32 = 1.0;

#[cfg(not(target_os = "windows"))]
pub use crate::meeting::echo::EchoRules;
#[cfg(target_os = "windows")]
#[derive(Debug, Default, PartialEq)]
pub struct EchoRules;

/// Schema entry for the meeting calendar source. On Windows (meeting gated
/// off) returns an empty vec so the `secrets` array is empty.
pub fn calendar_schema_entry() -> Vec<serde_json::Value> {
    #[cfg(not(target_os = "windows"))]
    {
        vec![crate::meeting::calendar::source::schema_entry(
            &crate::meeting::calendar::source::Store::new(
                crate::meeting::calendar::source::Store::default_dir(),
            ),
        )]
    }
    #[cfg(target_os = "windows")]
    {
        Vec::new()
    }
}
