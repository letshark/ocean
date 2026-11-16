//! The binary end to end: it serves on the address it logs, and SIGTERM
//! (what `docker stop` sends) or SIGINT (Ctrl-C) stops it with exit code 0.

mod common;

use common::{BIN, Runtime, get};
use tokio::process::Command;

const ARGS: &[&str] = &["--threads=1", "--drain-timeout=1"];

async fn stops_cleanly_on(signal: &str) {
    let runtime = Runtime::start(ARGS).await;
    let mut stream = runtime.connect().await;
    assert_eq!(get(&mut stream, "/healthz").await.status, 200);

    runtime.signal(signal);
    let (success, log) = runtime.wait().await;
    assert!(success, "{signal}: {log}");
    assert!(
        log.contains("ocean-runtime: shutting down\n"),
        "{signal}: {log:?}"
    );
    assert!(log.contains("ocean-runtime: stopped"), "{signal}: {log:?}");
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
            let runtime = Runtime::start(ARGS).await;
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
    let running = Runtime::start(ARGS).await;
    let addr = running.addr;
    let output = Command::new(BIN)
        .arg(format!("--listen={addr}"))
        .output()
        .await
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("ocean-runtime: cannot listen on {addr}: ")),
        "{stderr}"
    );
}
