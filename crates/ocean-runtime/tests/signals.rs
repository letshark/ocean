//! The binary end to end: it serves on the address it logs, and SIGTERM
//! (what `docker stop` sends) or SIGINT (Ctrl-C) stops it with exit code 0.
//! Its log is JSON by default and text on request.

mod common;

use std::process::Stdio;
use std::time::Duration;

use common::{Artifact, BIN, Runtime, events, find, get, logged};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

const WORKER: &str = "test-worker.php";
const ARGS: &[&str] = &["--threads=1", "--workers=1", "--drain-timeout=1"];

async fn stops_cleanly_on(signal: &str) {
    let runtime = Runtime::start(WORKER, ARGS).await;
    assert_eq!(runtime.listening["scheme"], "http", "{}", runtime.listening);
    let mut stream = runtime.connect().await;
    assert_eq!(get(&mut stream, "/healthz").await.status, 200);

    runtime.signal(signal);
    let (success, log) = runtime.wait().await;
    assert!(success, "{signal}: {log}");
    let shutting_down = find(&log, "shutting down");
    assert_eq!(shutting_down.len(), 1, "{signal}: {log}");
    assert_eq!(shutting_down[0]["level"], "INFO", "{log}");
    assert_eq!(shutting_down[0]["signal"], format!("SIG{signal}"), "{log}");
    assert!(logged(&log, "stopped"), "{signal}: {log}");
}

#[tokio::test]
async fn sigterm_stops_the_runtime_with_exit_code_0() {
    stops_cleanly_on("TERM").await;
}

#[tokio::test]
async fn sigint_stops_the_runtime_with_exit_code_0() {
    stops_cleanly_on("INT").await;
}

/// A signal right after the "listening" line still drains the runtime:
/// the handlers are installed before the line is printed. When they were
/// installed lazily, by the first poll of the shutdown future, a connection
/// accepted first could leave a signal sent at once to the signal's default
/// action, which killed the runtime (step 4 cloud run, 1 of 60). The window
/// is narrow: on a fast host this test passed against the old code too, so
/// it guards the startup path rather than reproducing the race on demand.
#[tokio::test]
async fn a_signal_right_after_startup_still_drains() {
    for round in 0..20 {
        for name in ["TERM", "INT"] {
            let runtime = Runtime::start(WORKER, ARGS).await;
            // A waiting connection makes the accept branch win the first
            // round of the serve loop.
            let _connection = runtime.connect().await;
            runtime.signal(name);
            let (success, log) = runtime.wait().await;
            assert!(success, "round {round}, SIG{name}: {log}");
        }
    }
}

#[tokio::test]
async fn a_busy_address_fails_with_exit_code_1() {
    let running = Runtime::start(WORKER, ARGS).await;
    let addr = running.addr;
    let artifact = Artifact::running(WORKER);
    let output = Command::new(BIN)
        .arg(format!("--listen={addr}"))
        .args(["--workers=1", &artifact.arg()])
        .output()
        .await
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    let failure = find(&stderr, "cannot listen");
    assert_eq!(failure.len(), 1, "{stderr}");
    assert_eq!(failure[0]["level"], "ERROR", "{stderr}");
    assert_eq!(failure[0]["address"], addr.to_string(), "{stderr}");
    assert!(
        failure[0]["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "{stderr}"
    );
}

#[tokio::test]
async fn every_log_line_is_json_by_default() {
    let runtime = Runtime::start(WORKER, ARGS).await;
    // Each startup line keeps its newline.
    let startup = runtime.startup_log.concat();
    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    // events() fails on any line that is not a JSON object.
    for event in events(&startup).iter().chain(&events(&log)) {
        assert!(event["timestamp"].is_string(), "{event}");
        assert!(event["level"].is_string(), "{event}");
        assert!(event["target"].is_string(), "{event}");
    }
}

#[tokio::test]
async fn the_text_format_is_for_people() {
    let artifact = Artifact::running(WORKER);
    let mut child = Command::new(BIN)
        .args(["--listen=127.0.0.1:0", "--threads=1", "--log-format=text"])
        .args(["--workers=1", &artifact.arg()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("the binary starts");
    let mut stderr = BufReader::new(child.stderr.take().expect("stderr is piped"));
    let mut seen = Vec::new();
    let listening = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let mut line = String::new();
            let read = stderr.read_line(&mut line).await.expect("readable");
            assert_ne!(read, 0, "the runtime exited: {seen:?}");
            if line.contains(" listening ") {
                break line;
            }
            seen.push(line);
        }
    })
    .await
    .expect("the listening line within 15 s");
    assert!(!listening.starts_with('{'), "{listening}");
    assert!(
        listening.contains(" INFO ocean_runtime: listening address=127.0.0.1:"),
        "{listening}"
    );
    assert!(listening.trim_end().ends_with(" threads=1"), "{listening}");

    // Values print as they read: signal=SIGTERM, not signal="SIGTERM".
    let pid = child.id().expect("running");
    let status = std::process::Command::new("bash")
        .args(["-c", &format!("kill -TERM {pid}")])
        .status()
        .expect("bash runs");
    assert!(status.success());
    let mut rest = String::new();
    tokio::time::timeout(Duration::from_secs(10), stderr.read_to_string(&mut rest))
        .await
        .expect("the runtime stops within 10 s")
        .expect("readable");
    assert!(
        rest.contains(" INFO ocean_runtime: shutting down signal=SIGTERM\n"),
        "{rest}"
    );
    assert!(!rest.contains('{') && !rest.contains('"'), "{rest}");
}

/// SIGHUP reloads the workers: a fresh one, started beside the old one,
/// answers once it is ready, and the runtime keeps serving and still stops
/// cleanly.
#[tokio::test]
async fn sighup_reloads_the_workers() {
    let runtime = Runtime::start(WORKER, ARGS).await;
    let mut stream = runtime.connect().await;
    let first = get(&mut stream, "/pid").await;
    assert_eq!(first.status, 200);

    runtime.signal("HUP");
    let mut fresh = None;
    for _ in 0..500 {
        let reply = get(&mut stream, "/pid").await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        if reply.text() != first.text() {
            fresh = Some(reply.text());
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let fresh = fresh.expect("a fresh worker within 5 s");

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    let reloading = find(&log, "reloading the PHP workers");
    assert_eq!(reloading.len(), 1, "{log}");
    assert_eq!(reloading[0]["level"], "INFO", "{log}");
    assert_eq!(reloading[0]["signal"], "SIGHUP", "{log}");
    let stopped = find(&log, "worker stopped for the reload");
    assert_eq!(stopped.len(), 1, "{log}");
    assert_eq!(stopped[0]["worker"].to_string(), first.text(), "{log}");
    // The reload's worker took the old one's place: no replacement.
    let booted = find(&log, "the reloaded code booted");
    assert_eq!(booted.len(), 1, "{log}");
    assert_eq!(booted[0]["worker"].to_string(), fresh, "{log}");
    assert!(find(&log, "worker replaced").is_empty(), "{log}");
}
