//! The fixture corpora that gate every Mago upgrade (ADR-0008): 25 files
//! of PHP 8.5 in `fixtures/php85`, and the cases of Ocean's rules in
//! `fixtures/rules`, each an `*.ok.php` that is valid or a `*.bad.php` with
//! errors. Both checks run over all of them, and every issue reported must
//! be expected by an annotation on its line:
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
//! instead of drifting past them. Failures are listed per line, with what
//! was reported and what was annotated there, so a code Mago renamed reads
//! as one change. A `*.bad.php` without any `expect` or `gap` fails: it
//! would check nothing.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ocean_analyzer::{Analyzer, Project, Range, Tool};

const KINDS: [&str; 3] = ["expect", "gap", "false-positive"];

/// The annotations of one line, by code.
#[derive(Debug, Default)]
struct Annotated {
    expect: BTreeMap<String, usize>,
    gap: BTreeMap<String, String>,
    false_positive: BTreeMap<String, String>,
}

/// What was reported on one line, by code: how often, and the first
/// message.
type Reported = BTreeMap<String, (usize, String)>;

/// A file relative to the workspace, and a 1-based line (0: no location).
type Location = (String, u32);

/// The totals of a corpus, so a change to it is deliberate.
#[derive(Debug, PartialEq, Eq)]
struct Totals {
    files: usize,
    expected: usize,
    gaps: usize,
    false_positives: usize,
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The rules' fixtures, relative to the repository.
const RULES: &str = "crates/ocean-analyzer/tests/fixtures/rules";

/// The repository root. The rules' fixtures are checked from there, so
/// `src/` (Ocean\Result, Ocean\Lint\Allow) provides the framework's
/// declarations, as `vendor/` will in an application.
fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate is in crates/ of the repository")
}

/// One annotation: its kind, codes and reason.
type Annotation<'a> = (&'a str, Vec<&'a str>, Option<&'a str>);

/// The annotations on `line`: each `//` followed by `expect:`, `gap:` or
/// `false-positive:`, up to the next one, so a line can carry an `expect`
/// for one tool and a `gap` for another, and a `//` that starts none (a
/// URL) is not one.
fn annotations_on(line: &str) -> Vec<Annotation<'_>> {
    let markers: Vec<(usize, &str, usize)> = line
        .match_indices("//")
        .filter_map(|(at, _)| {
            let after = &line[at + 2..];
            let comment = after.trim_start();
            let kind = KINDS.into_iter().find(|kind| {
                comment
                    .strip_prefix(kind)
                    .is_some_and(|rest| rest.starts_with(':'))
            })?;
            let codes = at + 2 + (after.len() - comment.len()) + kind.len() + 1;
            Some((at, kind, codes))
        })
        .collect();
    markers
        .iter()
        .enumerate()
        .map(|(index, &(_, kind, start))| {
            let end = markers.get(index + 1).map_or(line.len(), |next| next.0);
            let text = &line[start..end];
            let (codes, reason) = match text.split_once('(') {
                Some((codes, reason)) => (codes, reason.trim_end().strip_suffix(')')),
                None => (text, None),
            };
            let codes = codes
                .split(',')
                .map(str::trim)
                .filter(|code| !code.is_empty())
                .collect();
            (kind, codes, reason)
        })
        .collect()
}

/// The annotations of `files` (relative to `workspace`), by location.
fn annotations(
    workspace: &Path,
    files: &[String],
) -> Result<BTreeMap<Location, Annotated>, String> {
    let mut found: BTreeMap<Location, Annotated> = BTreeMap::new();
    for file in files {
        let text = std::fs::read_to_string(workspace.join(file))
            .map_err(|error| format!("{file}: {error}"))?;
        let mut checks = false;
        for (index, line) in text.lines().enumerate() {
            let at = u32::try_from(index + 1).map_err(|_| format!("{file}: too many lines"))?;
            for (kind, codes, reason) in annotations_on(line) {
                if codes.is_empty() {
                    return Err(format!("{file}:{at}: `// {kind}:` without codes"));
                }
                if kind != "expect" && reason.is_none() {
                    return Err(format!("{file}:{at}: `// {kind}:` needs a (reason)"));
                }
                checks |= kind != "false-positive";
                let line = found.entry((file.clone(), at)).or_default();
                for code in codes {
                    let reason = reason.unwrap_or_default().to_owned();
                    match kind {
                        "expect" => *line.expect.entry(code.to_owned()).or_default() += 1,
                        "gap" => {
                            line.gap.insert(code.to_owned(), reason);
                        }
                        _ => {
                            line.false_positive.insert(code.to_owned(), reason);
                        }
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

fn times(count: usize) -> String {
    if count == 1 {
        "1 time".to_owned()
    } else {
        format!("{count} times")
    }
}

/// What does not match on one line, or nothing.
fn problems(annotated: &Annotated, reported: &Reported) -> Vec<String> {
    let mut problems = Vec::new();
    for (code, (count, _)) in reported {
        if let Some(reason) = annotated.gap.get(code) {
            problems.push(format!(
                "{code}: a known gap is reported now ({reason}); update the annotation"
            ));
        } else if !annotated.false_positive.contains_key(code) {
            // A known false positive is accepted however often it is
            // reported; anything else must match its `expect` count.
            let expected = annotated.expect.get(code).copied().unwrap_or(0);
            if expected != *count {
                problems.push(format!(
                    "{code}: reported {}, expected {expected}",
                    times(*count)
                ));
            }
        }
    }
    for (code, expected) in &annotated.expect {
        if !reported.contains_key(code) {
            problems.push(format!(
                "{code}: expected {}, not reported",
                times(*expected)
            ));
        }
    }
    for (code, reason) in &annotated.false_positive {
        if !reported.contains_key(code) {
            problems.push(format!(
                "{code}: a known false positive is no longer reported ({reason}); update the annotation"
            ));
        }
    }
    problems
}

/// One failure: the line, what was reported and annotated there, and what
/// does not match.
fn describe(
    location: &Location,
    annotated: &Annotated,
    reported: &Reported,
    problems: &[String],
) -> String {
    let mut text = match location {
        (file, 0) if file.is_empty() => "(an issue without a location)".to_owned(),
        (file, line) => format!("{file}:{line}"),
    };
    let reported: Vec<String> = reported
        .iter()
        .map(|(code, (count, message))| match count {
            1 => format!("{code} ({message})"),
            _ => format!("{code} x{count} ({message})"),
        })
        .collect();
    let mut annotations: Vec<String> = annotated
        .expect
        .iter()
        .map(|(code, count)| match count {
            1 => format!("expect {code}"),
            _ => format!("expect {code} x{count}"),
        })
        .collect();
    annotations.extend(
        annotated
            .gap
            .iter()
            .map(|(code, reason)| format!("gap {code} ({reason})")),
    );
    annotations.extend(
        annotated
            .false_positive
            .iter()
            .map(|(code, reason)| format!("false-positive {code} ({reason})")),
    );
    let none = || "nothing".to_owned();
    let _ = write!(
        text,
        "\n    reported:  {}\n    annotated: {}",
        if reported.is_empty() {
            none()
        } else {
            reported.join("; ")
        },
        if annotations.is_empty() {
            none()
        } else {
            annotations.join("; ")
        },
    );
    for problem in problems {
        let _ = write!(text, "\n    - {problem}");
    }
    text
}

/// Runs both checks over `directory` (relative to `workspace`) and
/// compares every line with its annotations; panics with every failure.
fn verify(analyzer: &Analyzer, workspace: &Path, directory: &str, includes: &[&str]) -> Totals {
    let mut files: Vec<String> = std::fs::read_dir(workspace.join(directory))
        .expect("the fixture directory")
        .map(|entry| {
            format!(
                "{directory}/{}",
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
    let annotations = annotations(workspace, &files).unwrap_or_else(|error| panic!("{error}"));

    let project = Project {
        paths: vec![directory.to_owned()],
        includes: includes.iter().map(|&include| include.to_owned()).collect(),
    };
    let mut reported: BTreeMap<Location, Reported> = BTreeMap::new();
    for tool in [Tool::Analyze, Tool::Lint] {
        let diagnostics = analyzer
            .check(workspace, &project, tool)
            .unwrap_or_else(|error| panic!("{tool:?}: {error}"));
        for diagnostic in diagnostics {
            let code = diagnostic.code.unwrap_or_else(|| "?".to_owned());
            let entry = reported
                .entry((diagnostic.file, diagnostic.range.line))
                .or_default()
                .entry(code)
                .or_insert((0, format!("{tool:?}: {}", diagnostic.message)));
            entry.0 += 1;
        }
    }

    let none = Annotated::default();
    let empty = Reported::new();
    let mut locations: Vec<&Location> = annotations.keys().chain(reported.keys()).collect();
    locations.sort();
    locations.dedup();
    let failures: Vec<String> = locations
        .into_iter()
        .filter_map(|location| {
            let annotated = annotations.get(location).unwrap_or(&none);
            let reported = reported.get(location).unwrap_or(&empty);
            let problems = problems(annotated, reported);
            (!problems.is_empty()).then(|| describe(location, annotated, reported, &problems))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} {}:\n{}",
        failures.len(),
        if failures.len() == 1 {
            "line fails"
        } else {
            "lines fail"
        },
        failures.join("\n"),
    );

    Totals {
        files: files.len(),
        expected: annotations
            .values()
            .flat_map(|line| line.expect.values())
            .sum(),
        gaps: annotations.values().map(|line| line.gap.len()).sum(),
        false_positives: annotations
            .values()
            .map(|line| line.false_positive.len())
            .sum(),
    }
}

#[test]
fn mago_reports_exactly_what_the_php85_fixtures_annotate() {
    let analyzer = Analyzer::new(None).expect("the analysis threads start");
    let totals = verify(&analyzer, &fixtures(), "php85", &[]);

    // The corpus as ADR-0008 records it (29 issues from Mago), plus what
    // Ocean's rules find in it (the backtick's `blocking-call`, two
    // `static-state` writes), so a change to it is deliberate.
    assert_eq!(
        totals,
        Totals {
            files: 25,
            expected: 32,
            gaps: 3,
            false_positives: 4
        }
    );
}

#[test]
fn oceans_rules_report_exactly_what_their_fixtures_annotate() {
    let analyzer = Analyzer::new(None).expect("the analysis threads start");
    let totals = verify(&analyzer, repository(), RULES, &["src"]);

    assert_eq!(
        totals,
        Totals {
            files: 8,
            expected: 111,
            gaps: 2,
            false_positives: 0
        }
    );
}

#[test]
fn a_finding_carries_its_range_labels_and_help() {
    let analyzer = Analyzer::new(None).expect("the analysis threads start");
    let project = Project {
        paths: vec![format!("{RULES}/unused_result.bad.php")],
        includes: vec!["src".to_owned()],
    };
    let diagnostics = analyzer
        .check(repository(), &project, Tool::Analyze)
        .expect("the check runs");
    // `    charge(10); // expect: unused-result`, the first one.
    let discarded = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_deref() == Some("unused-result"))
        .expect("an unused-result");

    assert_eq!(discarded.file, format!("{RULES}/unused_result.bad.php"));
    assert_eq!(
        discarded.range,
        Range {
            line: 44,
            column: 5,
            end_line: 44,
            end_column: 16
        }
    );
    let label = &discarded.labels[0];
    assert!(label.primary);
    assert_eq!(
        (label.file.as_str(), label.range),
        (discarded.file.as_str(), discarded.range)
    );
    assert!(
        label.message.as_deref().is_some_and(|message| {
            message.starts_with("This `Ocean\\Result<") && message.ends_with("` is never used.")
        }),
        "{:?}",
        label.message
    );
    assert_eq!(
        discarded.help.as_deref(),
        Some(
            "Handle the result (`match`, return it, or pass it on), or add #[Allow('unused-result', reason: '...')] to the function or its class (a closure needs its own)."
        )
    );
}

#[test]
fn annotations_parse_as_written() {
    assert_eq!(
        annotations_on("    return match ($e) { // expect: match-not-exhaustive"),
        [("expect", vec!["match-not-exhaustive"], None)]
    );
    assert_eq!(
        annotations_on("$x = 1; // expect: a, a"),
        [("expect", vec!["a", "a"], None)]
    );
    assert_eq!(
        annotations_on("// gap: clone-with (not checked against properties)"),
        [(
            "gap",
            vec!["clone-with"],
            Some("not checked against properties")
        )]
    );
    assert_eq!(
        annotations_on("f(); // false-positive: a, b (reason (nested))"),
        [("false-positive", vec!["a", "b"], Some("reason (nested)"))]
    );
    // A `//` earlier on the line, in a URL, does not hide the annotation.
    assert_eq!(
        annotations_on("$u = 'https://example.com/'; // expect: invalid-argument"),
        [("expect", vec!["invalid-argument"], None)]
    );
    // Two on one line: an issue of one tool, a known gap of another.
    assert_eq!(
        annotations_on(
            "C::$n = 0; // expect: static-state // gap: invalid-property-write (not enforced)"
        ),
        [
            ("expect", vec!["static-state"], None),
            ("gap", vec!["invalid-property-write"], Some("not enforced"))
        ]
    );
    // Without codes: parsed, then refused by `annotations`.
    assert_eq!(
        annotations_on("f(); // expect:"),
        [("expect", vec![], None)]
    );
    assert_eq!(annotations_on("// a comment"), Vec::<Annotation>::new());
    assert_eq!(
        annotations_on("$a = 'no comment';"),
        Vec::<Annotation>::new()
    );
}

#[test]
fn a_line_that_does_not_match_reads_as_one_change() {
    let annotated = Annotated {
        expect: BTreeMap::from([("old-code".to_owned(), 1)]),
        gap: BTreeMap::from([("guessed".to_owned(), "a reason".to_owned())]),
        ..Annotated::default()
    };
    let reported = Reported::from([("new-code".to_owned(), (1, "Analyze: a message".to_owned()))]);
    let problems = problems(&annotated, &reported);
    assert_eq!(
        problems,
        [
            "new-code: reported 1 time, expected 0",
            "old-code: expected 1 time, not reported"
        ]
    );
    assert_eq!(
        describe(
            &("php85/a.bad.php".to_owned(), 7),
            &annotated,
            &reported,
            &problems
        ),
        "php85/a.bad.php:7\n    \
         reported:  new-code (Analyze: a message)\n    \
         annotated: expect old-code; gap guessed (a reason)\n    \
         - new-code: reported 1 time, expected 0\n    \
         - old-code: expected 1 time, not reported"
    );
    assert!(
        describe(&(String::new(), 0), &Annotated::default(), &reported, &[])
            .starts_with("(an issue without a location)\n")
    );
}

#[test]
fn an_annotation_without_codes_is_refused() {
    let directory = std::env::temp_dir().join(format!("ocean-corpus-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("a temporary directory");
    std::fs::write(directory.join("empty.bad.php"), "<?php\nf(); // expect:\n").expect("a fixture");
    let refused = annotations(&directory, &["empty.bad.php".to_owned()]);
    std::fs::remove_dir_all(&directory).expect("the temporary directory is removed");
    assert_eq!(
        refused.err().as_deref(),
        Some("empty.bad.php:2: `// expect:` without codes")
    );
}
