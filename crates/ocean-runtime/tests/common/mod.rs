//! Shared by the integration tests: artifacts that run a fixture worker,
//! the runtime binary and its JSON log, and a minimal raw HTTP/1.1 client,
//! so no client library is needed.

#![allow(dead_code, reason = "each test crate uses a subset of the helpers")]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ocean_artifact::{Manifest, Route};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStderr, Command};

pub const BIN: &str = env!("CARGO_BIN_EXE_ocean-runtime");

/// The build id of the tests' artifacts, and the one the fixtures announce
/// when no artifact sets `$build` (the pool tests start them directly).
pub const TEST_BUILD: &str = "test";

/// An artifact in a fresh temporary directory, removed on drop, or one
/// `sea build` wrote into the repository, left where it is.
pub struct Artifact {
    pub dir: PathBuf,
    owned: bool,
}

impl Artifact {
    /// The artifact `sea build` wrote to `dir`, relative to the repository
    /// root: served where it is, and never removed.
    pub fn built(dir: &str) -> Self {
        Self {
            dir: Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(dir),
            owned: false,
        }
    }

    /// An empty directory, for a test to write its own manifest into.
    pub fn empty() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ocean-runtime-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        Self { dir, owned: true }
    }

    /// An artifact whose worker script, `worker.php`, runs `fixture` from
    /// `tests/fixtures/`, with a route for each path the fixture answers
    /// ([`fixture_routes`]): it stands in for what `sea build` will
    /// generate.
    pub fn running(fixture: &str) -> Self {
        Self::running_after("", fixture)
    }

    /// Like [`Self::running`], with the PHP statements `prelude` run
    /// first.
    pub fn running_after(prelude: &str, fixture: &str) -> Self {
        Self::with_routes(prelude, fixture, fixture_routes(fixture))
    }

    /// Like [`Self::running_after`], with these routes, as
    /// `(method, path)`.
    pub fn with_routes(prelude: &str, fixture: &str, routes: &[(&str, &str)]) -> Self {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture);
        let routes = routes
            .iter()
            .map(|(method, path)| (*method, *path, "Ocean\\Tests\\Fixture"))
            .collect::<Vec<_>>();
        Self::create(prelude, &fixture, TEST_BUILD, &routes)
    }

    /// An artifact around an application's own worker script (`script`,
    /// relative to the repository root), with its build id and its routes
    /// as `(method, path, action)`: the manifest `sea build` would write
    /// next to the script it generated.
    pub fn for_app(script: &str, build: &str, routes: &[(&str, &str, &str)]) -> Self {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(script);
        Self::create("", &script, build, routes)
    }

    fn create(prelude: &str, script: &Path, build: &str, routes: &[(&str, &str, &str)]) -> Self {
        let artifact = Self::empty();
        let quoted = script
            .display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('\'', "\\'");
        std::fs::write(
            artifact.dir.join("worker.php"),
            // `$build` stands in for the build id sea build will generate;
            // the fixtures announce it in their ready frame.
            format!(
                "<?php\n\ndeclare(strict_types=1);\n\n$build = '{TEST_BUILD}';\n{prelude}\nrequire '{quoted}';\n"
            ),
        )
        .expect("worker script written");
        ocean_artifact::write(
            &artifact.dir,
            &Manifest {
                build: build.to_owned(),
                worker: "worker.php".to_owned(),
                routes: routes
                    .iter()
                    .map(|(method, path, action)| {
                        Route::new(method, path, action).expect("a valid route")
                    })
                    .collect(),
            },
        )
        .expect("manifest written");
        artifact
    }

    pub fn arg(&self) -> String {
        format!("--artifact={}", self.dir.display())
    }
}

impl Drop for Artifact {
    fn drop(&mut self) {
        if self.owned {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// The routes a fixture answers, as its header comment lists them.
pub fn fixture_routes(fixture: &str) -> &'static [(&'static str, &'static str)] {
    match fixture {
        "test-worker.php" => &[
            ("GET", "/hello"),
            ("POST", "/echo"),
            ("GET", "/pid"),
            ("GET", "/crash"),
            ("GET", "/sleep"),
            ("GET", "/grow"),
            ("GET", "/raw"),
            ("GET", "/quit"),
            ("GET", "/orders/{id:int}"),
        ],
        "async-worker.php" => &[("GET", "/pid"), ("GET", "/sleep"), ("GET", "/crash")],
        "app-worker.php" => &[
            ("GET", "/hello"),
            ("GET", "/pid"),
            ("GET", "/noisy"),
            ("GET", "/throw"),
            ("GET", "/bad-status"),
            ("GET", "/fatal"),
        ],
        _ => &[],
    }
}

/// The runtime binary on an ephemeral port.
pub struct Runtime {
    pub child: Child,
    /// The rest of its log, after the "listening" event.
    pub stderr: BufReader<ChildStderr>,
    pub addr: SocketAddr,
    /// The "listening" event.
    pub listening: Value,
    /// The log lines before the "listening" event.
    pub startup_log: Vec<String>,
    /// Kept while the runtime runs: replacement workers start from it.
    pub artifact: Artifact,
}

impl Runtime {
    /// Starts the binary on `127.0.0.1:0` with an artifact running
    /// `fixture` and `args`, and waits for its "listening" event, which
    /// names the address.
    pub async fn start(fixture: &str, args: &[&str]) -> Self {
        Self::start_artifact(Artifact::running(fixture), args).await
    }

    /// Like [`Self::start`], on a prepared artifact.
    pub async fn start_artifact(artifact: Artifact, args: &[&str]) -> Self {
        let mut command = Command::new(BIN);
        command.arg(artifact.arg()).args(args);
        Self::spawn(command, artifact).await
    }

    /// Starts `command`, the binary with its arguments, on `127.0.0.1:0`,
    /// keeping `artifact` until the runtime is dropped.
    pub async fn spawn(mut command: Command, artifact: Artifact) -> Self {
        let mut child = command
            .arg("--listen=127.0.0.1:0")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the binary starts");
        let mut stderr = BufReader::new(child.stderr.take().expect("stderr is piped"));

        let mut startup_log = Vec::new();
        let (addr, listening) = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let mut line = String::new();
                let read = stderr
                    .read_line(&mut line)
                    .await
                    .expect("stderr is readable");
                assert_ne!(
                    read, 0,
                    "the runtime exited during startup: {startup_log:?}"
                );
                let event: Option<Value> = serde_json::from_str(&line).ok();
                if let Some(event) = event
                    && event["message"] == "listening"
                {
                    let addr = event["address"]
                        .as_str()
                        .and_then(|addr| addr.parse().ok())
                        .unwrap_or_else(|| panic!("no address in {line}"));
                    break (addr, event);
                }
                startup_log.push(line);
            }
        })
        .await
        .expect("the listening event within 15 s");
        Self {
            child,
            stderr,
            addr,
            listening,
            startup_log,
            artifact,
        }
    }

    /// Sends a signal with the shell's `kill` builtin, so the tests need
    /// neither libc bindings nor a `kill` binary in the image.
    pub fn signal(&self, name: &str) {
        let pid = self.child.id().expect("the runtime is running");
        let status = std::process::Command::new("bash")
            .args(["-c", &format!("kill -{name} {pid}")])
            .status()
            .expect("bash runs");
        assert!(status.success(), "kill -{name} {pid}");
    }

    /// Waits for the exit and returns whether it was 0, with the rest of
    /// the log.
    pub async fn wait(mut self) -> (bool, String) {
        let status = tokio::time::timeout(Duration::from_secs(10), self.child.wait())
            .await
            .expect("the runtime exits within 10 s")
            .expect("the exit status");
        let mut rest = String::new();
        self.stderr
            .read_to_string(&mut rest)
            .await
            .expect("stderr is readable");
        (status.success(), rest)
    }

    pub async fn connect(&self) -> TcpStream {
        TcpStream::connect(self.addr).await.expect("connected")
    }
}

/// The runtime's log lines, each parsed as a JSON event. A line that is not
/// one fails the test: nothing may reach stderr unstructured.
pub fn events(log: &str) -> Vec<Value> {
    log.lines()
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("not a JSON event ({error}): {line:?}"))
        })
        .collect()
}

/// The events in `log` with this message.
pub fn find(log: &str, message: &str) -> Vec<Value> {
    events(log)
        .into_iter()
        .filter(|event| event["message"] == message)
        .collect()
}

/// Whether `log` has an event with this message.
pub fn logged(log: &str, message: &str) -> bool {
    !find(log, message).is_empty()
}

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

    /// The body as text, invalid UTF-8 replaced, so a failed assertion
    /// prints words instead of bytes.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// A connection to the runtime: TCP, or TLS over TCP.
pub trait Stream: AsyncRead + AsyncWrite + Unpin {}

impl<S: AsyncRead + AsyncWrite + Unpin> Stream for S {}

/// Sends a request without a body and reads the response. A `HEAD`
/// response has no body to read.
pub async fn send(stream: &mut impl Stream, method: &str, target: &str) -> Reply {
    let head = format!("{method} {target} HTTP/1.1\r\nhost: test\r\n\r\n");
    stream
        .write_all(head.as_bytes())
        .await
        .expect("request written");
    read_reply(stream, method != "HEAD").await
}

pub async fn get(stream: &mut impl Stream, target: &str) -> Reply {
    send(stream, "GET", target).await
}

/// Sends a request with `body` and reads the response.
pub async fn send_body(stream: &mut impl Stream, method: &str, target: &str, body: &[u8]) -> Reply {
    let head = format!(
        "{method} {target} HTTP/1.1\r\nhost: test\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .await
        .expect("head written");
    stream.write_all(body).await.expect("body written");
    read_reply(stream, method != "HEAD").await
}

/// Whether a process with this id still exists (the shell's `kill -0`).
pub fn alive(pid: u32) -> bool {
    std::process::Command::new("bash")
        .args(["-c", &format!("kill -0 {pid} 2>/dev/null")])
        .status()
        .expect("bash runs")
        .success()
}

/// Longest wait for any single read: a server that stops answering fails
/// the test instead of hanging it.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

async fn read_some(stream: &mut impl Stream, chunk: &mut [u8]) -> usize {
    tokio::time::timeout(READ_TIMEOUT, stream.read(chunk))
        .await
        .unwrap_or_else(|_| panic!("no response within {READ_TIMEOUT:?}"))
        .expect("readable")
}

/// Reads one response; its body is `content-length` bytes when `with_body`.
pub async fn read_reply(stream: &mut impl Stream, with_body: bool) -> Reply {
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
    // Every response the runtime sends has a content-length: hyper sets it
    // from the full body. Its absence means framing went wrong (a chunked
    // body, for example).
    let length: usize = reply
        .header("content-length")
        .first()
        .unwrap_or_else(|| panic!("the response has no content-length header:\n{}", reply.head))
        .trim()
        .parse()
        .expect("a numeric content-length");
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
pub async fn closed_within(stream: &mut impl Stream, within: Duration) -> bool {
    let mut byte = [0_u8; 1];
    matches!(
        tokio::time::timeout(within, stream.read(&mut byte)).await,
        Ok(Ok(0) | Err(_))
    )
}
