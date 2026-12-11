//! Lint levels (ADR-0002): what a diagnostic becomes once `ocean.toml` is
//! applied. A level applies per report, not per code: a report at Mago's
//! error level (a type or syntax error, `invalid-allow`) is always an
//! error, whatever its code's level; a report at warning, help or note
//! level takes its code's level, or else the warnings' level, which is
//! the selected profile's or, without one, `[build]`'s.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use crate::{Diagnostic, Lint, Severity, mago};

/// A level as `ocean.toml` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Reported as an error: the check fails.
    Deny,
    /// Reported as a warning.
    Warn,
    /// Not reported.
    Allow,
}

impl FromStr for Level {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "deny" => Ok(Self::Deny),
            "warn" => Ok(Self::Warn),
            "allow" => Ok(Self::Allow),
            _ => Err(format!("`{value}` is not a level (deny, warn or allow)")),
        }
    }
}

/// What a reported diagnostic is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Warning,
    Error,
}

/// The levels in force: the warnings' level, and each code's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Levels {
    warnings: Level,
    codes: BTreeMap<String, Level>,
}

impl Default for Levels {
    /// Warnings are errors, with no code set (ADR-0002).
    fn default() -> Self {
        Self {
            warnings: Level::Deny,
            codes: BTreeMap::new(),
        }
    }
}

impl Levels {
    /// The levels with `warnings` for reports below error level and
    /// `codes` for theirs.
    ///
    /// # Errors
    ///
    /// [`UnknownCode`] for the first code that is neither Mago's nor one of
    /// Ocean's lints.
    pub fn new(warnings: Level, codes: BTreeMap<String, Level>) -> Result<Self, UnknownCode> {
        for code in codes.keys() {
            check_code(code)?;
        }
        Ok(Self { warnings, codes })
    }

    /// What `diagnostic` is reported as, or `None` when it is not.
    #[must_use]
    pub fn outcome(&self, diagnostic: &Diagnostic) -> Option<Outcome> {
        if diagnostic.severity == Severity::Error {
            return Some(Outcome::Error);
        }
        let level = diagnostic
            .code
            .as_deref()
            .and_then(|code| self.codes.get(code))
            .copied()
            .unwrap_or(self.warnings);
        match level {
            Level::Deny => Some(Outcome::Error),
            Level::Warn => Some(Outcome::Warning),
            Level::Allow => None,
        }
    }
}

/// Codes that changed name: a configuration naming the old one is told
/// the new one. A Mago upgrade that renames a code adds a line here, as
/// the code list's test shows (`tests/codes.rs`).
pub const RENAMED: &[(&str, &str)] = &[("static-variable", "static-state")];

/// A code in `ocean.toml` that no check reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownCode {
    pub code: String,
    /// The code it was renamed to.
    pub renamed_to: Option<&'static str>,
    /// The closest known code, when one is close.
    pub closest: Option<&'static str>,
}

impl fmt::Display for UnknownCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown lint `{}`", self.code)?;
        if let Some(renamed) = self.renamed_to {
            write!(f, ": it was renamed to `{renamed}`")
        } else if let Some(closest) = self.closest {
            write!(f, ": did you mean `{closest}`?")
        } else {
            Ok(())
        }
    }
}

impl std::error::Error for UnknownCode {}

/// Every code a check can report and `ocean.toml` can set: Mago's
/// analyzer and linter codes, as the pinned Mago version has them, and
/// Ocean's lints. Sorted.
#[must_use]
pub fn known_codes() -> Vec<&'static str> {
    let mut codes = mago::codes();
    codes.extend(Lint::ALL.map(Lint::code));
    codes.sort_unstable();
    codes.dedup();
    codes
}

/// Whether `code` is known, and if not, what it may have meant.
///
/// # Errors
///
/// [`UnknownCode`] when no check reports `code`.
pub fn check_code(code: &str) -> Result<(), UnknownCode> {
    let known = known_codes();
    if known.contains(&code) {
        return Ok(());
    }
    let renamed_to = RENAMED
        .iter()
        .find(|(old, _)| *old == code)
        .map(|(_, new)| *new);
    // Close: at most a third of the name differs (two typos in
    // `unused-result`), and at least one edit is allowed.
    let limit = (code.chars().count() / 3).max(1);
    let closest = known
        .into_iter()
        .map(|candidate| (distance(code, candidate), candidate))
        .filter(|(distance, _)| *distance <= limit)
        .min()
        .map(|(_, candidate)| candidate);
    Err(UnknownCode {
        code: code.to_owned(),
        renamed_to,
        closest,
    })
}

/// The Levenshtein distance between `a` and `b`, in characters.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, a) in a.chars().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, b) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(a != *b);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        previous = current;
    }
    previous[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Range, Tool};

    fn diagnostic(severity: Severity, code: &str) -> Diagnostic {
        Diagnostic {
            tool: Tool::Analyze,
            severity,
            code: Some(code.to_owned()),
            message: String::new(),
            file: String::new(),
            range: Range::default(),
            labels: Vec::new(),
            help: None,
            notes: Vec::new(),
        }
    }

    #[test]
    fn a_level_applies_per_report_below_error_level() {
        let levels = Levels::new(
            Level::Warn,
            BTreeMap::from([
                ("blocking-call".to_owned(), Level::Deny),
                ("unused-result".to_owned(), Level::Allow),
            ]),
        )
        .expect("known codes");

        assert_eq!(
            levels.outcome(&diagnostic(Severity::Warning, "blocking-call")),
            Some(Outcome::Error)
        );
        assert_eq!(
            levels.outcome(&diagnostic(Severity::Warning, "unused-result")),
            None
        );
        // Not set: the warnings' level, for help and notes too.
        assert_eq!(
            levels.outcome(&diagnostic(Severity::Help, "static-state")),
            Some(Outcome::Warning)
        );
        // An error stays one, whatever its code's level.
        assert_eq!(
            levels.outcome(&diagnostic(Severity::Error, "unused-result")),
            Some(Outcome::Error)
        );
    }

    #[test]
    fn by_default_warnings_are_errors() {
        assert_eq!(
            Levels::default().outcome(&diagnostic(Severity::Note, "unused-result")),
            Some(Outcome::Error)
        );
    }

    #[test]
    fn an_unknown_code_names_its_new_name_or_the_closest() {
        assert_eq!(check_code("unused-result"), Ok(()));
        assert_eq!(check_code("invalid-argument"), Ok(()));
        assert_eq!(
            check_code("static-variable").map_err(|error| error.to_string()),
            Err("unknown lint `static-variable`: it was renamed to `static-state`".to_owned())
        );
        assert_eq!(
            check_code("unused-reslt").map_err(|error| error.to_string()),
            Err("unknown lint `unused-reslt`: did you mean `unused-result`?".to_owned())
        );
        assert_eq!(
            check_code("whatever").map_err(|error| error.to_string()),
            Err("unknown lint `whatever`".to_owned())
        );
        assert!(
            Levels::new(
                Level::Deny,
                BTreeMap::from([("blocking-cal".to_owned(), Level::Warn)])
            )
            .is_err()
        );
    }

    #[test]
    fn levels_parse_as_written() {
        assert_eq!("deny".parse(), Ok(Level::Deny));
        assert_eq!("warn".parse(), Ok(Level::Warn));
        assert_eq!("allow".parse(), Ok(Level::Allow));
        assert!("Deny".parse::<Level>().is_err());
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(distance("", "ab"), 2);
    }
}
