//! Audio capture module
//!
//! Provides audio recording capabilities using cpal, which works with
//! PipeWire, PulseAudio, and ALSA backends.

pub mod cpal_capture;
pub mod devices;
pub mod dual_capture;
pub mod echo_cancel;
#[cfg(feature = "onnx-common")]
pub mod enhance;
pub mod feedback;
pub mod input_guard;
pub mod levels;
pub mod media;
pub mod resampler;

#[cfg(not(target_os = "windows"))]
pub use dual_capture::{AudioSourceType, DualCapture, DualSamples, SourcedSample};

use crate::config::AudioConfig;
use crate::error::AudioError;
use tokio::sync::mpsc;

/// Trait for audio capture implementations
#[async_trait::async_trait]
#[allow(
    clippy::double_must_use,
    reason = "async_trait adds #[must_use] to methods returning must-use futures"
)]
pub trait AudioCapture: Send + Sync {
    /// Start capturing audio
    /// Returns a channel receiver for audio chunks (f32 samples, mono, 16kHz)
    async fn start(&mut self) -> Result<mpsc::Receiver<Vec<f32>>, AudioError>;

    /// Stop capturing and return all recorded samples
    async fn stop(&mut self) -> Result<Vec<f32>, AudioError>;

    /// Get current samples without stopping (for continuous recording modes)
    /// This drains the internal buffer and returns samples collected since the last call.
    /// Returns an empty Vec if not yet started or already stopped.
    async fn get_samples(&mut self) -> Vec<f32>;
}

/// Factory function to create audio capture
pub fn create_capture(config: &AudioConfig) -> Result<Box<dyn AudioCapture>, AudioError> {
    Ok(Box::new(cpal_capture::CpalCapture::new(config)?))
}

/// Open the shared warm input stream ahead of the first recording
/// (`audio.warm_capture`). A no-op when the option is off.
pub async fn prewarm_capture(config: &AudioConfig) {
    cpal_capture::prewarm(config).await;
}

/// Close the warm input stream, if any, so the next recording reopens the
/// device. Used after the Windows audio service has been restarted: the
/// old stream belonged to an audiodg that no longer exists.
pub fn reset_warm_capture() {
    cpal_capture::warm_shutdown();
}
