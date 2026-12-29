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
//! | 1 request | runtime to worker | request id (`u64`), route id (`u32`), parameter count (`u16`), parameters, method, target, header count (`u32`), name/value pairs, body |
//! | 2 response | worker to runtime | request id (`u64`), status (`u16`), header count (`u32`), name/value pairs, body |
//! | 3 ready | worker to runtime | protocol version (`u16`), build id, extension version; sent once, after the worker booted |
//! | 4 stop | runtime to worker | none; the worker finishes and exits |
//! | 5 cancel | runtime to worker | request id (`u64`) |
//! | 6 cancelled | worker to runtime | request id (`u64`) |
//!
//! A parameter is a kind byte (1 int, 2 string) and a byte field: an int as
//! its canonical decimal text, a string as its bytes. The response echoes
//! the request's id. The ready frame names the artifact build the worker
//! loaded and the version of the `ocean` extension it runs on. `cancel`
//! asks the worker to end a request in flight, and `cancelled` says it did
//! (ADR-0015, version 3).
//!
//! A new kind or field needs a new [`PROTOCOL_VERSION`]. The PHP side is
//! `src/Worker/Frame/` (`Ocean\Worker\Frame\Codec`).

use std::{error, fmt, io};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The protocol version this runtime speaks. A worker announces its version
/// in the ready frame; any other version is refused.
pub const PROTOCOL_VERSION: u16 = 3;

/// Largest accepted payload, so a corrupt length cannot trigger a huge
/// allocation.
pub const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

const KIND_REQUEST: u8 = 1;
const KIND_RESPONSE: u8 = 2;
const KIND_READY: u8 = 3;
const KIND_STOP: u8 = 4;
const KIND_CANCEL: u8 = 5;
const KIND_CANCELLED: u8 = 6;

const PARAM_INT: u8 = 1;
const PARAM_STRING: u8 = 2;

/// Name/value pairs in the order they were received.
pub type Headers = Vec<(Bytes, Bytes)>;

/// A route parameter's value, as the route's pattern typed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    Int(i64),
    /// UTF-8 text, percent-decoded.
    String(Bytes),
}

/// A request for a worker to handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Unique among the requests one runtime process sends; the response
    /// echoes it.
    pub id: u64,
    /// The index of the matched route in the artifact's table.
    pub route: u32,
    /// The route's parameters, in path order.
    pub params: Vec<Param>,
    pub method: Bytes,
    /// Path and query, as received.
    pub target: Bytes,
    pub headers: Headers,
    pub body: Bytes,
}

/// A worker's answer to a [`Request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The id of the request it answers.
    pub id: u64,
    pub status: u16,
    pub headers: Headers,
    pub body: Bytes,
}

/// What a worker can send to the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerMessage {
    /// The worker booted and speaks [`PROTOCOL_VERSION`].
    Ready {
        /// The id of the artifact build it loaded.
        build: Bytes,
        /// The version of the `ocean` extension it runs on, as
        /// `phpversion('ocean')` gives it.
        extension: Bytes,
    },
    Response(Response),
    /// The worker ended request `id` after a [`cancel_frame`], and sends
    /// no response for it.
    Cancelled {
        id: u64,
    },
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
    /// [`FrameError::TooLarge`] if the payload exceeds [`MAX_PAYLOAD`] or
    /// there are more parameters than a `u16` counts.
    pub fn to_frame(&self) -> Result<Bytes, FrameError> {
        let params: Vec<(u8, Bytes)> = self
            .params
            .iter()
            .map(|param| match param {
                Param::Int(value) => (PARAM_INT, Bytes::from(value.to_string())),
                Param::String(value) => (PARAM_STRING, value.clone()),
            })
            .collect();
        let fields = [&self.method, &self.target, &self.body]
            .into_iter()
            .chain(self.headers.iter().flat_map(|(name, value)| [name, value]));
        let payload_len = 1
            + 8
            + 4
            + 2
            + params
                .iter()
                .map(|(_, value)| 1 + 4 + value.len())
                .sum::<usize>()
            + 4
            + fields.map(|field| 4 + field.len()).sum::<usize>();
        let param_count =
            u16::try_from(params.len()).map_err(|_| FrameError::TooLarge(payload_len))?;
        if payload_len > MAX_PAYLOAD {
            return Err(FrameError::TooLarge(payload_len));
        }

        let mut frame = BytesMut::with_capacity(4 + payload_len);
        put_len(&mut frame, payload_len);
        frame.put_u8(KIND_REQUEST);
        frame.put_u64(self.id);
        frame.put_u32(self.route);
        frame.put_u16(param_count);
        for (kind, value) in &params {
            frame.put_u8(*kind);
            put_field(&mut frame, value);
        }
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

/// The frame that asks a worker to end request `id`.
#[must_use]
pub fn cancel_frame(id: u64) -> Bytes {
    let mut frame = BytesMut::with_capacity(4 + 1 + 8);
    put_len(&mut frame, 1 + 8);
    frame.put_u8(KIND_CANCEL);
    frame.put_u64(id);
    frame.freeze()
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
                // The version first: a worker of another version need not
                // lay out the rest as this one does.
                let version = take_u16(&mut payload)?;
                if version != PROTOCOL_VERSION {
                    return Err(FrameError::UnsupportedVersion(version));
                }
                Self::Ready {
                    build: take_field(&mut payload)?,
                    extension: take_field(&mut payload)?,
                }
            }
            KIND_RESPONSE => Self::Response(take_response(&mut payload)?),
            KIND_CANCELLED => Self::Cancelled {
                id: take_u64(&mut payload)?,
            },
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
    let id = take_u64(payload)?;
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
        id,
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

fn take_u64(payload: &mut Bytes) -> Result<u64, FrameError> {
    payload.try_get_u64().map_err(|_| FrameError::Truncated)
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
        0, 0, 0, 89, // payload length
        1,  // kind: request
        0, 0, 0, 0, 0, 0, 0, 7, // request id
        0, 0, 0, 3, // route id
        0, 2, // parameter count
        1, 0, 0, 0, 3, b'-', b'4', b'2', // int -42
        2, 0, 0, 0, 3, 0xc3, 0xa9, b'/', // string "é/"
        0, 0, 0, 4, b'P', b'O', b'S', b'T', // method
        0, 0, 0, 6, b'/', b'a', b'?', b'b', b'=', b'1', // target
        0, 0, 0, 2, // header count
        0, 0, 0, 6, b'a', b'c', b'c', b'e', b'p', b't', 0, 0, 0, 1, b'x', //
        0, 0, 0, 6, b'a', b'c', b'c', b'e', b'p', b't', 0, 0, 0, 1, b'y', //
        0, 0, 0, 2, 0, 0xff, // body
    ];

    const RESPONSE_PAYLOAD: &[u8] = &[
        2, // kind: response
        0, 0, 0, 0, 0, 0, 0, 7, // request id
        0, 201, // status
        0, 0, 0, 1, // header count
        0, 0, 0, 1, b'a', 0, 0, 0, 0, // "a": ""
        0, 0, 0, 2, b'o', b'k', // body
    ];

    const READY_PAYLOAD: &[u8] = &[
        3, // kind: ready
        0, 3, // protocol version
        0, 0, 0, 2, b'b', b'1', // build id
        0, 0, 0, 5, b'0', b'.', b'2', b'.', b'0', // extension version
    ];

    const CANCEL_FRAME: &[u8] = &[
        0, 0, 0, 9, // payload length
        5, // kind: cancel
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe, // request id
    ];

    const CANCELLED_PAYLOAD: &[u8] = &[
        6, // kind: cancelled
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe, // request id
    ];

    fn request() -> Request {
        Request {
            id: 7,
            route: 3,
            params: vec![
                Param::Int(-42),
                Param::String(Bytes::from_static("é/".as_bytes())),
            ],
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
    fn cancel_frame_layout() {
        assert_eq!(&cancel_frame(u64::MAX - 1)[..], CANCEL_FRAME);
    }

    #[test]
    fn cancelled_decodes() {
        assert_eq!(
            WorkerMessage::decode(Bytes::from_static(CANCELLED_PAYLOAD)),
            Ok(WorkerMessage::Cancelled { id: u64::MAX - 1 })
        );
        let mut trailing = CANCELLED_PAYLOAD.to_vec();
        trailing.push(0);
        assert_eq!(
            WorkerMessage::decode(Bytes::from(trailing)),
            Err(FrameError::TrailingBytes(1))
        );
    }

    #[test]
    fn response_decodes() {
        assert_eq!(
            WorkerMessage::decode(Bytes::from_static(RESPONSE_PAYLOAD)),
            Ok(WorkerMessage::Response(Response {
                id: 7,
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
            Ok(WorkerMessage::Ready {
                build: Bytes::from_static(b"b1"),
                extension: Bytes::from_static(b"0.2.0"),
            })
        );
        // Earlier versions' ready frames lack fields of this one's: the
        // version is what they are refused for. Version 2's ends after the
        // build id.
        for (payload, version) in [
            (&[3, 0, 1][..], 1),
            (&[3, 0, 2, 0, 0, 0, 2, b'b', b'1'][..], 2),
            (&[3, 0, 4, 9, 9][..], 4),
        ] {
            assert_eq!(
                WorkerMessage::decode(Bytes::from_static(payload)),
                Err(FrameError::UnsupportedVersion(version))
            );
        }
        assert_eq!(
            WorkerMessage::decode(Bytes::from_static(&[3, 0])),
            Err(FrameError::Truncated)
        );
        let mut trailing = READY_PAYLOAD.to_vec();
        trailing.push(0);
        assert_eq!(
            WorkerMessage::decode(Bytes::from(trailing)),
            Err(FrameError::TrailingBytes(1))
        );
    }

    #[test]
    fn every_truncation_is_refused() {
        for payload in [RESPONSE_PAYLOAD, READY_PAYLOAD, CANCELLED_PAYLOAD] {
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
        for kind in [0, KIND_REQUEST, KIND_STOP, KIND_CANCEL, 7, 0xff] {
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
        let bogus =
            Bytes::from_static(&[2, 0, 0, 0, 0, 0, 0, 0, 1, 0, 200, 0xff, 0xff, 0xff, 0xff]);
        assert_eq!(WorkerMessage::decode(bogus), Err(FrameError::Truncated));
    }

    #[test]
    fn int_parameters_travel_as_canonical_decimal_text() {
        for (value, text) in [
            (0, "0"),
            (7, "7"),
            (i64::MAX, "9223372036854775807"),
            (i64::MIN, "-9223372036854775808"),
        ] {
            let request = Request {
                params: vec![Param::Int(value)],
                ..request()
            };
            let frame = request.to_frame().unwrap();
            // After the length, kind, id, route and count: kind byte, length,
            // text.
            let at = 4 + 1 + 8 + 4 + 2;
            assert_eq!(frame[at], PARAM_INT);
            let len = u32::from_be_bytes(frame[at + 1..at + 5].try_into().unwrap());
            let len = usize::try_from(len).unwrap();
            assert_eq!(&frame[at + 5..at + 5 + len], text.as_bytes());
        }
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
        write_frame(&mut wire, &cancel_frame(3)).await.unwrap();
        write_frame(&mut wire, &stop_frame()).await.unwrap();

        let mut stream = &wire[..];
        assert_eq!(
            read_frame(&mut stream).await.unwrap().as_deref(),
            Some(&REQUEST_FRAME[4..])
        );
        assert_eq!(
            read_frame(&mut stream).await.unwrap().as_deref(),
            Some(&[KIND_CANCEL, 0, 0, 0, 0, 0, 0, 0, 3][..])
        );
        assert_eq!(
            read_frame(&mut stream).await.unwrap().as_deref(),
            Some(&[KIND_STOP][..])
        );
        assert_eq!(read_frame(&mut stream).await.unwrap(), None);
    }
}
