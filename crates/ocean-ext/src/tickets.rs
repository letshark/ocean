//! Operations started from PHP and identified by a ticket, a plain integer
//! (ADR-0004 point 2): no PHP object per operation. A finished operation's
//! result waits in the table until `wait()` collects every finished one at
//! once, so one call serves many Fibers.
//!
//! Results stay plain Rust data until `wait()`: PHP values are built on
//! the PHP thread only, inside a call from PHP.
//!
//! Two rules from spike S3 (step 2) keep `wait()` from missing a
//! completion:
//!
//! - an operation announces its result through a [`Notify`], whose permit
//!   is kept when nobody waits yet, so a completion between `wait()`'s
//!   check and its sleep is not lost;
//! - the table is never locked while the runtime runs: operations lock it
//!   themselves when they finish, on this same thread.

use std::collections::HashMap;
use std::future::Future;
use std::mem;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ext_php_rs::binary::Binary;
use ext_php_rs::boxed::ZBox;
use ext_php_rs::prelude::*;
use ext_php_rs::types::ZendHashTable;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::error::ExtensionError;
use crate::runtime;

/// The longest one `wait()` blocks, whatever the caller asks: PHP runs
/// signal handlers only between VM instructions, so they run within this
/// (ADR-0004 point 4).
pub const MAX_WAIT: Duration = Duration::from_millis(100);

/// One table per process (ADR-0004 point 2).
static TICKETS: LazyLock<Mutex<Tickets>> = LazyLock::new(|| Mutex::new(Tickets::default()));

/// Notified by a finishing operation, inside the runtime, on the PHP
/// thread itself.
static FINISHED: Notify = Notify::const_new();

/// Work that outlives the operation that started it: a frame being
/// written is finished even if its operation is cancelled
/// ([`spawn_background`]).
static BACKGROUND: AtomicUsize = AtomicUsize::new(0);

/// Registers this module's functions.
pub fn register(module: ModuleBuilder) -> ModuleBuilder {
    module
        .function(wrap_function!(timer))
        .function(wrap_function!(wait))
        .function(wrap_function!(cancel))
}

#[derive(Default)]
struct Tickets {
    /// The last ticket handed out; tickets start at 1.
    last: u64,
    running: HashMap<u64, JoinHandle<()>>,
    /// Finished and not collected yet, in order of completion.
    finished: Vec<(u64, Outcome)>,
}

impl Tickets {
    /// Whether `wait()` should keep waiting: nothing to collect yet, but
    /// something that may still finish, or work in the background that
    /// needs the runtime to run.
    fn nothing_finished_yet(&self) -> bool {
        self.finished.is_empty()
            && (!self.running.is_empty() || BACKGROUND.load(Ordering::Acquire) > 0)
    }
}

/// What an operation produced, as plain Rust data.
pub enum Outcome {
    /// Done, with no value: `null`.
    Done,
    /// Bytes: a PHP string.
    Bytes(Vec<u8>),
    /// A failure: its code, an `int` (the stubs list the codes per
    /// operation).
    Failed(i64),
}

impl Outcome {
    fn insert_into(self, table: &mut ZendHashTable, ticket: u64) -> Result<(), ExtensionError> {
        let key = php_ticket(ticket)?;
        let inserted = match self {
            Self::Done => table.insert_at_index(key, ()),
            Self::Bytes(bytes) => table.insert_at_index(key, Binary::new(bytes)),
            Self::Failed(code) => table.insert_at_index(key, code),
        };
        inserted.map_err(|e| ExtensionError::Convert(e.to_string()))
    }
}

fn lock() -> MutexGuard<'static, Tickets> {
    TICKETS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn php_ticket(ticket: u64) -> Result<i64, ExtensionError> {
    i64::try_from(ticket).map_err(|e| ExtensionError::Convert(e.to_string()))
}

/// Spawns `operation` on the runtime and returns its ticket.
///
/// # Errors
///
/// [`ExtensionError::Forked`] in a forked child, [`ExtensionError::Runtime`]
/// if the runtime cannot start.
pub fn start<F>(operation: F) -> Result<i64, ExtensionError>
where
    F: Future<Output = Outcome> + Send + 'static,
{
    let runtime = runtime::start()?;
    let live = live::Operation::new();
    // Spawned while the table is locked, and run only inside a later
    // `wait()` or `cancel()`: it cannot finish before it is registered.
    let mut tickets = lock();
    let ticket = tickets.last + 1;
    let key = php_ticket(ticket)?;
    let join = runtime.spawn(async move {
        let outcome = operation.await;
        // Dropped before the result is announced, so a count read as soon
        // as PHP has the result is already right. An aborted task drops it
        // with the future.
        drop(live);
        finish(ticket, outcome);
    });
    tickets.last = ticket;
    tickets.running.insert(ticket, join);
    Ok(key)
}

/// Queues the result of a finished operation, unless it was cancelled.
fn finish(ticket: u64, outcome: Outcome) {
    let mut tickets = lock();
    if tickets.running.remove(&ticket).is_some() {
        tickets.finished.push((ticket, outcome));
        drop(tickets);
        FINISHED.notify_one();
    }
}

/// Spawns `work` beside the operations, from inside one: it runs to its
/// end even if that operation is cancelled, and `wait()` keeps the
/// runtime running while it does. Must be called inside the runtime.
pub fn spawn_background<F>(work: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    /// Counts the work while it is alive, dropped or not.
    struct Running;

    impl Drop for Running {
        fn drop(&mut self) {
            BACKGROUND.fetch_sub(1, Ordering::AcqRel);
            // wait() checks again whether anything still needs it.
            FINISHED.notify_one();
        }
    }

    BACKGROUND.fetch_add(1, Ordering::AcqRel);
    let running = Running;
    tokio::spawn(async move {
        let output = work.await;
        drop(running);
        output
    })
}

/// Milliseconds from PHP: 0 or more.
fn duration(
    function: &'static str,
    name: &'static str,
    value: i64,
) -> Result<Duration, ExtensionError> {
    u64::try_from(value)
        .map(Duration::from_millis)
        .map_err(|_| ExtensionError::Argument {
            function,
            position: 1,
            name,
            rule: "must be greater than or equal to 0",
        })
}

/// Starts a timer of `milliseconds` and returns its ticket. When it
/// fires, `wait()` reports the ticket with the result `null`.
///
/// # Errors
///
/// `ValueError` for a negative `milliseconds`; [`ExtensionError::Forked`]
/// in a forked child; [`ExtensionError::Runtime`] if the runtime cannot
/// start.
#[php_function]
#[php(name = "Ocean\\Ext\\timer")]
pub fn timer(milliseconds: i64) -> Result<i64, ExtensionError> {
    runtime::ensure_owner()?;
    let duration = duration("Ocean\\Ext\\timer", "milliseconds", milliseconds)?;
    // The timer is created inside the runtime, whose clock it needs.
    start(async move {
        tokio::time::sleep(duration).await;
        Outcome::Done
    })
}

/// Returns every operation that finished since the last call, as
/// `[ticket => result]` in order of completion. Waits up to
/// `milliseconds`, at most [`MAX_WAIT`], for the first one; returns an
/// empty array at once if nothing is running, in an operation or in the
/// background.
///
/// # Errors
///
/// `ValueError` for a negative `milliseconds`; [`ExtensionError::Forked`]
/// in a forked child; [`ExtensionError::Convert`] if a result cannot be
/// converted to a PHP value.
#[php_function]
#[php(name = "Ocean\\Ext\\wait")]
pub fn wait(milliseconds: i64) -> Result<ZBox<ZendHashTable>, ExtensionError> {
    runtime::ensure_owner()?;
    let timeout = duration("Ocean\\Ext\\wait", "milliseconds", milliseconds)?.min(MAX_WAIT);
    let finished = match runtime::active() {
        // Nothing was ever started, so nothing can be running.
        None => Vec::new(),
        Some(runtime) => drive(&runtime, timeout),
    };

    let mut table = ZendHashTable::with_capacity(u32::try_from(finished.len()).unwrap_or(u32::MAX));
    for (ticket, outcome) in finished {
        outcome.insert_into(&mut table, ticket)?;
    }
    Ok(table)
}

/// Runs the runtime on the PHP thread until an operation finishes or
/// `timeout` passes, then takes every finished result. The table is not
/// locked meanwhile.
fn drive(runtime: &Runtime, timeout: Duration) -> Vec<(u64, Outcome)> {
    runtime.block_on(async {
        if timeout.is_zero() {
            // Let the operations that are ready run once, without blocking.
            tokio::task::yield_now().await;
            return;
        }
        // A permit may be left over from results already collected, so a
        // notification only means "check again".
        let finished = async {
            while lock().nothing_finished_yet() {
                FINISHED.notified().await;
            }
        };
        // Elapsed is the empty batch, not an error.
        let _ = tokio::time::timeout(timeout, finished).await;
    });
    mem::take(&mut lock().finished)
}

/// Cancels the operation of `ticket` and returns whether there was one to
/// cancel. A running operation is dropped before this returns, so what it
/// holds (a connection, a socket) is released now, not at the next
/// `wait()` (ADR-0004 point 2); a finished one is discarded uncollected.
///
/// # Errors
///
/// [`ExtensionError::Forked`] in a forked child.
#[php_function]
#[php(name = "Ocean\\Ext\\cancel")]
pub fn cancel(ticket: i64) -> Result<bool, ExtensionError> {
    runtime::ensure_owner()?;
    let Ok(ticket) = u64::try_from(ticket) else {
        return Ok(false);
    };
    let mut tickets = lock();
    if let Some(running) = tickets.running.remove(&ticket) {
        // Unlocked first: an operation that finishes while the runtime
        // runs below locks the table.
        drop(tickets);
        running.abort();
        // The runtime drops an aborted future only while it runs: run it
        // until this one is gone. Cancelling is rare; this costs one turn
        // of the runtime.
        if let Some(runtime) = runtime::active() {
            // Err(cancelled) is the expected outcome.
            let _ = runtime.block_on(running);
        }
        return Ok(true);
    }
    let before = tickets.finished.len();
    tickets.finished.retain(|(finished, _)| *finished != ticket);
    Ok(tickets.finished.len() != before)
}

/// Operation futures alive on the runtime. Counted in every build, one
/// atomic per operation; read by test builds only (`probes`), whose tests
/// prove a cancelled operation is dropped, not just forgotten.
pub mod live {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LIVE: AtomicUsize = AtomicUsize::new(0);

    /// Moved into an operation's future; dropped with it.
    pub struct Operation;

    impl Operation {
        pub fn new() -> Self {
            LIVE.fetch_add(1, Ordering::Relaxed);
            Self
        }
    }

    impl Drop for Operation {
        fn drop(&mut self) {
            LIVE.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// How many operation futures are alive.
    #[cfg(feature = "probes")]
    pub fn count() -> usize {
        LIVE.load(Ordering::Relaxed)
    }
}
