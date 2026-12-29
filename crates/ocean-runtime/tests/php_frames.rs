//! Cross-language test: Rust encodes request, cancel and stop frames, a
//! real PHP process decodes them with `Ocean\Worker\Frame` and answers with
//! response and cancelled frames, and Rust decodes those. Needs `php` on the
//! PATH with the `ocean` extension of this version loaded, and the Composer
//! autoloader (`composer dump-autoload --dev`) at the repository root.

use std::future::Future;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use ocean_runtime::ipc::frame::{self, Param, Request, Response, WorkerMessage};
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
        assert_eq!(
            worker.receive().await,
            WorkerMessage::Ready {
                build: Bytes::from_static(b"echo"),
                extension: Bytes::from_static(env!("CARGO_PKG_VERSION").as_bytes()),
            }
        );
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
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    Request {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        route: 0,
        params: vec![],
        method: Bytes::from_static(b"POST"),
        target: Bytes::copy_from_slice(target.as_bytes()),
        headers,
        body,
    }
}

/// The echo worker appends method, target, route and each parameter as
/// extra headers, a parameter as `int:` or `string:` and its value, and
/// answers with the request's id.
fn echoed(request: &Request) -> WorkerMessage {
    let mut headers = request.headers.clone();
    headers.push((Bytes::from_static(b"x-method"), request.method.clone()));
    headers.push((Bytes::from_static(b"x-target"), request.target.clone()));
    headers.push((
        Bytes::from_static(b"x-route"),
        Bytes::from(request.route.to_string()),
    ));
    for param in &request.params {
        let value = match param {
            Param::Int(value) => Bytes::from(format!("int:{value}")),
            Param::String(value) => [&b"string:"[..], value].concat().into(),
        };
        headers.push((Bytes::from_static(b"x-param"), value));
    }
    WorkerMessage::Response(Response {
        id: request.id,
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
        // A route with parameters: ints arrive as PHP ints, at both ends of
        // the 64-bit range; strings as UTF-8, `/` included.
        Request {
            route: 7,
            params: vec![
                Param::Int(i64::MIN),
                Param::Int(0),
                Param::Int(i64::MAX),
                Param::String(Bytes::from_static("café/x".as_bytes())),
            ],
            ..request("/r/x", vec![], Bytes::new())
        },
        // A request id above PHP's int range comes back unchanged.
        Request {
            id: u64::MAX,
            ..request("/big-id", vec![], Bytes::new())
        },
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
async fn php_answers_a_cancel_with_cancelled_for_the_same_id() {
    let mut worker = EchoWorker::start().await;
    // Ids above PHP's int range too, which PHP reads as negative.
    for id in [1, 1 << 32, u64::MAX - 1, u64::MAX] {
        worker.send(&frame::cancel_frame(id)).await;
        assert_eq!(worker.receive().await, WorkerMessage::Cancelled { id });
    }

    // Requests and cancels share the channel and keep their boundaries.
    let case = request("/after", vec![], Bytes::from_static(b"2"));
    assert_eq!(worker.exchange(&case).await, echoed(&case));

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
