//! The PHP worker loop (`Ocean\Worker\Loop`) under the real runtime, with
//! `tests/fixtures/app-worker.php`: stray output goes to the log instead of
//! breaking frames, and an application failure costs one request, not the
//! worker. Needs `php` on the PATH and the Composer autoloader at the
//! repository root.

mod common;

use std::path::Path;

use common::{Runtime, alive, events, find, get, logged};

async fn start() -> Runtime {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/app-worker.php");
    let worker = format!("--worker={}", script.display());
    Runtime::start(&["--threads=1", "--workers=1", worker.as_str()]).await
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
