//! The fixture corpus that gates every Mago upgrade (ADR-0008): 25 files
//! of PHP 8.5, carried over from spike S5, each an `*.ok.php` that is valid
//! or a `*.bad.php` with errors. Both checks run over all of them, and
//! every issue reported must be expected by an annotation on its line:
//!
//! ```text
//! // expect: code[, code]                   reported on this line, as many
//!                                           times as listed
//! // gap: code (reason)                     an error Mago is known to miss
//! // false-positive: code[, code] (reason)  valid code Mago is known to
//!                                           report
//! ```
//!
//! A known gap that Mago starts to report, or a known false positive it
//! stops reporting, fails too, so an upgrade updates the annotations
//! instead of drifting past them. A `*.bad.php` without any `expect` or
//! `gap` fails: it would check nothing.

use std::collections::BTreeMap;
use std::path::Path;

use ocean_analyzer::{Project, Tool, check, configure_threads};

const DIRECTORY: &str = "php85";

/// Expected counts, known gaps and known false positives, keyed
/// `file:line:code`.
#[derive(Default)]
struct Annotations {
    expect: BTreeMap<String, usize>,
    gap: BTreeMap<String, String>,
    false_positive: BTreeMap<String, String>,
}

fn fixtures() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The `kind: codes (reason)` of an annotation comment on `line`, if any.
fn annotation(line: &str) -> Option<(&str, Vec<&str>, Option<&str>)> {
    let comment = line[line.find("//")? + 2..].trim_start();
    let (kind, rest) = ["expect", "gap", "false-positive"]
        .into_iter()
        .find_map(|kind| Some((kind, comment.strip_prefix(kind)?.strip_prefix(':')?)))?;
    let (codes, reason) = match rest.split_once('(') {
        Some((codes, reason)) => (codes, reason.trim_end().strip_suffix(')')),
        None => (rest, None),
    };
    let codes = codes
        .split(',')
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .collect();
    Some((kind, codes, reason))
}

fn annotations(files: &[String]) -> Result<Annotations, String> {
    let mut found = Annotations::default();
    for file in files {
        let text = std::fs::read_to_string(fixtures().join(file))
            .map_err(|error| format!("{file}: {error}"))?;
        let mut checks = false;
        for (index, line) in text.lines().enumerate() {
            let Some((kind, codes, reason)) = annotation(line) else {
                continue;
            };
            let at = index + 1;
            if kind != "expect" && reason.is_none() {
                return Err(format!("{file}:{at}: a {kind} annotation needs a (reason)"));
            }
            checks |= kind != "false-positive";
            for code in codes {
                let key = format!("{file}:{at}:{code}");
                let reason = reason.unwrap_or_default().to_owned();
                match kind {
                    "expect" => *found.expect.entry(key).or_default() += 1,
                    "gap" => {
                        found.gap.insert(key, reason);
                    }
                    _ => {
                        found.false_positive.insert(key, reason);
                    }
                }
            }
        }
        if file.ends_with(".bad.php") && !checks {
            return Err(format!(
                "{file}: a bad fixture without `expect` or `gap` checks nothing"
            ));
        }
    }
    Ok(found)
}

#[test]
fn mago_reports_exactly_what_the_fixtures_annotate() {
    // The pool may already exist when other tests ran first.
    let _ = configure_threads(None);

    let mut files: Vec<String> = std::fs::read_dir(fixtures().join(DIRECTORY))
        .expect("the fixture directory")
        .map(|entry| {
            format!(
                "{DIRECTORY}/{}",
                entry.expect("an entry").file_name().to_string_lossy()
            )
        })
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension == "php")
        })
        .collect();
    files.sort();
    assert_eq!(files.len(), 25, "{files:?}");
    let annotations = annotations(&files).unwrap_or_else(|error| panic!("{error}"));

    // Both checks over the whole directory, counted per file, line and code.
    let project = Project {
        paths: vec![DIRECTORY.to_owned()],
        includes: Vec::new(),
    };
    let mut reported: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for tool in [Tool::Analyze, Tool::Lint] {
        let diagnostics =
            check(&fixtures(), &project, tool).unwrap_or_else(|error| panic!("{tool:?}: {error}"));
        for diagnostic in diagnostics {
            let code = diagnostic.code.as_deref().unwrap_or("?");
            let key = format!("{}:{}:{code}", diagnostic.file, diagnostic.line);
            let entry = reported
                .entry(key)
                .or_insert((0, format!("{tool:?}: {}", diagnostic.message)));
            entry.0 += 1;
        }
    }

    let mut failures = Vec::new();
    for (key, (count, message)) in &reported {
        if annotations.gap.contains_key(key) {
            failures.push(format!(
                "{key}: a known gap is reported now; update the annotation ({message})"
            ));
        } else if !annotations.false_positive.contains_key(key) {
            // A known false positive is accepted however often it is
            // reported; anything else must match its `expect` count.
            let expected = annotations.expect.get(key).copied().unwrap_or(0);
            if expected != *count {
                failures.push(format!(
                    "{key}: reported {count} times, expected {expected} ({message})"
                ));
            }
        }
    }
    for (key, expected) in &annotations.expect {
        if !reported.contains_key(key) {
            failures.push(format!("{key}: expected {expected} times, not reported"));
        }
    }
    for (key, reason) in &annotations.false_positive {
        if !reported.contains_key(key) {
            failures.push(format!("{key}: a known false positive is no longer reported ({reason}); update the annotation"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );

    // The corpus as spike S5 left it, so a change to it is deliberate.
    let expected: usize = annotations.expect.values().sum();
    assert_eq!(
        (
            expected,
            annotations.gap.len(),
            annotations.false_positive.len()
        ),
        (29, 3, 4),
        "expected issues, known gaps, known false positives"
    );
}

#[test]
fn annotations_parse_as_written() {
    assert_eq!(
        annotation("    return match ($e) { // expect: match-not-exhaustive"),
        Some(("expect", vec!["match-not-exhaustive"], None))
    );
    assert_eq!(
        annotation("$x = 1; // expect: a, a"),
        Some(("expect", vec!["a", "a"], None))
    );
    assert_eq!(
        annotation("// gap: clone-with (not checked against properties)"),
        Some((
            "gap",
            vec!["clone-with"],
            Some("not checked against properties")
        ))
    );
    assert_eq!(
        annotation("f(); // false-positive: a, b (reason (nested))"),
        Some(("false-positive", vec!["a", "b"], Some("reason (nested)")))
    );
    assert_eq!(annotation("// a comment"), None);
    assert_eq!(annotation("$a = 'no comment';"), None);
}
