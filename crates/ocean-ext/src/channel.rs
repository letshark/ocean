//! The worker's channel to the runtime (ADR-0015) as ticket operations
//! (ADR-0015 point 7): new requests and I/O completions arrive through the
//! same `wait()`.
//!
//! The extension knows only the frame's length prefix: a read completes
//! with one whole payload, and a write takes one whole frame. What a
//! payload holds is the PHP codec's business (`Ocean\Worker\Frame\Codec`),
//! the format's one PHP implementation.
//!
//! - **Reads** keep what they received in the channel, so a cancelled
//!   read loses no byte: the next one starts where it stopped. Reads are
//!   served one at a time, in order.
//! - **Writes** run in the background ([`tickets::spawn_background`]): a
//!   frame, once started, is written whole even if its operation is
//!   cancelled, and no two frames' bytes interleave.
//!
//! A failed read or write completes with an `int` code (the stubs list
//! them). After a failure, every later read, or write, fails with it too.

use std::io;
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::sync::Arc;

use ext_php_rs::binary::Binary;
use ext_php_rs::flags::ClassFlags;
use ext_php_rs::prelude::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::runtime::Runtime;
use tokio::sync::Mutex;

use crate::error::ExtensionError;
use crate::fd;
use crate::runtime::{self, ProcessBound};
use crate::tickets::{self, Outcome};

/// Largest payload a frame may announce, the runtime's limit (ADR-0015
/// point 2).
const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

/// The length prefix: a big-endian `u32`.
const PREFIX: usize = 4;

/// The least free space a read asks the socket to fill.
const READ_CHUNK: usize = 64 * 1024;

/// Above this, an empty read buffer gives its memory back, so one large
/// frame does not keep 16 MiB for the worker's life.
const KEEP_CAPACITY: usize = 1024 * 1024;

/// Failure codes, the `int` result of a read or write.
const ENDED_INSIDE_A_FRAME: i64 = 1;
const TOO_LARGE: i64 = 2;
const READ_FAILED: i64 = 3;
const WRITE_FAILED: i64 = 4;

/// Registers this module's class and functions.
pub fn register(module: ModuleBuilder) -> ModuleBuilder {
    module
        .class::<Channel>()
        .function(wrap_function!(channel))
        .function(wrap_function!(read_frame))
        .function(wrap_function!(write_frame))
}

/// An opaque handle: the channel's two ends. Only `channel()` creates
/// one; it is bound to the process that did (ADR-0021 point 6).
#[php_class]
#[php(name = "Ocean\\Ext\\Channel")]
#[php(flags = ClassFlags::Final.union(ClassFlags::NoDynamicProperties))]
pub struct Channel {
    ends: ProcessBound<Arc<Ends>>,
}

struct Ends {
    reader: Mutex<Reader>,
    writer: Mutex<Writer>,
}

struct Reader {
    stream: UnixStream,
    /// Received and not yet returned: the start of the next frame.
    buffer: Vec<u8>,
    failed: Option<i64>,
}

struct Writer {
    stream: UnixStream,
    failed: bool,
}

/// Opens the channel on the descriptors `input` and `output`, Unix
/// sockets that may be the same; the worker's are 0 and 1, one socket
/// (ADR-0015 point 1).
/// The extension reads and writes duplicates of them. Both become
/// non-blocking, as the descriptors they duplicate do: PHP must not read
/// or write them itself afterwards.
///
/// # Errors
///
/// `ValueError` for a number that is no descriptor;
/// [`ExtensionError::Channel`] if a descriptor is not open, is no Unix
/// socket, or cannot be read and written asynchronously; [`ExtensionError::Forked`] in a
/// forked child.
#[php_function]
#[php(name = "Ocean\\Ext\\channel")]
pub fn channel(input: i64, output: i64) -> Result<Channel, ExtensionError> {
    runtime::ensure_owner()?;
    let input = descriptor(1, "input", input)?;
    let output = descriptor(2, "output", output)?;
    let runtime = runtime::start()?;
    let ends = Ends {
        reader: Mutex::new(Reader {
            stream: open(&runtime, input)?,
            buffer: Vec::new(),
            failed: None,
        }),
        writer: Mutex::new(Writer {
            stream: open(&runtime, output)?,
            failed: false,
        }),
    };
    Ok(Channel {
        ends: ProcessBound::new(Arc::new(ends)),
    })
}

/// Starts reading the next frame and returns its ticket. The result is
/// the frame's payload, a string (empty for a frame of 0 bytes); `null`
/// when the peer closed the channel between frames; or a failure code:
/// 1 the channel ended inside a frame, 2 a frame announced more than
/// 16 MiB, 3 reading failed.
///
/// # Errors
///
/// [`ExtensionError::Forked`] in a forked child.
#[php_function]
#[php(name = "Ocean\\Ext\\read_frame")]
pub fn read_frame(channel: &Channel) -> Result<i64, ExtensionError> {
    runtime::ensure_owner()?;
    let ends = Arc::clone(channel.ends.get()?);
    tickets::start(read(ends))
}

/// Starts writing `frame`, a whole frame (length prefix and payload), and
/// returns its ticket. The result is `null` once the frame is written, or
/// the failure code 4: writing failed, the peer gone.
///
/// # Errors
///
/// `ValueError` for a string that is not one whole frame of at most
/// 16 MiB of payload; [`ExtensionError::Forked`] in a forked child.
#[php_function]
#[php(name = "Ocean\\Ext\\write_frame")]
pub fn write_frame(channel: &Channel, frame: Binary<u8>) -> Result<i64, ExtensionError> {
    runtime::ensure_owner()?;
    let ends = Arc::clone(channel.ends.get()?);
    let frame: Vec<u8> = frame.into();
    check_frame(&frame)?;
    tickets::start(async move {
        tickets::spawn_background(write(ends, frame))
            .await
            .unwrap_or(Outcome::Failed(WRITE_FAILED))
    })
}

fn descriptor(position: u8, name: &'static str, value: i64) -> Result<RawFd, ExtensionError> {
    RawFd::try_from(value)
        .ok()
        .filter(|fd| *fd >= 0)
        .ok_or(ExtensionError::Argument {
            function: "Ocean\\Ext\\channel",
            position,
            name,
            rule: "must be a file descriptor number",
        })
}

/// A non-blocking stream on a duplicate of `fd`, registered with the
/// runtime.
fn open(runtime: &Runtime, fd: RawFd) -> Result<UnixStream, ExtensionError> {
    let stream = StdUnixStream::from(fd::duplicate(fd).map_err(ExtensionError::Channel)?);
    // The channel is a Unix socket pair (ADR-0015), and reads and writes
    // are recv(2) and send(2): refuse anything else here, rather than fail
    // the first operation. getsockname(2) fails on what is no socket, and
    // the address's family tells a Unix socket from others.
    stream.local_addr().map_err(ExtensionError::Channel)?;
    stream
        .set_nonblocking(true)
        .map_err(ExtensionError::Channel)?;
    let _context = runtime.enter();
    UnixStream::from_std(stream).map_err(ExtensionError::Channel)
}

/// A frame's length prefix must announce exactly the bytes that follow it.
fn check_frame(frame: &[u8]) -> Result<(), ExtensionError> {
    let invalid = |rule| ExtensionError::Argument {
        function: "Ocean\\Ext\\write_frame",
        position: 2,
        name: "frame",
        rule,
    };
    let length = announced(frame).ok_or(invalid(
        "must be a whole frame: a big-endian u32 payload length, then the payload",
    ))?;
    if length > MAX_PAYLOAD {
        return Err(invalid("must hold a payload of at most 16 MiB"));
    }
    if frame.len() - PREFIX != length {
        return Err(invalid(
            "must be a whole frame: a big-endian u32 payload length, then the payload",
        ));
    }
    Ok(())
}

/// The payload length a buffer's prefix announces, once it has one.
fn announced(buffer: &[u8]) -> Option<usize> {
    let prefix: [u8; PREFIX] = buffer.get(..PREFIX)?.try_into().ok()?;
    usize::try_from(u32::from_be_bytes(prefix)).ok()
}

async fn read(ends: Arc<Ends>) -> Outcome {
    let mut reader = ends.reader.lock().await;
    let Reader {
        stream,
        buffer,
        failed,
    } = &mut *reader;
    loop {
        if let Some(code) = *failed {
            return Outcome::Failed(code);
        }
        if let Some(length) = announced(buffer) {
            if length > MAX_PAYLOAD {
                *failed = Some(TOO_LARGE);
                continue;
            }
            let end = PREFIX + length;
            if buffer.len() >= end {
                let payload = buffer[PREFIX..end].to_vec();
                buffer.drain(..end);
                if buffer.is_empty() && buffer.capacity() > KEEP_CAPACITY {
                    *buffer = Vec::new();
                }
                return Outcome::Bytes(payload);
            }
            buffer.reserve(end - buffer.len());
        }
        if buffer.capacity() - buffer.len() < READ_CHUNK {
            buffer.reserve(READ_CHUNK);
        }
        // Cancel-safe: dropped while waiting, it has received nothing, and
        // what earlier reads received stays in the buffer.
        match stream.read_buf(buffer).await {
            Ok(0) if buffer.is_empty() => return Outcome::Done,
            Ok(0) => *failed = Some(ENDED_INSIDE_A_FRAME),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => *failed = Some(READ_FAILED),
        }
    }
}

async fn write(ends: Arc<Ends>, frame: Vec<u8>) -> Outcome {
    let mut writer = ends.writer.lock().await;
    if writer.failed {
        return Outcome::Failed(WRITE_FAILED);
    }
    if writer.stream.write_all(&frame).await.is_ok() {
        Outcome::Done
    } else {
        writer.failed = true;
        Outcome::Failed(WRITE_FAILED)
    }
}
