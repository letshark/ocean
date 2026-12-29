//! A fixed pool of PHP worker processes; each handles one request at a time
//! (ADR-0015).
//!
//! Every worker talks to the runtime over one Unix socket pair, which is its
//! stdin and its stdout. It joins the pool only after its ready frame, with
//! the runtime's protocol version, so a worker that cannot boot never
//! receives requests.
//!
//! Idle workers wait in a list; a semaphore holds one permit per entry, so a
//! request waits asynchronously until one is free.
//!
//! Every worker has a watcher task that owns its process. When the process
//! ends, for any reason, the watcher drops the worker from the idle list and
//! starts exactly one replacement, unless the pool is shutting down.
//!
//! A request is retried on another worker only when it provably never
//! reached PHP: the write failed, or the worker ended with part of it still
//! unread, which the kernel reports as a connection reset on the socket
//! (Linux). A worker that dies after reading a request fails that request,
//! because it may already have had effects. On macOS, which reports such a
//! socket as a plain end of stream, an unread request fails instead of being
//! retried; macOS is a development platform only (ADR-0017).
//!
//! An exchange with a worker always runs to completion, even when the caller
//! stops waiting (a client disconnects): a worker left with half a frame
//! written or its answer unread could not be reused.
//!
//! A worker's stderr is read line by line and logged as events with target
//! `php` and the worker's pid, so PHP's messages carry the process they came
//! from and stay in the runtime's log format.
//!
//! A reload ([`Pool::reload`]) replaces every worker with a fresh one, which
//! loads the application's PHP anew. It starts one worker beside the
//! others first: the workers started before it are stopped only once it is
//! ready, each when it is idle, never during a request, and their watchers
//! start the replacements. If it does not boot, nothing is stopped: the
//! workers keep serving the code they loaded.
//!
//! The pool keeps its size by counting its ready workers: a replacement is
//! started, and retried, only while the pool has fewer, so the reload's
//! worker, once ready, takes the place of the first worker to end. One
//! that boots when the pool has its workers without it, none of them
//! started before the reload (they were all replaced meanwhile), is
//! stopped.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::future::Future;
use std::num::NonZeroUsize;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};
use std::{error, fmt, io};

use bytes::Bytes;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::process::{Child, ChildStderr, Command};
use tokio::runtime::Handle;
use tokio::sync::{Notify, Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{error, info, warn};

use super::frame::{self, FrameError, Request, Response, WorkerMessage};

/// Default for [`PoolOptions::request_timeout`].
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Default for [`PoolOptions::boot_timeout`].
pub const DEFAULT_BOOT_TIMEOUT: Duration = Duration::from_secs(10);

/// First pause between attempts to replace a worker that cannot be
/// started; it doubles after each failed attempt, up to
/// [`MAX_RESPAWN_BACKOFF`], so a broken worker script costs neither a crash
/// loop nor a flood of log lines.
const RESPAWN_BACKOFF: Duration = Duration::from_millis(500);

/// Longest pause between attempts to replace a worker.
const MAX_RESPAWN_BACKOFF: Duration = Duration::from_secs(30);

/// How often a request waiting for a worker checks whether workers still
/// boot at all.
const BOOT_CHECK: Duration = Duration::from_millis(250);

/// While requests are refused for want of a worker, at most one log line
/// per this interval says so, with the count since the last one.
const REFUSED_LOG_EVERY: Duration = Duration::from_secs(30);

/// What the pool knows while replacements fail to boot.
#[derive(Debug, Default)]
struct Outage {
    /// When the next attempt to boot a replacement is due.
    next_attempt: Option<Instant>,
    /// Requests refused since the last log line about them.
    refused: u64,
    /// When that line was written.
    logged_at: Option<Instant>,
}

/// Attempts for a request whose worker was found dead before it read it.
const MAX_ATTEMPTS: usize = 3;

/// Read buffer for a worker's output: most responses arrive in one read.
const READ_BUFFER: usize = 64 * 1024;

/// Longest piece of a worker's stderr logged as one event; a longer line is
/// split, so a worker cannot make the runtime buffer without bound.
const MAX_STDERR_LINE: u64 = 16 * 1024;

/// How `Ocean\Worker\Loop` starts the lines it writes to stderr.
const LOOP_PREFIX: &str = "ocean-worker: ";

/// How PHP starts the messages of the errors that end a script.
const FATAL_PREFIXES: [&str; 2] = ["Fatal error: ", "Parse error: "];

/// How long a worker's last stderr lines may take to arrive after it ended.
/// A process it started that keeps stderr open must not hold the pool up.
const STDERR_GRACE: Duration = Duration::from_millis(500);

type BoxFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// How to start a worker process: a program (the PHP CLI) and its
/// arguments (the worker script first).
#[derive(Debug, Clone)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

#[derive(Debug, Clone)]
pub struct PoolOptions {
    pub size: NonZeroUsize,
    /// The artifact build the runtime serves. A worker that announces
    /// another build in its ready frame is refused (ADR-0015).
    pub build: Bytes,
    /// The version of the `ocean` extension a worker must run on: the
    /// runtime's own, by default. A worker that announces another in its
    /// ready frame is refused (ADR-0015 version 3, ADR-0021).
    pub extension: Bytes,
    /// Longest a worker may take for one request before it is killed and
    /// replaced.
    pub request_timeout: Duration,
    /// Longest a new worker may take to send its ready frame.
    pub boot_timeout: Duration,
    /// Resident memory a worker may reach. A worker above it after a request
    /// is stopped and replaced; the request it answered succeeds. Measured
    /// with RSS, not PHP's `memory_get_usage()`, which misses memory that
    /// extensions allocate outside PHP's allocator. Linux only:
    /// elsewhere the limit is not checked.
    pub max_rss: Option<u64>,
}

impl PoolOptions {
    #[must_use]
    pub fn new(size: NonZeroUsize, build: Bytes) -> Self {
        Self {
            size,
            build,
            extension: Bytes::from_static(env!("CARGO_PKG_VERSION").as_bytes()),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            boot_timeout: DEFAULT_BOOT_TIMEOUT,
            max_rss: None,
        }
    }
}

/// What to do about [`BootError::OtherExtension`], for the log.
pub const EXTENSION_HINT: &str = "the PHP that runs the workers loads another ocean extension than this runtime's version: install the ocean extension of this runtime's version";

/// Default for the stop timeout of [`Pool::shutdown`] and of workers stopped
/// for their memory: how long a worker gets to exit after the stop frame.
pub const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// The resident memory of process `pid` in bytes, from `/proc` (Linux), or
/// `None` if it cannot be read.
#[cfg(target_os = "linux")]
fn rss_bytes(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kib: u64 = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .trim()
        .strip_suffix("kB")?
        .trim()
        .parse()
        .ok()?;
    kib.checked_mul(1024)
}

/// The memory limit is not checked outside Linux.
#[cfg(not(target_os = "linux"))]
fn rss_bytes(_pid: u32) -> Option<u64> {
    None
}

/// Worker restarts since the pool started, for diagnostics and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RestartStats {
    pub count: u64,
    /// From the old worker's end to the replacement's ready frame.
    pub last: Option<Duration>,
    /// Workers stopped because they were above [`PoolOptions::max_rss`].
    pub memory_retirements: u64,
    /// Workers stopped because a reload asked for fresh ones.
    pub reload_retirements: u64,
    /// Reloads whose worker did not boot: the others were kept.
    pub reload_failures: u64,
}

/// How many workers the pool has, for it to keep its size.
#[derive(Debug, Default)]
struct Staff {
    /// Workers that sent their ready frame and have not ended, by the
    /// generation they were started under.
    admitted: BTreeMap<u64, usize>,
}

impl Staff {
    fn admitted(&self) -> usize {
        self.admitted.values().sum()
    }

    /// Workers started under `generation` or a later one.
    fn admitted_since(&self, generation: u64) -> usize {
        self.admitted
            .range(generation..)
            .map(|(_, count)| count)
            .sum()
    }

    /// A worker being started sent its ready frame.
    fn admit(&mut self, generation: u64) {
        *self.admitted.entry(generation).or_default() += 1;
    }

    /// An admitted worker ended.
    fn leave(&mut self, generation: u64) {
        if let Some(count) = self.admitted.get_mut(&generation) {
            *count -= 1;
            if *count == 0 {
                self.admitted.remove(&generation);
            }
        }
    }
}

/// Why a new worker did not join the pool.
#[derive(Debug)]
pub enum BootError {
    /// The process ended before its ready frame.
    Exited,
    /// No ready frame within the boot timeout.
    NotReady(Duration),
    /// Its first frame does not decode, or announces another protocol
    /// version.
    Frame(FrameError),
    /// Its first frame answers a request (a response or `cancelled`), not
    /// the ready frame.
    UnexpectedResponse,
    /// It runs on another version of the `ocean` extension than the
    /// runtime's; `found` is empty when it has none.
    OtherExtension { expected: Bytes, found: Bytes },
    /// It loaded another artifact build than the one the runtime serves.
    OtherBuild { expected: Bytes, found: Bytes },
    /// Reading its first frame failed.
    Io(io::Error),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exited => f.write_str("it exited before reporting ready"),
            Self::NotReady(after) => write!(f, "it was not ready within {after:?}"),
            Self::Frame(error) => write!(f, "its ready frame is invalid: {error}"),
            Self::UnexpectedResponse => f.write_str("it answered a request before reporting ready"),
            Self::OtherExtension { expected, found } if found.is_empty() => write!(
                f,
                "it runs without the ocean extension, which the runtime needs at version {}",
                String::from_utf8_lossy(expected)
            ),
            Self::OtherExtension { expected, found } => write!(
                f,
                "it runs on the ocean extension {}, the runtime needs version {}",
                String::from_utf8_lossy(found),
                String::from_utf8_lossy(expected)
            ),
            Self::OtherBuild { expected, found } => write!(
                f,
                "it loaded build {}, the runtime serves build {}",
                String::from_utf8_lossy(found),
                String::from_utf8_lossy(expected)
            ),
            Self::Io(error) => write!(f, "reading its ready frame failed: {error}"),
        }
    }
}

#[derive(Debug)]
pub enum PoolError {
    /// A worker process could not be started.
    Spawn(io::Error),
    /// A worker started but did not join the pool.
    Boot(BootError),
    /// Reading from or writing to the worker failed.
    Io(io::Error),
    /// The worker closed its output instead of answering.
    WorkerExited,
    /// The request does not fit a frame, or the worker's answer does not
    /// decode.
    Frame(FrameError),
    /// The worker sent a second ready frame instead of an answer.
    UnexpectedReady,
    /// The worker sent `cancelled` for a request. The pool sends no
    /// `cancel` yet, so no `cancelled` is expected.
    UnexpectedCancelled(u64),
    /// The worker answered another request than the one it was sent.
    OtherRequest { expected: u64, found: u64 },
    /// The worker did not answer within the request timeout.
    Timeout,
    /// No worker became free within the request timeout, or none is left
    /// and replacements fail to boot.
    NoWorker,
    /// The pool is shutting down.
    Closed,
}

impl fmt::Display for PoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(error) => write!(f, "cannot start a PHP worker: {error}"),
            Self::Boot(error) => write!(f, "PHP worker did not boot: {error}"),
            Self::Io(error) => write!(f, "worker I/O failed: {error}"),
            Self::WorkerExited => f.write_str("worker exited without answering"),
            Self::Frame(error) => write!(f, "invalid frame: {error}"),
            Self::UnexpectedReady => f.write_str("worker sent a ready frame instead of an answer"),
            Self::UnexpectedCancelled(id) => {
                write!(f, "worker cancelled request {id}, which was not cancelled")
            }
            Self::OtherRequest { expected, found } => {
                write!(f, "worker answered request {found} instead of {expected}")
            }
            Self::Timeout => f.write_str("worker did not answer within the request timeout"),
            Self::NoWorker => f.write_str("no PHP worker is ready"),
            Self::Closed => f.write_str("worker pool is shutting down"),
        }
    }
}

impl error::Error for PoolError {}

struct Worker {
    pid: u32,
    /// The pool's generation when it was started: one below the pool's
    /// once a reload asked for fresh workers.
    generation: u64,
    /// Dropping it shuts the socket down for writing: the worker reads end
    /// of stream.
    input: OwnedWriteHalf,
    output: BufReader<OwnedReadHalf>,
    /// Shared with the watcher.
    state: Arc<WorkerState>,
    /// Completes when the watcher has seen the process end.
    exited: oneshot::Receiver<()>,
    /// Dropping it makes the watcher kill the process.
    kill: oneshot::Sender<()>,
}

impl Worker {
    /// Starts a worker on a new socket pair and waits for its ready frame.
    async fn spawn(pool: &Arc<Pool>) -> Result<Self, PoolError> {
        // Both ends are close-on-exec, so no other worker inherits them.
        // Read before the process starts: a reload after this point finds
        // the worker out of date, since it may have loaded the old code.
        let generation = pool.generation.load(Ordering::Acquire);
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().map_err(PoolError::Spawn)?;
        let theirs_out = theirs.try_clone().map_err(PoolError::Spawn)?;
        let mut command = Command::new(&pool.command.program);
        command
            .args(&pool.command.args)
            .stdin(OwnedFd::from(theirs))
            .stdout(OwnedFd::from(theirs_out))
            // Logged by forward_stderr.
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(PoolError::Spawn)?;
        // Closes our copies of the worker's end, so the worker exiting reads
        // as end of stream.
        drop(command);
        let Some(pid) = child.id() else {
            return Err(PoolError::Boot(BootError::Exited));
        };
        let stderr = child
            .stderr
            .take()
            .map(|stderr| tokio::spawn(forward_stderr(pid, stderr)));

        ours.set_nonblocking(true).map_err(PoolError::Spawn)?;
        let (read, input) = tokio::net::UnixStream::from_std(ours)
            .map_err(PoolError::Spawn)?
            .into_split();
        let mut output = BufReader::with_capacity(READ_BUFFER, read);

        let boot_timeout = pool.options.boot_timeout;
        let ready = match tokio::time::timeout(boot_timeout, frame::read_frame(&mut output)).await {
            Ok(Ok(Some(payload))) => match WorkerMessage::decode(payload) {
                // The extension first: a worker of another Ocean version
                // is refused for that, whatever build it loaded.
                Ok(WorkerMessage::Ready { extension, .. })
                    if extension != pool.options.extension =>
                {
                    Err(BootError::OtherExtension {
                        expected: pool.options.extension.clone(),
                        found: extension,
                    })
                }
                Ok(WorkerMessage::Ready { build, .. }) if build == pool.options.build => Ok(()),
                Ok(WorkerMessage::Ready { build, .. }) => Err(BootError::OtherBuild {
                    expected: pool.options.build.clone(),
                    found: build,
                }),
                Ok(WorkerMessage::Response(_) | WorkerMessage::Cancelled { .. }) => {
                    Err(BootError::UnexpectedResponse)
                }
                Err(error) => Err(BootError::Frame(error)),
            },
            Ok(Ok(None)) => Err(BootError::Exited),
            Ok(Err(error)) => Err(BootError::Io(error)),
            Err(_) => Err(BootError::NotReady(boot_timeout)),
        };
        if let Err(error) = ready {
            // A worker that closed its output is exiting: its status says
            // how. One still running is not waited for.
            let status = if matches!(error, BootError::Exited) {
                tokio::time::timeout(STDERR_GRACE, child.wait())
                    .await
                    .ok()
                    .and_then(Result::ok)
            } else {
                None
            };
            // kill_on_drop ends a process still running.
            drop(child);
            // What it wrote to stderr is usually why it did not boot: it
            // comes first.
            finish_stderr(stderr).await;
            if let Some(status) = status {
                warn!(worker = pid, %status, %error, "worker did not boot");
            } else {
                warn!(worker = pid, %error, "worker did not boot");
            }
            return Err(PoolError::Boot(error));
        }
        info!(worker = pid, "worker started");

        let state = Arc::new(WorkerState::default());
        let (kill, killed) = oneshot::channel();
        let (exit_sender, exited) = oneshot::channel();
        pool.lock_staff().admit(generation);
        tokio::spawn(watch(
            Arc::downgrade(pool),
            child,
            pid,
            generation,
            stderr,
            Arc::clone(&state),
            killed,
            exit_sender,
        ));
        Ok(Self {
            pid,
            generation,
            input,
            output,
            state,
            exited,
            kill,
        })
    }

    fn is_dead(&self) -> bool {
        self.state.dead.load(Ordering::Acquire)
    }

    async fn send(&mut self, frame_bytes: &[u8]) -> io::Result<()> {
        frame::write_frame(&mut self.input, frame_bytes).await
    }

    /// The worker's answer to request `id`.
    async fn receive(&mut self, id: u64) -> Result<Response, PoolError> {
        let payload = frame::read_frame(&mut self.output)
            .await
            .map_err(PoolError::Io)?
            .ok_or(PoolError::WorkerExited)?;
        match WorkerMessage::decode(payload).map_err(PoolError::Frame)? {
            WorkerMessage::Response(response) if response.id == id => Ok(response),
            WorkerMessage::Response(response) => Err(PoolError::OtherRequest {
                expected: id,
                found: response.id,
            }),
            WorkerMessage::Ready { .. } => Err(PoolError::UnexpectedReady),
            WorkerMessage::Cancelled { id } => Err(PoolError::UnexpectedCancelled(id)),
        }
    }

    /// Sends the stop frame and closes the worker's input, then waits for
    /// the process; has it killed if it does not exit within `timeout`.
    /// Returns once the process is gone.
    async fn stop(self, timeout: Duration) {
        let Self {
            mut input,
            mut exited,
            kill,
            state,
            ..
        } = self;
        state.asked_to_stop.store(true, Ordering::Release);
        // A worker that already died makes the write fail; it is still
        // waited for below.
        let _ = tokio::time::timeout(
            timeout,
            frame::write_frame(&mut input, &frame::stop_frame()),
        )
        .await;
        drop(input);
        if tokio::time::timeout(timeout, &mut exited).await.is_err() {
            drop(kill);
            let _ = exited.await;
        }
    }
}

/// Whether a failed read shows that the worker ended with part of the
/// request still unread, so its handler cannot have run.
fn left_request_unread(error: &PoolError) -> bool {
    matches!(error, PoolError::Io(error) if error.kind() == io::ErrorKind::ConnectionReset)
}

/// Logs each line of a worker's stderr: as an error when it is one (see
/// [`is_error_line`]); as a warning otherwise, since a worker that behaves
/// writes nothing there.
async fn forward_stderr(pid: u32, stderr: ChildStderr) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader)
            .take(MAX_STDERR_LINE)
            .read_until(b'\n', &mut line)
            .await
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end();
        if text.is_empty() {
            continue;
        }
        if is_error_line(text) {
            error!(target: "php", worker = pid, "{text}");
        } else {
            warn!(target: "php", worker = pid, "{text}");
        }
    }
}

/// Whether a line from a worker's stderr is an error: one the loop marked
/// with [`LOOP_PREFIX`], or one of PHP's fatal errors, which end the
/// worker. PHP writes those as `PHP Fatal error:` when it logs to stderr
/// and as `Fatal error:` when it displays them.
fn is_error_line(text: &str) -> bool {
    text.starts_with(LOOP_PREFIX)
        || FATAL_PREFIXES.iter().any(|prefix| {
            text.starts_with(prefix)
                || text
                    .strip_prefix("PHP ")
                    .is_some_and(|rest| rest.starts_with(prefix))
        })
}

/// Waits for a worker's stderr to be logged to its end, up to
/// [`STDERR_GRACE`].
async fn finish_stderr(stderr: Option<JoinHandle<()>>) {
    if let Some(stderr) = stderr {
        let _ = tokio::time::timeout(STDERR_GRACE, stderr).await;
    }
}

/// Logs how a worker ended, unless it exited with 0 after the runtime
/// asked it to stop (`stopping`). Otherwise a clean exit is still news: the
/// worker left on its own and is replaced.
fn log_end(pid: u32, status: io::Result<std::process::ExitStatus>, stopping: bool) {
    match status {
        Ok(status) if status.success() && stopping => {}
        Ok(status) => warn!(worker = pid, %status, "worker ended"),
        Err(error) => error!(worker = pid, %error, "waiting for the worker failed"),
    }
}

/// What a worker and its watcher both know.
#[derive(Default)]
struct WorkerState {
    /// Set by the watcher once the process has ended.
    dead: AtomicBool,
    /// Set when the runtime sends the stop frame, so the watcher knows the
    /// exit was asked for.
    asked_to_stop: AtomicBool,
    /// Set, with the pool's staff locked, when the worker no longer counts
    /// among the pool's: by its watcher once it ended, or by the pool when
    /// it stops it as one worker too many.
    counted_out: AtomicBool,
}

/// Owns a worker process until it ends, then replaces it, unless the pool
/// has its workers without it.
#[expect(
    clippy::too_many_arguments,
    reason = "what a worker's spawn hands its watcher, each piece once"
)]
async fn watch(
    pool: Weak<Pool>,
    mut child: Child,
    pid: u32,
    generation: u64,
    stderr: Option<JoinHandle<()>>,
    state: Arc<WorkerState>,
    killed: oneshot::Receiver<()>,
    exited: oneshot::Sender<()>,
) {
    // How it ended; `None` if it was killed.
    let ended = tokio::select! {
        status = child.wait() => {
            state.dead.store(true, Ordering::Release);
            Some(status)
        }
        // The Worker was dropped (failed request, timeout, stop timeout).
        _ = killed => {
            state.dead.store(true, Ordering::Release);
            // A worker that failed a request may have ended already.
            if let Ok(Some(status)) = child.try_wait() {
                Some(Ok(status))
            } else {
                // kill() also reaps the process.
                let _ = child.kill().await;
                None
            }
        }
    };
    let lost_at = Instant::now();
    // Its last stderr lines come before the news that it ended.
    finish_stderr(stderr).await;
    let pool = pool.upgrade();
    if let Some(status) = ended {
        // Stopped by the runtime: for the memory limit, or because the
        // pool shuts down.
        let stopping = state.asked_to_stop.load(Ordering::Acquire)
            || pool.as_ref().is_none_or(|pool| pool.available.is_closed());
        log_end(pid, status, stopping);
    } else {
        warn!(worker = pid, "worker killed");
    }

    if let Some(pool) = pool {
        let replace = pool.leave(generation, &state);
        pool.forget_idle(pid);
        let _ = exited.send(());
        if replace {
            pool.replace(pid, lost_at).await;
        }
    } else {
        let _ = exited.send(());
    }
}

pub struct Pool {
    command: WorkerCommand,
    options: PoolOptions,
    idle: Mutex<Vec<Worker>>,
    available: Semaphore,
    staff: Mutex<Staff>,
    restarts: Mutex<RestartStats>,
    /// Set while replacements fail to boot; cleared when one succeeds.
    boot_failing: AtomicBool,
    outage: Mutex<Outage>,
    /// Raised by each reload: what a worker started now is started under.
    generation: AtomicU64,
    /// The latest generation a worker of which is ready: a worker started
    /// under a lower one is stopped when idle. Changed only with the idle
    /// list locked.
    serving: AtomicU64,
    /// Notified by each reload, so a replacement waiting to retry boots at
    /// once, on the new code.
    reloaded: Notify,
}

impl Pool {
    /// Starts the workers and waits until all of them are ready. Must run
    /// inside the tokio runtime.
    ///
    /// # Errors
    ///
    /// [`PoolError::Spawn`] or [`PoolError::Boot`] if a worker cannot be
    /// started; the workers already started are stopped.
    pub async fn start(
        command: WorkerCommand,
        options: PoolOptions,
    ) -> Result<Arc<Self>, PoolError> {
        let size = options.size.get();
        let boot_timeout = options.boot_timeout;
        let pool = Arc::new(Self {
            command,
            options,
            idle: Mutex::new(Vec::with_capacity(size)),
            available: Semaphore::new(0),
            staff: Mutex::new(Staff::default()),
            restarts: Mutex::new(RestartStats::default()),
            boot_failing: AtomicBool::new(false),
            outage: Mutex::new(Outage::default()),
            generation: AtomicU64::new(0),
            serving: AtomicU64::new(0),
            reloaded: Notify::new(),
        });

        let mut boots = JoinSet::new();
        for _ in 0..size {
            let pool = Arc::clone(&pool);
            boots.spawn(async move { Worker::spawn(&pool).await });
        }
        let mut failure = None;
        while let Some(booted) = boots.join_next().await {
            match booted {
                Ok(Ok(worker)) => pool.put_idle(worker),
                Ok(Err(error)) => failure = failure.or(Some(error)),
                Err(error) => failure = failure.or(Some(PoolError::Spawn(io::Error::other(error)))),
            }
        }
        if let Some(error) = failure {
            pool.shutdown(boot_timeout).await;
            return Err(error);
        }
        Ok(pool)
    }

    /// Sends `request` to an idle worker and returns its response.
    ///
    /// Cancellation safe: if the caller is dropped mid-request (for example
    /// the client disconnects), the exchange finishes in the background and
    /// the worker returns to the pool.
    ///
    /// # Errors
    ///
    /// [`PoolError::Closed`] once shutdown started, [`PoolError::Frame`] for
    /// a request too large for a frame; any other variant means the worker
    /// failed (it is replaced) or every attempt hit a dead one.
    pub async fn handle(self: &Arc<Self>, request: &Request) -> Result<Response, PoolError> {
        let frame_bytes = request.to_frame().map_err(PoolError::Frame)?;
        let mut attempt = 1;
        loop {
            let worker = self.take_live().await?;
            let exchange = exchange(Arc::clone(self), worker, frame_bytes.clone(), request.id);
            match CompleteOnDrop::new(exchange).await {
                Attempt::Done(result) => return result,
                // The request never reached PHP: try another worker.
                Attempt::NotDelivered(error) => {
                    if attempt == MAX_ATTEMPTS {
                        return Err(PoolError::Io(error));
                    }
                    attempt += 1;
                }
            }
        }
    }

    /// Stops accepting requests and stops every idle worker, all at once,
    /// each with the stop frame and `timeout` to exit before it is killed.
    /// Requests still running finish first; their workers are stopped when
    /// they return.
    pub async fn shutdown(&self, timeout: Duration) {
        self.available.close();
        let workers = std::mem::take(&mut *self.lock_idle());
        let mut stops = JoinSet::new();
        for worker in workers {
            stops.spawn(worker.stop(timeout));
        }
        while stops.join_next().await.is_some() {}
    }

    /// Workers that sent their ready frame and have not ended, busy or idle.
    #[must_use]
    pub fn admitted(&self) -> usize {
        self.lock_staff().admitted()
    }

    /// Process ids of the idle, live workers, for diagnostics and tests.
    #[must_use]
    pub fn idle_pids(&self) -> Vec<u32> {
        self.lock_idle()
            .iter()
            .filter(|worker| !worker.is_dead())
            .map(|worker| worker.pid)
            .collect()
    }

    #[must_use]
    pub fn restart_stats(&self) -> RestartStats {
        *self.restarts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes an idle worker whose process is still running.
    ///
    /// Waits at most the request timeout. When no worker is left and
    /// replacements fail to boot, it gives up at once: waiting would only
    /// hold the client until the timeout.
    async fn take_live(&self) -> Result<Worker, PoolError> {
        let deadline = Instant::now() + self.options.request_timeout;
        loop {
            if self.admitted() == 0 && self.boot_failing.load(Ordering::Acquire) {
                return Err(PoolError::NoWorker);
            }
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .min(BOOT_CHECK);
            let permit = match tokio::time::timeout(wait, self.available.acquire()).await {
                Ok(permit) => permit.map_err(|_| PoolError::Closed)?,
                Err(_) if Instant::now() >= deadline => return Err(PoolError::NoWorker),
                Err(_) => continue,
            };
            permit.forget();
            // The entry may have been removed by a watcher after the permit
            // was granted; the permit is then spent and we wait again.
            let Some(worker) = self.lock_idle().pop() else {
                continue;
            };
            if !worker.is_dead() {
                return Ok(worker);
            }
            // Dead: its watcher is already starting a replacement.
        }
    }

    /// Parks `worker` in the idle list, or stops it: when the pool shuts
    /// down, or when a worker of a later generation is ready (its watcher
    /// then starts a fresh one). The first worker of a generation to be
    /// parked shows that the code it loaded boots: the idle workers of
    /// earlier ones are stopped then.
    fn put_idle(&self, worker: Worker) {
        if self.available.is_closed() {
            // Shutting down: stop the worker instead of parking it.
            tokio::spawn(worker.stop(DEFAULT_STOP_TIMEOUT));
            return;
        }
        let mut idle = self.lock_idle();
        let serving = self.serving.fetch_max(worker.generation, Ordering::AcqRel);
        if worker.generation < serving {
            drop(idle);
            self.retire_for_reload(worker);
            return;
        }
        let stale = if worker.generation > serving {
            let (stale, kept): (Vec<Worker>, Vec<Worker>) = std::mem::take(&mut *idle)
                .into_iter()
                .partition(|parked| parked.generation < worker.generation);
            *idle = kept;
            stale
        } else {
            Vec::new()
        };
        idle.push(worker);
        drop(idle);
        for _ in &stale {
            // One permit per entry, as in forget_idle: a taker holding one
            // finds the list short and waits again.
            if let Ok(permit) = self.available.try_acquire() {
                permit.forget();
            }
        }
        self.available.add_permits(1);
        for worker in stale {
            self.retire_for_reload(worker);
        }
    }

    /// Parks a worker that just booted, unless the pool has its workers
    /// without it and none of them is to be stopped for a reload: a
    /// reload's worker and a replacement booted for one place. Then it is
    /// stopped, and its watcher does not replace it.
    fn settle(&self, worker: Worker) {
        let serving = self.serving.load(Ordering::Acquire).max(worker.generation);
        let mut staff = self.lock_staff();
        // Counted out here, under the lock, so of two workers booted for
        // one place only one is stopped.
        if worker.generation == serving
            && staff.admitted_since(serving) > self.options.size.get()
            && !worker.state.counted_out.swap(true, Ordering::AcqRel)
        {
            staff.leave(worker.generation);
            drop(staff);
            info!(
                worker = worker.pid,
                "worker not needed: the pool has its workers"
            );
            tokio::spawn(worker.stop(DEFAULT_STOP_TIMEOUT));
            return;
        }
        drop(staff);
        self.put_idle(worker);
    }

    /// Has every worker replaced by a fresh one, which loads the
    /// application's PHP anew. One is started beside the others first; once
    /// it is ready, the others are stopped with the stop frame and replaced
    /// by their watchers: the idle ones at once, a busy one once it has
    /// answered its request, one still booting once it is ready. If it does
    /// not boot, the others are kept, and it is logged. A replacement
    /// waiting to retry after a failed boot retries at once. Nothing
    /// happens once shutdown started.
    pub fn reload(self: &Arc<Self>) {
        if self.available.is_closed() {
            return;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.reloaded.notify_waiters();
        tokio::spawn(Arc::clone(self).boot_reloaded());
    }

    /// Starts the worker of a reload: the first on the code as it is now.
    async fn boot_reloaded(self: Arc<Self>) {
        match Worker::spawn(&self).await {
            Ok(worker) => {
                info!(worker = worker.pid, "the reloaded code booted");
                self.boot_failing.store(false, Ordering::Release);
                self.settle(worker);
            }
            Err(error) => {
                {
                    let mut stats = self.restarts.lock().unwrap_or_else(PoisonError::into_inner);
                    stats.reload_failures += 1;
                }
                error!(
                    %error,
                    "the reloaded code did not boot: the workers keep serving the code they loaded"
                );
            }
        }
    }

    /// Counts out a worker that ended, started under `generation`, unless
    /// the pool already did when it stopped it as one too many. Returns
    /// whether to look for a replacement: not for that worker, nor once
    /// shutdown started.
    fn leave(&self, generation: u64, state: &WorkerState) -> bool {
        let mut staff = self.lock_staff();
        if state.counted_out.swap(true, Ordering::AcqRel) {
            return false;
        }
        staff.leave(generation);
        !self.available.is_closed()
    }

    /// Whether a replacement is still wanted: the pool is open and has
    /// fewer ready workers than its size. A reload's worker that became
    /// ready may have taken the place.
    fn still_short(&self) -> bool {
        !self.available.is_closed() && self.lock_staff().admitted() < self.options.size.get()
    }

    fn retire_for_reload(&self, worker: Worker) {
        info!(worker = worker.pid, "worker stopped for the reload");
        {
            let mut stats = self.restarts.lock().unwrap_or_else(PoisonError::into_inner);
            stats.reload_retirements += 1;
        }
        tokio::spawn(worker.stop(DEFAULT_STOP_TIMEOUT));
    }

    /// Returns a worker that just answered to the idle list, unless it is
    /// above the memory limit: then it is stopped, and its watcher starts a
    /// replacement.
    fn return_or_retire(&self, worker: Worker) {
        if let Some(limit) = self.options.max_rss
            && let Some(rss) = rss_bytes(worker.pid)
            && rss > limit
        {
            warn!(
                worker = worker.pid,
                rss_mib = rss / (1024 * 1024),
                limit_mib = limit / (1024 * 1024),
                "worker above the memory limit; replacing it"
            );
            {
                let mut stats = self.restarts.lock().unwrap_or_else(PoisonError::into_inner);
                stats.memory_retirements += 1;
            }
            tokio::spawn(worker.stop(DEFAULT_STOP_TIMEOUT));
            return;
        }
        self.put_idle(worker);
    }

    /// Removes a dead worker from the idle list, so its socket is closed now
    /// rather than whenever a request would reach it.
    fn forget_idle(&self, pid: u32) {
        let mut idle = self.lock_idle();
        if let Some(position) = idle.iter().position(|worker| worker.pid == pid) {
            idle.swap_remove(position);
            // Keep one permit per entry. If every permit is already taken,
            // one taker finds the list short and waits again instead.
            if let Ok(permit) = self.available.try_acquire() {
                permit.forget();
            }
        }
    }

    /// Starts a replacement for worker `pid`, retrying with a backoff until
    /// it is ready, the pool has its workers without it (a reload's worker
    /// took the place), or the pool shuts down. A reload ends the wait
    /// between two attempts and resets the backoff: the code changed.
    ///
    /// Boxed with an explicit `Send` type: `replace` starts a worker whose
    /// watcher calls `replace` again, and the compiler cannot infer `Send`
    /// through that recursive future type.
    fn replace(self: Arc<Self>, pid: u32, lost_at: Instant) -> BoxFuture {
        Box::pin(async move {
            let mut backoff = RESPAWN_BACKOFF;
            loop {
                if !self.still_short() {
                    if !self.available.is_closed() {
                        info!(
                            worker = pid,
                            "worker not replaced: the pool has its workers"
                        );
                    }
                    return;
                }
                // Listening from before the attempt: a reload during it may
                // have come after the worker loaded the code.
                let mut reloaded = std::pin::pin!(self.reloaded.notified());
                reloaded.as_mut().enable();
                match Worker::spawn(&self).await {
                    Ok(worker) => {
                        self.boot_failing.store(false, Ordering::Release);
                        let unreported = std::mem::take(&mut *self.lock_outage()).refused;
                        if unreported > 0 {
                            // The refusals since the last line, so the log
                            // accounts for every one of them.
                            warn!(
                                refused = unreported,
                                "requests answered 503 while no PHP worker was ready"
                            );
                        }
                        let took = lost_at.elapsed();
                        info!(
                            worker = pid,
                            replacement = worker.pid,
                            took = ?took,
                            "worker replaced"
                        );
                        {
                            let mut stats =
                                self.restarts.lock().unwrap_or_else(PoisonError::into_inner);
                            stats.count += 1;
                            stats.last = Some(took);
                        }
                        self.settle(worker);
                        return;
                    }
                    Err(error) => {
                        self.boot_failing.store(true, Ordering::Release);
                        if let PoolError::Boot(BootError::OtherBuild { .. }) = error {
                            error!(
                                worker = pid,
                                %error,
                                retry_in = ?backoff,
                                hint = "the artifact changed under the running runtime: restart it to serve the new build",
                                "cannot replace the worker"
                            );
                        } else if let PoolError::Boot(BootError::OtherExtension { .. }) = error {
                            error!(
                                worker = pid,
                                %error,
                                retry_in = ?backoff,
                                hint = EXTENSION_HINT,
                                "cannot replace the worker"
                            );
                        } else {
                            error!(worker = pid, %error, retry_in = ?backoff, "cannot replace the worker");
                        }
                        self.lock_outage().next_attempt = Some(Instant::now() + backoff);
                        tokio::select! {
                            () = tokio::time::sleep(backoff) => {
                                backoff = (backoff * 2).min(MAX_RESPAWN_BACKOFF);
                            }
                            () = reloaded.as_mut() => {
                                info!(worker = pid, "retrying at once: the workers were reloaded");
                                backoff = RESPAWN_BACKOFF;
                            }
                        }
                    }
                }
            }
        })
    }

    /// While replacements fail to boot, how long until the next attempt:
    /// what a refused client is told to wait (`Retry-After`).
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        if !self.boot_failing.load(Ordering::Acquire) {
            return None;
        }
        let next = self.lock_outage().next_attempt?;
        Some(next.saturating_duration_since(Instant::now()))
    }

    /// Counts a request refused for want of a worker. Returns the count to
    /// log when a line is due: for the first refusal, then at most once per
    /// [`REFUSED_LOG_EVERY`], so an outage under traffic does not write a
    /// line per request.
    #[must_use]
    pub fn note_refused(&self) -> Option<u64> {
        let mut outage = self.lock_outage();
        outage.refused += 1;
        let due = outage
            .logged_at
            .is_none_or(|at| at.elapsed() >= REFUSED_LOG_EVERY);
        if !due {
            return None;
        }
        outage.logged_at = Some(Instant::now());
        Some(std::mem::take(&mut outage.refused))
    }

    fn lock_outage(&self) -> MutexGuard<'_, Outage> {
        self.outage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_idle(&self) -> MutexGuard<'_, Vec<Worker>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_staff(&self) -> MutexGuard<'_, Staff> {
        self.staff.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Outcome of one request on one worker.
enum Attempt {
    /// The request never reached PHP.
    NotDelivered(io::Error),
    Done(Result<Response, PoolError>),
}

/// Sends `frame_bytes` to `worker` and waits for its answer, then returns
/// the worker to the pool, or drops it (it is killed and replaced) if it
/// failed. Owns everything it uses, so it can finish in the background.
async fn exchange(pool: Arc<Pool>, mut worker: Worker, frame_bytes: Bytes, id: u64) -> Attempt {
    if let Err(error) = worker.send(&frame_bytes).await {
        return Attempt::NotDelivered(error);
    }
    match tokio::time::timeout(pool.options.request_timeout, worker.receive(id)).await {
        Ok(Ok(response)) => {
            pool.return_or_retire(worker);
            Attempt::Done(Ok(response))
        }
        Ok(Err(error)) if left_request_unread(&error) => Attempt::NotDelivered(io::Error::new(
            io::ErrorKind::BrokenPipe,
            format!("worker ended before reading the request: {error}"),
        )),
        Ok(Err(error)) => Attempt::Done(Err(error)),
        Err(_) => Attempt::Done(Err(PoolError::Timeout)),
    }
}

/// Awaits `future` like a plain `.await`, but if dropped before the future
/// finished (the caller was cancelled), spawns the rest so it completes.
/// Unlike a spawn per request, the task is only created on cancellation.
struct CompleteOnDrop<F: Future<Output: Send> + Send + 'static> {
    future: Option<Pin<Box<F>>>,
}

impl<F: Future<Output: Send> + Send + 'static> CompleteOnDrop<F> {
    fn new(future: F) -> Self {
        Self {
            future: Some(Box::pin(future)),
        }
    }
}

impl<F: Future<Output: Send> + Send + 'static> Future for CompleteOnDrop<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let Some(future) = self.future.as_mut() else {
            panic!("CompleteOnDrop polled after it completed");
        };
        let output = ready!(future.as_mut().poll(cx));
        self.future = None;
        Poll::Ready(output)
    }
}

impl<F: Future<Output: Send> + Send + 'static> Drop for CompleteOnDrop<F> {
    fn drop(&mut self) {
        if let Some(future) = self.future.take() {
            // Outside a runtime there is nothing to finish it on; dropping
            // it drops the worker, whose process kill_on_drop then ends.
            if let Ok(runtime) = Handle::try_current() {
                runtime.spawn(future);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_lines_and_php_fatal_errors_are_errors() {
        for line in [
            "ocean-worker: uncaught RuntimeException: boom",
            "Fatal error: Allowed memory size of 134217728 bytes exhausted",
            "PHP Fatal error:  Uncaught Error: Call to undefined function f()",
            "Parse error: syntax error, unexpected end of file",
            "PHP Parse error:  syntax error, unexpected end of file",
        ] {
            assert!(is_error_line(line), "{line}");
        }
        for line in [
            "Warning: Undefined variable $x",
            "PHP Warning:  Undefined variable $x",
            "Deprecated: a deprecated call",
            "stray output from the application",
            "the word Fatal error: in the middle",
            "PHP Fatal",
        ] {
            assert!(!is_error_line(line), "{line}");
        }
    }

    #[test]
    fn only_a_reset_means_the_request_was_left_unread() {
        assert!(left_request_unread(&PoolError::Io(io::Error::from(
            io::ErrorKind::ConnectionReset
        ))));
        for error in [
            PoolError::WorkerExited,
            PoolError::Timeout,
            PoolError::UnexpectedReady,
            PoolError::Io(io::Error::from(io::ErrorKind::BrokenPipe)),
            PoolError::Io(io::Error::from(io::ErrorKind::UnexpectedEof)),
        ] {
            assert!(!left_request_unread(&error), "{error}");
        }
    }

    #[test]
    fn errors_name_their_cause() {
        assert_eq!(
            PoolError::Boot(BootError::NotReady(Duration::from_millis(300))).to_string(),
            "PHP worker did not boot: it was not ready within 300ms"
        );
        assert_eq!(
            PoolError::Boot(BootError::Frame(FrameError::UnsupportedVersion(1))).to_string(),
            "PHP worker did not boot: its ready frame is invalid: worker speaks protocol version 1, the runtime speaks 3"
        );
        assert_eq!(
            PoolError::Boot(BootError::OtherExtension {
                expected: Bytes::from_static(b"0.2.0"),
                found: Bytes::from_static(b"0.1.9"),
            })
            .to_string(),
            "PHP worker did not boot: it runs on the ocean extension 0.1.9, the runtime needs version 0.2.0"
        );
        assert_eq!(
            PoolError::Boot(BootError::OtherExtension {
                expected: Bytes::from_static(b"0.2.0"),
                found: Bytes::new(),
            })
            .to_string(),
            "PHP worker did not boot: it runs without the ocean extension, which the runtime needs at version 0.2.0"
        );
        assert_eq!(
            PoolError::UnexpectedCancelled(7).to_string(),
            "worker cancelled request 7, which was not cancelled"
        );
        assert_eq!(
            PoolError::Boot(BootError::OtherBuild {
                expected: Bytes::from_static(b"b2"),
                found: Bytes::from_static(b"b1"),
            })
            .to_string(),
            "PHP worker did not boot: it loaded build b1, the runtime serves build b2"
        );
        assert_eq!(PoolError::NoWorker.to_string(), "no PHP worker is ready");
        assert_eq!(
            PoolError::OtherRequest {
                expected: 7,
                found: 8
            }
            .to_string(),
            "worker answered request 8 instead of 7"
        );
    }
}
