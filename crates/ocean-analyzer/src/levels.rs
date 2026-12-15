//! Lint levels (ADR-0002): what a diagnostic becomes once `ocean.toml` is
//! applied. A report at warning, help or note level takes its code's
//! level, or else the warnings' level, which is the selected profile's or,
//! without one, `[build]`'s. A report at Mago's error level is an error:
//! a type or syntax error, `invalid-allow`, and the rest of the analysis's
//! and Ocean's. But for a rule of Mago's linter, whose code's level, when
//! `ocean.toml` sets one, applies whatever Mago's level for it (Mago
//! reports `too-many-methods`, `no-eval` and others as errors); without
//! one, it stays an error, and the warnings' level does not lower it.
//! Some codes are always errors ([`always_errors`]): `ocean.toml` refuses
//! a level for one.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use crate::{Diagnostic, Lint, Severity, Tool, mago};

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
    /// The codes set in `codes` that are rules of Mago's linter.
    rules: BTreeSet<String>,
}

impl Default for Levels {
    /// Warnings are errors, with no code set (ADR-0002).
    fn default() -> Self {
        Self {
            warnings: Level::Deny,
            codes: BTreeMap::new(),
            rules: BTreeSet::new(),
        }
    }
}

impl Levels {
    /// The levels with `warnings` for reports below error level and
    /// `codes` for theirs.
    ///
    /// # Errors
    ///
    /// [`CodeError`] for the first code that no check reports.
    pub fn new(warnings: Level, codes: BTreeMap<String, Level>) -> Result<Self, CodeError> {
        for code in codes.keys() {
            check_code(code)?;
        }
        let linter = mago::codes().rules;
        let rules = codes
            .keys()
            .filter(|code| linter.contains(&code.as_str()))
            .cloned()
            .collect();
        Ok(Self {
            warnings,
            codes,
            rules,
        })
    }

    /// What `diagnostic` is reported as, or `None` when it is not.
    #[must_use]
    pub fn outcome(&self, diagnostic: &Diagnostic) -> Option<Outcome> {
        let code = diagnostic.code.as_deref();
        let set = code.and_then(|code| self.codes.get(code)).copied();
        let level = if diagnostic.severity == Severity::Error {
            match (set, code) {
                (Some(level), Some(code))
                    if diagnostic.tool == Tool::Lint && self.rules.contains(code) =>
                {
                    level
                }
                _ => return Some(Outcome::Error),
            }
        } else {
            set.unwrap_or(self.warnings)
        };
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

/// Why `ocean.toml` cannot set a code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeError {
    /// No check knows the code.
    Unknown {
        code: String,
        /// The code it was renamed to.
        renamed_to: Option<&'static str>,
        /// The closest code that is reported, when one is close.
        closest: Option<&'static str>,
    },
    /// A linter rule that does not run in Ocean: a level would do nothing.
    NotRun {
        code: String,
        /// Whether Ocean switches it off ([`switched_off`]), rather than
        /// Mago leaving it off.
        by_ocean: bool,
    },
    /// A code that is always an error ([`always_errors`], or a problem of
    /// `sea build`'s compiler).
    AlwaysError { code: String },
}

impl fmt::Display for CodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown {
                code,
                renamed_to,
                closest,
            } => {
                write!(f, "unknown lint `{code}`")?;
                if let Some(renamed) = renamed_to {
                    write!(f, ": it was renamed to `{renamed}`")
                } else if let Some(closest) = closest {
                    write!(f, ": did you mean `{closest}`?")
                } else {
                    Ok(())
                }
            }
            Self::NotRun { code, by_ocean } => write!(
                f,
                "`{code}` is {}, so a level for it would do nothing",
                if *by_ocean {
                    "a Mago rule Ocean switches off"
                } else {
                    "a Mago rule that Mago leaves off and Ocean does not turn on"
                }
            ),
            Self::AlwaysError { code } => {
                write!(f, "`{code}` is always an error, so its level cannot be set")
            }
        }
    }
}

impl std::error::Error for CodeError {}

/// Every code a check can report and `ocean.toml` names: Mago's analyzer
/// codes and the linter rules Ocean runs, as the pinned Mago version has
/// them, and Ocean's lints. Sorted. Those of [`always_errors`] among them
/// cannot be set.
#[must_use]
pub fn known_codes() -> Vec<&'static str> {
    let mut codes = mago::codes().reported;
    codes.extend(Lint::ALL.map(Lint::code));
    codes.sort_unstable();
    codes.dedup();
    codes
}

/// The linter rules that do not run in Ocean, whose codes `ocean.toml`
/// refuses. Sorted.
#[must_use]
pub fn not_run_codes() -> Vec<&'static str> {
    let mut codes = mago::codes().not_run;
    codes.sort_unstable();
    codes
}

/// The linter rules Ocean switches off (ADR-0008).
#[must_use]
pub fn switched_off() -> &'static [&'static str] {
    &mago::OFF
}

/// The codes of the checks that are always errors, whatever `ocean.toml`
/// says (ADR-0002): the parser's, `no-missing-format-argument`, and
/// Ocean's own errors, such as `invalid-allow`.
#[must_use]
pub fn always_errors() -> &'static [&'static str] {
    &mago::ALWAYS_ERRORS
}

/// Whether `ocean.toml` can set `code`, and if not, why.
///
/// # Errors
///
/// [`CodeError`] when no check reports `code`, or it is always an error.
pub fn check_code(code: &str) -> Result<(), CodeError> {
    if always_errors().contains(&code) {
        return Err(CodeError::AlwaysError {
            code: code.to_owned(),
        });
    }
    let known = known_codes();
    if known.contains(&code) {
        return Ok(());
    }
    if not_run_codes().contains(&code) {
        return Err(CodeError::NotRun {
            code: code.to_owned(),
            by_ocean: switched_off().contains(&code),
        });
    }
    let renamed_to = RENAMED
        .iter()
        .find(|(old, _)| *old == code)
        .map(|(_, new)| *new);
    // Close: at most a third of the name differs (two typos in
    // `unused-result`), and at least one edit is allowed. Only codes that
    // are reported and can be set are suggested.
    let limit = (code.chars().count() / 3).max(1);
    let closest = known
        .into_iter()
        .filter(|candidate| !always_errors().contains(candidate))
        .map(|candidate| (distance(code, candidate), candidate))
        .filter(|(distance, _)| *distance <= limit)
        .min()
        .map(|(_, candidate)| candidate);
    Err(CodeError::Unknown {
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
    fn a_linter_rule_takes_its_code_s_level_whatever_mago_s() {
        let levels = Levels::new(
            Level::Allow,
            BTreeMap::from([
                ("too-many-methods".to_owned(), Level::Allow),
                ("excessive-parameter-list".to_owned(), Level::Warn),
                ("no-eval".to_owned(), Level::Deny),
                ("invalid-argument".to_owned(), Level::Allow),
            ]),
        )
        .expect("known codes");
        let lint = |code: &str| Diagnostic {
            tool: Tool::Lint,
            ..diagnostic(Severity::Error, code)
        };
        assert_eq!(levels.outcome(&lint("too-many-methods")), None);
        assert_eq!(
            levels.outcome(&lint("excessive-parameter-list")),
            Some(Outcome::Warning)
        );
        assert_eq!(levels.outcome(&lint("no-eval")), Some(Outcome::Error));
        // Not set: an error, though the warnings are allowed.
        assert_eq!(
            levels.outcome(&lint("too-many-properties")),
            Some(Outcome::Error)
        );
        // Only a rule's code: what the linter reports of a file it cannot
        // parse (`syntax`, `parse`, `semantics`) is no rule's.
        assert_eq!(levels.outcome(&lint("syntax")), Some(Outcome::Error));
        assert_eq!(
            levels.outcome(&lint("invalid-argument")),
            Some(Outcome::Error)
        );
        // The analysis's errors stay errors, whatever their code's level.
        assert_eq!(
            levels.outcome(&diagnostic(Severity::Error, "invalid-argument")),
            Some(Outcome::Error)
        );
        assert_eq!(
            levels.outcome(&diagnostic(Severity::Error, "too-many-methods")),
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
    fn a_rule_that_does_not_run_is_refused_and_never_suggested() {
        assert_eq!(
            check_code("file-name").map_err(|error| error.to_string()),
            Err(
                "`file-name` is a Mago rule Ocean switches off, so a level for it would do nothing"
                    .to_owned()
            )
        );
        assert_eq!(
            check_code("ambiguous-constant-access").map_err(|error| error.to_string()),
            Err("`ambiguous-constant-access` is a Mago rule that Mago leaves off and Ocean does not turn on, so a level for it would do nothing".to_owned())
        );
        for code in switched_off() {
            assert_eq!(
                check_code(code),
                Err(CodeError::NotRun {
                    code: (*code).to_owned(),
                    by_ocean: true
                })
            );
        }
        let known = known_codes();
        let not_run = not_run_codes();
        assert!(
            not_run.len() > switched_off().len(),
            "Mago leaves some rules off too"
        );
        for code in &not_run {
            assert!(!known.contains(code), "{code} is both");
            if !switched_off().contains(code) {
                assert!(matches!(
                    check_code(code),
                    Err(CodeError::NotRun {
                        by_ocean: false,
                        ..
                    })
                ));
            }
        }
        // A typo of a rule that does not run is not led to it.
        match check_code("file-nam") {
            Err(CodeError::Unknown { closest, .. }) => assert_ne!(closest, Some("file-name")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_code_that_is_always_an_error_is_refused_and_never_suggested() {
        assert_eq!(
            check_code("no-missing-format-argument").map_err(|error| error.to_string()),
            Err(
                "`no-missing-format-argument` is always an error, so its level cannot be set"
                    .to_owned()
            )
        );
        for code in always_errors() {
            assert_eq!(
                check_code(code),
                Err(CodeError::AlwaysError {
                    code: (*code).to_owned()
                })
            );
            assert!(
                Levels::new(
                    Level::Deny,
                    BTreeMap::from([((*code).to_owned(), Level::Allow)])
                )
                .is_err()
            );
        }
        // Rather than an unrelated code (`invalid-throw`).
        assert_eq!(
            check_code("invalid-allow"),
            Err(CodeError::AlwaysError {
                code: "invalid-allow".to_owned()
            })
        );
        match check_code("no-missing-format-argumen") {
            Err(CodeError::Unknown { closest, .. }) => {
                assert_ne!(closest, Some("no-missing-format-argument"));
            }
            other => panic!("{other:?}"),
        }
        // Still a rule that runs, reported and kept an error.
        let levels = Levels::new(Level::Allow, BTreeMap::new()).expect("no codes");
        let report = Diagnostic {
            tool: Tool::Lint,
            ..diagnostic(Severity::Error, "no-missing-format-argument")
        };
        assert_eq!(levels.outcome(&report), Some(Outcome::Error));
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
