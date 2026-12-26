//! The `ocean` extension's stubs (`stubs/ocean.php`, ADR-0021) are part of
//! every analysis: code that calls the extension is checked against them
//! with no `vendor/` and no include, and the package's own copy in
//! `vendor/` changes nothing.

use std::path::{Path, PathBuf};

use ocean_analyzer::{Analyzer, Diagnostic, Project, Tool};

/// A workspace in a fresh temporary directory, removed on drop.
struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ocean-analyzer-stubs-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(path, text).expect("the file is written");
        }
        Self(dir)
    }

    /// `src` checked, `includes` read for declarations, as `sea` passes
    /// `vendor` and its `--include` paths.
    fn analyze(&self, includes: &[&str]) -> Vec<Diagnostic> {
        Analyzer::new(None)
            .expect("threads")
            .analyze(
                &self.0,
                &Project {
                    paths: vec!["src".to_owned()],
                    includes: includes.iter().map(|&include| include.to_owned()).collect(),
                },
            )
            .expect("the analysis runs")
            .diagnostics
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate is in crates/ of the repository")
}

/// Calls the extension as the framework will: the result is a string.
const USES: &str = r"<?php

declare(strict_types=1);

namespace App;

final readonly class Uses
{
    public function version(): string
    {
        return \Ocean\Ext\version();
    }

    public function length(): int
    {
        return \strlen(\Ocean\Ext\version());
    }
}
";

/// `(code, line)` of each of the analysis's diagnostics.
fn codes(diagnostics: &[Diagnostic]) -> Vec<(String, u32)> {
    diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.tool == Tool::Analyze)
        .map(|diagnostic| {
            (
                diagnostic.code.clone().unwrap_or_default(),
                diagnostic.range.line,
            )
        })
        .collect()
}

#[test]
fn the_extension_is_declared_without_vendor_or_include() {
    let workspace = Workspace::new("plain", &[("src/Uses.php", USES)]);
    let diagnostics = workspace.analyze(&[]);
    assert_eq!(codes(&diagnostics), [], "{diagnostics:#?}");
}

#[test]
fn a_function_the_stubs_lack_or_a_wrong_type_is_reported() {
    let workspace = Workspace::new(
        "wrong",
        &[(
            "src/Wrong.php",
            r"<?php

declare(strict_types=1);

namespace App;

final readonly class Wrong
{
    public function missing(): string
    {
        return \Ocean\Ext\missing();
    }

    public function number(): int
    {
        return \Ocean\Ext\version();
    }
}
",
        )],
    );
    let diagnostics = workspace.analyze(&[]);
    let found = codes(&diagnostics);
    // Line 11: no such function in the stubs. Line 16: version() exists,
    // and is a string, not the int the method returns.
    assert!(
        found
            .iter()
            .any(|(code, line)| code == "non-existent-function" && *line == 11),
        "{diagnostics:#?}"
    );
    let line_16: Vec<&str> = found
        .iter()
        .filter(|(_, line)| *line == 16)
        .map(|(code, _)| code.as_str())
        .collect();
    assert!(
        !line_16.is_empty() && !line_16.contains(&"non-existent-function"),
        "{diagnostics:#?}"
    );
}

#[test]
fn the_package_s_copy_in_vendor_changes_nothing() {
    let stubs = std::fs::read_to_string(repository().join("stubs/ocean.php")).expect("the stubs");
    let workspace = Workspace::new(
        "vendor",
        &[
            ("src/Uses.php", USES),
            ("vendor/letshark/ocean/stubs/ocean.php", &stubs),
        ],
    );
    let diagnostics = workspace.analyze(&["vendor"]);
    assert_eq!(codes(&diagnostics), [], "{diagnostics:#?}");
}
