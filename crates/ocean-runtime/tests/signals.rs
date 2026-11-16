//! The binary end to end: it serves on the address it logs, and SIGTERM
//! (what `docker stop` sends) or SIGINT (Ctrl-C) stops it with exit code 0.

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::Duration;

use common::get;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStderr, Command};

const BIN: &str = env!("CARGO_BIN_EXE_ocean-runtime");

/// Starts the runtime on an ephemeral port and returns it with the address
/// from its "listening on" line.
async fn start() -> (Child, BufReader<ChildStderr>, SocketAddr) {
    let mut child = Command::new(BIN)
        .args(["--listen=127.0.0.1:0", "--threads=1", "--drain-timeout=1"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("the binary starts");
    let mut stderr = BufReader::new(child.stderr.take().expect("stderr is piped"));

    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), stderr.read_line(&mut line))
        .await
        .expect("a log line within 5 s")
        .expect("stderr is readable");
    let addr = line
        .strip_prefix("ocean-runtime: listening on ")
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|addr| addr.parse().ok())
        .unwrap_or_else(|| panic!("unexpected first line {line:?}"));
    (child, stderr, addr)
}

/// Sends a signal with the shell's `kill` builtin, so the test needs
/// neither libc bindings nor a `kill` binary in the image.
fn send_signal(child: &Child, name: &str) {
    let pid = child.id().expect("the child is running");
    let status = std::process::Command::new("bash")
        .args(["-c", &format!("kill -{name} {pid}")])
        .status()
        .expect("bash runs");
    assert!(status.success(), "kill -{name} {pid}");
}

async fn stops_cleanly_on(signal: &str) {
    let (mut child, mut stderr, addr) = start().await;
    let mut stream = TcpStream::connect(addr).await.expect("connected");
    assert_eq!(get(&mut stream, "/healthz").await.status, 200);

    send_signal(&child, signal);
    let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .expect("the runtime exits within 5 s")
        .expect("the exit status");
    assert!(status.success(), "{signal}: {status}");

    let mut rest = String::new();
    stderr
        .read_to_string(&mut rest)
        .await
        .expect("stderr is readable");
    assert!(
        rest.contains("ocean-runtime: shutting down\n"),
        "{signal}: {rest:?}"
    );
    assert!(
        rest.contains("ocean-runtime: stopped"),
        "{signal}: {rest:?}"
    );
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
            let (mut child, _stderr, addr) = start().await;
            // A waiting connection makes the accept branch win the first
            // round of the serve loop.
            let _connection = TcpStream::connect(addr).await.expect("connected");
            send_signal(&child, name);
            let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
                .await
                .expect("the runtime exits within 5 s")
                .expect("the exit status");
            assert!(status.success(), "round {round}, SIG{name}: {status}");
        }
    }
}

#[tokio::test]
async fn a_busy_address_fails_with_exit_code_1() {
    let (_running, _stderr, addr) = start().await;
    let output = Command::new(BIN)
        .arg(format!("--listen={addr}"))
        .output()
        .await
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with(&format!("ocean-runtime: cannot listen on {addr}: ")),
        "{stderr}"
    );
}
