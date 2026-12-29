//! The tokio runtime of this process (ADR-0004 point 3): a
//! `current_thread` runtime, started on first use and driven only by the
//! PHP thread inside `wait()` and `cancel()`. There is no runtime thread:
//! operations progress only while PHP waits, which the scheduler does
//! whenever every Fiber is suspended.
//!
//! The fork guard (spike S3 point 9, ADR-0021 point 6): a process forked
//! after the runtime started inherits its state, including the epoll
//! instance it would share with the parent and possibly a lock held at the
//! fork. Every entry point that touches the runtime or the ticket table
//! therefore calls [`ensure_owner`] first, before any lock; every handle
//! that owns I/O is a [`ProcessBound`], leaked in a forked child; and
//! module shutdown leaks the runtime there instead of stopping it. A fork
//! before first use is safe: the child starts its own runtime.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use std::{mem, process};

use tokio::runtime::{Builder, Runtime};

use crate::error::ExtensionError;

/// How long module shutdown waits for the runtime's blocking tasks, so a
/// worker exits well within a second (spike S2).
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);

/// The runtime of this process; `None` until first use. Shared through an
/// `Arc`, so `wait()` and `cancel()` drive it without holding this lock.
static RUNTIME: Mutex<Option<Arc<Runtime>>> = Mutex::new(None);

/// The process that started the runtime; 0 before first use.
static OWNER: AtomicU32 = AtomicU32::new(0);

/// Fails in a process forked after the runtime started.
///
/// # Errors
///
/// [`ExtensionError::Forked`] in such a process.
pub fn ensure_owner() -> Result<(), ExtensionError> {
    let owner = OWNER.load(Ordering::Acquire);
    let current = process::id();
    if owner == 0 || owner == current {
        Ok(())
    } else {
        Err(ExtensionError::Forked { owner, current })
    }
}

/// A value tied to this process's runtime: a channel, later a connection
/// or a client (ADR-0021 point 6). Dropped normally in the process that
/// created it; leaked in a forked child, because dropping it there would
/// touch the parent's runtime: removing a socket from the epoll instance
/// the two processes share would stop the parent from hearing of it.
pub struct ProcessBound<T> {
    value: Option<T>,
    pid: u32,
}

impl<T> ProcessBound<T> {
    pub fn new(value: T) -> Self {
        Self {
            value: Some(value),
            pid: process::id(),
        }
    }

    /// The value, unless this is a forked child.
    ///
    /// # Errors
    ///
    /// [`ExtensionError::Forked`] in a process other than the one that
    /// created it.
    pub fn get(&self) -> Result<&T, ExtensionError> {
        ensure_owner()?;
        let current = process::id();
        match &self.value {
            Some(value) if self.pid == current => Ok(value),
            _ => Err(ExtensionError::Forked {
                owner: self.pid,
                current,
            }),
        }
    }
}

impl<T> Drop for ProcessBound<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take()
            && self.pid != process::id()
        {
            mem::forget(value);
        }
    }
}

/// Returns the runtime, starting it on first use.
///
/// # Errors
///
/// [`ExtensionError::Forked`] in a forked child, [`ExtensionError::Runtime`]
/// if tokio cannot start.
pub fn start() -> Result<Arc<Runtime>, ExtensionError> {
    ensure_owner()?;
    let mut slot = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(runtime) = slot.as_ref() {
        return Ok(Arc::clone(runtime));
    }
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(ExtensionError::Runtime)?;
    let runtime = Arc::new(runtime);
    *slot = Some(Arc::clone(&runtime));
    OWNER.store(process::id(), Ordering::Release);
    Ok(runtime)
}

/// Returns the runtime if it has started.
pub fn active() -> Option<Arc<Runtime>> {
    RUNTIME
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Stops the runtime at module shutdown: running operations are dropped,
/// and the wait for blocking tasks is bounded by [`SHUTDOWN_TIMEOUT`]. In
/// a forked child the inherited runtime is leaked instead: it belongs to
/// the parent, and dropping it would touch the parent's I/O registrations.
pub fn shutdown() {
    let runtime = RUNTIME
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if ensure_owner().is_err() {
        mem::forget(runtime);
        return;
    }
    // No clone outlives a call into the extension, so this is the last
    // reference; were it not, dropping it would still stop the runtime.
    if let Some(runtime) = runtime.and_then(Arc::into_inner) {
        runtime.shutdown_timeout(SHUTDOWN_TIMEOUT);
    }
}
