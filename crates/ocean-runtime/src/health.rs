//! `ocean-runtime health`: the health check of a container (ADR-0016, plan
//! decision 3). One HTTP/1.1 `GET` to a running runtime, `/readyz` by
//! default, which answers 200 once a PHP worker is admitted; anything else
//! is a failure. The production image has no shell and no HTTP client, so
//! its `HEALTHCHECK` runs the runtime binary in this mode. The standard
//! library only, and plain HTTP: a runtime that serves only HTTPS cannot be
//! checked this way.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

/// The runtime's default address, seen from inside its container.
pub const DEFAULT_ADDRESS: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080);

/// Ready: at least one PHP worker admitted.
pub const DEFAULT_PATH: &str = "/readyz";

/// Longest each of connecting, sending and reading may take.
pub const TIMEOUT: Duration = Duration::from_secs(2);

/// The most read while looking for the status line.
const MAX_HEAD: usize = 1024;

/// What to check.
#[derive(Debug, PartialEq, Eq)]
pub struct Check {
    /// Where the runtime listens.
    pub address: SocketAddr,
    /// The path to request: visible ASCII, starting with `/`.
    pub path: String,
}

/// Why a check failed.
#[derive(Debug)]
pub enum Failure {
    /// Nothing answered on the address.
    Connect(io::Error),
    /// The request could not be written.
    Send(io::Error),
    /// The answer could not be read.
    Read(io::Error),
    /// What came back is not an HTTP/1.x status line.
    NotHttp(String),
    /// The runtime answered with another status than 200.
    Status(u16),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(error) => write!(f, "cannot connect: {error}"),
            Self::Send(error) => write!(f, "cannot send the request: {error}"),
            Self::Read(error) => write!(f, "cannot read the answer: {error}"),
            Self::NotHttp(head) => write!(f, "not an HTTP answer: {head:?}"),
            Self::Status(code) => write!(f, "answered {code}"),
        }
    }
}

/// Whether `path` can be sent as a request target as it is.
#[must_use]
pub fn valid_path(path: &str) -> bool {
    path.starts_with('/') && path.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Sends the request and reads the status.
///
/// # Errors
///
/// Every way the check fails, a status other than 200 included.
pub fn run(check: &Check, timeout: Duration) -> Result<(), Failure> {
    let mut stream =
        TcpStream::connect_timeout(&check.address, timeout).map_err(Failure::Connect)?;
    stream
        .set_write_timeout(Some(timeout))
        .and_then(|()| stream.set_read_timeout(Some(timeout)))
        .map_err(Failure::Connect)?;
    write!(
        stream,
        "GET {} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\n\r\n",
        check.path, check.address
    )
    .map_err(Failure::Send)?;

    let mut head = Vec::new();
    let mut buffer = [0_u8; 256];
    while head.len() < MAX_HEAD && !head.windows(2).any(|pair| pair == b"\r\n") {
        let read = stream.read(&mut buffer).map_err(Failure::Read)?;
        if read == 0 {
            break;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    match status(&head)? {
        200 => Ok(()),
        code => Err(Failure::Status(code)),
    }
}

/// The status code of an HTTP/1.x status line at the start of `head`.
fn status(head: &[u8]) -> Result<u16, Failure> {
    let line = head
        .split(|&byte| byte == b'\r' || byte == b'\n')
        .next()
        .unwrap_or_default();
    let text = String::from_utf8_lossy(line);
    let mut parts = text.splitn(3, ' ');
    match (parts.next(), parts.next()) {
        (Some("HTTP/1.0" | "HTTP/1.1"), Some(code))
            if code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            code.parse()
                .map_err(|_| Failure::NotHttp(text.clone().into_owned()))
        }
        _ => Err(Failure::NotHttp(text.into_owned())),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    #[test]
    fn reads_the_status_code() {
        for (head, code) in [
            (&b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok"[..], 200),
            (b"HTTP/1.0 503 Service Unavailable\r\n", 503),
            (b"HTTP/1.1 404 \r\n", 404),
            // No reason phrase at all.
            (b"HTTP/1.1 204", 204),
        ] {
            assert_eq!(status(head).ok(), Some(code), "{head:?}");
        }
    }

    #[test]
    fn rejects_what_is_not_a_status_line() {
        for head in [
            &b""[..],
            b"SSH-2.0-OpenSSH_9.9\r\n",
            b"HTTP/1.1 OK\r\n",
            b"HTTP/1.1 20 OK\r\n",
            b"HTTP/1.1 2000 OK\r\n",
            b"HTTP/2 200\r\n",
            b"\x16\x03\x01\x00",
        ] {
            assert!(matches!(status(head), Err(Failure::NotHttp(_))), "{head:?}");
        }
    }

    #[test]
    fn paths_are_request_targets() {
        for path in ["/readyz", "/healthz", "/a/b?c=d", "/%20"] {
            assert!(valid_path(path), "{path}");
        }
        for path in ["", "readyz", "/a b", "/a\r\nx: y", "/caf\u{e9}", "/\t"] {
            assert!(!valid_path(path), "{path:?}");
        }
    }

    /// A server that reads one request head, sends `answer` in the given
    /// pieces, a moment apart, and returns the request line it read.
    fn answering(answer: &'static [&'static [u8]]) -> (SocketAddr, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            reader.read_line(&mut request).expect("request line");
            let mut line = String::new();
            while reader.read_line(&mut line).expect("header") > 2 {
                line.clear();
            }
            for piece in answer {
                reader.get_mut().write_all(piece).expect("answer");
                thread::sleep(Duration::from_millis(20));
            }
            request
        });
        (address, server)
    }

    fn check(address: SocketAddr, path: &str) -> Result<(), Failure> {
        run(
            &Check {
                address,
                path: path.to_owned(),
            },
            TIMEOUT,
        )
    }

    #[test]
    fn passes_on_200_and_sends_the_path() {
        let (address, server) = answering(&[b"HTTP/1.1 200 OK\r\ncontent-length: 3\r\n\r\nok\n"]);
        assert!(check(address, "/readyz").is_ok());
        assert_eq!(server.join().expect("server"), "GET /readyz HTTP/1.1\r\n");
    }

    #[test]
    fn fails_on_any_other_answer() {
        let (address, server) = answering(&[b"HTTP/1.1 503 Service Unavailable\r\n\r\n"]);
        assert!(matches!(
            check(address, "/readyz"),
            Err(Failure::Status(503))
        ));
        server.join().expect("server");

        // A status line split over several reads is still read.
        let (address, server) = answering(&[b"HTTP/1.", b"1 40", b"4 Not Found\r", b"\n\r\n"]);
        assert!(matches!(check(address, "/x"), Err(Failure::Status(404))));
        server.join().expect("server");

        let (address, server) = answering(&[b"220 smtp ready\r\n"]);
        let failure = check(address, "/readyz").unwrap_err();
        assert_eq!(
            failure.to_string(),
            r#"not an HTTP answer: "220 smtp ready""#
        );
        server.join().expect("server");

        // Closed without a word.
        let (address, server) = answering(&[]);
        assert!(matches!(
            check(address, "/readyz"),
            Err(Failure::NotHttp(_))
        ));
        server.join().expect("server");
    }

    #[test]
    fn fails_when_nothing_listens() {
        // A port that was free a moment ago.
        let address = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port");
        let failure = check(address, "/readyz").unwrap_err();
        assert!(matches!(failure, Failure::Connect(_)), "{failure}");
        assert!(failure.to_string().starts_with("cannot connect: "));
    }

    #[test]
    fn fails_within_the_timeout_when_nothing_answers() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        let started = std::time::Instant::now();
        let failure = run(
            &Check {
                address,
                path: "/readyz".to_owned(),
            },
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(matches!(failure, Failure::Read(_)), "{failure}");
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(listener);
    }
}
