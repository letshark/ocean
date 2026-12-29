//! The worker pool with real PHP workers (`tests/fixtures/test-worker.php`):
//! requests, crashes, timeouts, boot failures, cancellation and shutdown.
//! Needs `php` on the PATH and the Composer autoloader at the repository
//! root.

use std::collections::HashSet;
use std::future::Future;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use ocean_runtime::ipc::frame::{FrameError, Request, Response};
use ocean_runtime::ipc::pool::{BootError, Pool, PoolError, PoolOptions, WorkerCommand};

/// Longest wait for any single step; a hang fails the test instead.
const STEP_TIMEOUT: Duration = Duration::from_secs(15);

async fn within<T>(what: &str, step: impl Future<Output = T>) -> T {
    tokio::time::timeout(STEP_TIMEOUT, step)
        .await
        .unwrap_or_else(|_| panic!("{what} took longer than {STEP_TIMEOUT:?}"))
}

fn worker(mode: &str) -> WorkerCommand {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test-worker.php");
    WorkerCommand {
        program: "php".into(),
        args: vec![script.into(), mode.into()],
    }
}

fn options(size: usize) -> PoolOptions {
    PoolOptions::new(
        NonZeroUsize::new(size).expect("at least one worker"),
        Bytes::from_static(b"test"),
    )
}

async fn start(mode: &str, options: PoolOptions) -> Arc<Pool> {
    start_command(worker(mode), options).await
}

async fn start_command(command: WorkerCommand, options: PoolOptions) -> Arc<Pool> {
    within("the pool start", Pool::start(command, options))
        .await
        .unwrap_or_else(|error| panic!("the pool starts: {error}"))
}

/// A file whose presence makes the workers of [`failing_while`] fail at
/// boot, as code that throws there would; removed on drop.
struct Flag(std::path::PathBuf);

impl Flag {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ocean-pool-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn raise(&self) {
        std::fs::write(&self.0, "").expect("the flag written");
    }

    fn lower(&self) {
        std::fs::remove_file(&self.0).expect("the flag removed");
    }
}

impl Drop for Flag {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Workers that exit at boot while `flag` is raised.
fn failing_while(flag: &Flag) -> WorkerCommand {
    let mut command = worker("exit-at-boot-if");
    command.args.push(flag.0.clone().into());
    command
}

fn request(target: &str, body: &'static [u8]) -> Request {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    Request {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        route: 0,
        params: vec![],
        method: Bytes::from_static(b"POST"),
        target: Bytes::copy_from_slice(target.as_bytes()),
        headers: vec![],
        body: Bytes::from_static(body),
    }
}

async fn send(pool: &Arc<Pool>, target: &str) -> Result<Response, PoolError> {
    within(target, pool.handle(&request(target, b""))).await
}

async fn body_of(pool: &Arc<Pool>, target: &str) -> String {
    let response = send(pool, target)
        .await
        .unwrap_or_else(|error| panic!("{target}: {error}"));
    assert_eq!(response.status, 200, "{target}");
    String::from_utf8(response.body.to_vec()).expect("UTF-8")
}

/// Sends a signal with the shell's `kill` builtin; the image has neither a
/// `kill` binary nor libc bindings in the tests.
fn signal(pid: u32, name: &str) -> bool {
    std::process::Command::new("bash")
        .args(["-c", &format!("kill -{name} {pid} 2>/dev/null")])
        .status()
        .expect("bash runs")
        .success()
}

/// Whether a process with this id still exists.
fn alive(pid: u32) -> bool {
    signal(pid, "0")
}

/// Polls `condition` every 5 ms for up to 5 s.
async fn eventually(mut condition: impl FnMut() -> bool) -> bool {
    for _ in 0..1000 {
        if condition() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_requests_and_keeps_bodies_unchanged() {
    let pool = start("normal", options(2)).await;
    assert_eq!(pool.admitted(), 2);
    assert_eq!(pool.idle_pids().len(), 2);

    assert_eq!(body_of(&pool, "/hello").await, "Hello, World!");
    let response = send(&pool, "/nope").await.expect("answered");
    assert_eq!(response.status, 404);

    // 1 MiB of every byte value: more than a socket buffer each way.
    let body: Vec<u8> = (0..=u8::MAX).cycle().take(1024 * 1024).collect();
    let mut big = request("/echo", b"");
    big.body = Bytes::from(body.clone());
    let response = within("the echo", pool.handle(&big))
        .await
        .expect("answered");
    assert_eq!(response.body, body);
    assert_eq!(
        response.headers,
        [(Bytes::from_static(b"x-method"), Bytes::from_static(b"POST"))]
    );

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_requests_run_on_different_workers() {
    let pool = start("normal", options(2)).await;
    let started = Instant::now();
    let (a, b) = tokio::join!(
        body_of(&pool, "/sleep?ms=400"),
        body_of(&pool, "/sleep?ms=400")
    );
    assert_eq!((a.as_str(), b.as_str()), ("slept", "slept"));
    assert!(
        started.elapsed() < Duration::from_millis(750),
        "two 400 ms requests took {:?}",
        started.elapsed()
    );
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_worker_killed_is_replaced_without_failing_requests() {
    let pool = start("normal", options(2)).await;
    let before = pool.idle_pids();
    assert!(signal(before[0], "KILL"));

    // A dead worker is skipped, and a request it could not receive is
    // retried on another.
    for _ in 0..20 {
        assert_eq!(body_of(&pool, "/hello").await, "Hello, World!");
    }
    assert!(
        eventually(|| {
            let pids = pool.idle_pids();
            pids.len() == 2 && !pids.contains(&before[0])
        })
        .await,
        "the pool did not return to 2 live workers: {:?}",
        pool.idle_pids()
    );
    assert_eq!(pool.admitted(), 2);
    let stats = pool.restart_stats();
    assert_eq!(stats.count, 1);
    let took = stats.last.expect("a restart time");
    assert!(took < Duration::from_secs(2), "the restart took {took:?}");

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_during_a_request_fails_only_that_request() {
    let pool = start("normal", options(1)).await;

    // The worker dies after reading the request: it may have had effects,
    // so it is not retried.
    assert!(
        matches!(send(&pool, "/crash").await, Err(PoolError::WorkerExited)),
        "a crash is reported as the worker exiting"
    );
    // The replacement answers the next request.
    assert_eq!(body_of(&pool, "/hello").await, "Hello, World!");
    assert_eq!(pool.restart_stats().count, 1);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_worker_times_out_and_is_replaced() {
    let mut options = options(1);
    options.request_timeout = Duration::from_millis(200);
    let pool = start("normal", options).await;
    let old = pool.idle_pids()[0];

    let started = Instant::now();
    assert!(matches!(
        send(&pool, "/sleep?ms=5000").await,
        Err(PoolError::Timeout)
    ));
    assert!(started.elapsed() < Duration::from_secs(1));

    // The slow worker was killed; a fresh one answers.
    assert_ne!(body_of(&pool, "/pid").await, old.to_string());
    assert!(eventually(|| !alive(old)).await, "worker {old} still alive");
    assert_eq!(pool.restart_stats().count, 1);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A worker is taken from the pool and sent a request, then dies before
/// reading it. Stopping the worker first makes that order certain. Linux
/// only: it reads the process state from /proc, and only Linux reports the
/// unread request as a reset.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_request_left_unread_by_a_dying_worker_is_retried() {
    fn state(pid: u32) -> Option<char> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // "pid (command) state ...": the command may contain spaces.
        stat[stat.rfind(')')? + 1..].trim_start().chars().next()
    }

    let pool = start("normal", options(1)).await;
    let pid = pool.idle_pids()[0];
    assert!(signal(pid, "STOP"));
    assert!(eventually(|| state(pid) == Some('T')).await);

    let sender = Arc::clone(&pool);
    let reply = tokio::spawn(async move { body_of(&sender, "/hello").await });
    // The worker was taken; give the request time to land in its socket.
    assert!(eventually(|| pool.idle_pids().is_empty()).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(signal(pid, "KILL"));

    assert_eq!(
        within("the retried request", reply)
            .await
            .expect("no panic"),
        "Hello, World!"
    );
    assert_eq!(pool.restart_stats().count, 1);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_request_still_returns_its_worker() {
    let pool = start("normal", options(1)).await;
    let pid = pool.idle_pids()[0];

    // The caller gives up after 50 ms; the exchange finishes anyway.
    let cancelled =
        tokio::time::timeout(Duration::from_millis(50), send(&pool, "/sleep?ms=300")).await;
    assert!(cancelled.is_err(), "the request should still be running");

    // The same worker serves the next request, once the first one is done.
    assert_eq!(body_of(&pool, "/pid").await, pid.to_string());
    assert_eq!(pool.restart_stats().count, 0);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn workers_that_cannot_boot_fail_the_start() {
    let mut options = options(2);
    options.boot_timeout = Duration::from_millis(500);

    for (mode, expected) in [
        ("exit-at-boot", "Exited"),
        ("version-2", "UnsupportedVersion(2)"),
        ("other-build", "OtherBuild"),
        ("other-extension", "OtherExtension"),
        ("never-ready", "NotReady"),
    ] {
        let started = Instant::now();
        let result = within(mode, Pool::start(worker(mode), options.clone())).await;
        let error = result
            .err()
            .unwrap_or_else(|| panic!("{mode}: the start succeeded"));
        let matches = match &error {
            PoolError::Boot(BootError::Exited) => expected == "Exited",
            PoolError::Boot(BootError::Frame(FrameError::UnsupportedVersion(2))) => {
                expected == "UnsupportedVersion(2)"
            }
            PoolError::Boot(BootError::OtherExtension {
                expected: runtime,
                found,
            }) => {
                expected == "OtherExtension"
                    && runtime == env!("CARGO_PKG_VERSION")
                    && found == "0.0.0-other"
            }
            PoolError::Boot(BootError::OtherBuild {
                expected: serves,
                found,
            }) => expected == "OtherBuild" && serves == "test" && found == "other",
            PoolError::Boot(BootError::NotReady(_)) => expected == "NotReady",
            _ => false,
        };
        assert!(matches, "{mode}: expected {expected}, got {error:?}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{mode}: {:?}",
            started.elapsed()
        );
    }

    let missing = WorkerCommand {
        program: "php".into(),
        args: vec!["/nonexistent/worker.php".into()],
    };
    assert!(matches!(
        within("a missing script", Pool::start(missing, options)).await,
        Err(PoolError::Boot(BootError::Exited))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_stops_workers_with_the_stop_frame() {
    let pool = start("normal", options(2)).await;
    let pids = pool.idle_pids();

    // Workers that ignored the stop frame would only be killed after the
    // 2 s timeout.
    let started = Instant::now();
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );

    for pid in pids {
        assert!(!alive(pid), "worker {pid} still running");
    }
    assert_eq!(pool.admitted(), 0);
    assert!(matches!(
        send(&pool, "/hello").await,
        Err(PoolError::Closed)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_kills_a_worker_that_ignores_the_stop_frame() {
    let pool = start("ignore-stop", options(1)).await;
    let pid = pool.idle_pids()[0];

    let started = Instant::now();
    within("the shutdown", pool.shutdown(Duration::from_millis(300))).await;
    let took = started.elapsed();
    assert!(
        (Duration::from_millis(250)..Duration::from_secs(2)).contains(&took),
        "{took:?}"
    );
    assert!(!alive(pid), "worker {pid} still running");
}

/// A worker above the memory limit answers its request, then is stopped and
/// replaced; one below it keeps serving. Linux only: RSS comes from /proc.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_above_the_memory_limit_is_replaced_after_its_request() {
    let mut options = options(1);
    options.max_rss = Some(64 * 1024 * 1024);
    let pool = start("normal", options).await;
    let first = pool.idle_pids()[0];

    // A little memory stays below the limit: the same worker answers.
    body_of(&pool, "/grow?mb=1").await;
    assert_eq!(body_of(&pool, "/pid").await, first.to_string());
    assert_eq!(pool.restart_stats().memory_retirements, 0);

    // 80 MiB more crosses it: the request still succeeds.
    let usage = body_of(&pool, "/grow?mb=80").await;
    assert!(
        eventually(|| pool.restart_stats().count == 1).await,
        "no replacement: {:?}; PHP reports {usage} MiB; /proc/{first}/status: {}",
        pool.restart_stats(),
        std::fs::read_to_string(format!("/proc/{first}/status")).map_or_else(
            |error| error.to_string(),
            |status| status
                .lines()
                .filter(|line| line.starts_with("Vm") || line.starts_with("State"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    );
    assert_eq!(pool.restart_stats().memory_retirements, 1);
    assert!(
        eventually(|| !alive(first)).await,
        "worker {first} still alive"
    );
    assert_ne!(body_of(&pool, "/pid").await, first.to_string());

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_pid_answers_from_a_live_worker() {
    let pool = start("normal", options(3)).await;
    let idle: HashSet<String> = pool.idle_pids().iter().map(u32::to_string).collect();
    for _ in 0..10 {
        assert!(idle.contains(&body_of(&pool, "/pid").await));
    }
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A response to another request than the one sent is a protocol error:
/// the request fails, as when the worker breaks, and the worker is
/// replaced rather than trusted with the next request.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_answers_another_request_is_replaced() {
    let pool = start("wrong-id", options(1)).await;
    let before = pool.idle_pids();
    let sent = request("/hello", b"");
    let error = within("the request", pool.handle(&sent))
        .await
        .expect_err("refused");
    assert!(
        matches!(error, PoolError::OtherRequest { expected, found } if expected == sent.id && found == sent.id + 1),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "worker answered request {} instead of {}",
            sent.id + 1,
            sent.id
        )
    );
    within("the replacement", async {
        while pool.idle_pids().is_empty() || pool.idle_pids() == before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A reload replaces every worker with a fresh one once the first fresh one
/// is ready: an idle one at once, a busy one once it has answered, and its
/// request succeeds.
#[tokio::test(flavor = "multi_thread")]
async fn a_reload_replaces_every_worker_none_during_a_request() {
    let pool = start("normal", options(2)).await;
    let before: HashSet<u32> = pool.idle_pids().into_iter().collect();

    let slow = {
        let pool = Arc::clone(&pool);
        tokio::spawn(async move { body_of(&pool, "/sleep?ms=500").await })
    };
    assert!(
        eventually(|| pool.idle_pids().len() == 1).await,
        "no worker took the slow request"
    );
    let busy = before
        .iter()
        .copied()
        .find(|pid| !pool.idle_pids().contains(pid))
        .expect("the busy worker");

    pool.reload();
    // Once the reload's worker is ready, the idle one is stopped, and the
    // next request finds the fresh one: the old one is not trusted with
    // one more.
    assert!(
        eventually(|| pool.restart_stats().reload_retirements == 1).await,
        "{:?}",
        pool.restart_stats()
    );
    let fresh: u32 = body_of(&pool, "/pid").await.parse().expect("a pid");
    assert!(
        !before.contains(&fresh),
        "worker {fresh} answered after the reload"
    );
    // The busy worker is still at its request.
    assert!(alive(busy), "worker {busy} stopped during its request");
    assert_eq!(pool.restart_stats().reload_retirements, 1);

    assert_eq!(
        within("the slow request", slow).await.expect("joined"),
        "slept"
    );
    assert!(
        eventually(|| pool.restart_stats().reload_retirements == 2 && pool.idle_pids().len() == 2)
            .await,
        "{:?}, idle {:?}",
        pool.restart_stats(),
        pool.idle_pids()
    );
    for pid in &before {
        assert!(
            eventually(|| !alive(*pid)).await,
            "worker {pid} still running"
        );
        assert!(!pool.idle_pids().contains(pid), "worker {pid} kept");
    }
    // The reload's worker took the idle one's place: only the busy one was
    // replaced, and nothing boots after.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pool.admitted(), 2);
    assert_eq!(pool.restart_stats().count, 1, "{:?}", pool.restart_stats());
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A worker still booting when a reload comes may have loaded the old code:
/// it is replaced too, once it is ready.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_booting_during_a_reload_is_replaced_too() {
    let pool = start("slow-boot", options(1)).await;
    // The worker leaves on its own; its replacement takes 300 ms to boot.
    assert_eq!(body_of(&pool, "/quit").await, "bye");
    assert!(
        eventually(|| pool.admitted() == 0).await,
        "the worker stayed"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;

    pool.reload();
    // The replacement is stopped once the reload's worker is ready, which
    // takes its place.
    assert!(
        eventually(|| pool.restart_stats().reload_retirements == 1
            && pool.restart_stats().count == 1
            && pool.admitted() == 1
            && pool.idle_pids().len() == 1)
        .await,
        "{:?}",
        pool.restart_stats()
    );
    assert_eq!(body_of(&pool, "/hello").await, "Hello, World!");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(pool.admitted(), 1);
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A reload whose code does not boot stops nothing: the workers keep
/// serving the code they loaded. A reload after the fix replaces them, and
/// the pool keeps its size.
#[tokio::test(flavor = "multi_thread")]
async fn a_reload_whose_code_does_not_boot_keeps_the_workers() {
    let flag = Flag::new();
    let pool = start_command(failing_while(&flag), options(2)).await;
    let before: HashSet<u32> = pool.idle_pids().into_iter().collect();

    flag.raise();
    pool.reload();
    assert!(
        eventually(|| pool.restart_stats().reload_failures == 1).await,
        "{:?}",
        pool.restart_stats()
    );
    for _ in 0..4 {
        let pid: u32 = body_of(&pool, "/pid").await.parse().expect("a pid");
        assert!(before.contains(&pid), "worker {pid} is not an old one");
    }
    assert_eq!(pool.admitted(), 2);
    assert_eq!(pool.restart_stats().reload_retirements, 0);

    flag.lower();
    pool.reload();
    assert!(
        eventually(|| pool.restart_stats().reload_retirements == 2
            && pool.idle_pids().len() == 2
            && pool.idle_pids().iter().all(|pid| !before.contains(pid)))
        .await,
        "{:?}, idle {:?}",
        pool.restart_stats(),
        pool.idle_pids()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(pool.admitted(), 2);
    assert_eq!(pool.restart_stats().reload_failures, 1);
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A worker that ends while a reload's worker boots is replaced, though
/// that one then fails: a reload's worker takes a place only once it is
/// ready.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_ending_during_a_failing_reload_is_replaced() {
    let flag = Flag::new();
    let pool = start_command(failing_while(&flag), options(2)).await;
    let killed = pool.idle_pids()[0];

    flag.raise();
    pool.reload();
    // The reload's worker takes 200 ms to fail.
    assert!(signal(killed, "KILL"), "worker {killed} killed");
    assert!(
        eventually(|| pool.restart_stats().reload_failures == 1).await,
        "{:?}",
        pool.restart_stats()
    );
    // The replacement fails too while the flag is up, and retries.
    flag.lower();
    assert!(
        eventually(|| pool.admitted() == 2 && pool.idle_pids().len() == 2).await,
        "{:?}, idle {:?}",
        pool.restart_stats(),
        pool.idle_pids()
    );
    assert!(!pool.idle_pids().contains(&killed));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pool.admitted(), 2);
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A replacement waiting to retry after a failed boot retries as soon as
/// the workers are reloaded: the code changed, so the backoff it reached
/// does not hold up the fix. Both workers are gone, so the reload's worker
/// fills one place only.
#[tokio::test(flavor = "multi_thread")]
async fn a_reload_retries_a_failing_replacement_at_once() {
    let flag = Flag::new();
    let pool = start_command(failing_while(&flag), options(2)).await;

    flag.raise();
    for killed in pool.idle_pids() {
        assert!(signal(killed, "KILL"), "worker {killed} killed");
    }
    // Pauses of 0.5, 1, 2 and 4 s between attempts: wait for the last.
    let mut waited = Duration::ZERO;
    while pool
        .retry_after()
        .is_none_or(|after| after < Duration::from_secs(3))
    {
        assert!(
            waited < STEP_TIMEOUT,
            "no long pause: {:?}",
            pool.retry_after()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }

    flag.lower();
    let reloaded = Instant::now();
    pool.reload();
    assert!(
        eventually(|| pool.admitted() == 2 && pool.idle_pids().len() == 2).await,
        "{:?}, idle {:?}",
        pool.restart_stats(),
        pool.idle_pids()
    );
    assert!(
        reloaded.elapsed() < Duration::from_millis(1500),
        "the pool was short for {:?}",
        reloaded.elapsed()
    );
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// When every worker is gone and their replacements fail to boot, the fix
/// and a reload boot both the replacement and the reload's worker, for
/// one place: one of them is stopped, and the pool keeps its size.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_booted_for_a_place_already_taken_is_stopped() {
    let flag = Flag::new();
    let pool = start_command(failing_while(&flag), options(1)).await;

    flag.raise();
    assert_eq!(body_of(&pool, "/quit").await, "bye");
    assert!(
        eventually(|| pool.admitted() == 0 && pool.retry_after().is_some()).await,
        "the worker stayed"
    );

    flag.lower();
    pool.reload();
    assert!(
        eventually(|| pool.idle_pids().len() == 1).await,
        "{:?}",
        pool.restart_stats()
    );
    assert_eq!(body_of(&pool, "/hello").await, "Hello, World!");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pool.admitted(), 1, "{:?}", pool.restart_stats());
    assert_eq!(pool.idle_pids().len(), 1);
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reload_after_shutdown_does_nothing() {
    let pool = start("normal", options(1)).await;
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
    pool.reload();
    assert_eq!(pool.restart_stats().reload_retirements, 0);
    assert_eq!(pool.admitted(), 0);
}
