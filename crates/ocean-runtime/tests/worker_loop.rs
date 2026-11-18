//! The PHP worker loop (`Ocean\Worker\Loop`) under the real runtime, with
//! `tests/fixtures/app-worker.php`: stray output goes to the log instead of
//! breaking frames, an application failure costs one request, not the
//! worker, an idle worker outlives PHP's socket read timeout, and a PHP
//! fatal error is logged as an error. Needs `php` on the PATH and the Composer autoloader at the
//! repository root.

mod common;

use std::time::Duration;

use common::{Artifact, Runtime, alive, events, find, get, logged};

async fn start() -> Runtime {
    Runtime::start("app-worker.php", &["--threads=1", "--workers=1"]).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_loop_serves_requests_and_survives_application_failures() {
    let runtime = start().await;
    let mut stream = runtime.connect().await;

    let hello = get(&mut stream, "/hello").await;
    assert_eq!(
        (hello.status, hello.text().as_str()),
        (200, "Hello, World!")
    );
    let pid = get(&mut stream, "/pid").await.text();

    // Output on stdout would corrupt the next frame; it reaches the log.
    let noisy = get(&mut stream, "/noisy").await;
    assert_eq!((noisy.status, noisy.text().as_str()), (200, "still fine"));

    // An exception and an unsendable response each cost one request.
    let thrown = get(&mut stream, "/throw").await;
    assert_eq!(
        (thrown.status, thrown.text().as_str()),
        (500, "Internal Server Error\n")
    );
    assert_eq!(get(&mut stream, "/bad-status").await.status, 500);

    // The same worker is still serving: nothing was replaced.
    assert_eq!(get(&mut stream, "/pid").await.text(), pid);
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    let startup = runtime.startup_log.concat();
    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    let pid: u32 = pid.parse().expect("a pid");

    // The runtime announced the worker it started.
    let started = find(&startup, "worker started");
    assert_eq!(started.len(), 1, "{startup}");
    assert_eq!(started[0]["worker"], pid, "{startup}");

    // Everything the worker wrote to stderr is an event from PHP, with its
    // pid: the loop's own lines as errors, anything else as warnings.
    // events() also fails on any line that is not JSON.
    let from_php: Vec<(String, String)> = events(&log)
        .into_iter()
        .filter(|event| event["target"] == "php")
        .map(|event| {
            assert_eq!(event["worker"], pid, "{log}");
            (
                event["level"].as_str().unwrap_or_default().to_owned(),
                event["message"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    for (level, expected) in [
        ("WARN", "stray output from the application"),
        ("WARN", "a warning from the application"),
        (
            "ERROR",
            "ocean-worker: uncaught RuntimeException: boom from the application in ",
        ),
        ("ERROR", "answering GET /throw with 500"),
        (
            "ERROR",
            "ocean-worker: the response to GET /bad-status cannot be sent (InvalidStatus), answering with 500",
        ),
    ] {
        assert!(
            from_php
                .iter()
                .any(|(logged_at, message)| logged_at == level && message.contains(expected)),
            "missing {expected:?} at {level} in the worker's events:\n{log}"
        );
    }
    assert!(logged(&log, "stopped"), "{log}");
    assert!(
        !logged(&log, "worker replaced"),
        "a worker was replaced:\n{log}"
    );
    assert!(!alive(pid), "worker {pid} survived the runtime");
}

/// PHP gives the worker's socket a read timeout, `default_socket_timeout`
/// (60 s), after which a read returns nothing, as at the end of the
/// stream. The worker must keep waiting instead of exiting: here the
/// timeout is 0.2 s and the worker idles for 1.2 s.
#[tokio::test(flavor = "multi_thread")]
async fn an_idle_worker_outlives_its_read_timeout() {
    let artifact =
        Artifact::running_after("stream_set_timeout(STDIN, 0, 200000);", "app-worker.php");
    let runtime = Runtime::start_artifact(artifact, &["--threads=1", "--workers=1"]).await;
    let mut stream = runtime.connect().await;
    let pid = get(&mut stream, "/pid").await.text();

    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(get(&mut stream, "/pid").await.text(), pid);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    assert!(!logged(&log, "worker ended"), "{log}");
    assert!(!logged(&log, "worker replaced"), "{log}");
}

/// A fatal error ends the worker; PHP's message about it is an error in the
/// log, not a warning, and the request gets 502.
#[tokio::test(flavor = "multi_thread")]
async fn a_fatal_error_is_logged_as_an_error() {
    let runtime = Runtime::start("app-worker.php", &["--threads=1", "--workers=1"]).await;
    let mut stream = runtime.connect().await;
    assert_eq!(get(&mut stream, "/fatal").await.status, 502);
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    let fatal: Vec<_> = events(&log)
        .into_iter()
        .filter(|event| {
            event["target"] == "php"
                && event["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("Fatal error: Allowed memory size"))
        })
        .collect();
    assert!(!fatal.is_empty(), "{log}");
    for event in &fatal {
        assert_eq!(event["level"], "ERROR", "{log}");
    }
}
