//! Windows audio-level hub: named-pipe transport.
//!
//! Unix carries the 16-byte [`AudioFrame`] stream over a filesystem socket.
//! Windows has no equivalent in this codebase (tokio's `UnixStream` is
//! unix-only), so the frames travel over a named pipe instead. The wire
//! format is identical — 16-byte frames, native endian, 100 Hz — so the
//! OSD client code is shared apart from the connect call.
//!
//! The pipe name is per-user (`\\.\pipe\voxtype-audio-<USERNAME>`) so two
//! users on the same box don't collide.

use super::AudioFrame;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Per-subscriber bounded queue. 30 frames = 300 ms at 100 Hz; if a client
/// can't keep up over that window, drop it.
const SUBSCRIBER_QUEUE_DEPTH: usize = 30;

/// Name of the named pipe that carries audio frames.
pub fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".to_string());
    format!(r"\\.\pipe\voxtype-audio-{user}")
}

/// Default path (pipe name) for the audio-frames transport.
pub fn default_socket_path() -> PathBuf {
    PathBuf::from(pipe_name())
}

/// The live broadcast endpoint plus telemetry counters.
struct HubState {
    /// Bounded mpsc channel: recording-session producers send frames here,
    /// the broadcaster task drains it and fans out to clients.
    broadcast_tx: mpsc::Sender<AudioFrame>,
    /// Running count of attached subscribers, for telemetry/logging.
    subscriber_count: Mutex<usize>,
}

struct HubInner {
    /// Live state; replaced atomically by the watchdog on respawn.
    state: RwLock<Arc<HubState>>,
    /// Immutable: the pipe name used both for `bind()` and `cleanup()`.
    socket_path: PathBuf,
}

impl HubInner {
    fn current(&self) -> Arc<HubState> {
        // Panic-on-poison is fine here: a poisoned lock means a writer task
        // panicked while replacing the state, which is already unrecoverable.
        self.state.read().expect("levels hub state lock").clone()
    }

    fn replace(&self, new_state: Arc<HubState>) {
        let mut guard = self.state.write().expect("levels hub state lock");
        *guard = new_state;
    }
}

/// Hub for distributing audio frames to subscribers.
///
/// Mirrors the Unix `LevelHub` API exactly: the hub owns the listener, the
/// recording sessions feed frames in through [`LevelHub::frame_sink`], and
/// the hub fans them out non-blockingly to every connected subscriber.
#[derive(Clone)]
pub struct LevelHub {
    inner: Arc<HubInner>,
}

impl LevelHub {
    /// Bind the named pipe and start the broadcaster task.
    pub async fn start(socket_path: PathBuf) -> io::Result<Self> {
        let (state, accept_h, broadcast_h) = bind_and_spawn(&socket_path)?;
        tracing::info!("Audio level pipe listening at {:?}", socket_path);

        let inner = Arc::new(HubInner {
            state: RwLock::new(state),
            socket_path: socket_path.clone(),
        });

        spawn_watchdog(inner.clone(), accept_h, broadcast_h);

        Ok(Self { inner })
    }

    /// Returns a sender that recording sessions can use to publish frames.
    ///
    /// The handle survives a hub respawn: it reads the current broadcast
    /// channel on each publish.
    pub fn frame_sink(&self) -> FrameSink {
        FrameSink {
            inner: self.inner.clone(),
        }
    }

    /// Path (pipe name) of the bound transport.
    pub fn socket_path(&self) -> &Path {
        &self.inner.socket_path
    }

    /// Best-effort cleanup. Named pipes are kernel objects that vanish with
    /// the last handle, so there is nothing to unlink.
    pub fn cleanup(&self) {}
}

/// Sender handle handed out by [`LevelHub::frame_sink`].
pub struct FrameSink {
    inner: Arc<HubInner>,
}

impl FrameSink {
    /// Try to publish a frame. Drops the frame if the broadcaster is backed
    /// up. Never blocks and never allocates.
    #[inline]
    pub fn publish(&self, frame: AudioFrame) {
        let state = self.inner.current();
        let _ = state.broadcast_tx.try_send(frame);
    }
}

/// One subscriber's per-connection mailbox.
struct SubscriberSlot {
    tx: mpsc::Sender<AudioFrame>,
}

/// Bind the pipe and spawn the accept + broadcast tasks. Returns the fresh
/// `HubState` plus both `JoinHandle`s so the watchdog can supervise them.
fn bind_and_spawn(
    pipe_path: &Path,
) -> io::Result<(Arc<HubState>, JoinHandle<()>, JoinHandle<()>)> {
    let name = pipe_path.to_string_lossy().to_string();

    // `first_pipe_instance(true)` fails loudly if another daemon already
    // holds the pipe, instead of silently sharing it.
    let first = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&name)?;

    // Frame fan-in: any number of recording-session producers can send.
    // 200 frames = 2 seconds of buffered headroom at 100 Hz.
    let (broadcast_tx, broadcast_rx) = mpsc::channel::<AudioFrame>(200);

    let state = Arc::new(HubState {
        broadcast_tx,
        subscriber_count: Mutex::new(0),
    });

    let (sub_tx, sub_rx) = mpsc::unbounded_channel::<SubscriberSlot>();

    let state_for_accept = state.clone();
    let accept_handle = tokio::spawn(run_accept_loop(first, name, sub_tx, state_for_accept));

    let broadcast_handle = tokio::spawn(run_broadcast_loop(broadcast_rx, sub_rx));

    Ok((state, accept_handle, broadcast_handle))
}

/// Watchdog task. Lives for the lifetime of the daemon.
///
/// Awaits both internal task handles via `select!`. The first one to
/// resolve triggers a loud ERROR log and a respawn of the entire hub.
fn spawn_watchdog(
    inner: Arc<HubInner>,
    mut accept_handle: JoinHandle<()>,
    mut broadcast_handle: JoinHandle<()>,
) {
    tokio::spawn(async move {
        loop {
            let exit = tokio::select! {
                res = &mut accept_handle => ("accept", res),
                res = &mut broadcast_handle => ("broadcast", res),
            };

            let (which, res) = exit;
            match res {
                Ok(()) => tracing::error!(
                    task = which,
                    "Audio level {} loop exited unexpectedly (no panic). \
                     Respawning the LevelHub. See issue #391.",
                    which
                ),
                Err(join_err) => tracing::error!(
                    task = which,
                    err = %join_err,
                    "Audio level {} loop panicked or was cancelled. \
                     Respawning the LevelHub. See issue #391.",
                    which
                ),
            }

            accept_handle.abort();
            broadcast_handle.abort();

            // Rebuild. If the pipe can't be created, back off and retry.
            // We never give up: a dead listener is the bug we're paid to fix.
            loop {
                match bind_and_spawn(&inner.socket_path) {
                    Ok((new_state, ah, bh)) => {
                        inner.replace(new_state);
                        tracing::info!("Audio level pipe rebound at {:?}", inner.socket_path);
                        accept_handle = ah;
                        broadcast_handle = bh;
                        break;
                    }
                    Err(e) => {
                        tracing::error!(
                            err = %e,
                            "Failed to rebind audio level pipe; will retry"
                        );
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }
            }
        }
    });
}

/// Accept loop: waits for OSD clients to connect to the pipe.
///
/// A named pipe instance serves exactly one client, so the loop keeps a
/// spare instance ready: it creates the next one as soon as the current
/// one is handed to a writer task.
async fn run_accept_loop(
    first: NamedPipeServer,
    pipe_name: String,
    sub_tx: mpsc::UnboundedSender<SubscriberSlot>,
    state: Arc<HubState>,
) {
    let mut pending = Some(first);
    loop {
        let server = match pending.take() {
            Some(s) => s,
            None => match ServerOptions::new().create(&pipe_name) {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("Audio pipe create error: {}", e);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };

        // Wait for a client to connect to this instance.
        if let Err(e) = server.connect().await {
            tracing::warn!("Audio pipe connect error: {}", e);
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }

        let (tx, rx) = mpsc::channel::<AudioFrame>(SUBSCRIBER_QUEUE_DEPTH);
        let slot = SubscriberSlot { tx };
        if sub_tx.send(slot).is_err() {
            // Broadcaster has shut down; close the new connection.
            break;
        }

        let state_for_writer = state.clone();
        tokio::spawn(async move {
            {
                let mut count = state_for_writer.subscriber_count.lock().expect("subscriber count");
                *count += 1;
                tracing::debug!("Audio subscriber connected (count={})", *count);
            }
            run_subscriber_writer(server, rx).await;
            {
                let mut count = state_for_writer.subscriber_count.lock().expect("subscriber count");
                *count = count.saturating_sub(1);
                tracing::debug!("Audio subscriber disconnected (count={})", *count);
            }
        });
    }
}

/// Writer task for one connected subscriber.
async fn run_subscriber_writer(mut server: NamedPipeServer, mut rx: mpsc::Receiver<AudioFrame>) {
    let mut written: u64 = 0;
    while let Some(frame) = rx.recv().await {
        let bytes = frame.to_bytes();
        if written == 0 {
            tracing::debug!("Audio subscriber writing first frame (seq={})", frame.seq);
        }
        written += 1;
        if let Err(e) = server.write_all(&bytes).await {
            tracing::trace!("Audio subscriber write error: {}", e);
            break;
        }
    }
    let _ = server.shutdown().await;
}

/// Fan-out: drain the broadcast channel and push each frame into every
/// subscriber's queue.
async fn run_broadcast_loop(
    mut frame_rx: mpsc::Receiver<AudioFrame>,
    mut new_subs: mpsc::UnboundedReceiver<SubscriberSlot>,
) {
    let mut subscribers: Vec<mpsc::Sender<AudioFrame>> = Vec::new();
    let mut seen_frame = false;

    loop {
        tokio::select! {
            // New subscriber connected; add to fan-out list.
            slot = new_subs.recv() => {
                match slot {
                    Some(slot) => subscribers.push(slot.tx),
                    None => {
                        // Listener gone; nothing more to do.
                        break;
                    }
                }
            }
            // New frame from a recording session; fan out.
            frame = frame_rx.recv() => {
                match frame {
                    Some(frame) => {
                        if !seen_frame {
                            seen_frame = true;
                            tracing::debug!(
                                "Audio broadcast received first frame (seq={})",
                                frame.seq
                            );
                        }
                        // Drain any pending new-subscriber notifications first
                        // so a fast reconnect after recording doesn't wait a
                        // whole frame to start receiving.
                        while let Ok(slot) = new_subs.try_recv() {
                            subscribers.push(slot.tx);
                        }
                        if subscribers.is_empty() {
                            continue;
                        }
                        for sub in &subscribers {
                            let _ = sub.try_send(frame);
                        }
                        if subscribers.is_empty() {
                            tracing::debug!("Audio broadcast has no subscribers; dropping frame");
                        }
                    }
                    None => break,
                }
            }
        }
    }
}
