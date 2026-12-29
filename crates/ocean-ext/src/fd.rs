//! File descriptors PHP names by number: the worker's stdin and stdout.
//!
//! The extension never takes over a descriptor PHP may still use; it
//! duplicates it and owns the copy. This module holds the crate's only
//! `unsafe` (ADR-0021 point 6); `phpt/channel/003-descriptors.phpt` tests
//! it.

#![allow(unsafe_code)]

use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

/// A close-on-exec duplicate of `fd`, owned by the caller.
///
/// # Errors
///
/// `fd` is not an open descriptor (`EBADF`), or no descriptor is free.
pub fn duplicate(fd: RawFd) -> io::Result<OwnedFd> {
    // F_DUPFD_CLOEXEC takes any integer and fails with EBADF for one that
    // is not open, so no value of `fd` is unsound here.
    // SAFETY: fcntl with F_DUPFD_CLOEXEC reads no memory; its third
    // argument is the lowest descriptor number to return.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `copy` was just returned by fcntl, so it is an open
    // descriptor that nothing else in the process owns or will close.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}
