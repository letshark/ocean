//! What `sea check` prints: the diagnostics that are reported, in order
//! (file, place, code, message), in one of three formats.
//!
//! - `text`, for a person: each diagnostic with its place, labels, help
//!   and notes, then the counts;
//! - `json`, for tools: one object, `"format": 1`, which changes only
//!   with its number;
//! - `github`, workflow commands that GitHub Actions shows as annotations
//!   on the changed lines.
//!
//! The JSON report, format 1:
//!
//! ```text
//! { "format": 1, "errors": N, "warnings": N, "diagnostics": [ {
//!     "severity": "error" | "warning",   what it is after ocean.toml
//!     "level": "error" | "warning" | "help" | "note",
//!                                        what the check reported; at
//!                                        "error", ocean.toml lowers it
//!                                        only for a rule of Mago's
//!                                        linter, by the rule's code
//!                                        ("tool": "lint")
//!     "code": string | null,
//!     "message": string,
//!     "file": string,                    relative to the root, `/`;
//!                                        "" without a location
//!     "range": { "line", "column", "end_line", "end_column" },
//!                                        1-based, the end exclusive,
//!                                        columns in characters (Unicode
//!                                        scalar values, not UTF-16)
//!     "labels": [ { "primary", "file", "range", "message": string | null } ],
//!     "help": string | null,
//!     "notes": [ string ],
//!     "tool": "analyze" | "lint" } ] }
//! ```

use std::fmt::Write as _;

use ocean_analyzer::levels::Outcome;
use ocean_analyzer::{Diagnostic, Range, Severity, Tool};
use serde_json::{Value, json};

/// The JSON report's format version.
pub const JSON_FORMAT: u32 = 1;

/// How the report is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
    Github,
}

impl std::str::FromStr for Format {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            "github" => Ok(Self::Github),
            _ => Err(format!("unknown format `{value}` (text, json or github)")),
        }
    }
}

/// A diagnostic as reported.
pub type Reported = (Outcome, Diagnostic);

/// How many errors and warnings `reported` holds.
#[must_use]
pub fn counts(reported: &[Reported]) -> (usize, usize) {
    let errors = reported
        .iter()
        .filter(|(outcome, _)| *outcome == Outcome::Error)
        .count();
    (errors, reported.len() - errors)
}

/// `reported`, written in `format`.
#[must_use]
pub fn write(format: Format, reported: &[Reported]) -> String {
    match format {
        Format::Text => text(reported),
        Format::Json => json(reported),
        Format::Github => github(reported),
    }
}

const fn severity(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Error => "error",
        Outcome::Warning => "warning",
    }
}

fn plural(count: usize, one: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {one}s")
    }
}

fn place(file: &str, range: Range) -> String {
    format!("{file}:{}:{}", range.line, range.column)
}

fn text(reported: &[Reported]) -> String {
    let mut out = String::new();
    for (outcome, diagnostic) in reported {
        let code = diagnostic
            .code
            .as_deref()
            .map_or_else(String::new, |code| format!("[{code}]"));
        let _ = writeln!(out, "{}{code}: {}", severity(*outcome), diagnostic.message);
        for label in &diagnostic.labels {
            let _ = write!(out, "  --> {}", place(&label.file, label.range));
            match &label.message {
                Some(message) if label.primary => {
                    let _ = write!(out, "\n   = {message}");
                }
                Some(message) => {
                    let _ = write!(out, ": {message}");
                }
                None => {}
            }
            out.push('\n');
        }
        if let Some(help) = &diagnostic.help {
            let _ = writeln!(out, "   = help: {help}");
        }
        for note in &diagnostic.notes {
            let _ = writeln!(out, "   = note: {note}");
        }
        out.push('\n');
    }
    let (errors, warnings) = counts(reported);
    let _ = writeln!(
        out,
        "{}, {}",
        plural(errors, "error"),
        plural(warnings, "warning")
    );
    out
}

fn range(range: Range) -> Value {
    json!({
        "line": range.line,
        "column": range.column,
        "end_line": range.end_line,
        "end_column": range.end_column,
    })
}

fn json(reported: &[Reported]) -> String {
    let diagnostics: Vec<Value> = reported
        .iter()
        .map(|(outcome, diagnostic)| {
            json!({
                "severity": severity(*outcome),
                "level": match diagnostic.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    Severity::Help => "help",
                    Severity::Note => "note",
                },
                "code": diagnostic.code,
                "message": diagnostic.message,
                "file": diagnostic.file,
                "range": range(diagnostic.range),
                "labels": diagnostic.labels.iter().map(|label| json!({
                    "primary": label.primary,
                    "file": label.file,
                    "range": range(label.range),
                    "message": label.message,
                })).collect::<Vec<Value>>(),
                "help": diagnostic.help,
                "notes": diagnostic.notes,
                "tool": match diagnostic.tool {
                    Tool::Analyze => "analyze",
                    Tool::Lint => "lint",
                },
            })
        })
        .collect();
    let (errors, warnings) = counts(reported);
    let report = json!({
        "format": JSON_FORMAT,
        "errors": errors,
        "warnings": warnings,
        "diagnostics": diagnostics,
    });
    format!("{report}\n")
}

/// `value` escaped for a workflow command's message.
fn escape_data(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// `value` escaped for a workflow command's property.
fn escape_property(value: &str) -> String {
    escape_data(value).replace(':', "%3A").replace(',', "%2C")
}

fn github(reported: &[Reported]) -> String {
    let mut out = String::new();
    for (outcome, diagnostic) in reported {
        let mut properties = Vec::new();
        if !diagnostic.file.is_empty() {
            let range = diagnostic.range;
            properties.push(format!("file={}", escape_property(&diagnostic.file)));
            properties.push(format!("line={}", range.line));
            properties.push(format!("col={}", range.column));
            properties.push(format!("endLine={}", range.end_line));
            properties.push(format!("endColumn={}", range.end_column));
        }
        if let Some(code) = &diagnostic.code {
            properties.push(format!("title={}", escape_property(code)));
        }
        let mut message = diagnostic.message.clone();
        if let Some(help) = &diagnostic.help {
            let _ = write!(message, "\n{help}");
        }
        let _ = writeln!(
            out,
            "::{} {}::{}",
            severity(*outcome),
            properties.join(","),
            escape_data(&message)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use ocean_analyzer::Label;

    use super::*;

    fn reported() -> Vec<Reported> {
        let range = Range {
            line: 4,
            column: 5,
            end_line: 4,
            end_column: 16,
        };
        vec![
            (
                Outcome::Error,
                Diagnostic {
                    tool: Tool::Analyze,
                    severity: Severity::Warning,
                    code: Some("unused-result".to_owned()),
                    message: "A `Result` is discarded, so its error is ignored.".to_owned(),
                    file: "src/a.php".to_owned(),
                    range,
                    labels: vec![Label {
                        primary: true,
                        file: "src/a.php".to_owned(),
                        range,
                        message: Some("This `Result` is never used.".to_owned()),
                    }],
                    help: Some("Handle it, or add #[Allow].".to_owned()),
                    notes: Vec::new(),
                },
            ),
            (
                Outcome::Warning,
                Diagnostic {
                    tool: Tool::Lint,
                    severity: Severity::Help,
                    code: Some("no-redundant-parentheses".to_owned()),
                    message: "Redundant parentheses, 100%: a, b".to_owned(),
                    file: "src/b.php".to_owned(),
                    range: Range {
                        line: 1,
                        column: 1,
                        end_line: 1,
                        end_column: 3,
                    },
                    labels: Vec::new(),
                    help: None,
                    notes: vec!["A note.".to_owned()],
                },
            ),
        ]
    }

    #[test]
    fn text_shows_place_labels_help_notes_and_counts() {
        assert_eq!(
            write(Format::Text, &reported()),
            "error[unused-result]: A `Result` is discarded, so its error is ignored.\n  \
             --> src/a.php:4:5\n   \
             = This `Result` is never used.\n   \
             = help: Handle it, or add #[Allow].\n\n\
             warning[no-redundant-parentheses]: Redundant parentheses, 100%: a, b\n   \
             = note: A note.\n\n\
             1 error, 1 warning\n"
        );
        assert_eq!(write(Format::Text, &[]), "0 errors, 0 warnings\n");
    }

    #[test]
    fn json_is_versioned_and_complete() {
        let report: Value =
            serde_json::from_str(&write(Format::Json, &reported())).expect("valid JSON");
        assert_eq!(report["format"], 1);
        assert_eq!(
            (report["errors"].clone(), report["warnings"].clone()),
            (json!(1), json!(1))
        );
        let first = &report["diagnostics"][0];
        assert_eq!(first["severity"], "error");
        // A warning made an error by ocean.toml: its own level says so.
        assert_eq!(first["level"], "warning");
        assert_eq!(report["diagnostics"][1]["level"], "help");
        assert_eq!(first["code"], "unused-result");
        assert_eq!(
            first["range"],
            json!({"line": 4, "column": 5, "end_line": 4, "end_column": 16})
        );
        assert_eq!(
            first["labels"][0]["message"],
            "This `Result` is never used."
        );
        assert_eq!(first["help"], "Handle it, or add #[Allow].");
        assert_eq!(first["tool"], "analyze");
        assert_eq!(report["diagnostics"][1]["notes"], json!(["A note."]));
    }

    #[test]
    fn github_writes_escaped_workflow_commands() {
        assert_eq!(
            write(Format::Github, &reported()),
            "::error file=src/a.php,line=4,col=5,endLine=4,endColumn=16,title=unused-result::\
             A `Result` is discarded, so its error is ignored.%0AHandle it, or add #[Allow].\n\
             ::warning file=src/b.php,line=1,col=1,endLine=1,endColumn=3,title=no-redundant-parentheses::\
             Redundant parentheses, 100%25: a, b\n"
        );
        assert_eq!(escape_property("a:b,c"), "a%3Ab%2Cc");
    }

    #[test]
    fn formats_parse_as_written() {
        assert_eq!("text".parse(), Ok(Format::Text));
        assert_eq!("json".parse(), Ok(Format::Json));
        assert_eq!("github".parse(), Ok(Format::Github));
        assert!("sarif".parse::<Format>().is_err());
    }
}
