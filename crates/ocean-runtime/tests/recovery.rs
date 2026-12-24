//! A runtime whose replacement workers cannot boot: here because the
//! artifact was rebuilt under it, so a new worker loads another build. A
//! request is answered 503 at once instead of waiting for a worker that
//! never comes, with `Retry-After` and one log line rather than one per
//! request; the pool retries with a growing pause and says what to do, and
//! it serves again once a worker boots. With a worker left, requests are
//! served as usual while the other one fails to boot. Needs `php` on the
//! PATH and the Composer autoloader at the repository root.

mod common;

use std::time::{Duration, Instant};

use common::{Artifact, Runtime, find, get};

/// The worker announces another build once `rebuilt` exists in the
/// artifact, as a worker started after `sea build` rewrote it would.
const PRELUDE: &str = "if (is_file(__DIR__ . '/rebuilt')) { $build = 'other'; }";

#[tokio::test(flavor = "multi_thread")]
async fn a_pool_that_cannot_boot_answers_503_backs_off_and_recovers() {
    let artifact = Artifact::running_after(PRELUDE, "test-worker.php");
    let rebuilt = artifact.dir.join("rebuilt");
    let runtime = Runtime::start_artifact(artifact, &["--threads=2", "--workers=1"]).await;
    let mut stream = runtime.connect().await;
    assert_eq!(get(&mut stream, "/hello").await.status, 200);

    // The artifact changes, then the only worker dies.
    std::fs::write(&rebuilt, "").expect("marker written");
    assert_eq!(get(&mut stream, "/crash").await.status, 502);

    // Answered at once, not after the request timeout (30 s).
    let asked = Instant::now();
    let reply = get(&mut stream, "/hello").await;
    assert_eq!(reply.status, 503, "{}", reply.text());
    // When to retry: the next attempt to boot a worker, in whole seconds.
    let retry_after = reply.header("retry-after");
    assert_eq!(
        retry_after.len(),
        1,
        "one Retry-After header:\n{}",
        reply.head
    );
    let retry_after: u64 = retry_after[0].parse().expect("whole seconds");
    assert!((1..=30).contains(&retry_after), "{retry_after}");
    let mut refused_requests = 1;
    assert!(
        asked.elapsed() < Duration::from_secs(3),
        "{:?}",
        asked.elapsed()
    );
    assert_eq!(get(&mut stream, "/readyz").await.status, 503);

    // Three failed attempts: 0.5 s, then 1 s, then 2 s apart.
    tokio::time::sleep(Duration::from_millis(1800)).await;

    // The artifact is whole again: the next attempt boots.
    std::fs::remove_file(&rebuilt).expect("marker removed");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = get(&mut stream, "/hello").await.status;
        if status == 200 {
            break;
        }
        assert_eq!(status, 503);
        refused_requests += 1;
        assert!(Instant::now() < deadline, "no worker within 10 s");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");

    let failures = find(&log, "cannot replace the worker");
    let pauses: Vec<_> = failures
        .iter()
        .map(|event| event["retry_in"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(pauses.len() >= 2, "{log}");
    assert_eq!(pauses[..2], ["500ms", "1s"], "{log}");
    for failure in &failures {
        assert_eq!(
            failure["hint"],
            "the artifact changed under the running runtime: restart it to serve the new build",
            "{log}"
        );
    }
    // Many refusals within the interval, one line.
    assert!(refused_requests > 3, "{refused_requests}");
    let refused = find(&log, "no PHP worker is ready, answering 503");
    assert_eq!(refused.len(), 1, "{log}");
    assert_eq!(refused[0]["level"], "WARN", "{log}");
    assert_eq!(refused[0]["refused"], 1, "{log}");
    // The rest are counted when the pool recovers: every refusal is in the
    // log.
    let rest = find(&log, "requests answered 503 while no PHP worker was ready");
    assert_eq!(rest.len(), 1, "{log}");
    assert_eq!(rest[0]["refused"], refused_requests - 1, "{log}");
    assert_eq!(find(&log, "worker replaced").len(), 1, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_left_keeps_serving_while_the_other_fails_to_boot() {
    let artifact = Artifact::running_after(PRELUDE, "test-worker.php");
    let rebuilt = artifact.dir.join("rebuilt");
    let runtime = Runtime::start_artifact(artifact, &["--threads=2", "--workers=2"]).await;
    let mut stream = runtime.connect().await;

    std::fs::write(&rebuilt, "").expect("marker written");
    assert_eq!(get(&mut stream, "/crash").await.status, 502);
    // The other worker answers; nothing is refused.
    for _ in 0..10 {
        assert_eq!(get(&mut stream, "/hello").await.status, 200);
    }
    assert_eq!(get(&mut stream, "/readyz").await.status, 200);
    tokio::time::sleep(Duration::from_millis(700)).await;
    std::fs::remove_file(&rebuilt).expect("marker removed");

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    assert!(!find(&log, "cannot replace the worker").is_empty(), "{log}");
    assert!(
        find(&log, "no PHP worker is ready, answering 503").is_empty(),
        "{log}"
    );
}
