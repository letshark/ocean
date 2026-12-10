//! Static analysis for `sea check` and `sea build` (ADR-0008): Mago 1.59.0,
//! embedded through its crates, checks a PHP codebase against PHP 8.5.
//!
//! Everything that names a Mago type lives in one module, [`mago`], so a
//! Mago upgrade touches that module and nothing else. The rest of Ocean
//! sees [`Project`], [`Tool`] and [`Diagnostic`]. Ocean's own rules
//! (`unused-result`, `blocking-call`) join as Mago plugins in a later
//! step, and lint levels from `ocean.toml` with `sea check`.

use std::fmt;
use std::num::NonZeroUsize;

mod mago;

pub use mago::check;

/// What to check, as paths relative to the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Files and directories that are checked.
    pub paths: Vec<String>,
    /// Files and directories that only provide declarations, such as
    /// `vendor/` or an extension's stubs: their code is not checked.
    pub includes: Vec<String>,
}

/// Which of Mago's two checks to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Type analysis: wrong types, unknown symbols, unhandled cases.
    Analyze,
    /// Lint rules: style, naming, suspicious constructs.
    Lint,
}

/// How serious a diagnostic is, as Mago reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Note,
    Help,
    Warning,
    Error,
}

/// One finding, located by its primary span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub tool: Tool,
    pub severity: Severity,
    /// Mago's issue code, such as `match-not-exhaustive`.
    pub code: Option<String>,
    pub message: String,
    /// The file, relative to the workspace, with `/` between names on
    /// every platform.
    pub file: String,
    /// 1-based; 0 when the issue has no location.
    pub line: u32,
}

/// Why a check could not run at all (as opposed to finding issues).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckError {
    /// The embedded prelude does not decode: a build problem.
    Prelude(String),
    /// The project's files cannot be read.
    Load(String),
    /// The analysis or the lint itself failed.
    Run(String),
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Prelude(reason) => write!(f, "cannot decode the embedded prelude: {reason}"),
            Self::Load(reason) => write!(f, "cannot load the project: {reason}"),
            Self::Run(reason) => write!(f, "the check failed: {reason}"),
        }
    }
}

impl std::error::Error for CheckError {}

/// Stack size of the analysis threads, the `mago` CLI's: the analysis
/// recurses deeply.
const THREAD_STACK: usize = 12 * 1024 * 1024;

/// Sizes the global thread pool Mago analyzes on: `threads` threads (one
/// per CPU when `None`), each with a 12 MiB stack. Call it once, before the
/// first check; the pool cannot change afterwards.
///
/// # Errors
///
/// When the pool was already built, by an earlier call or by a first check.
pub fn configure_threads(threads: Option<NonZeroUsize>) -> Result<(), String> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads.map_or(0, NonZeroUsize::get))
        .stack_size(THREAD_STACK)
        .build_global()
        .map_err(|error| error.to_string())
}
