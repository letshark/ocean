//! A fixed pool of PHP worker processes, each serving up to
//! [`PoolOptions::concurrency`] requests at once (ADR-0015 point 7).
//!
//! Every worker talks to the runtime over one Unix socket pair, which is its
//! stdin and its stdout. It joins the pool only after its ready frame, with
//! the runtime's protocol version, extension and build, so a worker that
//! cannot boot never receives requests.
//!
//! A request goes to the live worker with the fewest requests in flight,
//! below the limit; when every worker is at it, the request waits for a
//! slot. Each worker has a writer task, which writes frames whole and in
//! order, and a reader task, which hands each answer to the request it
//! names: responses come in the order the worker finishes them.
//!
//! A request whose caller goes away (the client disconnected), or that
//! runs past the request timeout, is cancelled: the worker is sent
//! `cancel`, and the request keeps its slot until the worker answers it,
//! with the response or with `cancelled`. A worker that answers neither
//! within [`PoolOptions::cancel_grace`] is killed and replaced, and the
//! requests still in flight on it fail.
//!
//! An answer for a request that is not in flight on the worker, a second
//! ready frame, or a frame that does not decode breaks the protocol: the
//! worker is killed and replaced, and every request in flight on it fails.
//!
//! Every worker has a watcher task that owns its process. When the process
//! ends, for any reason, the requests still in flight on it fail, it leaves
//! the pool, and the watcher starts exactly one replacement, unless the
//! pool is shutting down.
//!
//! A request is retried on another worker only when writing its frame
//! failed. Once the frame is written, PHP may have read it and acted on it,
//! so a worker that dies then fails the request.
//!
//! A worker whose socket breaks while its process runs on is killed and
//! replaced: one that a write to fails, or one that closed its output and
//! has not exited shortly after. It could no longer take requests, nor be
//! sent `cancel` or the stop frame.
//!
//! A worker's stderr is read line by line and logged as events with target
//! `php` and the worker's pid, so PHP's messages carry the process they came
//! from and stay in the runtime's log format.
//!
//! A worker is retired, for a reload or for its memory, by taking no new
//! request: once it has none in flight, it is sent the stop frame, and its
//! watcher starts the replacement.
//!
//! A reload ([`Pool::reload`]) replaces every worker with a fresh one, which
//! loads the application's PHP anew. It starts one worker beside the
//! others first: the workers started before it are retired only once it is
//! ready. If it does not boot, nothing is retired: the workers keep serving
//! the code they loaded.
//!
//! The pool keeps its size by counting its ready workers: a replacement is
//! started, and retried, only while the pool has fewer, so the reload's
//! worker, once ready, takes the place of the first worker to end. One
//! that boots when the pool has its workers without it, none of them
//! started before the reload (they were all replaced meanwhile), is
//! stopped.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::future::Future;
use std::num::NonZeroUsize;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::pin::{Pin, pin};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};
use std::{error, fmt, io};

use bytes::Bytes;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::process::{Child, ChildStderr, Command};
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{error, info, warn};

use super::frame::{self, FrameError, Request, Response, WorkerMessage};

/// Default for [`PoolOptions::request_timeout`].
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Default for [`PoolOptions::boot_timeout`].
pub const DEFAULT_BOOT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default for [`PoolOptions::concurrency`] (the plan's decision 4).
pub const DEFAULT_CONCURRENCY: NonZeroUsize = NonZeroUsize::new(100).expect("100 is not zero");

/// Default for [`PoolOptions::cancel_grace`] (ADR-0015 point 7).
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(5);

/// First pause between attempts to replace a worker that cannot be
/// started; it doubles after each failed attempt, up to
/// [`MAX_RESPAWN_BACKOFF`], so a broken worker script costs neither a crash
/// loop nor a flood of log lines.
const RESPAWN_BACKOFF: Duration = Duration::from_millis(500);

/// Longest pause between attempts to replace a worker.
const MAX_RESPAWN_BACKOFF: Duration = Duration::from_secs(30);

/// How often a request waiting for a slot checks whether workers still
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

/// Attempts for a request whose frame could not be written.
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

/// How long the answers a worker wrote before it ended may take to be
/// read, for the same reason.
const ANSWERS_GRACE: Duration = Duration::from_millis(500);

/// How long a worker that closed its output has to exit before it is
/// killed: one that no longer answers must not keep its place.
const EXIT_GRACE: Duration = Duration::from_millis(500);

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
    /// Requests in flight on one worker at most (`--worker-concurrency`).
    /// The limit is the runtime's alone: the worker takes what it is sent.
    pub concurrency: NonZeroUsize,
    /// Longest a request may wait for a slot, and then for its answer. A
    /// request past it is answered with [`PoolError::Timeout`] and
    /// cancelled in the worker.
    pub request_timeout: Duration,
    /// How long a worker has to answer a `cancel`, with the response or
    /// `cancelled`, before it is killed.
    pub cancel_grace: Duration,
    /// Longest a new worker may take to send its ready frame.
    pub boot_timeout: Duration,
    /// Resident memory a worker may reach. A worker above it after a
    /// response takes no new request, and is stopped and replaced once it
    /// has none in flight; the requests it answers succeed. Measured with
    /// RSS, not PHP's `memory_get_usage()`, which misses memory that
    /// extensions allocate outside PHP's allocator. Linux only: elsewhere
    /// the limit is not checked.
    pub max_rss: Option<u64>,
}

impl PoolOptions {
    #[must_use]
    pub fn new(size: NonZeroUsize, build: Bytes) -> Self {
        Self {
            size,
            build,
            extension: Bytes::from_static(env!("CARGO_PKG_VERSION").as_bytes()),
            concurrency: DEFAULT_CONCURRENCY,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            cancel_grace: DEFAULT_CANCEL_GRACE,
            boot_timeout: DEFAULT_BOOT_TIMEOUT,
            max_rss: None,
        }
    }
}

/// What to do about [`BootError::OtherExtension`], for the log.
pub const EXTENSION_HINT: &str = "the PHP that runs the workers loads another ocean extension than this runtime's version: install the ocean extension of this runtime's version";

/// Default for the stop timeout of [`Pool::shutdown`] and of retired
/// workers: how long a worker gets to exit after the stop frame.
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

/// How a ready worker broke the protocol (ADR-0015 point 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// A frame from the worker does not decode.
    Frame(FrameError),
    /// It sent a second ready frame.
    UnexpectedReady,
    /// It answered a request that is not in flight on it.
    UnknownResponse(u64),
    /// It sent `cancelled` for a request that is not in flight on it, or
    /// was not cancelled.
    UnexpectedCancelled(u64),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Frame(error) => write!(f, "its frame is invalid: {error}"),
            Self::UnexpectedReady => f.write_str("it sent a ready frame instead of an answer"),
            Self::UnknownResponse(id) => {
                write!(f, "it answered request {id}, which is not in flight on it")
            }
            Self::UnexpectedCancelled(id) => {
                write!(f, "it cancelled request {id}, which was not cancelled")
            }
        }
    }
}

#[derive(Debug)]
pub enum PoolError {
    /// A worker process could not be started.
    Spawn(io::Error),
    /// A worker started but did not join the pool.
    Boot(BootError),
    /// Writing the request to a worker failed, on every attempt.
    Io(io::Error),
    /// The worker ended, or closed its output, before it answered.
    WorkerExited,
    /// The request does not fit a frame.
    Frame(FrameError),
    /// The worker broke the protocol, this request's or another's: it was
    /// killed, and every request in flight on it failed.
    Protocol(ProtocolError),
    /// The worker was killed because it answered a `cancel` for another
    /// request neither with the response nor with `cancelled` within the
    /// grace period.
    CancelNotAnswered,
    /// No answer within the request timeout: the request was cancelled in
    /// the worker.
    Timeout,
    /// No slot became free within the request timeout, or no worker is left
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
            Self::Protocol(error) => write!(f, "worker broke the protocol: {error}"),
            Self::CancelNotAnswered => {
                f.write_str("worker was killed: it did not answer a cancel within the grace period")
            }
            Self::Timeout => f.write_str("worker did not answer within the request timeout"),
            Self::NoWorker => f.write_str("no PHP worker is ready"),
            Self::Closed => f.write_str("worker pool is shutting down"),
        }
    }
}

impl error::Error for PoolError {}

/// What the writer task writes.
enum Outgoing {
    /// A whole frame; `written` learns whether writing it succeeded.
    Frame {
        bytes: Bytes,
        written: Option<oneshot::Sender<io::Result<()>>>,
    },
    /// Shut the socket down for writing: the worker reads end of stream.
    Close,
}

/// The answer a request waits for.
type Answer = Result<Response, PoolError>;

/// A request in flight on a worker.
enum Slot {
    /// Its caller waits for the answer.
    Waiting(oneshot::Sender<Answer>),
    /// It was cancelled: nobody waits for it, and the worker has the grace
    /// period to answer it.
    Cancelled,
}

/// Why a worker takes no new request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closing {
    /// Retired for a reload: stopped once it has no request in flight.
    Reload,
    /// Retired for its memory: stopped once it has no request in flight.
    Memory,
    /// Being stopped now: the pool shuts down, or does not need it.
    Stopping,
    /// Its socket broke, or it ended or was killed.
    Failed,
}

/// A worker's requests in flight, and whether it takes more.
#[derive(Default)]
struct Slots {
    in_flight: HashMap<u64, Slot>,
    /// Why it takes no new request; `None` while it does.
    closing: Option<Closing>,
}

struct Worker {
    pid: u32,
    /// The pool's generation when it was started: one below the pool's
    /// once a reload asked for fresh workers.
    generation: u64,
    /// Shared with the watcher.
    state: Arc<WorkerState>,
    /// To the writer task, which owns the socket's write half.
    frames: mpsc::UnboundedSender<Outgoing>,
    slots: Mutex<Slots>,
    /// Set once the pool starts stopping it, so it is stopped once.
    stopping: AtomicBool,
    /// Taken to make the watcher kill the process.
    kill: Mutex<Option<oneshot::Sender<()>>>,
    /// Completes when the watcher has seen the process end; taken by
    /// [`Worker::stop`].
    exited: Mutex<Option<oneshot::Receiver<()>>>,
}

impl Worker {
    /// Starts a worker on a new socket pair and waits for its ready frame;
    /// then starts its watcher, writer and reader tasks.
    async fn spawn(pool: &Arc<Pool>) -> Result<Arc<Self>, PoolError> {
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

        let (frames, outgoing) = mpsc::unbounded_channel();
        let (kill, killed) = oneshot::channel();
        let (exit_sender, exited) = oneshot::channel();
        let worker = Arc::new(Self {
            pid,
            generation,
            state: Arc::new(WorkerState::default()),
            frames,
            slots: Mutex::new(Slots::default()),
            stopping: AtomicBool::new(false),
            kill: Mutex::new(Some(kill)),
            exited: Mutex::new(Some(exited)),
        });
        pool.lock_staff().admit(generation);
        tokio::spawn(write_frames(input, outgoing));
        let answers = tokio::spawn(read_answers(
            Arc::downgrade(pool),
            Arc::clone(&worker),
            output,
        ));
        tokio::spawn(watch(
            Arc::downgrade(pool),
            Arc::clone(&worker),
            child,
            Ended { answers, stderr },
            killed,
            exit_sender,
        ));
        Ok(worker)
    }

    fn is_dead(&self) -> bool {
        self.state.dead.load(Ordering::Acquire)
    }

    fn lock_slots(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Its requests in flight, if it takes another below `limit`.
    fn load(&self, limit: usize) -> Option<usize> {
        if self.is_dead() {
            return None;
        }
        let slots = self.lock_slots();
        (slots.closing.is_none() && slots.in_flight.len() < limit).then_some(slots.in_flight.len())
    }

    /// Takes a slot for request `id` if the worker takes it, and returns
    /// where its answer will arrive.
    fn claim(&self, id: u64, limit: usize) -> Option<oneshot::Receiver<Answer>> {
        if self.is_dead() {
            return None;
        }
        let mut slots = self.lock_slots();
        if slots.closing.is_some() || slots.in_flight.len() >= limit {
            return None;
        }
        let (caller, answer) = oneshot::channel();
        slots.in_flight.insert(id, Slot::Waiting(caller));
        Some(answer)
    }

    /// Whether it takes new requests and has none in flight.
    fn is_idle(&self) -> bool {
        let slots = self.lock_slots();
        slots.closing.is_none() && slots.in_flight.is_empty()
    }

    /// Writes `bytes`, after the frames queued before, and returns once it
    /// is written. The write completes even if the caller goes away.
    async fn send(&self, bytes: Bytes) -> io::Result<()> {
        let (written, outcome) = oneshot::channel();
        self.frames
            .send(Outgoing::Frame {
                bytes,
                written: Some(written),
            })
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        outcome
            .await
            .unwrap_or_else(|_| Err(io::Error::from(io::ErrorKind::BrokenPipe)))
    }

    /// Queues `bytes` without waiting for the write.
    fn push(&self, bytes: Bytes) {
        let _ = self.frames.send(Outgoing::Frame {
            bytes,
            written: None,
        });
    }

    /// Cancels request `id` if its caller still waits: sends `cancel`, and
    /// kills the worker if neither the response nor `cancelled` comes
    /// within the grace period.
    fn cancel(self: &Arc<Self>, pool: &Pool, id: u64) {
        {
            let mut slots = self.lock_slots();
            match slots.in_flight.get_mut(&id) {
                Some(slot @ Slot::Waiting(_)) => *slot = Slot::Cancelled,
                _ => return,
            }
        }
        self.push(frame::cancel_frame(id));
        let grace = pool.options.cancel_grace;
        let worker = Arc::clone(self);
        // Outside a runtime nothing can time the grace period; the worker
        // is then killed with the runtime.
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(async move {
                tokio::time::sleep(grace).await;
                let ignored = matches!(
                    worker.lock_slots().in_flight.get(&id),
                    Some(Slot::Cancelled)
                );
                if ignored {
                    error!(
                        worker = worker.pid,
                        request = id,
                        ?grace,
                        "the worker did not answer a cancel in time; killing it"
                    );
                    worker.fail(|| PoolError::CancelNotAnswered);
                    worker.kill();
                }
            });
        }
    }

    /// Writing request `id` failed: its slot is freed, and the worker, whose
    /// socket is broken, takes no more requests. It is killed, so that its
    /// watcher replaces it: a worker that reads no more could not be sent
    /// a cancel or the stop frame either.
    fn write_failed(&self, pool: &Pool, id: u64, error: &io::Error) {
        {
            let mut slots = self.lock_slots();
            slots.in_flight.remove(&id);
            slots.closing.get_or_insert(Closing::Failed);
        }
        if !self.is_dead() {
            warn!(worker = self.pid, %error, "writing to the worker failed; replacing it");
        }
        self.kill();
        pool.freed.notify_waiters();
    }

    /// Hands `message` to the request it answers and frees its slot.
    fn answer(self: &Arc<Self>, pool: &Pool, message: WorkerMessage) -> Result<(), ProtocolError> {
        let (id, response) = match message {
            WorkerMessage::Response(response) => (response.id, Some(response)),
            WorkerMessage::Cancelled { id } => (id, None),
            WorkerMessage::Ready { .. } => return Err(ProtocolError::UnexpectedReady),
        };
        let mut slots = self.lock_slots();
        let answered = match (slots.in_flight.remove(&id), response) {
            (Some(Slot::Waiting(caller)), Some(response)) => {
                // The caller may have gone in the meantime: nothing to do.
                let _ = caller.send(Ok(response));
                true
            }
            // The response after a cancel, or `cancelled`: either frees
            // the slot.
            (Some(Slot::Cancelled), _) => false,
            (Some(slot @ Slot::Waiting(_)), None) => {
                // Kept, so the caller learns of the protocol error.
                slots.in_flight.insert(id, slot);
                return Err(ProtocolError::UnexpectedCancelled(id));
            }
            (None, Some(_)) => return Err(ProtocolError::UnknownResponse(id)),
            (None, None) => return Err(ProtocolError::UnexpectedCancelled(id)),
        };
        let retired = matches!(slots.closing, Some(Closing::Reload | Closing::Memory))
            && slots.in_flight.is_empty();
        drop(slots);
        pool.freed.notify_waiters();
        if answered {
            pool.check_memory(self);
        }
        if retired {
            pool.stop_retired(self);
        }
        Ok(())
    }

    /// Fails every request whose caller waits with `error`, frees every
    /// slot, and takes no more requests.
    fn fail(&self, error: impl Fn() -> PoolError) {
        let in_flight = {
            let mut slots = self.lock_slots();
            slots.closing = Some(Closing::Failed);
            std::mem::take(&mut slots.in_flight)
        };
        for slot in in_flight.into_values() {
            if let Slot::Waiting(caller) = slot {
                let _ = caller.send(Err(error()));
            }
        }
    }

    /// Has the watcher kill the process.
    fn kill(&self) {
        drop(
            self.kill
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
    }

    /// Sends the stop frame and closes the worker's input, then waits for
    /// the process; has it killed if it does not exit within `timeout`.
    /// Returns once the process is gone. A worker finishes the requests in
    /// flight before it exits (ADR-0015 point 7).
    async fn stop(self: Arc<Self>, timeout: Duration) {
        let Some(mut exited) = self
            .exited
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        self.state.asked_to_stop.store(true, Ordering::Release);
        // A worker that already died leaves these unwritten; it is still
        // waited for below.
        self.push(frame::stop_frame());
        let _ = self.frames.send(Outgoing::Close);
        if tokio::time::timeout(timeout, &mut exited).await.is_err() {
            self.kill();
            let _ = exited.await;
        }
    }
}

/// Writes the frames queued for a worker, whole and in order, until the
/// worker is closed or gone. Dropping the write half at the end shuts the
/// socket down for writing: the worker reads end of stream.
async fn write_frames(mut input: OwnedWriteHalf, mut frames: mpsc::UnboundedReceiver<Outgoing>) {
    while let Some(outgoing) = frames.recv().await {
        match outgoing {
            Outgoing::Frame { bytes, written } => {
                let outcome = frame::write_frame(&mut input, &bytes).await;
                if let Some(written) = written {
                    let _ = written.send(outcome);
                }
            }
            Outgoing::Close => return,
        }
    }
}

/// Reads a worker's answers and hands each to its request, until the
/// worker closes its output or breaks the protocol. Then every request
/// still in flight on it fails; a worker that broke the protocol is killed
/// too, as is one still running after it closed its output, and its
/// watcher replaces it.
async fn read_answers(pool: Weak<Pool>, worker: Arc<Worker>, mut output: BufReader<OwnedReadHalf>) {
    let broken = loop {
        // A read that fails means the worker is gone, as the end of its
        // output does: its watcher logs how it ended.
        let Ok(Some(payload)) = frame::read_frame(&mut output).await else {
            break None;
        };
        let answered = WorkerMessage::decode(payload)
            .map_err(ProtocolError::Frame)
            .and_then(|message| match pool.upgrade() {
                Some(pool) => worker.answer(&pool, message),
                None => Ok(()),
            });
        if let Err(error) = answered {
            break Some(error);
        }
    };
    if let Some(error) = broken {
        error!(worker = worker.pid, %error, "the worker broke the protocol; replacing it");
        worker.fail(|| PoolError::Protocol(error.clone()));
        worker.kill();
        return;
    }
    worker.fail(|| PoolError::WorkerExited);
    // A worker that closed its output is exiting, or can no longer answer:
    // one still running a moment later is killed, and its watcher replaces
    // it. Timed in a task of its own: the watcher waits for this one.
    tokio::spawn(async move {
        tokio::time::sleep(EXIT_GRACE).await;
        if !worker.is_dead() {
            warn!(
                worker = worker.pid,
                "the worker closed its output; killing it"
            );
            worker.kill();
        }
    });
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

/// The tasks that read what a worker wrote, which its watcher lets finish
/// once it ended.
struct Ended {
    answers: JoinHandle<()>,
    stderr: Option<JoinHandle<()>>,
}

/// Owns a worker process until it ends; then fails the requests still in
/// flight on it, and replaces it, unless the pool has its workers without
/// it.
async fn watch(
    pool: Weak<Pool>,
    worker: Arc<Worker>,
    mut child: Child,
    Ended { answers, stderr }: Ended,
    killed: oneshot::Receiver<()>,
    exited: oneshot::Sender<()>,
) {
    let pid = worker.pid;
    let state = Arc::clone(&worker.state);
    // How it ended; `None` if it was killed.
    let ended = tokio::select! {
        status = child.wait() => {
            state.dead.store(true, Ordering::Release);
            Some(status)
        }
        // The pool killed it: a broken protocol, an unanswered cancel, a
        // stop timeout.
        _ = killed => {
            state.dead.store(true, Ordering::Release);
            // A worker that broke may have ended already.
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
    // A worker that answered and then exited has its answer read first:
    // the exit can be seen before it.
    let _ = tokio::time::timeout(ANSWERS_GRACE, answers).await;
    worker.fail(|| PoolError::WorkerExited);
    // Its last stderr lines come before the news that it ended.
    finish_stderr(stderr).await;
    let pool = pool.upgrade();
    if let Some(status) = ended {
        // Stopped by the runtime: retired, or the pool shuts down.
        let stopping = state.asked_to_stop.load(Ordering::Acquire)
            || pool
                .as_ref()
                .is_none_or(|pool| pool.closed.load(Ordering::Acquire));
        log_end(pid, status, stopping);
    } else {
        warn!(worker = pid, "worker killed");
    }

    if let Some(pool) = pool {
        let replace = pool.leave(worker.generation, &state);
        pool.forget(pid);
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
    /// The ready workers, those that take requests and those retired but
    /// not stopped yet.
    workers: Mutex<Vec<Arc<Worker>>>,
    /// Notified whenever a slot may have become free: a request answered or
    /// failed, a worker joined, the pool closed.
    freed: Notify,
    /// Set once shutdown started.
    closed: AtomicBool,
    staff: Mutex<Staff>,
    restarts: Mutex<RestartStats>,
    /// Set while replacements fail to boot; cleared when one succeeds.
    boot_failing: AtomicBool,
    outage: Mutex<Outage>,
    /// Raised by each reload: what a worker started now is started under.
    generation: AtomicU64,
    /// The latest generation a worker of which is ready: a worker started
    /// under a lower one is retired. Changed only with the worker list
    /// locked.
    serving: AtomicU64,
    /// Notified by each reload, so a replacement waiting to retry boots at
    /// once, on the new code.
    reloaded: Notify,
}

/// A request's slot while its caller waits: dropped before the answer
/// arrived (the caller went away, or timed out), it cancels the request.
struct Flight<'a> {
    pool: &'a Pool,
    worker: &'a Arc<Worker>,
    id: u64,
    open: bool,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        if self.open {
            self.worker.cancel(self.pool, self.id);
        }
    }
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
            workers: Mutex::new(Vec::with_capacity(size)),
            freed: Notify::new(),
            closed: AtomicBool::new(false),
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
                Ok(Ok(worker)) => pool.join(worker),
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

    /// Sends `request` to the least loaded worker and returns its response.
    ///
    /// If the caller is dropped before the answer (the client disconnects),
    /// or the answer does not come within the request timeout, the request
    /// is cancelled in the worker, which keeps its slot until the worker
    /// answers it (ADR-0015 point 7).
    ///
    /// # Errors
    ///
    /// [`PoolError::Closed`] once shutdown started, [`PoolError::Frame`] for
    /// a request too large for a frame, [`PoolError::Timeout`] past the
    /// request timeout, [`PoolError::NoWorker`] without a slot; any other
    /// variant means the worker failed (it is replaced), or every attempt
    /// to write the request failed.
    pub async fn handle(self: &Arc<Self>, request: &Request) -> Result<Response, PoolError> {
        let frame_bytes = request.to_frame().map_err(PoolError::Frame)?;
        let mut attempt = 1;
        loop {
            let (worker, answer) = self.take_slot(request.id).await?;
            let mut flight = Flight {
                pool: self,
                worker: &worker,
                id: request.id,
                open: true,
            };
            if let Err(error) = worker.send(frame_bytes.clone()).await {
                // The request never reached PHP: try another worker.
                flight.open = false;
                worker.write_failed(self, request.id, &error);
                if attempt == MAX_ATTEMPTS {
                    return Err(PoolError::Io(error));
                }
                attempt += 1;
                continue;
            }
            return match tokio::time::timeout(self.options.request_timeout, answer).await {
                Ok(answer) => {
                    flight.open = false;
                    answer.unwrap_or(Err(PoolError::WorkerExited))
                }
                // `flight`, dropped open, cancels the request.
                Err(_) => Err(PoolError::Timeout),
            };
        }
    }

    /// Stops accepting requests and sends every worker the stop frame, all
    /// at once, each with `timeout` to finish its requests in flight and
    /// exit before it is killed. Returns once they are gone.
    pub async fn shutdown(&self, timeout: Duration) {
        self.closed.store(true, Ordering::Release);
        self.freed.notify_waiters();
        let workers = std::mem::take(&mut *self.lock_workers());
        let mut stops = JoinSet::new();
        for worker in workers {
            if !worker.stopping.swap(true, Ordering::AcqRel) {
                worker.lock_slots().closing.get_or_insert(Closing::Stopping);
                stops.spawn(worker.stop(timeout));
            }
        }
        while stops.join_next().await.is_some() {}
    }

    /// Workers that sent their ready frame and have not ended, busy or idle.
    #[must_use]
    pub fn admitted(&self) -> usize {
        self.lock_staff().admitted()
    }

    /// Process ids of the live workers that take requests and have none in
    /// flight, for diagnostics and tests.
    #[must_use]
    pub fn idle_pids(&self) -> Vec<u32> {
        self.lock_workers()
            .iter()
            .filter(|worker| !worker.is_dead() && worker.is_idle())
            .map(|worker| worker.pid)
            .collect()
    }

    #[must_use]
    pub fn restart_stats(&self) -> RestartStats {
        *self.restarts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A slot for request `id` on the least loaded worker below the
    /// concurrency limit, and where its answer will arrive.
    ///
    /// Waits at most the request timeout. When no worker is left and
    /// replacements fail to boot, it gives up at once: waiting would only
    /// hold the client until the timeout.
    async fn take_slot(
        &self,
        id: u64,
    ) -> Result<(Arc<Worker>, oneshot::Receiver<Answer>), PoolError> {
        let deadline = Instant::now() + self.options.request_timeout;
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Err(PoolError::Closed);
            }
            if self.admitted() == 0 && self.boot_failing.load(Ordering::Acquire) {
                return Err(PoolError::NoWorker);
            }
            // Listening before looking: a slot freed in between is not
            // missed.
            let mut freed = pin!(self.freed.notified());
            freed.as_mut().enable();
            if let Some(claimed) = self.claim(id) {
                return Ok(claimed);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(PoolError::NoWorker);
            }
            let _ = tokio::time::timeout(left.min(BOOT_CHECK), freed).await;
        }
    }

    /// Claims a slot on the least loaded worker that has one.
    fn claim(&self, id: u64) -> Option<(Arc<Worker>, oneshot::Receiver<Answer>)> {
        let limit = self.options.concurrency.get();
        let workers = self.lock_workers();
        let mut candidates: Vec<(usize, &Arc<Worker>)> = workers
            .iter()
            .filter_map(|worker| worker.load(limit).map(|load| (load, worker)))
            .collect();
        candidates.sort_by_key(|(load, _)| *load);
        // A worker found with a slot can lose it before the claim: the
        // next one is tried then.
        candidates.into_iter().find_map(|(_, worker)| {
            worker
                .claim(id, limit)
                .map(|answer| (Arc::clone(worker), answer))
        })
    }

    /// Lists a worker that just booted, or stops it: when the pool shuts
    /// down, or when a worker of a later generation is ready. The first
    /// worker of a generation to join shows that the code it loaded boots:
    /// the workers of earlier ones are retired then.
    fn join(&self, worker: Arc<Worker>) {
        if self.closed.load(Ordering::Acquire) {
            // Shutting down: stop the worker instead of listing it.
            worker.stopping.store(true, Ordering::Release);
            tokio::spawn(worker.stop(DEFAULT_STOP_TIMEOUT));
            return;
        }
        let mut workers = self.lock_workers();
        let serving = self.serving.fetch_max(worker.generation, Ordering::AcqRel);
        if worker.generation < serving {
            drop(workers);
            self.retire(&worker, Closing::Reload);
            return;
        }
        let stale: Vec<Arc<Worker>> = if worker.generation > serving {
            workers
                .iter()
                .filter(|listed| listed.generation < worker.generation)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        workers.push(worker);
        drop(workers);
        self.freed.notify_waiters();
        for worker in stale {
            self.retire(&worker, Closing::Reload);
        }
    }

    /// Lists a worker that just booted, unless the pool has its workers
    /// without it and none of them is to be stopped for a reload: a
    /// reload's worker and a replacement booted for one place. Then it is
    /// stopped, and its watcher does not replace it.
    fn settle(&self, worker: Arc<Worker>) {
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
            worker.stopping.store(true, Ordering::Release);
            tokio::spawn(worker.stop(DEFAULT_STOP_TIMEOUT));
            return;
        }
        drop(staff);
        self.join(worker);
    }

    /// Has every worker replaced by a fresh one, which loads the
    /// application's PHP anew. One is started beside the others first; once
    /// it is ready, the others are retired: they take no new request, and
    /// each is stopped with the stop frame once it has none in flight, and
    /// replaced by its watcher. One still booting is retired once it is
    /// ready. If the new one does not boot, the others are kept, and it is
    /// logged. A replacement waiting to retry after a failed boot retries
    /// at once. Nothing happens once shutdown started.
    pub fn reload(self: &Arc<Self>) {
        if self.closed.load(Ordering::Acquire) {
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
        !self.closed.load(Ordering::Acquire)
    }

    /// Whether a replacement is still wanted: the pool is open and has
    /// fewer ready workers than its size. A reload's worker that became
    /// ready may have taken the place.
    fn still_short(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
            && self.lock_staff().admitted() < self.options.size.get()
    }

    /// Has `worker` take no new request, for `why`; it is stopped once it
    /// has none in flight.
    fn retire(&self, worker: &Arc<Worker>, why: Closing) {
        let idle = {
            let mut slots = worker.lock_slots();
            if slots.closing.is_some() {
                return;
            }
            slots.closing = Some(why);
            slots.in_flight.is_empty()
        };
        if idle {
            self.stop_retired(worker);
        }
    }

    /// Stops a retired worker that has no request in flight left: it
    /// leaves the list, and its watcher starts the replacement.
    fn stop_retired(&self, worker: &Arc<Worker>) {
        if worker.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        let why = worker.lock_slots().closing;
        {
            let mut stats = self.restarts.lock().unwrap_or_else(PoisonError::into_inner);
            match why {
                Some(Closing::Reload) => {
                    stats.reload_retirements += 1;
                    info!(worker = worker.pid, "worker stopped for the reload");
                }
                Some(Closing::Memory) => {
                    stats.memory_retirements += 1;
                    info!(worker = worker.pid, "worker stopped for its memory");
                }
                _ => {}
            }
        }
        self.forget(worker.pid);
        tokio::spawn(Arc::clone(worker).stop(DEFAULT_STOP_TIMEOUT));
    }

    /// Retires a worker that just answered if it is above the memory
    /// limit: it answers the requests in flight on it, then is stopped and
    /// replaced.
    fn check_memory(&self, worker: &Arc<Worker>) {
        if let Some(limit) = self.options.max_rss
            && let Some(rss) = rss_bytes(worker.pid)
            && rss > limit
            && worker.lock_slots().closing.is_none()
        {
            warn!(
                worker = worker.pid,
                rss_mib = rss / (1024 * 1024),
                limit_mib = limit / (1024 * 1024),
                "worker above the memory limit; replacing it"
            );
            self.retire(worker, Closing::Memory);
        }
    }

    /// Removes worker `pid` from the list, so its socket is closed now
    /// rather than whenever the last request on it is done.
    fn forget(&self, pid: u32) {
        let mut workers = self.lock_workers();
        if let Some(position) = workers.iter().position(|worker| worker.pid == pid) {
            workers.swap_remove(position);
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
                    if !self.closed.load(Ordering::Acquire) {
                        info!(
                            worker = pid,
                            "worker not replaced: the pool has its workers"
                        );
                    }
                    return;
                }
                // Listening from before the attempt: a reload during it may
                // have come after the worker loaded the code.
                let mut reloaded = pin!(self.reloaded.notified());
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

    fn lock_workers(&self) -> MutexGuard<'_, Vec<Arc<Worker>>> {
        self.workers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_staff(&self) -> MutexGuard<'_, Staff> {
        self.staff.lock().unwrap_or_else(PoisonError::into_inner)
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
            PoolError::Boot(BootError::OtherBuild {
                expected: Bytes::from_static(b"b2"),
                found: Bytes::from_static(b"b1"),
            })
            .to_string(),
            "PHP worker did not boot: it loaded build b1, the runtime serves build b2"
        );
        assert_eq!(PoolError::NoWorker.to_string(), "no PHP worker is ready");
        assert_eq!(
            PoolError::Protocol(ProtocolError::UnknownResponse(8)).to_string(),
            "worker broke the protocol: it answered request 8, which is not in flight on it"
        );
        assert_eq!(
            PoolError::Protocol(ProtocolError::UnexpectedCancelled(7)).to_string(),
            "worker broke the protocol: it cancelled request 7, which was not cancelled"
        );
        assert_eq!(
            PoolError::Protocol(ProtocolError::UnexpectedReady).to_string(),
            "worker broke the protocol: it sent a ready frame instead of an answer"
        );
        assert_eq!(
            PoolError::CancelNotAnswered.to_string(),
            "worker was killed: it did not answer a cancel within the grace period"
        );
    }
}
