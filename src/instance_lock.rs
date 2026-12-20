//! The single-instance lock.
//!
//! Two daemons must not run at once: they would fight over the hotkey, the
//! overlay and the runtime files. The lock is a file in the runtime directory
//! that carries the owner's PID, and every external caller (`voxtype status`,
//! `voxtype record`, the settings window) reads that PID to find the daemon.
//!
//! On Unix the lock is a `pidlock`, which binds a Unix socket. On Windows
//! there is no `flock`, so the lockfile is created exclusively (`CREATE_NEW`)
//! and the owner's PID is written into it. A lockfile left behind by a
//! crashed daemon is reclaimed only when the PID it names is gone.

#[cfg(unix)]
pub use pidlock::Pidlock as InstanceLock;

#[cfg(windows)]
use std::path::PathBuf;

/// A platform with neither of the above gets a lock that does nothing.
#[cfg(not(any(unix, windows)))]
pub struct InstanceLock;

#[cfg(not(any(unix, windows)))]
impl InstanceLock {
    pub fn new(_path: &str) -> Self {
        Self
    }
    pub fn acquire(&mut self) -> std::result::Result<(), String> {
        Ok(())
    }
    pub fn release(&mut self) -> std::result::Result<(), String> {
        Ok(())
    }
}

#[cfg(windows)]
pub struct InstanceLock {
    path: PathBuf,
    held: bool,
}

#[cfg(windows)]
impl InstanceLock {
    pub fn new(path: &str) -> Self {
        Self {
            path: PathBuf::from(path),
            held: false,
        }
    }

    /// Take the lock by creating the lockfile exclusively.
    ///
    /// Windows has no `flock`, so exclusivity comes from `CREATE_NEW`: a
    /// second daemon cannot create the file while the first holds it. A
    /// lockfile left behind by a crashed daemon is reclaimed only when the
    /// PID it names is no longer alive.
    pub fn acquire(&mut self) -> std::result::Result<(), String> {
        use std::io::Write;

        for attempt in 0..2 {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&self.path)
            {
                Ok(mut file) => {
                    let _ = file.write_all(std::process::id().to_string().as_bytes());
                    self.held = true;
                    return Ok(());
                }
                Err(_) => {
                    if attempt == 1 {
                        return Err(format!("lock file exists at {:?}", self.path));
                    }
                    let holder = std::fs::read_to_string(&self.path)
                        .ok()
                        .and_then(|contents| contents.trim().parse::<i32>().ok())
                        .filter(|pid| *pid > 1);
                    if let Some(pid) = holder {
                        if crate::daemon_status::is_running(pid) {
                            return Err(format!("voxtype daemon already running (pid {})", pid));
                        }
                    }
                    tracing::info!("Removing stale lockfile at {:?}", self.path);
                    let _ = std::fs::remove_file(&self.path);
                }
            }
        }
        Err(format!(
            "could not acquire the instance lock at {:?}",
            self.path
        ))
    }

    pub fn release(&mut self) -> std::result::Result<(), String> {
        // Only the instance that actually took the lock may clear it. A
        // refused second instance drops its (never-held) lock on the way
        // out and must not delete the running daemon's lockfile.
        if self.held {
            let _ = std::fs::remove_file(&self.path);
            self.held = false;
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
