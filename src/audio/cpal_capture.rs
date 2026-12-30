//! cpal-based audio capture
//!
//! Uses the cpal crate for cross-platform audio input.
//! Works with PipeWire, PulseAudio, and ALSA backends.
//!
//! Note: cpal::Stream is not Send, so we run the audio capture in a
//! dedicated thread and communicate via channels.

use super::AudioCapture;
use crate::config::AudioConfig;
use crate::error::AudioError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use tokio::sync::{mpsc, oneshot};

/// How long `start()` waits for the capture thread to confirm the stream is
/// running before returning anyway.
const STREAM_READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Commands sent to the audio capture thread
enum CaptureCommand {
    Stop(oneshot::Sender<Vec<f32>>),
    /// Get current samples and clear the buffer (for continuous recording)
    GetSamples(oneshot::Sender<Vec<f32>>),
}

/// Parameters for building an audio input stream
struct StreamBuildParams {
    samples: Arc<Mutex<Vec<f32>>>,
    tx: Option<mpsc::Sender<Vec<f32>>>,
    source_channels: usize,
    /// Shared with the capture thread so the tail can be flushed on stop.
    /// The resampler lags its input by a chunk, so without this the last
    /// ~21ms of every recording stays stuck in the delay line (#641).
    resampler: Arc<Mutex<Option<super::resampler::StreamResampler>>>,
    /// Set for a warm stream (see `warm` below): the callback routes samples
    /// by recording state instead of appending to `samples` unconditionally.
    warm: Option<WarmShared>,
}

/// cpal-based audio capture implementation
pub struct CpalCapture {
    /// Audio configuration
    config: AudioConfig,
    /// Command sender to the capture thread
    cmd_tx: Option<std::sync::mpsc::Sender<CaptureCommand>>,
    /// Handle to the capture thread
    thread_handle: Option<thread::JoinHandle<()>>,
    /// Set when this recording rides the shared warm stream
    /// (`audio.warm_capture`); `cmd_tx`/`thread_handle` are then unused.
    warm: Option<std::sync::mpsc::Sender<WarmCommand>>,
}

impl CpalCapture {
    /// Create a new cpal audio capture instance
    pub fn new(config: &AudioConfig) -> Result<Self, AudioError> {
        Ok(Self {
            config: config.clone(),
            cmd_tx: None,
            thread_handle: None,
            warm: None,
        })
    }
}

/// Find an audio input device by name with flexible matching.
///
/// Matching strategy (in order):
/// 1. Exact match (case-sensitive)
/// 2. Exact match (case-insensitive)
/// 3. Substring match: device name contains the search term (case-insensitive)
///
/// This allows users to specify either:
/// - Full cpal device names: "alsa_input.pci-0000_00_1f.3.analog-stereo"
/// - PipeWire/PulseAudio short names: "vox_buffer"
/// - Partial device names: "analog-stereo"
fn find_audio_device(host: &cpal::Host, device_name: &str) -> Result<cpal::Device, AudioError> {
    use cpal::traits::{DeviceTrait, HostTrait};

    let devices: Vec<cpal::Device> = host
        .input_devices()
        .map_err(|e| AudioError::Connection(e.to_string()))?
        .collect();

    // Collect device names for error message
    let device_names: Vec<String> = devices.iter().filter_map(|d| d.name().ok()).collect();

    let search_lower = device_name.to_lowercase();

    // 1. Try exact match (case-sensitive)
    for device in &devices {
        if let Ok(name) = device.name() {
            if name == device_name {
                tracing::debug!("Found audio device by exact match: {}", name);
                return host
                    .input_devices()
                    .map_err(|e| AudioError::Connection(e.to_string()))?
                    .find(|d| d.name().map(|n| n == device_name).unwrap_or(false))
                    .ok_or_else(|| AudioError::DeviceNotFound(device_name.to_string()));
            }
        }
    }

    // 2. Try exact match (case-insensitive)
    for device in &devices {
        if let Ok(name) = device.name() {
            if name.to_lowercase() == search_lower {
                tracing::debug!(
                    "Found audio device by case-insensitive match: {} (searched for: {})",
                    name,
                    device_name
                );
                let matched_name = name.clone();
                return host
                    .input_devices()
                    .map_err(|e| AudioError::Connection(e.to_string()))?
                    .find(|d| d.name().map(|n| n == matched_name).unwrap_or(false))
                    .ok_or_else(|| AudioError::DeviceNotFound(device_name.to_string()));
            }
        }
    }

    // 3. Try substring match (case-insensitive)
    for device in &devices {
        if let Ok(name) = device.name() {
            if name.to_lowercase().contains(&search_lower) {
                tracing::debug!(
                    "Found audio device by substring match: {} (searched for: {})",
                    name,
                    device_name
                );
                let matched_name = name.clone();
                return host
                    .input_devices()
                    .map_err(|e| AudioError::Connection(e.to_string()))?
                    .find(|d| d.name().map(|n| n == matched_name).unwrap_or(false))
                    .ok_or_else(|| AudioError::DeviceNotFound(device_name.to_string()));
            }
        }
    }

    // No match found - provide helpful error with available devices
    let available = if device_names.is_empty() {
        "No audio input devices found.".to_string()
    } else {
        format!(
            "Available devices:\n{}",
            device_names
                .iter()
                .map(|n| format!("  - {}", n))
                .collect::<Vec<_>>()
                .join("\n")
        )
    };

    Err(AudioError::DeviceNotFoundWithList {
        requested: device_name.to_string(),
        available,
    })
}

#[async_trait::async_trait]
impl AudioCapture for CpalCapture {
    async fn start(&mut self) -> Result<mpsc::Receiver<Vec<f32>>, AudioError> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        if self.config.warm_capture {
            let (chunk_tx, chunk_rx) = mpsc::channel(64);
            match warm::begin(&self.config, chunk_tx).await {
                Ok(cmd_tx) => {
                    self.warm = Some(cmd_tx);
                    return Ok(chunk_rx);
                }
                Err(e) => {
                    // One cold recording beats none: fall through to a stream
                    // of our own. The next press retries the warm path.
                    tracing::warn!(
                        "Warm capture unavailable ({}); opening the device for this recording",
                        e
                    );
                }
            }
        }

        // Find the device and its config before spawning the capture
        // thread. ALSA blocks forever here when a sound server's socket
        // exists but nothing answers, and this runs on the daemon's event
        // loop, so it gets a deadline and a thread of its own.
        let wanted = self.config.device.clone();
        let lookup = move || -> Result<(cpal::Device, cpal::SupportedStreamConfig), AudioError> {
            let host = cpal::default_host();
            let device = if wanted == "default" {
                host.default_input_device()
                    .ok_or_else(|| AudioError::DeviceNotFound("default".to_string()))?
            } else {
                find_audio_device(&host, &wanted)?
            };
            let config = device
                .default_input_config()
                .map_err(|e| AudioError::Connection(e.to_string()))?;
            Ok((device, config))
        };
        let timeout = super::devices::SOUND_SERVER_TIMEOUT;
        let (device, supported_config) = super::devices::bounded_async(timeout, lookup)
            .await
            .ok_or(AudioError::NoSoundServer(timeout.as_secs()))??;

        let device_name = device.name().unwrap_or_else(|_| "unknown".to_string());
        tracing::info!("Using audio device: {}", device_name);

        let source_sample_rate = supported_config.sample_rate().0;
        let source_channels = supported_config.channels() as usize;
        let target_sample_rate = self.config.sample_rate;
        let sample_format = supported_config.sample_format();

        tracing::debug!(
            "Device config: {} Hz, {} channel(s), format: {:?}",
            source_sample_rate,
            source_channels,
            sample_format
        );

        // Create channels
        let (chunk_tx, chunk_rx) = mpsc::channel(64);
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<CaptureCommand>();
        // The stream is built on the capture thread. Its outcome comes back
        // here so a device that refuses to open fails `start()` instead of
        // handing back a receiver that never yields a sample.
        let (ready_tx, ready_rx) = oneshot::channel::<Result<(), String>>();

        // Shared state
        let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
        let samples_clone = samples.clone();

        // Spawn audio capture thread
        let thread_handle = thread::spawn(move || {
            // Build stream config
            let stream_config = cpal::StreamConfig {
                channels: supported_config.channels(),
                sample_rate: supported_config.sample_rate(),
                buffer_size: cpal::BufferSize::Default,
            };

            // A stream error is terminal for that stream: cpal will deliver no
            // further callbacks. Logging alone left capture silently dead
            // until the daemon restarted, which is what a USB or Bluetooth
            // microphone disconnect looks like in practice (#642).
            //
            // The flag is read by `is_stream_dead` so `start()` can rebuild
            // rather than hand back a stream that will never produce a sample.
            let stream_dead = Arc::new(AtomicBool::new(false));
            let stream_dead_for_cb = stream_dead.clone();
            let device_label = device_name.clone();
            let err_fn = move |err| {
                tracing::error!("Audio stream error, capture is now dead: {}", err);
                stream_dead_for_cb.store(true, Ordering::SeqCst);
            };

            // One resampler for the life of the stream, shared with the stop
            // path so its delay line can be drained.
            let resampler: Arc<Mutex<Option<super::resampler::StreamResampler>>> =
                Arc::new(Mutex::new(if source_sample_rate == target_sample_rate {
                    None
                } else {
                    match super::resampler::StreamResampler::new(
                        source_sample_rate,
                        target_sample_rate,
                    ) {
                        Ok(r) => Some(r),
                        Err(e) => {
                            tracing::error!("{e}; capture will run without rate conversion");
                            None
                        }
                    }
                }));
            let resampler_for_stop = resampler.clone();

            // Create the input stream based on sample format
            let make_params = || StreamBuildParams {
                samples: samples_clone.clone(),
                tx: Some(chunk_tx.clone()),
                source_channels,
                resampler: resampler.clone(),
                warm: None,
            };

            let stream_result = match sample_format {
                cpal::SampleFormat::F32 => {
                    build_stream::<f32>(&device, &stream_config, make_params(), err_fn)
                }
                cpal::SampleFormat::I16 => {
                    build_stream::<i16>(&device, &stream_config, make_params(), err_fn)
                }
                cpal::SampleFormat::U16 => {
                    build_stream::<u16>(&device, &stream_config, make_params(), err_fn)
                }
                format => {
                    let _ = ready_tx.send(Err(format!("unsupported sample format {format:?}")));
                    return;
                }
            };

            let stream = match stream_result {
                Ok(s) => s,
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("could not open the input stream: {e}")));
                    return;
                }
            };

            if let Err(e) = stream.play() {
                let _ = ready_tx.send(Err(format!("could not start the input stream: {e}")));
                return;
            }
            let _ = ready_tx.send(Ok(()));

            tracing::debug!("Audio capture thread started");

            // Handle commands in a loop
            loop {
                match cmd_rx.recv() {
                    Ok(CaptureCommand::Stop(response_tx)) => {
                        // Pause before dropping. On macOS, cpal 0.15 keeps a
                        // clone of a non-default device's stream inside its
                        // own disconnect listener, so dropping it alone never
                        // stops the AudioUnit: the callback keeps appending to
                        // `samples` after every recording and the daemon grows
                        // without bound.
                        let _ = stream.pause();
                        drop(stream);

                        // A stream error is terminal: cpal stops delivering
                        // callbacks, so whatever was captured before the error
                        // is all there is. Saying so beats handing back a
                        // truncated recording as though it were complete
                        // (#642).
                        if stream_dead.load(Ordering::SeqCst) {
                            tracing::error!(
                                "Audio device '{}' failed during this recording; \
                                 the transcript will be short or empty. \
                                 Reconnect the device and record again.",
                                device_label
                            );
                        }

                        // Drain whatever the resampler still holds. Its delay
                        // line is a chunk deep, so skipping this drops the end
                        // of every recording.
                        if let Ok(mut guard) = resampler_for_stop.lock() {
                            if let Some(r) = guard.as_mut() {
                                let tail = r.flush();
                                if !tail.is_empty() {
                                    if let Ok(mut s) = samples_clone.lock() {
                                        s.extend_from_slice(&tail);
                                    }
                                }
                            }
                        }

                        // Hand over the collected samples. Taken, not cloned:
                        // the capture is ending, a 30-minute recording is over
                        // 100 MB, and on macOS a leaked stream closure can
                        // still hold this buffer, so leave it empty.
                        let collected = {
                            let mut guard = samples_clone.lock().unwrap();
                            std::mem::take(&mut *guard)
                        };

                        // Send samples back
                        let _ = response_tx.send(collected);
                        break;
                    }
                    Ok(CaptureCommand::GetSamples(response_tx)) => {
                        // Get and clear current samples (for continuous recording)
                        let samples = {
                            let mut guard = samples_clone.lock().unwrap();
                            std::mem::take(&mut *guard)
                        };
                        let _ = response_tx.send(samples);
                    }
                    Err(_) => {
                        // Channel closed, exit thread. Pause for the same
                        // reason as Stop: drop alone may not stop the unit.
                        tracing::debug!("Command channel closed");
                        let _ = stream.pause();
                        break;
                    }
                }
            }

            tracing::debug!("Audio capture thread stopped");
        });

        match tokio::time::timeout(STREAM_READY_TIMEOUT, ready_rx).await {
            Ok(Ok(Err(message))) => {
                let _ = thread_handle.join();
                return Err(AudioError::StreamError(message));
            }
            Ok(Err(_)) => {
                let _ = thread_handle.join();
                return Err(AudioError::StreamError(
                    "the capture thread exited before the stream started".to_string(),
                ));
            }
            // A slow backend keeps the old behaviour: carry on and let the
            // stream deliver samples when it comes up.
            Err(_) => tracing::warn!(
                "Audio stream not confirmed after {:?}; continuing",
                STREAM_READY_TIMEOUT
            ),
            Ok(Ok(Ok(()))) => {}
        }

        self.cmd_tx = Some(cmd_tx);
        self.thread_handle = Some(thread_handle);

        Ok(chunk_rx)
    }

    async fn stop(&mut self) -> Result<Vec<f32>, AudioError> {
        // Warm stream: hand the recording back and leave the stream open.
        if let Some(cmd_tx) = self.warm.take() {
            let (response_tx, response_rx) = oneshot::channel();
            if cmd_tx.send(WarmCommand::Finish(response_tx)).is_ok() {
                return match tokio::time::timeout(std::time::Duration::from_secs(2), response_rx)
                    .await
                {
                    Ok(Ok(samples)) if !samples.is_empty() => Ok(samples),
                    Ok(Ok(_)) => Err(AudioError::EmptyRecording),
                    Ok(Err(_)) => Err(AudioError::StreamError("Channel closed".to_string())),
                    Err(_) => Err(AudioError::Timeout(2)),
                };
            }
            return Err(AudioError::EmptyRecording);
        }

        // Send stop command and get samples back
        let samples = if let Some(cmd_tx) = self.cmd_tx.take() {
            let (response_tx, response_rx) = oneshot::channel();

            if cmd_tx.send(CaptureCommand::Stop(response_tx)).is_ok() {
                // Wait for response (with timeout)
                match tokio::time::timeout(std::time::Duration::from_secs(2), response_rx).await {
                    Ok(Ok(samples)) => samples,
                    Ok(Err(_)) => {
                        return Err(AudioError::StreamError("Channel closed".to_string()))
                    }
                    Err(_) => return Err(AudioError::Timeout(2)),
                }
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        // Wait for thread to finish
        if let Some(handle) = self.thread_handle.take() {
            let _ = handle.join();
        }

        let duration_secs = samples.len() as f32 / self.config.sample_rate as f32;
        tracing::debug!(
            "Audio capture stopped: {} samples ({:.2}s)",
            samples.len(),
            duration_secs
        );

        if samples.is_empty() {
            return Err(AudioError::EmptyRecording);
        }

        Ok(samples)
    }

    async fn get_samples(&mut self) -> Vec<f32> {
        // Get current samples without stopping
        if let Some(cmd_tx) = &self.warm {
            let (response_tx, response_rx) = oneshot::channel();
            if cmd_tx.send(WarmCommand::GetSamples(response_tx)).is_ok() {
                match tokio::time::timeout(std::time::Duration::from_millis(500), response_rx).await
                {
                    Ok(Ok(samples)) => return samples,
                    Ok(Err(_)) => tracing::warn!("get_samples: channel closed"),
                    Err(_) => tracing::warn!("get_samples: timeout"),
                }
            }
            return Vec::new();
        }
        if let Some(ref cmd_tx) = self.cmd_tx {
            let (response_tx, response_rx) = oneshot::channel();

            if cmd_tx.send(CaptureCommand::GetSamples(response_tx)).is_ok() {
                // Wait for response (with short timeout)
                match tokio::time::timeout(std::time::Duration::from_millis(500), response_rx).await
                {
                    Ok(Ok(samples)) => return samples,
                    Ok(Err(_)) => {
                        tracing::warn!("get_samples: channel closed");
                    }
                    Err(_) => {
                        tracing::warn!("get_samples: timeout");
                    }
                }
            }
        }
        Vec::new()
    }
}

/// State shared between the warm capture thread, its stream callback and
/// the recording in flight (`audio.warm_capture`).
#[derive(Clone)]
struct WarmShared {
    /// Whether the callback appends to `buffer` (a recording is live) or
    /// to `ring` (idle).
    recording: Arc<AtomicBool>,
    /// The live recording, 16 kHz mono.
    buffer: Arc<Mutex<Vec<f32>>>,
    /// The last `ring_cap` samples before the hotkey press.
    ring: Arc<Mutex<Vec<f32>>>,
    ring_cap: usize,
    /// Chunk sink for the recording in flight (levels, streaming); swapped
    /// per recording, `None` while idle.
    tx: Arc<Mutex<Option<mpsc::Sender<Vec<f32>>>>>,
}

/// Commands for the warm capture thread
enum WarmCommand {
    /// Start a recording: seed it with the ring, route chunks to `tx`.
    Begin {
        tx: mpsc::Sender<Vec<f32>>,
        resp: oneshot::Sender<Result<(), String>>,
    },
    /// End the recording and hand back its samples; the stream stays open.
    Finish(oneshot::Sender<Vec<f32>>),
    GetSamples(oneshot::Sender<Vec<f32>>),
    /// Close the stream and exit the thread.
    Shutdown,
}

/// One open input stream shared by every recording. Lives in `WARM`.
struct WarmHandle {
    cmd_tx: std::sync::mpsc::Sender<WarmCommand>,
    stream_dead: Arc<AtomicBool>,
    thread: thread::JoinHandle<()>,
    /// The device and rate the stream was built for; a change rebuilds it.
    key: (String, u32),
}

static WARM: std::sync::OnceLock<Mutex<Option<WarmHandle>>> = std::sync::OnceLock::new();
/// Serialises `warm::ensure` so a startup pre-warm and a key press cannot
/// each tear down the other's stream.
static WARM_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

fn warm_slot() -> &'static Mutex<Option<WarmHandle>> {
    WARM.get_or_init(|| Mutex::new(None))
}

/// Take the current warm stream out of the slot and shut it down.
pub(super) fn warm_shutdown() {
    let handle = warm_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    if let Some(WarmHandle {
        cmd_tx,
        thread,
        ..
    }) = handle
    {
        let _ = cmd_tx.send(WarmCommand::Shutdown);
        let _ = thread.join();
    }
}

/// Open the warm stream at daemon start so the first recording is warm too.
pub(crate) async fn prewarm(config: &AudioConfig) {
    if config.warm_capture {
        if let Err(e) = warm::ensure(config).await {
            tracing::warn!(
                "Warm capture not started ({}); the first recording opens the device itself",
                e
            );
        }
    }
}

mod warm {
    use super::*;

    /// Make sure a live warm stream exists for `config`, then start a
    /// recording on it. A stream that died, or was built for another device
    /// or sample rate, is rebuilt first.
    pub(super) async fn begin(
        config: &AudioConfig,
        tx: mpsc::Sender<Vec<f32>>,
    ) -> Result<std::sync::mpsc::Sender<WarmCommand>, AudioError> {
        let cmd_tx = ensure(config).await?;
        let (resp_tx, resp_rx) = oneshot::channel();
        if cmd_tx
            .send(WarmCommand::Begin { tx, resp: resp_tx })
            .is_err()
        {
            warm_shutdown();
            return Err(AudioError::StreamError(
                "warm capture thread exited".to_string(),
            ));
        }
        match tokio::time::timeout(std::time::Duration::from_secs(2), resp_rx).await {
            Ok(Ok(Ok(()))) => Ok(cmd_tx),
            Ok(Ok(Err(e))) => {
                // The stream died between recordings: drop it so the next
                // press rebuilds instead of failing the same way.
                warm_shutdown();
                Err(AudioError::StreamError(e))
            }
            Ok(Err(_)) => Err(AudioError::StreamError(
                "warm capture thread exited".to_string(),
            )),
            Err(_) => Err(AudioError::Timeout(2)),
        }
    }

    /// Open the warm stream if there is none for this config.
    pub(super) async fn ensure(
        config: &AudioConfig,
    ) -> Result<std::sync::mpsc::Sender<WarmCommand>, AudioError> {
        let _serial = WARM_LOCK
            .get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await;
        let key = (config.device.clone(), config.sample_rate);
        {
            let slot = warm_slot();
            let guard = slot.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(handle) = guard.as_ref() {
                if handle.key == key && !handle.stream_dead.load(Ordering::SeqCst) {
                    return Ok(handle.cmd_tx.clone());
                }
            }
        }
        // Wrong device, or dead: start over.
        warm_shutdown();
        let (handle, ready_rx) = spawn(config.clone(), key);
        let cmd_tx = handle.cmd_tx.clone();
        *warm_slot().lock().unwrap_or_else(|p| p.into_inner()) = Some(handle);
        let budget = super::super::devices::SOUND_SERVER_TIMEOUT + STREAM_READY_TIMEOUT;
        match tokio::time::timeout(budget, ready_rx).await {
            Ok(Ok(Ok(()))) => Ok(cmd_tx),
            Ok(Ok(Err(e))) => {
                warm_shutdown();
                Err(AudioError::StreamError(e))
            }
            Ok(Err(_)) => {
                warm_shutdown();
                Err(AudioError::StreamError(
                    "warm capture thread exited before the stream started".to_string(),
                ))
            }
            Err(_) => {
                warm_shutdown();
                Err(AudioError::Timeout(budget.as_secs() as u32))
            }
        }
    }

    /// Spawn the thread that owns the stream. Resolves `ready` once the
    /// stream is playing, or with the reason it could not be.
    fn spawn(
        config: AudioConfig,
        key: (String, u32),
    ) -> (WarmHandle, oneshot::Receiver<Result<(), String>>) {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<WarmCommand>();
        let (ready_tx, ready_rx) = oneshot::channel::<Result<(), String>>();
        let rate = config.sample_rate as usize;
        let ring_cap = (config.pre_roll_ms as usize * rate / 1000).min(rate * 2);
        let shared = WarmShared {
            recording: Arc::new(AtomicBool::new(false)),
            buffer: Arc::new(Mutex::new(Vec::new())),
            ring: Arc::new(Mutex::new(Vec::new())),
            ring_cap,
            tx: Arc::new(Mutex::new(None)),
        };
        let stream_dead = Arc::new(AtomicBool::new(false));
        let stream_dead_for_cb = stream_dead.clone();
        let stream_dead_for_thread = stream_dead.clone();

        let thread = thread::spawn(move || {
            // The device lookup blocks on some hosts; this is its own thread,
            // so the daemon's event loop never waits on it.
            let host = cpal::default_host();
            let device = if config.device == "default" {
                host.default_input_device()
                    .ok_or_else(|| AudioError::DeviceNotFound("default".to_string()))
            } else {
                find_audio_device(&host, &config.device)
            };
            let device = match device {
                Ok(d) => d,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.to_string()));
                    return;
                }
            };
            let supported = match device.default_input_config() {
                Ok(c) => c,
                Err(e) => {
                    let _ = ready_tx.send(Err(AudioError::Connection(e.to_string()).to_string()));
                    return;
                }
            };
            let device_name = device.name().unwrap_or_else(|_| "unknown".to_string());
            let source_rate = supported.sample_rate().0;
            tracing::info!(
                "Warm capture: keeping audio device open: {} ({} Hz, {} ch)",
                device_name,
                source_rate,
                supported.channels()
            );
            let stream_config = cpal::StreamConfig {
                channels: supported.channels(),
                sample_rate: supported.sample_rate(),
                buffer_size: cpal::BufferSize::Default,
            };
            // A stream error is terminal for that stream (#642). The flag is
            // what the next `ensure` reads to rebuild instead of reusing it.
            let err_fn = move |err| {
                tracing::error!("Audio stream error, warm capture is now dead: {}", err);
                stream_dead_for_cb.store(true, Ordering::SeqCst);
            };
            let resampler: Arc<Mutex<Option<super::super::resampler::StreamResampler>>> =
                Arc::new(Mutex::new(if source_rate == config.sample_rate {
                    None
                } else {
                    match super::super::resampler::StreamResampler::new(
                        source_rate,
                        config.sample_rate,
                    ) {
                        Ok(r) => Some(r),
                        Err(e) => {
                            tracing::error!("{e}; capture will run without rate conversion");
                            None
                        }
                    }
                }));
            let resampler_for_finish = resampler.clone();
            let make_params = || StreamBuildParams {
                samples: shared.buffer.clone(),
                tx: None,
                source_channels: supported.channels() as usize,
                resampler: resampler.clone(),
                warm: Some(shared.clone()),
            };

            let stream = match supported.sample_format() {
                cpal::SampleFormat::F32 => {
                    build_stream::<f32>(&device, &stream_config, make_params(), err_fn)
                }
                cpal::SampleFormat::I16 => {
                    build_stream::<i16>(&device, &stream_config, make_params(), err_fn)
                }
                cpal::SampleFormat::U16 => {
                    build_stream::<u16>(&device, &stream_config, make_params(), err_fn)
                }
                format => {
                    let _ = ready_tx.send(Err(format!("unsupported sample format {format:?}")));
                    return;
                }
            };
            let stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("could not open the input stream: {e}")));
                    return;
                }
            };
            if let Err(e) = stream.play() {
                let _ = ready_tx.send(Err(format!("could not start the input stream: {e}")));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            tracing::debug!("Warm capture thread started");

            loop {
                match cmd_rx.recv() {
                    Ok(WarmCommand::Begin { tx, resp }) => {
                        if stream_dead_for_thread.load(Ordering::SeqCst) {
                            let _ = resp.send(Err(
                                "audio stream failed; it will be reopened on the next recording"
                                    .to_string(),
                            ));
                            continue;
                        }
                        if let Ok(mut slot) = shared.tx.lock() {
                            *slot = Some(tx);
                        }
                        if let Ok(mut buffer) = shared.buffer.lock() {
                            buffer.clear();
                            if ring_cap > 0 {
                                if let Ok(ring) = shared.ring.lock() {
                                    buffer.extend_from_slice(&ring);
                                }
                            }
                        }
                        shared.recording.store(true, Ordering::SeqCst);
                        tracing::debug!("Warm capture: recording (pre-roll {} ms)", config.pre_roll_ms);
                        let _ = resp.send(Ok(()));
                    }
                    Ok(WarmCommand::Finish(resp)) => {
                        shared.recording.store(false, Ordering::SeqCst);
                        if let Ok(mut slot) = shared.tx.lock() {
                            *slot = None;
                        }
                        if stream_dead_for_thread.load(Ordering::SeqCst) {
                            tracing::error!(
                                "Audio device '{}' failed during this recording; \
                                 the transcript will be short or empty.",
                                device_name
                            );
                        }
                        // Drain the resampler's delay line into the recording (#641).
                        if let Ok(mut guard) = resampler_for_finish.lock() {
                            if let Some(r) = guard.as_mut() {
                                let tail = r.flush();
                                if !tail.is_empty() {
                                    if let Ok(mut b) = shared.buffer.lock() {
                                        b.extend_from_slice(&tail);
                                    }
                                }
                            }
                        }
                        let collected = shared
                            .buffer
                            .lock()
                            .map(|mut b| std::mem::take(&mut *b))
                            .unwrap_or_default();
                        let _ = resp.send(collected);
                    }
                    Ok(WarmCommand::GetSamples(resp)) => {
                        let samples = shared
                            .buffer
                            .lock()
                            .map(|mut b| std::mem::take(&mut *b))
                            .unwrap_or_default();
                        let _ = resp.send(samples);
                    }
                    Ok(WarmCommand::Shutdown) | Err(_) => {
                        let _ = stream.pause();
                        drop(stream);
                        tracing::debug!("Warm capture thread stopped");
                        break;
                    }
                }
            }
        });

        (
            WarmHandle {
                cmd_tx,
                stream_dead,
                thread,
                key,
            },
            ready_rx,
        )
    }
}

/// Build an input stream for a specific sample type
fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    params: StreamBuildParams,
    err_fn: impl Fn(cpal::StreamError) + Send + 'static,
) -> Result<cpal::Stream, AudioError>
where
    T: cpal::Sample + cpal::SizedSample + Send + 'static,
    f32: cpal::FromSample<T>,
{
    use cpal::traits::DeviceTrait;

    let StreamBuildParams {
        samples,
        tx,
        source_channels,
        resampler,
        warm,
    } = params;

    let stream = device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                // Convert to f32 and mix to mono
                let mono_f32: Vec<f32> = data
                    .chunks(source_channels)
                    .map(|frame| {
                        let sum: f32 = frame
                            .iter()
                            .map(|&s| <f32 as cpal::FromSample<T>>::from_sample_(s))
                            .sum();
                        sum / source_channels as f32
                    })
                    .collect();

                // Resample if needed. The resampler is stateful and lives as
                // long as the stream: converting each callback independently
                // reset the read position ~100 times a second and produced a
                // discontinuity at every chunk boundary (#641).
                let resampled = match resampler.lock() {
                    Ok(mut r) => match r.as_mut() {
                        Some(r) => r.push(&mono_f32),
                        None => mono_f32,
                    },
                    Err(_) => mono_f32,
                };

                match &warm {
                    Some(w) => {
                        // Warm stream. Between recordings only the pre-roll
                        // ring is kept; during one, the recording buffer and
                        // the chunk sink for this recording.
                        if w.recording.load(Ordering::SeqCst) {
                            if let Ok(mut b) = w.buffer.lock() {
                                b.extend_from_slice(&resampled);
                            }
                            let sink = w.tx.lock().ok().and_then(|g| (*g).clone());
                            if let Some(t) = sink {
                                let _ = t.try_send(resampled);
                            }
                        } else if w.ring_cap > 0 {
                            if let Ok(mut r) = w.ring.lock() {
                                r.extend_from_slice(&resampled);
                                let over = r.len() as i64 - w.ring_cap as i64;
                                if over > 0 {
                                    r.drain(..over as usize);
                                }
                            }
                        }
                    }
                    None => {
                        // Store samples
                        if let Ok(mut guard) = samples.lock() {
                            guard.extend_from_slice(&resampled);
                        }

                        // Send chunk for streaming (ignore errors - receiver might be gone)
                        if let Some(tx) = &tx {
                            let _ = tx.try_send(resampled);
                        }
                    }
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| AudioError::StreamError(e.to_string()))?;

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::super::resampler::resample_buffer;

    // These moved off the removed linear-interpolation `resample()` and onto
    // the band-limited path (#641). They cover very short inputs, which is a
    // real case: a recording shorter than one FFT chunk still has to come out
    // the other side.

    #[test]
    fn test_resample_same_rate() {
        let samples = vec![1.0, 2.0, 3.0, 4.0];
        let result = resample_buffer(&samples, 16000, 16000);
        assert_eq!(result, samples);
    }

    #[test]
    fn test_resample_downsample() {
        let samples = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let result = resample_buffer(&samples, 48000, 16000);
        // 48000 -> 16000 is 3:1, so 8 samples land around 3.
        assert!(
            result.len() >= 2 && result.len() <= 4,
            "expected about 3 samples, got {}",
            result.len()
        );
    }

    #[test]
    fn test_resample_upsample() {
        let samples = vec![1.0, 2.0];
        let result = resample_buffer(&samples, 8000, 16000);
        assert_eq!(result.len(), 4);
    }

    #[test]
    fn test_resample_empty() {
        let samples: Vec<f32> = vec![];
        assert!(resample_buffer(&samples, 48000, 16000).is_empty());
    }
}
