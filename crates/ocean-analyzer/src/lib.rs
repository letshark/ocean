//! Static analysis for `sea check` and `sea build` (ADR-0008): Mago 1.59.0,
//! embedded through its crates, checks a PHP codebase against PHP 8.5.
//!
//! Everything that depends on Mago lives in one module, [`mago`]: its
//! types, its thread pool and its plugin API. A Mago upgrade touches that
//! module and `build.rs`, which builds Mago's prelude, and nothing else.
//! The rest of Ocean sees [`Analyzer`], [`Project`], [`Tool`],
//! [`Diagnostic`] and [`Lint`], Ocean's own rules, which run inside Mago's
//! analysis as plugins. What `blocking-call` matches is data, in
//! [`blocking`]; what a diagnostic becomes under `ocean.toml`'s lint
//! levels, in [`levels`]; what `sea build` reads of the application's
//! classes, in [`model`].

use std::fmt;

pub mod blocking;
pub mod levels;
mod mago;
pub mod model;

pub use mago::{Analyzer, without_repeated_parse_errors};

/// What [`Analyzer::analyze`] finds: the diagnostics, sorted, and the
/// model of every class of the checked paths, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Analysis {
    pub diagnostics: Vec<Diagnostic>,
    pub classes: Vec<model::Class>,
}

/// Ocean's own lints (ADR-0008). Their codes are Ocean's, not Mago's, so
/// they stay the same across Mago releases: `#[Allow]` in PHP
/// (`src/Lint/Allow.php`) and `[build.lints]` in `ocean.toml` name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lint {
    /// A value of type `Ocean\Result` is discarded, so its error is
    /// ignored.
    UnusedResult,
    /// A call blocks the worker's thread (sleep, network, database,
    /// processes, locks, mail).
    BlockingCall,
    /// State that outlives the request: a `static` variable, or a write
    /// to a static property, in code that runs per request. `global` and
    /// `$GLOBALS` are Mago's `no-global`, set by its lint level.
    StaticState,
}

impl Lint {
    /// Every lint, in the order `#[Allow]` lists them.
    pub const ALL: [Self; 3] = [Self::UnusedResult, Self::BlockingCall, Self::StaticState];

    /// The code diagnostics carry and `#[Allow]` names.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnusedResult => "unused-result",
            Self::BlockingCall => "blocking-call",
            Self::StaticState => "static-state",
        }
    }
}

/// What to check, as paths relative to the workspace or absolute.
///
/// A file both checked and included is one or the other by how specific
/// Mago finds each spelling, so a caller keeps the two apart.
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

/// A stretch of source: from `line`:`column` to `end_line`:`end_column`
/// (exclusive). Lines and columns are 1-based; a column counts characters
/// (Unicode scalar values), not bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Range {
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

/// A place a diagnostic points at, with what it says there: the primary
/// label is the issue itself, secondary ones give context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub primary: bool,
    /// The file, relative to the workspace, with `/` between names.
    pub file: String,
    pub range: Range,
    /// Such as "This `Ocean\Result<int, PayError>` is never used."
    pub message: Option<String>,
}

/// One finding, located by its primary span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub tool: Tool,
    pub severity: Severity,
    /// The issue's code, such as `match-not-exhaustive`.
    pub code: Option<String>,
    pub message: String,
    /// The file, relative to the workspace, with `/` between names on
    /// every platform; empty when the issue has no location.
    pub file: String,
    /// Where the primary span starts and ends; all 0 when the issue has
    /// no location.
    pub range: Range,
    /// Every annotated place, the primary one first.
    pub labels: Vec<Label>,
    /// What to do about it.
    pub help: Option<String>,
    pub notes: Vec<String>,
}

/// Why a check could not run at all (as opposed to finding issues).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckError {
    /// The analysis threads cannot be started.
    Threads(String),
    /// The embedded prelude does not decode: a build problem.
    Prelude(String),
    /// The project's files cannot be read.
    Load(String),
    /// The analysis or the lint itself failed.
    Run(String),
    /// The checked paths hold no PHP file: a check would pass having read
    /// nothing.
    Nothing,
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Threads(reason) => write!(f, "cannot start the analysis threads: {reason}"),
            Self::Prelude(reason) => write!(f, "cannot decode the embedded prelude: {reason}"),
            Self::Load(reason) => write!(f, "cannot load the project: {reason}"),
            Self::Run(reason) => write!(f, "the check failed: {reason}"),
            Self::Nothing => f.write_str("nothing to check: the checked paths hold no PHP file"),
        }
    }
}

impl std::error::Error for CheckError {}

#[cfg(test)]
mod tests {
    use super::Lint;

    /// `#[Allow]`'s constructor lists the lint names as a literal union, so
    /// Mago itself rejects an unknown one; it must list exactly these.
    #[test]
    fn allow_names_every_lint() {
        let allow = include_str!("../../../src/Lint/Allow.php");
        let union = allow
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("* @param ")?
                    .strip_suffix(" $lint")
            })
            .expect("Allow.php documents `@param ... $lint`");
        let names: Vec<&str> = union
            .split('|')
            .map(|name| name.trim_matches('\''))
            .collect();
        assert_eq!(names, Lint::ALL.map(Lint::code));
    }
}
