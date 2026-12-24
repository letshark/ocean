//! `ocean.toml`, as far as `sea check` reads it: the lint levels
//! (ADR-0002).
//!
//! ```toml
//! [build]
//! warnings = "deny"            # deny | warn | allow
//!
//! [build.lints]
//! blocking-call = "warn"
//!
//! [profile.dev]
//! warnings = "warn"
//! ```
//!
//! A code's level in `[build.lints]` comes first, then the selected
//! profile's `warnings`, then `[build]`'s; without any, warnings are
//! errors. Every key is checked: an unknown one, or an unknown lint, is
//! an error, never ignored.

use std::collections::BTreeMap;
use std::fmt;

use ocean_analyzer::levels::{CodeError, Level, Levels, check_code};

use crate::build;

/// The profiles `ocean.toml` may set and `--profile` may select.
pub const PROFILES: &[&str] = &["dev"];

/// The lint levels of an `ocean.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    warnings: Option<Level>,
    codes: BTreeMap<String, Level>,
    profiles: BTreeMap<String, Option<Level>>,
}

/// Why `ocean.toml` cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// Not TOML.
    Syntax(String),
    /// TOML, but not what `sea` reads.
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(reason) => write!(f, "ocean.toml is not valid TOML: {reason}"),
            Self::Invalid(reason) => write!(f, "ocean.toml: {reason}"),
        }
    }
}

impl std::error::Error for ConfigError {}

fn invalid(reason: impl Into<String>) -> ConfigError {
    ConfigError::Invalid(reason.into())
}

impl Config {
    /// Reads `text`, the contents of an `ocean.toml`.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] when it is not TOML, has a key `sea` does not know,
    /// or a value that is not a level.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let table: toml::Table = toml::from_str(text).map_err(|error| {
            let line = error.span().map_or(0, |span| {
                text.get(..span.start)
                    .unwrap_or_default()
                    .matches('\n')
                    .count()
                    + 1
            });
            ConfigError::Syntax(format!("line {line}: {}", error.message()))
        })?;
        let mut config = Self::default();
        for (key, value) in &table {
            match key.as_str() {
                "build" => config.build(value)?,
                "profile" => config.profiles(value)?,
                other => return Err(invalid(format!("unknown section [{other}]"))),
            }
        }
        Ok(config)
    }

    fn build(&mut self, value: &toml::Value) -> Result<(), ConfigError> {
        let table = value
            .as_table()
            .ok_or_else(|| invalid("[build] must be a table"))?;
        for (key, value) in table {
            match key.as_str() {
                "warnings" => self.warnings = Some(level("[build] warnings", value)?),
                "lints" => {
                    let lints = value
                        .as_table()
                        .ok_or_else(|| invalid("[build.lints] must be a table"))?;
                    for (code, value) in lints {
                        let level = level(&format!("[build.lints] {code}"), value)?;
                        self.codes.insert(code.clone(), level);
                    }
                }
                other => return Err(invalid(format!("unknown key `{other}` in [build]"))),
            }
        }
        Ok(())
    }

    fn profiles(&mut self, value: &toml::Value) -> Result<(), ConfigError> {
        let table = value
            .as_table()
            .ok_or_else(|| invalid("[profile] must be a table"))?;
        for (name, value) in table {
            if !PROFILES.contains(&name.as_str()) {
                return Err(invalid(format!(
                    "unknown profile [profile.{name}] (known: {})",
                    PROFILES.join(", ")
                )));
            }
            let profile = value
                .as_table()
                .ok_or_else(|| invalid(format!("[profile.{name}] must be a table")))?;
            let mut warnings = None;
            for (key, value) in profile {
                match key.as_str() {
                    "warnings" => {
                        warnings = Some(level(&format!("[profile.{name}] warnings"), value)?);
                    }
                    other => {
                        return Err(invalid(format!(
                            "unknown key `{other}` in [profile.{name}]"
                        )));
                    }
                }
            }
            self.profiles.insert(name.clone(), warnings);
        }
        Ok(())
    }

    /// The levels in force under `profile` (none: `[build]`'s).
    ///
    /// # Errors
    ///
    /// [`ConfigError`] for an unknown profile, or a lint in
    /// `[build.lints]` that is unknown (with the closest known one or its
    /// new name), does not run, or is always an error.
    pub fn levels(&self, profile: Option<&str>) -> Result<Levels, ConfigError> {
        if let Some(name) = profile
            && !PROFILES.contains(&name)
        {
            return Err(invalid(format!(
                "unknown profile `{name}` (known: {})",
                PROFILES.join(", ")
            )));
        }
        let warnings = profile
            .and_then(|name| self.profiles.get(name).copied().flatten())
            .or(self.warnings)
            .unwrap_or(Level::Deny);
        // The compiler's codes, in order with the checks': `sea build`'s
        // problems are always errors.
        for code in self.codes.keys() {
            if build::CODES.contains(&code.as_str()) {
                return Err(invalid(format!(
                    "[build.lints] {}",
                    CodeError::AlwaysError { code: code.clone() }
                )));
            }
            check_code(code).map_err(|error| invalid(format!("[build.lints] {error}")))?;
        }
        Levels::new(warnings, self.codes.clone())
            .map_err(|error| invalid(format!("[build.lints] {error}")))
    }
}

fn level(key: &str, value: &toml::Value) -> Result<Level, ConfigError> {
    value
        .as_str()
        .ok_or_else(|| "must be a string (deny, warn or allow)".to_owned())
        .and_then(str::parse)
        .map_err(|reason| invalid(format!("{key} {reason}")))
}

#[cfg(test)]
mod tests {
    use ocean_analyzer::levels::Outcome;
    use ocean_analyzer::{Diagnostic, Range, Severity, Tool};

    use super::*;

    fn warning(code: &str) -> Diagnostic {
        Diagnostic {
            tool: Tool::Analyze,
            severity: Severity::Warning,
            code: Some(code.to_owned()),
            message: String::new(),
            file: String::new(),
            range: Range::default(),
            labels: Vec::new(),
            help: None,
            notes: Vec::new(),
        }
    }

    fn outcome(text: &str, profile: Option<&str>, code: &str) -> Option<Outcome> {
        Config::parse(text)
            .expect("valid")
            .levels(profile)
            .expect("known")
            .outcome(&warning(code))
    }

    const FULL: &str = r#"
        [build]
        warnings = "deny"

        [build.lints]
        blocking-call = "warn"
        static-state = "deny"

        [profile.dev]
        warnings = "allow"
    "#;

    #[test]
    fn a_code_comes_first_then_the_profile_then_build() {
        assert_eq!(outcome(FULL, None, "blocking-call"), Some(Outcome::Warning));
        assert_eq!(outcome(FULL, None, "unused-result"), Some(Outcome::Error));
        assert_eq!(outcome(FULL, Some("dev"), "unused-result"), None);
        assert_eq!(
            outcome(FULL, Some("dev"), "static-state"),
            Some(Outcome::Error)
        );
        assert_eq!(
            outcome(FULL, Some("dev"), "blocking-call"),
            Some(Outcome::Warning)
        );
    }

    #[test]
    fn without_a_setting_warnings_are_errors() {
        assert_eq!(outcome("", None, "unused-result"), Some(Outcome::Error));
        // A profile that sets nothing falls back to [build].
        assert_eq!(
            outcome(
                "[build]\nwarnings = \"warn\"\n[profile.dev]\n",
                Some("dev"),
                "unused-result"
            ),
            Some(Outcome::Warning)
        );
    }

    #[test]
    fn every_key_is_checked() {
        let error = |text: &str| Config::parse(text).expect_err(text).to_string();
        assert_eq!(error("[routes]\n"), "ocean.toml: unknown section [routes]");
        assert_eq!(
            error("[build]\nwarning = \"deny\"\n"),
            "ocean.toml: unknown key `warning` in [build]"
        );
        assert_eq!(
            error("[build]\nwarnings = \"forbid\"\n"),
            "ocean.toml: [build] warnings `forbid` is not a level (deny, warn or allow)"
        );
        assert_eq!(
            error("[build.lints]\nunused-result = true\n"),
            "ocean.toml: [build.lints] unused-result must be a string (deny, warn or allow)"
        );
        assert_eq!(
            error("[profile.release]\nwarnings = \"warn\"\n"),
            "ocean.toml: unknown profile [profile.release] (known: dev)"
        );
        assert!(
            error("[build]\nwarnings = \"deny\"\n[build\n")
                .starts_with("ocean.toml is not valid TOML: line 3: "),
            "{}",
            error("[build]\nwarnings = \"deny\"\n[build\n")
        );
    }

    #[test]
    fn an_unknown_lint_or_profile_is_refused_with_a_hint() {
        let levels = |text: &str, profile| {
            Config::parse(text)
                .expect("valid")
                .levels(profile)
                .map(|_| ())
                .map_err(|error| error.to_string())
        };
        assert_eq!(
            levels("[build.lints]\nunused-reslt = \"warn\"\n", None),
            Err("ocean.toml: [build.lints] unknown lint `unused-reslt`: did you mean `unused-result`?".to_owned())
        );
        assert_eq!(
            levels("[build.lints]\nstatic-variable = \"warn\"\n", None),
            Err("ocean.toml: [build.lints] unknown lint `static-variable`: it was renamed to `static-state`".to_owned())
        );
        assert_eq!(
            levels("", Some("prod")),
            Err("ocean.toml: unknown profile `prod` (known: dev)".to_owned())
        );
    }

    #[test]
    fn a_code_that_is_always_an_error_takes_no_level() {
        let levels = |text: &str| {
            Config::parse(text)
                .expect("valid")
                .levels(None)
                .map(|_| ())
                .map_err(|error| error.to_string())
        };
        for code in ["duplicate-route", "invalid-allow", "parse"] {
            assert_eq!(
                levels(&format!("[build.lints]\n{code} = \"warn\"\n")),
                Err(format!(
                    "ocean.toml: [build.lints] `{code}` is always an error, so its level cannot be set"
                ))
            );
        }
        // In order with the other codes.
        assert_eq!(
            levels("[build.lints]\naaa = \"warn\"\nduplicate-route = \"warn\"\n"),
            Err("ocean.toml: [build.lints] unknown lint `aaa`".to_owned())
        );
    }
}
