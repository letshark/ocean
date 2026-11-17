//! The binary with real PHP workers (`tests/fixtures/test-worker.php`):
//! requests reach PHP and come back, worker failures become 502 and 504,
//! large bodies 413, and a shutdown drains requests before it stops the
//! workers. Needs `php` on the PATH and the Composer autoloader at the
//! repository root.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{BIN, Runtime, alive, get, send_body};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

fn worker_arg() -> String {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test-worker.php");
    format!("--worker={}", script.display())
}

async fn start(extra: &[&str]) -> Runtime {
    let worker = worker_arg();
    let mut args = vec!["--threads=2", "--drain-timeout=5", worker.as_str()];
    args.extend_from_slice(extra);
    Runtime::start(&args).await
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_reach_php_and_answers_come_back() {
    let runtime = start(&["--workers=2"]).await;
    assert!(
        runtime
            .startup_log
            .iter()
            .any(|line| line.starts_with("ocean-runtime: 2 PHP workers ready")),
        "{:?}",
        runtime.startup_log
    );
    let mut stream = runtime.connect().await;

    let hello = get(&mut stream, "/hello").await;
    assert_eq!(hello.status, 200);
    assert_eq!(hello.text(), "Hello, World!");
    assert_eq!(hello.header("content-type"), ["text/plain; charset=utf-8"]);

    // The runtime's own routes stay with the runtime.
    assert_eq!(get(&mut stream, "/healthz").await.status, 200);
    assert_eq!(get(&mut stream, "/readyz").await.status, 200);

    // PHP answers unknown paths itself.
    assert_eq!(get(&mut stream, "/nope").await.status, 404);

    // 1 MiB of every byte value each way, on the same connection.
    let body: Vec<u8> = (0..=u8::MAX).cycle().take(1024 * 1024).collect();
    let echo = send_body(&mut stream, "POST", "/echo", &body).await;
    assert_eq!(echo.status, 200);
    assert_eq!(echo.header("x-method"), ["POST"]);
    // Compared without printing a mismatch: that would be a million numbers.
    assert!(
        echo.body == body,
        "the echoed body differs: {} bytes back of {}, first difference at byte {:?}",
        echo.body.len(),
        body.len(),
        echo.body
            .iter()
            .zip(&body)
            .position(|(back, sent)| back != sent)
    );

    // Framing headers from PHP are replaced by hyper's own.
    let raw = get(&mut stream, "/raw?status=201").await;
    assert_eq!(raw.status, 201);
    assert_eq!(raw.header("x-raw"), ["yes"]);
    assert!(raw.header("transfer-encoding").is_empty(), "{}", raw.head);
    assert_eq!(raw.header("content-length"), ["3"]);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_failures_become_502_and_504() {
    let runtime = start(&["--workers=1", "--request-timeout=1"]).await;
    let mut stream = runtime.connect().await;

    // The worker dies after reading the request.
    assert_eq!(get(&mut stream, "/crash").await.status, 502);
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    // The worker cannot encode a status below 100 and exits.
    assert_eq!(get(&mut stream, "/raw?status=99").await.status, 502);
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    // The worker takes longer than the request timeout.
    let started = Instant::now();
    assert_eq!(get(&mut stream, "/sleep?ms=5000").await.status, 504);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_body_over_the_limit_gets_413() {
    let runtime = start(&["--workers=1"]).await;
    let mut stream = runtime.connect().await;

    let size = ocean_runtime::http::MAX_BODY + 1024 * 1024;
    let head = format!("POST /echo HTTP/1.1\r\nhost: test\r\ncontent-length: {size}\r\n\r\n");
    stream
        .write_all(head.as_bytes())
        .await
        .expect("head written");
    let (reader, mut writer) = stream.into_split();
    // The server may answer before it has read everything; writes after
    // that may fail.
    let body = tokio::spawn(async move {
        let chunk = vec![0_u8; 64 * 1024];
        for _ in 0..size / chunk.len() {
            if writer.write_all(&chunk).await.is_err() {
                break;
            }
        }
        writer
    });
    let mut stream = reader
        .reunite(body.await.expect("the writer"))
        .expect("same stream");
    let reply = common::read_reply(&mut stream, true).await;
    assert_eq!(reply.status, 413);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_finishes_requests_then_stops_the_workers() {
    let runtime = start(&["--workers=1"]).await;
    let mut stream = runtime.connect().await;
    let pid: u32 = get(&mut stream, "/pid")
        .await
        .text()
        .parse()
        .expect("a pid");

    // A request in flight when SIGTERM arrives still gets its answer.
    let in_flight = tokio::spawn(async move { get(&mut stream, "/sleep?ms=500").await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    runtime.signal("TERM");

    let reply = in_flight.await.expect("no panic");
    assert_eq!(reply.status, 200);
    assert_eq!(reply.text(), "slept");

    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    assert!(log.contains("ocean-runtime: stopped"), "{log}");
    assert!(!alive(pid), "worker {pid} survived the runtime");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_cannot_boot_fails_the_start_with_exit_code_1() {
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        Command::new(BIN)
            .args(["--listen=127.0.0.1:0", "--worker=/nonexistent/worker.php"])
            .output(),
    )
    .await
    .expect("the runtime gives up within 15 s")
    .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ocean-runtime: PHP worker did not boot"),
        "{stderr}"
    );
    assert!(!stderr.contains("listening on"), "{stderr}");
}
