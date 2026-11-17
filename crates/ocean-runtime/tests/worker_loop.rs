//! The PHP worker loop (`Ocean\Worker\Loop`) under the real runtime, with
//! `tests/fixtures/app-worker.php`: stray output goes to the log instead of
//! breaking frames, and an application failure costs one request, not the
//! worker. Needs `php` on the PATH and the Composer autoloader at the
//! repository root.

mod common;

use std::path::Path;

use common::{Runtime, alive, get};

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

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    for expected in [
        "stray output from the application",
        "a warning from the application",
        "ocean-worker: uncaught RuntimeException: boom from the application in ",
        "answering GET /throw with 500",
        "ocean-worker: the response to GET /bad-status cannot be sent (InvalidStatus), answering with 500",
        "ocean-runtime: stopped",
    ] {
        assert!(
            log.contains(expected),
            "missing {expected:?} in the log:\n{log}"
        );
    }
    assert!(
        !log.contains("replaced by"),
        "a worker was replaced:\n{log}"
    );
    let pid: u32 = pid.parse().expect("a pid");
    assert!(!alive(pid), "worker {pid} survived the runtime");
}
