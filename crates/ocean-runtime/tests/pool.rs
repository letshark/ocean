//! The worker pool with real PHP workers: `tests/fixtures/test-worker.php`,
//! which serves one request at a time and ignores cancels, and
//! `tests/fixtures/async-worker.php`, on `Ocean\Worker\Loop`, which serves
//! several at once. Requests, concurrency, crashes, timeouts and cancels,
//! boot failures, protocol errors, reloads and shutdown. Needs `php` on the
//! PATH with the `ocean` extension, and the Composer autoloader at the
//! repository root.

use std::collections::HashSet;
use std::future::Future;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use ocean_runtime::ipc::frame::{FrameError, Request, Response};
use ocean_runtime::ipc::pool::{
    BootError, Pool, PoolError, PoolOptions, ProtocolError, WorkerCommand,
};
use tokio::task::JoinSet;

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

/// A worker that serves several requests at once.
fn async_worker() -> WorkerCommand {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/async-worker.php");
    WorkerCommand {
        program: "php".into(),
        args: vec![script.into()],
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

/// Whether the process has ended: it is gone, or a zombie whose files the
/// kernel has already closed.
fn ended(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
        Err(_) => true,
    }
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
    // A worker still dying could read a request and take it down with it:
    // such a request is not retried. Once the process has ended, its input
    // is closed and a write to it fails.
    assert!(
        eventually(|| ended(before[0])).await,
        "the worker did not end"
    );

    // A dead worker is skipped, and a request whose frame could not be
    // written to it is retried on another.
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
async fn a_worker_that_answers_then_exits_has_its_answer_delivered() {
    let pool = start("normal", options(1)).await;
    // Its exit can be seen before its answer is read: the answer still
    // counts. A request sent before the exit is seen could reach the
    // worker that quits, and be lost with it: each time, the next request
    // waits for the replacement.
    for restarts in 1..=10 {
        assert_eq!(body_of(&pool, "/quit").await, "bye");
        assert!(
            eventually(|| pool.restart_stats().count == restarts && pool.idle_pids().len() == 1)
                .await,
            "{} restarts of {restarts}",
            pool.restart_stats().count
        );
    }
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_whose_frame_cannot_be_written_is_retried_and_the_worker_replaced() {
    let flag = Flag::new();
    flag.raise();
    let mut command = worker("deaf-if");
    command.args.push(flag.0.clone().into());
    let pool = start_command(command, options(2)).await;
    let deaf = pool.idle_pids();
    flag.lower();

    // Writing to either worker fails: the request never reached PHP, so it
    // is tried again, and its third attempt goes to a replacement. Each
    // deaf worker is killed and replaced.
    assert_eq!(body_of(&pool, "/hello").await, "Hello, World!");
    assert!(
        eventually(|| {
            let pids = pool.idle_pids();
            pids.len() == 2 && !pids.iter().any(|pid| deaf.contains(pid))
        })
        .await,
        "deaf {deaf:?}, idle {:?}",
        pool.idle_pids()
    );
    for pid in &deaf {
        assert!(eventually(|| !alive(*pid)).await, "worker {pid} still runs");
    }
    assert_eq!(pool.restart_stats().count, 2);
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_closes_its_output_is_killed_and_replaced() {
    let pool = start("normal", options(1)).await;
    let before = pool.idle_pids()[0];

    // It still runs, but can no longer answer.
    assert!(
        matches!(send(&pool, "/hang-up").await, Err(PoolError::WorkerExited)),
        "the request fails as the worker is lost"
    );
    assert!(
        eventually(|| !alive(before)).await,
        "worker {before} still runs"
    );
    assert_eq!(body_of(&pool, "/hello").await, "Hello, World!");
    assert_eq!(pool.restart_stats().count, 1);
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

/// A timed-out request is cancelled, not its worker killed (the plan's
/// decision 2): the worker answers `cancelled`, which frees the slot, and
/// keeps serving.
#[tokio::test(flavor = "multi_thread")]
async fn a_timed_out_request_is_cancelled_and_its_worker_kept() {
    let mut options = options(1);
    options.concurrency = NonZeroUsize::MIN;
    options.request_timeout = Duration::from_millis(300);
    let pool = start_command(async_worker(), options).await;
    let pid = pool.idle_pids()[0];

    let started = Instant::now();
    assert!(matches!(
        send(&pool, "/sleep?ms=5000").await,
        Err(PoolError::Timeout)
    ));
    assert!(started.elapsed() < Duration::from_secs(1));

    // With one slot, the next request waits for the cancelled one to free
    // it: the worker answered the cancel at once.
    let freed = Instant::now();
    assert_eq!(body_of(&pool, "/pid").await, pid.to_string());
    assert!(
        freed.elapsed() < Duration::from_secs(1),
        "the slot was freed after {:?}",
        freed.elapsed()
    );
    assert_eq!(pool.restart_stats().count, 0);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A worker that answers a cancel neither with the response nor with
/// `cancelled` within the grace period is killed and replaced, and the
/// other requests in flight on it fail.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_ignores_a_cancel_is_killed_after_the_grace_period() {
    let mut options = options(1);
    options.request_timeout = Duration::from_millis(1000);
    options.cancel_grace = Duration::from_millis(200);
    let pool = start("normal", options).await;
    let old = pool.idle_pids()[0];

    let slow = {
        let pool = Arc::clone(&pool);
        tokio::spawn(async move { send(&pool, "/sleep?ms=5000").await })
    };
    // Sent later than the grace period lasts, so it still waits when the
    // worker is killed, 1.2 s in.
    tokio::time::sleep(Duration::from_millis(700)).await;
    let queued = send(&pool, "/hello").await;

    assert!(matches!(
        within("the slow request", slow).await.expect("joined"),
        Err(PoolError::Timeout)
    ));
    assert!(
        matches!(queued, Err(PoolError::CancelNotAnswered)),
        "{queued:?}"
    );
    assert!(eventually(|| !alive(old)).await, "worker {old} still alive");
    assert_ne!(body_of(&pool, "/pid").await, old.to_string());
    assert_eq!(pool.restart_stats().count, 1);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A worker is sent a request, then dies before reading it. Stopping the
/// worker first makes that order certain. The request is not retried: with
/// several requests on one socket, nothing tells which of them the worker
/// read, so any request whose frame was written may have had effects
/// (ADR-0015 point 7). Linux only: it reads the process state from /proc.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_request_written_to_a_worker_that_dies_is_not_retried() {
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
    let reply = tokio::spawn(async move { send(&sender, "/hello").await });
    // The request took the worker's slot; give it time to land in its
    // socket.
    assert!(eventually(|| pool.idle_pids().is_empty()).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(signal(pid, "KILL"));

    let reply = within("the request", reply).await.expect("no panic");
    assert!(matches!(reply, Err(PoolError::WorkerExited)), "{reply:?}");
    assert_eq!(body_of(&pool, "/hello").await, "Hello, World!");
    assert_eq!(pool.restart_stats().count, 1);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A caller that goes away (a client that disconnected) cancels its
/// request: the worker answers `cancelled` and keeps serving.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_goes_away_cancels_its_request() {
    let mut options = options(1);
    options.concurrency = NonZeroUsize::MIN;
    let pool = start_command(async_worker(), options).await;
    let pid = pool.idle_pids()[0];

    let gone = tokio::time::timeout(Duration::from_millis(50), send(&pool, "/sleep?ms=5000")).await;
    assert!(gone.is_err(), "the request should still be running");

    // With one slot, the next request waits for the cancelled one.
    let freed = Instant::now();
    assert_eq!(body_of(&pool, "/pid").await, pid.to_string());
    assert!(
        freed.elapsed() < Duration::from_secs(1),
        "the slot was freed after {:?}",
        freed.elapsed()
    );
    assert_eq!(pool.restart_stats().count, 0);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A worker that ignores a cancel but answers within the grace period
/// frees the slot with the response, and is kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_response_after_a_cancel_frees_the_slot() {
    let pool = start("normal", options(1)).await;
    let pid = pool.idle_pids()[0];

    let gone = tokio::time::timeout(Duration::from_millis(50), send(&pool, "/sleep?ms=300")).await;
    assert!(gone.is_err(), "the request should still be running");

    // The same worker serves the next request, once the first one is done.
    assert_eq!(body_of(&pool, "/pid").await, pid.to_string());
    assert!(
        eventually(|| pool.idle_pids() == [pid]).await,
        "the worker keeps a slot: idle {:?}",
        pool.idle_pids()
    );
    assert_eq!(pool.restart_stats().count, 0);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// One worker on the extension's timer serves 100 requests at once, in
/// about the time of one.
#[tokio::test(flavor = "multi_thread")]
async fn a_hundred_requests_on_one_worker_take_about_one_requests_time() {
    let pool = start_command(async_worker(), options(1)).await;
    let pid = pool.idle_pids()[0].to_string();

    let started = Instant::now();
    let mut requests = JoinSet::new();
    for _ in 0..100 {
        let pool = Arc::clone(&pool);
        requests.spawn(async move { body_of(&pool, "/sleep?ms=300").await });
    }
    let mut answered = 0;
    while let Some(body) = requests.join_next().await {
        assert_eq!(body.expect("joined"), pid);
        answered += 1;
    }
    assert_eq!(answered, 100);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "100 requests of 300 ms took {:?}; one after another, 30 s",
        started.elapsed()
    );

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A worker takes no more requests than its concurrency: the one over it
/// waits for a slot.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_takes_no_more_requests_than_its_concurrency() {
    let mut options = options(1);
    options.concurrency = NonZeroUsize::new(2).expect("two");
    let pool = start_command(async_worker(), options).await;

    let started = Instant::now();
    let (a, b, c) = tokio::join!(
        body_of(&pool, "/sleep?ms=400"),
        body_of(&pool, "/sleep?ms=400"),
        body_of(&pool, "/sleep?ms=400")
    );
    assert!(a == b && b == c, "one worker answered: {a}, {b}, {c}");
    let took = started.elapsed();
    assert!(
        (Duration::from_millis(780)..Duration::from_millis(1200)).contains(&took),
        "three 400 ms requests with two slots took {took:?}"
    );

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// Each request goes to the worker with the fewest in flight.
#[tokio::test(flavor = "multi_thread")]
async fn each_request_goes_to_the_least_loaded_worker() {
    let pool = start_command(async_worker(), options(2)).await;

    let mut requests = JoinSet::new();
    for _ in 0..6 {
        let pool = Arc::clone(&pool);
        requests.spawn(async move { body_of(&pool, "/sleep?ms=300").await });
    }
    let mut by_worker = std::collections::HashMap::<String, usize>::new();
    while let Some(body) = requests.join_next().await {
        *by_worker.entry(body.expect("joined")).or_default() += 1;
    }
    let mut counts: Vec<usize> = by_worker.into_values().collect();
    counts.sort_unstable();
    assert_eq!(counts, [3, 3]);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A worker that dies fails every request in flight on it; its
/// replacement serves the next.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_dies_fails_every_request_in_flight_on_it() {
    let pool = start_command(async_worker(), options(1)).await;

    let mut requests = JoinSet::new();
    for _ in 0..2 {
        let pool = Arc::clone(&pool);
        requests.spawn(async move { send(&pool, "/sleep?ms=3000").await });
    }
    assert!(eventually(|| pool.idle_pids().is_empty()).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let crashed = send(&pool, "/crash").await;
    assert!(
        matches!(crashed, Err(PoolError::WorkerExited)),
        "{crashed:?}"
    );
    while let Some(reply) = requests.join_next().await {
        let reply = reply.expect("joined");
        assert!(matches!(reply, Err(PoolError::WorkerExited)), "{reply:?}");
    }
    assert!(body_of(&pool, "/pid").await.parse::<u32>().is_ok());
    assert_eq!(pool.restart_stats().count, 1);

    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
}

/// A shutdown lets the requests in flight finish before the workers exit.
#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_lets_the_requests_in_flight_finish() {
    let pool = start_command(async_worker(), options(1)).await;
    let pid = pool.idle_pids()[0];

    let slow = {
        let pool = Arc::clone(&pool);
        tokio::spawn(async move { send(&pool, "/sleep?ms=300").await })
    };
    assert!(eventually(|| pool.idle_pids().is_empty()).await);
    within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;

    let reply = within("the slow request", slow)
        .await
        .expect("joined")
        .expect("answered");
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, pid.to_string());
    assert!(!alive(pid), "worker {pid} still running");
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

/// An answer for a request that is not in flight, `cancelled` for one
/// that was not cancelled, or a second ready frame is a protocol error: the
/// request in flight fails, and the worker is replaced rather than trusted
/// with the next request.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_breaks_the_protocol_is_replaced() {
    for mode in ["wrong-id", "cancelled-unasked", "ready-again"] {
        let pool = start(mode, options(1)).await;
        let before = pool.idle_pids();
        let sent = request("/hello", b"");
        let error = within("the request", pool.handle(&sent))
            .await
            .expect_err("refused");
        let (expected, message) = match mode {
            "wrong-id" => (
                ProtocolError::UnknownResponse(sent.id + 1),
                format!(
                    "worker broke the protocol: it answered request {}, which is not in flight on it",
                    sent.id + 1
                ),
            ),
            "cancelled-unasked" => (
                ProtocolError::UnexpectedCancelled(sent.id),
                format!(
                    "worker broke the protocol: it cancelled request {}, which was not cancelled",
                    sent.id
                ),
            ),
            _ => (
                ProtocolError::UnexpectedReady,
                "worker broke the protocol: it sent a ready frame instead of an answer".to_owned(),
            ),
        };
        assert!(
            matches!(&error, PoolError::Protocol(found) if *found == expected),
            "{mode}: {error:?}"
        );
        assert_eq!(error.to_string(), message, "{mode}");
        within("the replacement", async {
            while pool.idle_pids().is_empty() || pool.idle_pids() == before {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert_eq!(pool.restart_stats().count, 1, "{mode}");
        within("the shutdown", pool.shutdown(Duration::from_secs(2))).await;
    }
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
