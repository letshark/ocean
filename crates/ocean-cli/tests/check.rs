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
