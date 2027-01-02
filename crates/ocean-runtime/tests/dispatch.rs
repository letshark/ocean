//! The binary with real PHP workers (`tests/fixtures/test-worker.php`):
//! requests reach PHP and come back, worker failures become 502 and 504,
//! large bodies 413, a worker that quits is logged and replaced, a client
//! that goes away frees its place in the worker
//! (`tests/fixtures/async-worker.php`), and a shutdown drains requests
//! before it stops the workers. Needs `php` on the PATH and the Composer
//! autoloader at the repository root.

mod common;

use std::time::{Duration, Instant};

use common::{Artifact, BIN, Runtime, alive, events, find, get, logged, send_body};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::process::Command;

async fn start(extra: &[&str]) -> Runtime {
    let mut args = vec!["--threads=2", "--drain-timeout=5"];
    args.extend_from_slice(extra);
    Runtime::start("test-worker.php", &args).await
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_reach_php_and_answers_come_back() {
    let runtime = start(&["--workers=2"]).await;
    let startup = runtime.startup_log.concat();
    let ready = find(&startup, "PHP workers ready");
    assert_eq!(ready.len(), 1, "{startup}");
    assert_eq!(ready[0]["workers"], 2, "{startup}");
    // Each worker is announced with its pid before the pool is ready.
    let started = find(&startup, "worker started");
    assert_eq!(started.len(), 2, "{startup}");
    assert_ne!(started[0]["worker"], started[1]["worker"], "{startup}");
    // The script is the artifact's.
    let artifact = runtime.artifact.dir.display().to_string();
    assert_eq!(ready[0]["artifact"], artifact, "{startup}");
    assert_eq!(ready[0]["build"], "test", "{startup}");
    assert_eq!(
        ready[0]["script"],
        format!("{artifact}/worker.php"),
        "{startup}"
    );
    let mut stream = runtime.connect().await;

    let hello = get(&mut stream, "/hello").await;
    assert_eq!(hello.status, 200);
    assert_eq!(hello.text(), "Hello, World!");
    assert_eq!(hello.header("content-type"), ["text/plain; charset=utf-8"]);

    // The runtime's own routes stay with the runtime.
    assert_eq!(get(&mut stream, "/healthz").await.status, 200);
    assert_eq!(get(&mut stream, "/readyz").await.status, 200);

    // An unknown path.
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

    // The worker cannot encode a status below 100, says so on stderr and
    // exits.
    let pid: u64 = get(&mut stream, "/pid")
        .await
        .text()
        .parse()
        .expect("a pid");
    assert_eq!(get(&mut stream, "/raw?status=99").await.status, 502);
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    // The worker takes longer than the request timeout: the client gets
    // 504 at once, and the request is cancelled in the worker. This worker
    // ignores the cancel, but its response, within the grace period, frees
    // the slot: the worker is kept and answers the next request.
    let kept = get(&mut stream, "/pid").await.text();
    let started = Instant::now();
    assert_eq!(get(&mut stream, "/sleep?ms=1500").await.status, 504);
    assert!(
        started.elapsed() < Duration::from_millis(1400),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(get(&mut stream, "/pid").await.text(), kept);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");

    // Each failure is logged with the request it cost.
    let failed: Vec<_> = find(&log, "the worker failed, answering 502")
        .iter()
        .map(|event| event["uri"].clone())
        .collect();
    assert_eq!(failed, ["/crash", "/raw?status=99"], "{log}");
    let timed_out = find(&log, "the worker timed out, answering 504");
    assert_eq!(timed_out.len(), 1, "{log}");
    assert_eq!(timed_out[0]["method"], "GET", "{log}");
    assert_eq!(timed_out[0]["uri"], "/sleep?ms=1500", "{log}");

    // What the worker wrote to stderr carries its pid, and so does its end.
    let said = find(&log, "test worker: frame error InvalidStatus");
    assert_eq!(said.len(), 1, "{log}");
    let said = &said[0];
    assert_eq!(said["target"], "php", "{log}");
    assert_eq!(said["level"], "WARN", "{log}");
    assert_eq!(said["worker"], pid, "{log}");
    // A worker that failed a request can end before or after the runtime
    // gives up on it, so it is logged as ended or as killed.
    let gone: Vec<_> = events(&log)
        .into_iter()
        .filter(|event| event["message"] == "worker ended" || event["message"] == "worker killed")
        .collect();
    assert_eq!(gone.len(), 2, "/crash and /raw?status=99:\n{log}");
    assert_eq!(gone[1]["worker"], pid, "{log}");

    // Each replacement was announced when it started, so every pid in the
    // log can be traced to its start.
    let replaced = find(&log, "worker replaced");
    assert_eq!(replaced.len(), 2, "{log}");
    let started: Vec<_> = find(&log, "worker started")
        .iter()
        .map(|event| event["worker"].clone())
        .collect();
    for replacement in &replaced {
        assert!(
            started.contains(&replacement["replacement"]),
            "{replacement} was not announced:\n{log}"
        );
    }
    assert_eq!(said["worker"], replaced[0]["replacement"], "{log}");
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
    assert!(logged(&log, "stopped"), "{log}");
    assert!(!alive(pid), "worker {pid} survived the runtime");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_goes_away_frees_its_place_in_the_worker() {
    // One worker on the PHP loop, which takes one request at a time: the
    // next request gets its place only once the first has been cancelled.
    let runtime = Runtime::start(
        "async-worker.php",
        &[
            "--threads=2",
            "--workers=1",
            "--worker-concurrency=1",
            "--request-timeout=10",
        ],
    )
    .await;
    let mut gone = runtime.connect().await;
    gone.write_all(b"GET /sleep?ms=5000 HTTP/1.1\r\nhost: localhost\r\n\r\n")
        .await
        .expect("the request is sent");
    // Long enough for the request to reach the worker.
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(gone);

    let started = Instant::now();
    let mut stream = runtime.connect().await;
    assert_eq!(get(&mut stream, "/pid").await.status, 200);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the next request waited {:?} for the place",
        started.elapsed()
    );

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

/// Reads the runtime's log until an event with this message, within 10 s,
/// and returns the lines read, that one included.
async fn read_log_until(runtime: &mut Runtime, message: &str) -> String {
    let mut read = String::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let mut line = String::new();
            let count = runtime
                .stderr
                .read_line(&mut line)
                .await
                .expect("stderr is readable");
            assert_ne!(count, 0, "the runtime exited before {message:?}: {read}");
            read.push_str(&line);
            let event: Option<serde_json::Value> = serde_json::from_str(&line).ok();
            if event.is_some_and(|event| event["message"] == message) {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {message:?} within 10 s: {read}"));
    read
}

/// A worker that exits with 0 while the runtime serves left on its own:
/// that is logged with its status, then it is replaced. (A worker stopped
/// by the runtime also exits with 0, and that is not news.)
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_exits_on_its_own_is_logged_and_replaced() {
    let mut runtime = start(&["--workers=1"]).await;
    let mut stream = runtime.connect().await;
    let pid: u64 = get(&mut stream, "/pid")
        .await
        .text()
        .parse()
        .expect("a pid");
    assert_eq!(get(&mut stream, "/quit").await.text(), "bye");
    // A request sent before the runtime sees the exit could still reach
    // the quitting worker, which the runtime then kills and logs as
    // killed: wait for the replacement first.
    let until_replaced = read_log_until(&mut runtime, "worker replaced").await;
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    runtime.signal("TERM");
    let (success, rest) = runtime.wait().await;
    let log = until_replaced + &rest;
    assert!(success, "{log}");
    let ended = find(&log, "worker ended");
    assert_eq!(ended.len(), 1, "only the worker that quit:\n{log}");
    assert_eq!(ended[0]["level"], "WARN", "{log}");
    assert_eq!(ended[0]["worker"], pid, "{log}");
    assert_eq!(ended[0]["status"], "exit status: 0", "{log}");
    let replaced = find(&log, "worker replaced");
    assert_eq!(replaced.len(), 1, "{log}");
    assert_eq!(replaced[0]["worker"], pid, "{log}");
}

/// A worker over the memory limit is stopped by the runtime after its
/// request. That is one warning, the limit's; its clean exit is not a
/// second one, since the runtime asked for it.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_over_the_memory_limit_is_retired_with_one_warning() {
    let runtime = start(&["--workers=1", "--max-worker-rss=64"]).await;
    let mut stream = runtime.connect().await;
    assert_eq!(get(&mut stream, "/grow?mb=80").await.status, 200);
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    let over = find(&log, "worker above the memory limit; replacing it");
    assert_eq!(over.len(), 1, "{log}");
    assert_eq!(find(&log, "worker replaced").len(), 1, "{log}");
    assert!(!logged(&log, "worker ended"), "{log}");
    let warnings = events(&log)
        .into_iter()
        .filter(|event| event["level"] != "INFO")
        .count();
    assert_eq!(warnings, 1, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_cannot_boot_fails_the_start_with_exit_code_1() {
    let artifact = Artifact::running("boot-fails.php");
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        Command::new(BIN)
            .arg("--listen=127.0.0.1:0")
            .arg("--workers=1")
            .arg(artifact.arg())
            .output(),
    )
    .await
    .expect("the runtime gives up within 15 s")
    .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    let failure = find(&stderr, "cannot start the PHP workers");
    assert_eq!(failure.len(), 1, "{stderr}");
    assert_eq!(failure[0]["level"], "ERROR", "{stderr}");
    assert!(
        failure[0]["error"]
            .as_str()
            .is_some_and(|error| error.starts_with("PHP worker did not boot: ")),
        "{stderr}"
    );
    assert!(!logged(&stderr, "listening"), "{stderr}");

    // Why a worker did not boot is usually on its stderr: it reaches the
    // log, with the worker's pid, before the runtime exits.
    let said = find(&stderr, "boot-fails: the application cannot start");
    assert_eq!(said.len(), 1, "{stderr}");
    assert_eq!(said[0]["target"], "php", "{stderr}");
    assert!(said[0]["worker"].is_u64(), "{stderr}");

    // Then the runtime says which worker it was and how it exited.
    let did_not_boot = find(&stderr, "worker did not boot");
    assert_eq!(did_not_boot.len(), 1, "{stderr}");
    assert_eq!(did_not_boot[0]["worker"], said[0]["worker"], "{stderr}");
    assert_eq!(did_not_boot[0]["status"], "exit status: 3", "{stderr}");
    assert_eq!(
        did_not_boot[0]["error"], "it exited before reporting ready",
        "{stderr}"
    );
    assert!(!logged(&stderr, "worker started"), "{stderr}");
}
