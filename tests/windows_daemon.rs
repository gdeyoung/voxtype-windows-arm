//! The Windows daemon has to be findable from the command line.
//!
//! Two things make that work, and both were broken on Windows:
//!
//!   * the single-instance lock. The Windows build stubbed it out, so the
//!     lockfile was never created and every caller (`voxtype status`,
//!     `voxtype record`, the settings window) reported "daemon not running"
//!     while a healthy daemon was up.
//!   * the liveness check behind that lock. It read `pid > 0`, which calls
//!     every stale lockfile live forever, so a crashed daemon's lockfile
//!     could never be reclaimed.
//!
//! The tests live here rather than in the library's unit tests because the
//! library's test modules are Linux-only: they do not compile on Windows.

#![cfg(windows)]

use voxtype::daemon_status::is_running;
use voxtype::instance_lock::InstanceLock;

/// A lockfile left behind by a process that is gone must not look live.
#[test]
fn is_running_follows_the_process_table() {
    assert!(is_running(std::process::id() as i32));
    assert!(!is_running(0));
    assert!(!is_running(-1));

    // A process that has exited is not running.
    let mut child = std::process::Command::new("cmd")
        .args(["/c", "exit"])
        .spawn()
        .expect("spawn cmd");
    let pid = child.id() as i32;
    child.wait().expect("wait for cmd");
    assert!(!is_running(pid));
}

/// The lock is exclusive, and it says who holds it.
#[test]
fn instance_lock_is_exclusive_and_reclaims_a_stale_lock() {
    let dir = std::env::temp_dir().join(format!("voxtype-lock-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the test dir");
    let path = dir.join("voxtype.lock");

    let mut first = InstanceLock::new(path.to_string_lossy().as_ref());
    assert!(first.acquire().is_ok(), "the first instance must take the lock");
    assert!(path.exists());
    // The lockfile carries the PID: that is how the CLI finds the daemon.
    assert_eq!(
        std::fs::read_to_string(&path)
            .expect("read the lockfile")
            .trim(),
        std::process::id().to_string()
    );

    // A second instance is refused and must not clear the holder's lock.
    let mut second = InstanceLock::new(path.to_string_lossy().as_ref());
    assert!(second.acquire().is_err(), "the lock must be exclusive");
    assert!(
        path.exists(),
        "a refused instance must not delete the running daemon's lockfile"
    );

    // A lock left behind by a process that is gone is reclaimed.
    std::fs::write(&path, "4294967294").expect("write a stale lockfile");
    let mut third = InstanceLock::new(path.to_string_lossy().as_ref());
    assert!(
        third.acquire().is_ok(),
        "a stale lockfile must be reclaimable"
    );

    std::fs::remove_dir_all(&dir).ok();
}
