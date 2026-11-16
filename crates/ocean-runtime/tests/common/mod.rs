//! Shared by the integration tests: a minimal raw HTTP/1.1 client, so no
//! client library is needed.

#![allow(dead_code, reason = "each test crate uses a subset of the helpers")]

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub struct Reply {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
}

impl Reply {
    /// Values of a response header, in order (names compared lowercase).
    pub fn header(&self, name: &str) -> Vec<String> {
        let prefix = format!("{}: ", name.to_ascii_lowercase());
        self.head
            .lines()
            .filter(|line| line.to_ascii_lowercase().starts_with(&prefix))
            .map(|line| line[prefix.len()..].to_owned())
            .collect()
    }
}

/// Sends a request without a body and reads the response. A `HEAD`
/// response has no body to read.
pub async fn send(stream: &mut TcpStream, method: &str, target: &str) -> Reply {
    let head = format!("{method} {target} HTTP/1.1\r\nhost: test\r\n\r\n");
    stream
        .write_all(head.as_bytes())
        .await
        .expect("request written");
    read_reply(stream, method != "HEAD").await
}

pub async fn get(stream: &mut TcpStream, target: &str) -> Reply {
    send(stream, "GET", target).await
}

/// Longest wait for any single read: a server that stops answering fails
/// the test instead of hanging it.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

async fn read_some(stream: &mut TcpStream, chunk: &mut [u8]) -> usize {
    tokio::time::timeout(READ_TIMEOUT, stream.read(chunk))
        .await
        .unwrap_or_else(|_| panic!("no response within {READ_TIMEOUT:?}"))
        .expect("readable")
}

/// Reads one response; its body is `content-length` bytes when `with_body`.
pub async fn read_reply(stream: &mut TcpStream, with_body: bool) -> Reply {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 8192];
    let head_end = loop {
        let read = read_some(stream, &mut chunk).await;
        assert_ne!(read, 0, "connection closed before the headers ended");
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let head = String::from_utf8(buffer[..head_end].to_vec()).expect("ASCII head");
    let status = head[9..12].parse().expect("a status code");
    let reply = Reply {
        status,
        head,
        body: Vec::new(),
    };
    if !with_body {
        return reply;
    }
    let length: usize = reply.header("content-length")[0]
        .trim()
        .parse()
        .expect("a content-length");
    while buffer.len() < head_end + length {
        let read = read_some(stream, &mut chunk).await;
        assert_ne!(read, 0, "connection closed before the body ended");
        buffer.extend_from_slice(&chunk[..read]);
    }
    Reply {
        body: buffer[head_end..head_end + length].to_vec(),
        ..reply
    }
}

/// Whether the server closed `stream` (read returns 0 or the connection is
/// reset) within `within`.
pub async fn closed_within(stream: &mut TcpStream, within: Duration) -> bool {
    let mut byte = [0_u8; 1];
    matches!(
        tokio::time::timeout(within, stream.read(&mut byte)).await,
        Ok(Ok(0) | Err(_))
    )
}
