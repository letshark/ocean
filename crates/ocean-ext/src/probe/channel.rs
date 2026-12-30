//! Socket pairs for the channel's tests: one end is the worker's, which
//! the test opens a channel on, the other the runtime's, which the test
//! reads and writes through `php://fd/N`. And a pipe, which the channel
//! refuses. One direction of the runtime's end can be shut down: writing,
//! as the runtime does when it stops a worker, or reading.
//!
//! The probe owns the descriptors until the test closes them with
//! `ocean_probe_close()`: PHP has no function that closes a descriptor by
//! number, and both `channel()` and `php://fd/N` work on duplicates.

use std::io;
use std::net::Shutdown;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, PoisonError};

use ext_php_rs::prelude::*;

/// The descriptors handed out and not closed yet.
static OPEN: Mutex<Vec<OwnedFd>> = Mutex::new(Vec::new());

/// Registers this module's functions.
pub fn register(module: ModuleBuilder) -> ModuleBuilder {
    module
        .function(wrap_function!(socket_pair))
        .function(wrap_function!(pipe))
        .function(wrap_function!(close))
        .function(wrap_function!(shutdown))
}

/// Returns the two descriptors of a new Unix stream socket pair.
///
/// # Errors
///
/// If the pair cannot be created.
#[php_function]
#[php(name = "ocean_probe_socket_pair")]
pub fn socket_pair() -> Result<Vec<i64>, String> {
    let (one, other) = UnixStream::pair().map_err(|e| format!("socketpair: {e}"))?;
    Ok(keep(OwnedFd::from(one), OwnedFd::from(other)))
}

/// Returns the two descriptors of a new pipe: the end to read, then the
/// end to write.
///
/// # Errors
///
/// If the pipe cannot be created.
#[php_function]
#[php(name = "ocean_probe_pipe")]
pub fn pipe() -> Result<Vec<i64>, String> {
    let (read, write) = io::pipe().map_err(|e| format!("pipe: {e}"))?;
    Ok(keep(OwnedFd::from(read), OwnedFd::from(write)))
}

/// Keeps two descriptors open until the test closes them, and returns
/// their numbers.
fn keep(one: OwnedFd, other: OwnedFd) -> Vec<i64> {
    let numbers = vec![i64::from(one.as_raw_fd()), i64::from(other.as_raw_fd())];
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    open.push(one);
    open.push(other);
    numbers
}

/// Closes a descriptor `socket_pair()` or `pipe()` returned; returns whether it was
/// open.
#[php_function]
#[php(name = "ocean_probe_close")]
#[must_use]
pub fn close(fd: i64) -> bool {
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    let before = open.len();
    open.retain(|owned| i64::from(owned.as_raw_fd()) != fd);
    open.len() != before
}

/// Shuts down one direction of a descriptor `socket_pair()` returned:
/// `"write"`, and its peer reads the end of its input but can still write
/// back; `"read"`, and its peer's writes fail while its reads still wait.
/// Returns whether the descriptor was open.
///
/// # Errors
///
/// If the direction is neither, or the descriptor cannot be duplicated or
/// shut down.
#[php_function]
#[php(name = "ocean_probe_shutdown")]
pub fn shutdown(fd: i64, direction: &str) -> Result<bool, String> {
    let how = match direction {
        "read" => Shutdown::Read,
        "write" => Shutdown::Write,
        other => return Err(format!("no direction {other:?}: \"read\" or \"write\"")),
    };
    let open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(owned) = open.iter().find(|owned| i64::from(owned.as_raw_fd()) == fd) else {
        return Ok(false);
    };
    // shutdown(2) acts on the socket, not on the descriptor: shutting down
    // a duplicate shuts down every descriptor of it.
    let stream = UnixStream::from(owned.try_clone().map_err(|e| format!("dup: {e}"))?);
    stream.shutdown(how).map_err(|e| format!("shutdown: {e}"))?;
    Ok(true)
}
