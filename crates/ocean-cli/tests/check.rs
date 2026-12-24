//! `sea check` on small applications written to a temporary directory:
//! exit codes, `ocean.toml`'s levels and their precedence, and the three
//! formats.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_sea");

/// A function that sleeps: one `blocking-call`, a report below error
/// level, so `ocean.toml` decides what it is.
const BLOCKING: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction pause(): void\n{\n    sleep(1);\n}\n";

/// A call to a function that does not exist: a type error, always one.
const UNDEFINED: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction call(): void\n{\n    undefined_function();\n}\n";

const CLEAN: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction add(int $a, int $b): int\n{\n    return $a + $b;\n}\n";

/// A fresh application directory holding `files`.
fn application(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("ocean-sea-check-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (path, contents) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        std::fs::write(path, contents).expect("a file");
    }
    root
}

/// `sea check ARGS` in `root`: exit code, stdout, stderr.
fn sea(root: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(BIN)
        .arg("check")
        .args(args)
        .current_dir(root)
        .output()
        .expect("sea runs");
    let _ = std::fs::remove_dir_all(root);
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn clean_code_passes() {
    let root = application("clean", &[("src/Math.php", CLEAN)]);
    assert_eq!(
        sea(&root, &[]),
        (Some(0), "0 errors, 0 warnings\n".to_owned(), String::new())
    );
}

#[test]
fn warnings_are_errors_by_default() {
    let (code, out, _) = sea(&application("default", &[("src/Pause.php", BLOCKING)]), &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.starts_with("error[blocking-call]: `sleep()` blocks the worker's thread: it sleeps.\n  --> src/Pause.php:9:5\n"), "{out}");
    assert!(out.ends_with("\n1 error, 0 warnings\n"), "{out}");
}

#[test]
fn a_code_level_comes_first_then_the_profile_then_build() {
    let files = |toml: &'static str| [("src/Pause.php", BLOCKING), ("ocean.toml", toml)];
    let run = |name: &str, toml: &'static str, args: &[&str]| {
        let (code, out, err) = sea(&application(name, &files(toml)), args);
        (code, out.lines().last().unwrap_or_default().to_owned(), err)
    };

    // A code's level.
    assert_eq!(
        run("code", "[build.lints]\nblocking-call = \"warn\"\n", &[]),
        (Some(0), "0 errors, 1 warning".to_owned(), String::new())
    );
    // The profile over [build].
    let profile = "[build]\nwarnings = \"deny\"\n[profile.dev]\nwarnings = \"warn\"\n";
    assert_eq!(run("build", profile, &[]).0, Some(1));
    assert_eq!(
        run("profile", profile, &["--profile", "dev"]),
        (Some(0), "0 errors, 1 warning".to_owned(), String::new())
    );
    // A code's level over the profile.
    let both = "[build.lints]\nblocking-call = \"deny\"\n[profile.dev]\nwarnings = \"allow\"\n";
    assert_eq!(run("both", both, &["--profile", "dev"]).0, Some(1));
    // Allowed: not reported at all.
    assert_eq!(
        run("allow", "[build]\nwarnings = \"allow\"\n", &[]),
        (Some(0), "0 errors, 0 warnings".to_owned(), String::new())
    );
}

#[test]
fn a_type_error_stays_an_error() {
    let root = application(
        "type",
        &[
            ("src/Call.php", UNDEFINED),
            (
                "ocean.toml",
                "[build]\nwarnings = \"allow\"\n[build.lints]\nnon-existent-function = \"allow\"\n",
            ),
        ],
    );
    let (code, out, _) = sea(&root, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("error[non-existent-function]"), "{out}");
}

/// A constructor with six parameters: Mago's linter reports
/// `excessive-parameter-list` at its error level.
const SIX: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfinal readonly class Order\n{\n    public function __construct(\n        public int $a,\n        public int $b,\n        public int $c,\n        public int $d,\n        public int $e,\n        public int $f,\n    ) {}\n}\n";

#[test]
fn a_linter_rule_mago_reports_as_an_error_takes_its_code_s_level() {
    let run = |name: &str, toml: &'static str| {
        let (code, out, err) = sea(
            &application(name, &[("src/Order.php", SIX), ("ocean.toml", toml)]),
            &[],
        );
        (
            code,
            out.lines().last().unwrap_or_default().to_owned(),
            out,
            err,
        )
    };

    let (code, summary, out, _) = run("rule-default", "");
    assert_eq!(
        (code, summary.as_str()),
        (Some(1), "1 error, 0 warnings"),
        "{out}"
    );
    assert!(
        out.starts_with("error[excessive-parameter-list]: Parameter list is too long.\n  --> src/Order.php:9:32\n"),
        "{out}"
    );
    // The warnings' level does not lower it: only its code's does.
    let (code, summary, out, _) = run("rule-warnings", "[build]\nwarnings = \"allow\"\n");
    assert_eq!(
        (code, summary.as_str()),
        (Some(1), "1 error, 0 warnings"),
        "{out}"
    );
    let (code, summary, out, _) = run(
        "rule-warn",
        "[build.lints]\nexcessive-parameter-list = \"warn\"\n",
    );
    assert_eq!(
        (code, summary.as_str()),
        (Some(0), "0 errors, 1 warning"),
        "{out}"
    );
    assert!(
        out.starts_with("warning[excessive-parameter-list]"),
        "{out}"
    );
    let (code, summary, out, _) = run(
        "rule-allow",
        "[build.lints]\nexcessive-parameter-list = \"allow\"\n",
    );
    assert_eq!(
        (code, summary.as_str()),
        (Some(0), "0 errors, 0 warnings"),
        "{out}"
    );
}

/// A `sprintf` given fewer values than its placeholders: Mago's linter
/// reports `no-missing-format-argument`, and PHP throws
/// `ArgumentCountError` at the call.
const FORMAT: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction label(string $a): string\n{\n    return sprintf('%s and %s', $a);\n}\n";

#[test]
fn a_code_that_is_always_an_error_takes_no_level() {
    let (code, out, _) = sea(
        &application(
            "format",
            &[
                ("src/Label.php", FORMAT),
                ("ocean.toml", "[build]\nwarnings = \"allow\"\n"),
            ],
        ),
        &[],
    );
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.starts_with("error[no-missing-format-argument]"),
        "{out}"
    );
    assert!(out.ends_with("\n1 error, 0 warnings\n"), "{out}");
    for (name, lint) in [
        ("format-allow", "no-missing-format-argument"),
        ("invalid-allow", "invalid-allow"),
        ("parse", "parse"),
        ("route", "duplicate-route"),
    ] {
        let root = application(
            name,
            &[
                ("src/Label.php", FORMAT),
                (
                    "ocean.toml",
                    &format!("[build.lints]\n{lint} = \"allow\"\n"),
                ),
            ],
        );
        assert_eq!(
            sea(&root, &[]),
            (
                Some(2),
                String::new(),
                format!(
                    "sea check: ocean.toml: [build.lints] `{lint}` is always an error, so its level cannot be set\n"
                )
            )
        );
    }
}

/// A function whose parameter list does not parse.
const SYNTAX: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction oops(: int\n{\n    return 1;\n}\n";

#[test]
fn a_parse_error_is_reported_once() {
    let (code, out, _) = sea(
        &application("syntax", &[("src/Oops.php", SYNTAX)]),
        &["--format", "json"],
    );
    assert_eq!(code, Some(1), "{out}");
    let report: Value = serde_json::from_str(&out).expect("JSON");
    let diagnostics = report["diagnostics"].as_array().expect("an array");
    assert!(!diagnostics.is_empty(), "{out}");
    // The analysis's: the linter parses the file alike.
    for diagnostic in diagnostics {
        assert_eq!(
            (&diagnostic["code"], &diagnostic["tool"]),
            (&Value::from("parse"), &Value::from("analyze")),
            "{out}"
        );
    }
    assert_eq!(report["errors"], diagnostics.len(), "{out}");
}

/// A class both `final` and `abstract`: an error of Mago's semantic check,
/// which the analysis and the linter both run.
const SEMANTIC: &str =
    "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfinal abstract class Oops\n{\n}\n";

#[test]
fn a_semantic_error_is_reported_once() {
    let (code, out, _) = sea(
        &application("semantic", &[("src/Oops.php", SEMANTIC)]),
        &["--format", "json"],
    );
    assert_eq!(code, Some(1), "{out}");
    let report: Value = serde_json::from_str(&out).expect("JSON");
    let diagnostics = report["diagnostics"].as_array().expect("an array");
    let semantic: Vec<&Value> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["code"] == "semantics")
        .collect();
    // The analysis's, once.
    assert_eq!(semantic.len(), 1, "{out}");
    assert_eq!(semantic[0]["tool"], "analyze", "{out}");
}

#[test]
fn what_cannot_run_exits_2() {
    let unknown = application(
        "unknown",
        &[
            ("src/Math.php", CLEAN),
            ("ocean.toml", "[build.lints]\nblocking-cal = \"warn\"\n"),
        ],
    );
    assert_eq!(
        sea(&unknown, &[]),
        (
            Some(2),
            String::new(),
            "sea check: ocean.toml: [build.lints] unknown lint `blocking-cal`: did you mean `blocking-call`?\n".to_owned()
        )
    );
    let missing = application("missing", &[("src/Math.php", CLEAN)]);
    assert_eq!(
        sea(&missing, &["lib"]),
        (
            Some(2),
            String::new(),
            "sea check: no such path: lib\n".to_owned()
        )
    );
    let usage = application("usage", &[("src/Math.php", CLEAN)]);
    let (code, out, err) = sea(&usage, &["--format", "sarif"]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(
        err.starts_with(
            "sea check: unknown format `sarif` (text, json or github)\nusage: sea check "
        ),
        "{err}"
    );
}

#[test]
fn json_is_versioned_and_ordered() {
    let root = application(
        "json",
        &[
            ("src/B.php", BLOCKING),
            ("src/A.php", UNDEFINED),
            ("src/Math.php", CLEAN),
        ],
    );
    let (code, out, _) = sea(&root, &["--format", "json"]);
    assert_eq!(code, Some(1));
    let report: Value = serde_json::from_str(&out).expect("one JSON document");
    assert_eq!(report["format"], 1);
    assert_eq!(
        (report["errors"].as_u64(), report["warnings"].as_u64()),
        (Some(2), Some(0))
    );
    let files: Vec<&str> = report["diagnostics"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|diagnostic| diagnostic["file"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(files, ["src/A.php", "src/B.php"]);
    assert_eq!(report["diagnostics"][1]["code"], "blocking-call");
    assert_eq!(report["diagnostics"][1]["range"]["line"], 9);
    assert_eq!(report["diagnostics"][1]["range"]["column"], 5);
}

#[test]
fn github_writes_one_annotation_per_diagnostic() {
    let root = application("github", &[("src/Pause.php", BLOCKING)]);
    let (code, out, _) = sea(&root, &["--format", "github"]);
    assert_eq!(code, Some(1));
    assert!(
        out.starts_with("::error file=src/Pause.php,line=9,col=5,endLine=9,endColumn=13,title=blocking-call::`sleep()` blocks the worker's thread: it sleeps.%0AMove the work out of the request, "),
        "{out}"
    );
    assert_eq!(out.lines().count(), 1, "{out}");
}

#[test]
fn an_include_that_overlaps_a_checked_path_is_refused() {
    let refused = |name: &str, args: &[&str], include: &str, path: &str| {
        let root = application(name, &[("src/Domain/Math.php", CLEAN)]);
        assert_eq!(
            sea(&root, args),
            (
                Some(2),
                String::new(),
                format!(
                    "sea check: --include {include} overlaps the checked path {path}: a path is either checked or read for declarations\n"
                )
            ),
            "{args:?}"
        );
    };
    refused("same", &["--include", "src"], "src", "src");
    refused(
        "inner",
        &["src", "--include", "./src/Domain"],
        "./src/Domain",
        "src",
    );
    refused(
        "outer",
        &["src/Domain", "--include", "src"],
        "src",
        "src/Domain",
    );
}

/// What `sea check` says when `--include include` overlaps `path`.
fn overlaps(include: &str, path: &str) -> (Option<i32>, String, String) {
    (
        Some(2),
        String::new(),
        format!(
            "sea check: --include {include} overlaps the checked path {path}: a path is either checked or read for declarations\n"
        ),
    )
}

#[test]
fn an_include_overlaps_however_it_is_spelled() {
    let root = application("absolute", &[("src/Math.php", CLEAN)]);
    let absolute = root.join("src").to_string_lossy().into_owned();
    assert_eq!(
        sea(&root, &["src", "--include", &absolute]),
        overlaps(&absolute, "src")
    );

    let root = application("climb", &[("src/Math.php", CLEAN)]);
    let climb = format!(
        "../{}/src",
        root.file_name().expect("a name").to_string_lossy()
    );
    assert_eq!(
        sea(&root, &["src", "--include", &climb]),
        overlaps(&climb, "src")
    );

    #[cfg(unix)]
    {
        let root = application("link", &[("src/Math.php", CLEAN)]);
        std::os::unix::fs::symlink(root.join("src"), root.join("link")).expect("a symlink");
        assert_eq!(
            sea(&root, &["src", "--include", "link"]),
            overlaps("link", "src")
        );
    }
}

/// A package's function, in code that would fail the check.
const PACKAGE: &str = "<?php\n\nnamespace Acme;\n\nfunction lib(): int\n{\n    undefined_function();\n\n    return 1;\n}\n";

/// The application's call to it.
const USES_PACKAGE: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction run(): int\n{\n    return \\Acme\\lib();\n}\n";

#[test]
fn vendor_is_read_for_declarations_even_inside_a_checked_path() {
    let files = [
        ("src/Run.php", USES_PACKAGE),
        ("vendor/acme/lib.php", PACKAGE),
        ("composer.json", "{}\n"),
    ];
    let runs: [&[&str]; 4] = [&[], &["."], &["./"], &["src", "."]];
    for args in runs {
        // A directory name with a dot: Mago would rank `.`, spelled as
        // that name, as specific as a file.
        let root = application("vendor.app", &files);
        assert_eq!(
            sea(&root, args),
            (Some(0), "0 errors, 0 warnings\n".to_owned(), String::new()),
            "{args:?}"
        );
    }

    // What `.` holds beside vendor/ is still checked.
    let root = application(
        "vendor-beside",
        &[("index.php", UNDEFINED), ("vendor/acme/lib.php", PACKAGE)],
    );
    let (code, out, _) = sea(&root, &["."]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("  --> index.php:9:5\n"), "{out}");
    assert!(!out.contains("vendor/"), "{out}");
}

#[test]
fn a_check_that_reads_no_php_file_is_refused() {
    let refused = |name: &str, files: &[(&str, &str)], args: &[&str], message: &str| {
        assert_eq!(
            sea(&application(name, files), args),
            (Some(2), String::new(), format!("sea check: {message}\n")),
            "{args:?}"
        );
    };
    let nothing = |path: &str| format!("nothing to check in {path}: it holds no PHP file");
    refused(
        "empty",
        &[("src/notes.txt", "not PHP")],
        &[],
        &nothing("src"),
    );
    refused(
        "only-vendor",
        &[("vendor/acme/lib.php", PACKAGE), ("README.md", "text\n")],
        &["."],
        &nothing("."),
    );
    // Each path on its own: an empty one beside a real one.
    refused(
        "beside",
        &[("src/Math.php", CLEAN), ("empty/notes.txt", "not PHP")],
        &["src", "empty"],
        &nothing("empty"),
    );
    // Mago would read a file named to it as PHP of inline HTML.
    refused(
        "named",
        &[("src/Math.php", CLEAN), ("composer.json", "{}\n")],
        &["src", "composer.json"],
        "composer.json is not a PHP file",
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_into_vendor_stays_out_of_the_checked_paths() {
    // `deps -> vendor/acme`, as `.` is split around vendor/: its files
    // would be both checked and included, and the tools disagree.
    let root = application(
        "deps",
        &[
            ("src/Run.php", USES_PACKAGE),
            ("vendor/acme/lib.php", PACKAGE),
        ],
    );
    std::os::unix::fs::symlink(root.join("vendor/acme"), root.join("deps")).expect("a symlink");
    assert_eq!(
        sea(&root, &["."]),
        (Some(0), "0 errors, 0 warnings\n".to_owned(), String::new())
    );
}

#[test]
fn help_prints_the_usage() {
    let root = application("help", &[("src/Math.php", CLEAN)]);
    let (code, out, err) = sea(&root, &["--help"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(
        out.starts_with("usage: sea check [--format text|json|github]"),
        "{out}"
    );
}

#[test]
fn a_comment_pragma_silences_nothing() {
    let silenced = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction call(): void\n{\n    // @mago-ignore analysis:non-existent-function\n    undefined_function();\n}\n";
    let (code, out, _) = sea(&application("pragma", &[("src/Call.php", silenced)]), &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("error[comment-pragma]: Mago's comment pragmas are not read in Ocean.\n  --> src/Call.php:9:8\n"), "{out}");
    assert!(out.contains("error[non-existent-function]"), "{out}");
}

#[test]
fn a_rule_that_does_not_run_cannot_be_set() {
    let root = application(
        "off",
        &[
            ("src/Math.php", CLEAN),
            ("ocean.toml", "[build.lints]\nfile-name = \"deny\"\n"),
        ],
    );
    assert_eq!(
        sea(&root, &[]),
        (
            Some(2),
            String::new(),
            "sea check: ocean.toml: [build.lints] `file-name` is a Mago rule Ocean switches off, so a level for it would do nothing\n".to_owned()
        )
    );
}
