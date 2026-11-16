//! Cross-language test: Rust encodes request and stop frames, a real PHP
//! process decodes them with `Ocean\Worker\Frame` and answers with response
//! frames, and Rust decodes those. Needs `php` on the PATH and the Composer
//! autoloader (`composer dump-autoload --dev`) at the repository root.

use std::future::Future;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use bytes::Bytes;
use ocean_runtime::ipc::frame::{self, Request, Response, WorkerMessage};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// Longest wait for one step of the exchange. A worker that stops answering
/// fails the test instead of hanging it.
const STEP_TIMEOUT: Duration = Duration::from_secs(10);

async fn within<T>(what: &str, step: impl Future<Output = T>) -> T {
    tokio::time::timeout(STEP_TIMEOUT, step)
        .await
        .unwrap_or_else(|_| panic!("{what} took longer than {STEP_TIMEOUT:?}"))
}

struct EchoWorker {
    child: Child,
    /// `None` once the input is closed.
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
}

impl EchoWorker {
    /// Starts the worker and reads its ready frame.
    async fn start() -> Self {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/echo-worker.php");
        let mut child = Command::new("php")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("php is on the PATH");
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut worker = Self {
            child,
            stdin: Some(stdin),
            stdout,
        };
        assert_eq!(worker.receive().await, WorkerMessage::Ready);
        worker
    }

    async fn receive(&mut self) -> WorkerMessage {
        let payload = within("reading a frame", frame::read_frame(&mut self.stdout))
            .await
            .expect("the worker's stdout is readable")
            .expect("a frame, not the end of the stream");
        WorkerMessage::decode(payload).expect("a valid worker message")
    }

    async fn send(&mut self, frame_bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("the input is still open");
        within("writing a frame", frame::write_frame(stdin, frame_bytes))
            .await
            .expect("the worker's stdin is writable");
    }

    async fn exchange(&mut self, request: &Request) -> WorkerMessage {
        self.send(&request.to_frame().expect("fits")).await;
        self.receive().await
    }

    /// Waits for the worker to close its stdout and exit with 0.
    async fn assert_exits_cleanly(mut self) {
        assert_eq!(
            within("the end of stdout", frame::read_frame(&mut self.stdout))
                .await
                .expect("readable"),
            None,
            "nothing after the last response"
        );
        let status = within("the worker's exit", self.child.wait())
            .await
            .expect("the worker exits");
        assert!(status.success(), "{status}");
    }
}

fn header(name: &'static str, value: &'static str) -> (Bytes, Bytes) {
    (
        Bytes::from_static(name.as_bytes()),
        Bytes::from_static(value.as_bytes()),
    )
}

fn request(target: &str, headers: Vec<(Bytes, Bytes)>, body: Bytes) -> Request {
    Request {
        method: Bytes::from_static(b"POST"),
        target: Bytes::copy_from_slice(target.as_bytes()),
        headers,
        body,
    }
}

/// The echo worker appends method and target as two extra headers.
fn echoed(request: &Request) -> WorkerMessage {
    let mut headers = request.headers.clone();
    headers.push((Bytes::from_static(b"x-method"), request.method.clone()));
    headers.push((Bytes::from_static(b"x-target"), request.target.clone()));
    WorkerMessage::Response(Response {
        status: 200,
        headers,
        body: request.body.clone(),
    })
}

#[tokio::test]
async fn php_echoes_requests_unchanged_and_stops_on_a_stop_frame() {
    let mut worker = EchoWorker::start().await;
    let all_bytes: Vec<u8> = (0..=255).collect();

    let cases = [
        request("/", vec![], Bytes::new()),
        // Repeated headers keep their order; values need not be UTF-8.
        request(
            "/search?q=laut&q=kopi",
            vec![
                header("accept", "text/html"),
                header("accept", "application/json"),
                (
                    Bytes::from_static(b"x-raw"),
                    Bytes::from_static(b"\xff\xfe"),
                ),
            ],
            Bytes::new(),
        ),
        // Every byte value, NUL included.
        request("/binary", vec![], Bytes::from(all_bytes)),
        // UTF-8 in the target.
        request(
            "/kota/D%C3%BCsseldorf/caf\u{e9}",
            vec![],
            Bytes::from_static(b"x"),
        ),
        // Larger than a pipe buffer: partial reads and writes on both sides.
        request("/large", vec![], Bytes::from(vec![0xab; 1024 * 1024])),
    ];
    for case in &cases {
        assert_eq!(worker.exchange(case).await, echoed(case));
    }

    // Many frames over the same channel keep their boundaries.
    for i in 0..100 {
        let case = request(&format!("/n/{i}"), vec![], Bytes::from(i.to_string()));
        assert_eq!(worker.exchange(&case).await, echoed(&case));
    }

    worker.send(&frame::stop_frame()).await;
    worker.assert_exits_cleanly().await;
}

#[tokio::test]
async fn php_exits_cleanly_when_its_input_ends() {
    let mut worker = EchoWorker::start().await;
    let case = request("/once", vec![], Bytes::from_static(b"1"));
    assert_eq!(worker.exchange(&case).await, echoed(&case));

    // Closing stdin without a stop frame also ends the worker (ADR-0015).
    worker.stdin = None;
    worker.assert_exits_cleanly().await;
}
