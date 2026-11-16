//! Frames exchanged with PHP workers (ADR-0015).
//!
//! A frame is a big-endian `u32` payload length, at most [`MAX_PAYLOAD`],
//! followed by the payload. A payload is a one-byte kind followed by fields
//! in a fixed order. A byte field is a `u32` length and the raw bytes, so
//! binary bodies and non-UTF-8 header values pass unchanged. Headers are an
//! ordered list of name/value pairs, which keeps repeated headers and their
//! order. All integers are big-endian, as PHP's `pack('N')` and `pack('n')`
//! write them.
//!
//! | Kind | Direction | Fields |
//! | --- | --- | --- |
//! | 1 request | runtime to worker | method, target, header count (`u32`), name/value pairs, body |
//! | 2 response | worker to runtime | status (`u16`), header count (`u32`), name/value pairs, body |
//! | 3 ready | worker to runtime | protocol version (`u16`); sent once, after the worker booted |
//! | 4 stop | runtime to worker | none; the worker finishes and exits |
//!
//! A new kind or field needs a new [`PROTOCOL_VERSION`]. The PHP side is
//! `src/Worker/Frame/` (`Ocean\Worker\Frame\Codec`).

use std::{error, fmt, io};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The protocol version this runtime speaks. A worker announces its version
/// in the ready frame; any other version is refused.
pub const PROTOCOL_VERSION: u16 = 1;

/// Largest accepted payload, so a corrupt length cannot trigger a huge
/// allocation.
pub const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

const KIND_REQUEST: u8 = 1;
const KIND_RESPONSE: u8 = 2;
const KIND_READY: u8 = 3;
const KIND_STOP: u8 = 4;

/// Name/value pairs in the order they were received.
pub type Headers = Vec<(Bytes, Bytes)>;

/// A request for a worker to handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Bytes,
    /// Path and query, as received.
    pub target: Bytes,
    pub headers: Headers,
    pub body: Bytes,
}

/// A worker's answer to a [`Request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Headers,
    pub body: Bytes,
}

/// What a worker can send to the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerMessage {
    /// The worker booted and speaks [`PROTOCOL_VERSION`].
    Ready,
    Response(Response),
}

/// Why a frame or payload was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// The payload is larger than [`MAX_PAYLOAD`].
    TooLarge(usize),
    /// The payload ended in the middle of a field.
    Truncated,
    /// The payload starts with a kind this side does not receive.
    UnexpectedKind(u8),
    /// Bytes are left after the last field.
    TrailingBytes(usize),
    /// A ready frame announced a protocol version other than
    /// [`PROTOCOL_VERSION`].
    UnsupportedVersion(u16),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(size) => {
                write!(f, "payload of {size} bytes exceeds {MAX_PAYLOAD} bytes")
            }
            Self::Truncated => f.write_str("payload ends in the middle of a field"),
            Self::UnexpectedKind(kind) => write!(f, "unexpected payload kind {kind}"),
            Self::TrailingBytes(count) => write!(f, "{count} bytes after the last field"),
            Self::UnsupportedVersion(version) => write!(
                f,
                "worker speaks protocol version {version}, the runtime speaks {PROTOCOL_VERSION}"
            ),
        }
    }
}

impl error::Error for FrameError {}

impl From<FrameError> for io::Error {
    fn from(error: FrameError) -> Self {
        Self::new(io::ErrorKind::InvalidData, error)
    }
}

impl Request {
    /// Encodes the request as a complete frame, length prefix included, so
    /// it goes out with a single write.
    ///
    /// # Errors
    ///
    /// [`FrameError::TooLarge`] if the payload exceeds [`MAX_PAYLOAD`].
    pub fn to_frame(&self) -> Result<Bytes, FrameError> {
        let fields = [&self.method, &self.target, &self.body]
            .into_iter()
            .chain(self.headers.iter().flat_map(|(name, value)| [name, value]));
        let payload_len = 1 + 4 + fields.map(|field| 4 + field.len()).sum::<usize>();
        if payload_len > MAX_PAYLOAD {
            return Err(FrameError::TooLarge(payload_len));
        }

        let mut frame = BytesMut::with_capacity(4 + payload_len);
        put_len(&mut frame, payload_len);
        frame.put_u8(KIND_REQUEST);
        put_field(&mut frame, &self.method);
        put_field(&mut frame, &self.target);
        put_len(&mut frame, self.headers.len());
        for (name, value) in &self.headers {
            put_field(&mut frame, name);
            put_field(&mut frame, value);
        }
        put_field(&mut frame, &self.body);
        Ok(frame.freeze())
    }
}

/// The frame that tells a worker to finish and exit.
#[must_use]
pub fn stop_frame() -> Bytes {
    Bytes::from_static(&[0, 0, 0, 1, KIND_STOP])
}

impl WorkerMessage {
    /// Decodes a payload (without the length prefix) sent by a worker.
    /// Fields share the payload's memory; nothing is copied.
    ///
    /// # Errors
    ///
    /// Any [`FrameError`] except `TooLarge`.
    pub fn decode(mut payload: Bytes) -> Result<Self, FrameError> {
        let message = match take_u8(&mut payload)? {
            KIND_READY => {
                let version = take_u16(&mut payload)?;
                if version != PROTOCOL_VERSION {
                    return Err(FrameError::UnsupportedVersion(version));
                }
                Self::Ready
            }
            KIND_RESPONSE => Self::Response(take_response(&mut payload)?),
            kind => return Err(FrameError::UnexpectedKind(kind)),
        };
        if payload.has_remaining() {
            return Err(FrameError::TrailingBytes(payload.remaining()));
        }
        Ok(message)
    }
}

/// Writes a complete frame, such as one from [`Request::to_frame`].
///
/// # Errors
///
/// Any I/O error from the writer.
pub async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, frame: &[u8]) -> io::Result<()> {
    writer.write_all(frame).await?;
    writer.flush().await
}

/// Reads one frame and returns its payload, or `None` if the stream ends
/// cleanly before a new frame starts.
///
/// # Errors
///
/// `InvalidData` for a payload over [`MAX_PAYLOAD`], `UnexpectedEof` if the
/// stream ends inside a frame, or any I/O error from the reader.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<Bytes>> {
    let mut prefix = [0_u8; 4];
    let first = reader.read(&mut prefix).await?;
    if first == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut prefix[first..]).await?;

    let len = usize::try_from(u32::from_be_bytes(prefix)).unwrap_or(usize::MAX);
    if len > MAX_PAYLOAD {
        return Err(FrameError::TooLarge(len).into());
    }
    let mut payload = BytesMut::zeroed(len);
    reader.read_exact(&mut payload).await?;
    Ok(Some(payload.freeze()))
}

fn take_response(payload: &mut Bytes) -> Result<Response, FrameError> {
    let status = take_u16(payload)?;
    let count = take_u32(payload)?;
    // Each pair needs at least 8 bytes, so a bogus count cannot reserve more
    // memory than the payload could hold.
    let mut headers = Vec::with_capacity(count.min(payload.remaining() / 8));
    for _ in 0..count {
        let name = take_field(payload)?;
        let value = take_field(payload)?;
        headers.push((name, value));
    }
    let body = take_field(payload)?;
    Ok(Response {
        status,
        headers,
        body,
    })
}

/// Writes a length that [`MAX_PAYLOAD`] already bounds, so it fits a `u32`.
fn put_len(buf: &mut BytesMut, len: usize) {
    buf.put_u32(u32::try_from(len).unwrap_or(u32::MAX));
}

fn put_field(buf: &mut BytesMut, field: &[u8]) {
    put_len(buf, field.len());
    buf.put_slice(field);
}

fn take_u8(payload: &mut Bytes) -> Result<u8, FrameError> {
    payload.try_get_u8().map_err(|_| FrameError::Truncated)
}

fn take_u16(payload: &mut Bytes) -> Result<u16, FrameError> {
    payload.try_get_u16().map_err(|_| FrameError::Truncated)
}

fn take_u32(payload: &mut Bytes) -> Result<usize, FrameError> {
    let value = payload.try_get_u32().map_err(|_| FrameError::Truncated)?;
    usize::try_from(value).map_err(|_| FrameError::Truncated)
}

fn take_field(payload: &mut Bytes) -> Result<Bytes, FrameError> {
    let len = take_u32(payload)?;
    if payload.remaining() < len {
        return Err(FrameError::Truncated);
    }
    Ok(payload.split_to(len))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The same bytes are pinned on the PHP side, in
    // tests/php/Worker/Frame/CodecTest.php.

    const REQUEST_FRAME: &[u8] = &[
        0, 0, 0, 59, // payload length
        1,  // kind: request
        0, 0, 0, 4, b'P', b'O', b'S', b'T', // method
        0, 0, 0, 6, b'/', b'a', b'?', b'b', b'=', b'1', // target
        0, 0, 0, 2, // header count
        0, 0, 0, 6, b'a', b'c', b'c', b'e', b'p', b't', 0, 0, 0, 1, b'x', //
        0, 0, 0, 6, b'a', b'c', b'c', b'e', b'p', b't', 0, 0, 0, 1, b'y', //
        0, 0, 0, 2, 0, 0xff, // body
    ];

    const RESPONSE_PAYLOAD: &[u8] = &[
        2, // kind: response
        0, 201, // status
        0, 0, 0, 1, // header count
        0, 0, 0, 1, b'a', 0, 0, 0, 0, // "a": ""
        0, 0, 0, 2, b'o', b'k', // body
    ];

    const READY_PAYLOAD: &[u8] = &[3, 0, 1];

    fn request() -> Request {
        Request {
            method: Bytes::from_static(b"POST"),
            target: Bytes::from_static(b"/a?b=1"),
            headers: vec![
                (Bytes::from_static(b"accept"), Bytes::from_static(b"x")),
                (Bytes::from_static(b"accept"), Bytes::from_static(b"y")),
            ],
            body: Bytes::from_static(b"\0\xff"),
        }
    }

    #[test]
    fn request_frame_layout() {
        assert_eq!(&request().to_frame().unwrap()[..], REQUEST_FRAME);
    }

    #[test]
    fn stop_frame_layout() {
        assert_eq!(&stop_frame()[..], &[0, 0, 0, 1, 4]);
    }

    #[test]
    fn response_decodes() {
        assert_eq!(
            WorkerMessage::decode(Bytes::from_static(RESPONSE_PAYLOAD)),
            Ok(WorkerMessage::Response(Response {
                status: 201,
                headers: vec![(Bytes::from_static(b"a"), Bytes::new())],
                body: Bytes::from_static(b"ok"),
            }))
        );
    }

    #[test]
    fn ready_decodes_and_checks_the_version() {
        assert_eq!(
            WorkerMessage::decode(Bytes::from_static(READY_PAYLOAD)),
            Ok(WorkerMessage::Ready)
        );
        assert_eq!(
            WorkerMessage::decode(Bytes::from_static(&[3, 0, 2])),
            Err(FrameError::UnsupportedVersion(2))
        );
        assert_eq!(
            WorkerMessage::decode(Bytes::from_static(&[3, 0])),
            Err(FrameError::Truncated)
        );
        assert_eq!(
            WorkerMessage::decode(Bytes::from_static(&[3, 0, 1, 0])),
            Err(FrameError::TrailingBytes(1))
        );
    }

    #[test]
    fn every_truncation_is_refused() {
        for payload in [RESPONSE_PAYLOAD, READY_PAYLOAD] {
            for cut in 0..payload.len() {
                assert_eq!(
                    WorkerMessage::decode(Bytes::copy_from_slice(&payload[..cut])),
                    Err(FrameError::Truncated),
                    "{payload:?} cut at {cut}"
                );
            }
        }
    }

    #[test]
    fn kinds_a_worker_does_not_send_are_refused() {
        for kind in [0, KIND_REQUEST, KIND_STOP, 5, 0xff] {
            let mut payload = RESPONSE_PAYLOAD.to_vec();
            payload[0] = kind;
            assert_eq!(
                WorkerMessage::decode(Bytes::from(payload)),
                Err(FrameError::UnexpectedKind(kind))
            );
        }
    }

    #[test]
    fn trailing_bytes_and_bogus_counts_are_refused() {
        let mut trailing = RESPONSE_PAYLOAD.to_vec();
        trailing.push(0);
        assert_eq!(
            WorkerMessage::decode(Bytes::from(trailing)),
            Err(FrameError::TrailingBytes(1))
        );

        // A huge header count with no data fails cleanly, without reserving
        // memory for it.
        let bogus = Bytes::from_static(&[2, 0, 200, 0xff, 0xff, 0xff, 0xff]);
        assert_eq!(WorkerMessage::decode(bogus), Err(FrameError::Truncated));
    }

    #[test]
    fn oversized_request_is_rejected() {
        let mut big = request();
        big.body = Bytes::from(vec![0; MAX_PAYLOAD]);
        assert!(matches!(big.to_frame(), Err(FrameError::TooLarge(_))));
    }

    #[tokio::test]
    async fn read_frame_boundaries() {
        // Clean end of stream before a frame: None.
        assert_eq!(read_frame(&mut &b""[..]).await.unwrap(), None);

        // Two frames back to back, the second empty.
        let mut stream = &[0, 0, 0, 2, b'h', b'i', 0, 0, 0, 0][..];
        assert_eq!(
            read_frame(&mut stream).await.unwrap(),
            Some(Bytes::from_static(b"hi"))
        );
        assert_eq!(read_frame(&mut stream).await.unwrap(), Some(Bytes::new()));
        assert_eq!(read_frame(&mut stream).await.unwrap(), None);

        // The stream ends inside the prefix or the payload.
        for broken in [&[0, 0][..], &[0, 0, 0, 3, b'a'][..]] {
            let error = read_frame(&mut &broken[..]).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        }

        // A length over the limit is refused before allocating.
        let error = read_frame(&mut &[0xff, 0xff, 0xff, 0xff][..])
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn write_then_read_round_trips() {
        let mut wire = Vec::new();
        write_frame(&mut wire, REQUEST_FRAME).await.unwrap();
        write_frame(&mut wire, &stop_frame()).await.unwrap();

        let mut stream = &wire[..];
        assert_eq!(
            read_frame(&mut stream).await.unwrap().as_deref(),
            Some(&REQUEST_FRAME[4..])
        );
        assert_eq!(
            read_frame(&mut stream).await.unwrap().as_deref(),
            Some(&[KIND_STOP][..])
        );
        assert_eq!(read_frame(&mut stream).await.unwrap(), None);
    }
}
