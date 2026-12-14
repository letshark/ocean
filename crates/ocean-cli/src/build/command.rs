//! `sea build`: checks the application, compiles it, and writes the
//! artifact the runtime boots from (ADR-0002, plan step 14).
//!
//! ```text
//! sea build [--out DIR] [--profile dev] [--include PATH]...
//! ```
//!
//! Run from the application's root, where `ocean.toml` is (none: every
//! default). The layout is a convention: the classes in `src/`, Composer's
//! autoloader at `vendor/autoload.php`, the artifact written to `build/`
//! (`--out`). `--include` paths, and `vendor`, only provide declarations,
//! as for `sea check`.
//!
//! Gate 1, in order; whatever stops it writes nothing:
//! 1. `src` is checked as `sea check` checks it, with the same levels
//!    (`--profile`): what is reported is printed, and an error stops it.
//! 2. The compiler reads the model; each [`Problem`] is an error.
//! 3. The generated PHP is written to a directory beside the output and
//!    checked: every report is an error, but for Mago's size rules
//!    ([`super::SIZE_RULES`]).
//!
//! The manifest is written into that directory last, and the directory
//! then takes the output's place: an output that exists is replaced only
//! when it is an artifact (it has a manifest) or empty.
//!
//! The build id is the first 16 hex characters of the blake3 hash of the
//! route table and the generated files as they read with the id left
//! empty: builds that write the same share an id, and builds that do not,
//! never (but by a hash collision).
//!
//! Exit code: 0 when built, 1 when gate 1 stops the build, 2 when it
//! cannot run (arguments, `ocean.toml`, a missing path or autoloader, the
//! file system, the analysis itself).

use std::fs;
use std::path::{Component, Path, PathBuf};

use ocean_analyzer::levels::{Levels, Outcome};
use ocean_analyzer::model::Class;
use ocean_analyzer::{Analyzer, Diagnostic, Label, Severity, Tool};
use ocean_artifact::{MANIFEST_FILE, Manifest};

use super::{Options as Compile, Output, Problem, compile, is_size_report};
use crate::check::{self, Failure};
use crate::report::{self, Format, Reported};

pub const USAGE: &str = "sea build [--out DIR] [--profile dev] [--include PATH]...";

/// Where the application's classes are.
const SOURCE: &str = "src";

/// Composer's autoloader, relative to the application's root.
const AUTOLOAD: &str = "vendor/autoload.php";

/// The worker script, in the artifact.
const WORKER: &str = "worker.php";

/// The options of one `sea build`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The artifact directory, relative to the root or absolute.
    pub out: String,
    pub profile: Option<String>,
    pub includes: Vec<String>,
}

impl Options {
    /// Reads `args`, the arguments after `build`.
    ///
    /// # Errors
    ///
    /// A message naming the argument that is wrong.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            out: "build".to_owned(),
            profile: None,
            includes: Vec::new(),
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let mut value = |name: &str| {
                args.next()
                    .cloned()
                    .ok_or_else(|| format!("{name} needs a value"))
            };
            match arg.as_str() {
                "--out" => options.out = value("--out")?,
                "--profile" => options.profile = Some(value("--profile")?),
                "--include" => options.includes.push(value("--include")?),
                flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}`")),
                path => return Err(format!("unexpected argument `{path}`")),
            }
        }
        Ok(options)
    }
}

/// Which step of gate 1 stopped the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The check of `src` reported an error.
    Check,
    /// The compiler found problems.
    Compile,
    /// The generated PHP did not pass the check.
    Generated,
}

/// What a build did.
#[derive(Debug)]
pub enum Built {
    /// The artifact is in place.
    Written {
        build: String,
        routes: usize,
        /// The warnings of the check of `src`.
        reported: Vec<Reported>,
        /// The old artifact, when it could not be removed after the new one
        /// took its place, and why.
        left: Option<(PathBuf, String)>,
    },
    /// Gate 1 stopped it: nothing was written.
    Stopped { stop: Stop, reported: Vec<Reported> },
}

/// Builds the application at `root`.
///
/// # Errors
///
/// [`Failure`] when the build cannot run: arguments, `ocean.toml`, a
/// missing path or autoloader, the file system, the analysis.
pub fn run(options: &Options, root: &Path) -> Result<Built, Failure> {
    let levels = check::levels(root, options.profile.as_deref())?;
    let root = resolve(root, ".")?;
    let autoload = root.join(AUTOLOAD);
    if !autoload.is_file() {
        return Err(Failure(format!(
            "no Composer autoloader at {AUTOLOAD}: run composer install"
        )));
    }
    let out = output(&root, &options.out)?;
    let worker_autoload = relative(&out, &autoload).ok_or_else(|| {
        Failure(format!(
            "--out {}: the artifact must be on the same file system root as the application",
            options.out
        ))
    })?;

    // 1. The source, as sea check checks it.
    let analyzer = Analyzer::new(None).map_err(|error| Failure(error.to_string()))?;
    let (mut reported, classes) = check_source(&analyzer, &root, &levels, &options.includes)?;
    if report::counts(&reported).0 > 0 {
        return Ok(Built::Stopped {
            stop: Stop::Check,
            reported,
        });
    }

    // 2. The compiler, once to find the id, then with it.
    let compiled = |build: String| {
        compile(
            &classes,
            &Compile {
                build,
                autoload: worker_autoload.clone(),
            },
        )
    };
    let draft = match compiled(String::new()) {
        Ok(draft) => draft,
        Err(problems) => {
            reported.extend(
                problems
                    .into_iter()
                    .map(|problem| (Outcome::Error, diagnostic(problem))),
            );
            return Ok(Built::Stopped {
                stop: Stop::Compile,
                reported,
            });
        }
    };
    let build = build_id(&draft);
    let output = compiled(build.clone()).map_err(|_| {
        Failure("the compiler refused with a build id what it compiled without one".to_owned())
    })?;

    // 3. The generated PHP, beside the output, then checked.
    let partial = sibling(&out, "sea-build");
    let checked = write_partial(&partial, &output)
        .and_then(|()| check_generated(&analyzer, &root, &partial, options));
    let refused = match checked {
        Ok(refused) => refused,
        Err(failure) => {
            let _ = fs::remove_dir_all(&partial);
            return Err(failure);
        }
    };
    if !refused.is_empty() {
        let _ = fs::remove_dir_all(&partial);
        // The default levels: every report is an error.
        reported.extend(check::reported(&Levels::default(), refused));
        return Ok(Built::Stopped {
            stop: Stop::Generated,
            reported,
        });
    }

    // The manifest last, then the directory takes the output's place.
    let manifest = Manifest {
        build: build.clone(),
        worker: WORKER.to_owned(),
        routes: output.routes.clone(),
    };
    if let Err(error) = ocean_artifact::write(&partial, &manifest) {
        let _ = fs::remove_dir_all(&partial);
        return Err(Failure(error.to_string()));
    }
    let left = replace(&out, &partial, &options.out)?;
    Ok(Built::Written {
        build,
        routes: output.routes.len(),
        reported,
        left,
    })
}

/// Checks `src` as `sea check` does, under `levels`: what is reported, and
/// the model of the application's classes.
fn check_source(
    analyzer: &Analyzer,
    root: &Path,
    levels: &Levels,
    includes: &[String],
) -> Result<(Vec<Reported>, Vec<Class>), Failure> {
    let source = check::project(root, &[SOURCE.to_owned()], includes)?;
    let analysis = analyzer
        .analyze(root, &source)
        .map_err(|error| Failure(error.to_string()))?;
    let mut diagnostics = analysis.diagnostics;
    diagnostics.extend(
        analyzer
            .check(root, &source, Tool::Lint)
            .map_err(|error| Failure(error.to_string()))?,
    );
    Ok((check::reported(levels, diagnostics), analysis.classes))
}

/// Checks the generated PHP in `partial`, with `src` and the includes for
/// declarations: what it reports but Mago's size rules, each named where
/// it would have been written.
fn check_generated(
    analyzer: &Analyzer,
    root: &Path,
    partial: &Path,
    options: &Options,
) -> Result<Vec<Diagnostic>, Failure> {
    let mut includes = options.includes.clone();
    includes.push(SOURCE.to_owned());
    let generated = check::project(root, &[text(partial)?], &includes)?;
    let mut refused = Vec::new();
    for tool in [Tool::Analyze, Tool::Lint] {
        refused.extend(
            analyzer
                .check(root, &generated, tool)
                .map_err(|error| Failure(error.to_string()))?
                .into_iter()
                .filter(|diagnostic| !is_size_report(diagnostic))
                .map(|diagnostic| in_output(diagnostic, root, partial, &options.out)),
        );
    }
    Ok(refused)
}

/// `path` resolved: absolute, with `.`, `..` and symlinks resolved. `name`
/// is how the user wrote it.
fn resolve(path: &Path, name: &str) -> Result<PathBuf, Failure> {
    fs::canonicalize(path).map_err(|error| {
        Failure(if error.kind() == std::io::ErrorKind::NotFound {
            format!("no such path: {name}")
        } else {
            format!("cannot read {name}: {error}")
        })
    })
}

/// The output directory `out`, resolved: its parent must exist, and it
/// must not be the root, hold `src` or be inside it.
fn output(root: &Path, out: &str) -> Result<PathBuf, Failure> {
    // `.`, `..` or a root names no directory of its own (a path ending in
    // `.` is read without it, so the last name is looked at as written).
    let path = root.join(out);
    let (Some(Component::Normal(_)), Some(parent), Some(name)) = (
        Path::new(out).components().next_back(),
        path.parent(),
        path.file_name(),
    ) else {
        return Err(Failure(format!("--out {out} does not name a directory")));
    };
    let resolved = resolve(parent, out)?.join(name);
    let source = resolve(&root.join(SOURCE), SOURCE)?;
    if resolved == root || resolved.starts_with(&source) || source.starts_with(&resolved) {
        return Err(Failure(format!(
            "--out {out} would replace the application or its {SOURCE}"
        )));
    }
    Ok(resolved)
}

/// The path from the directory `from` to `to`, both resolved, with `/`
/// between names; `None` when they share no root (another drive) or a
/// name is not UTF-8.
fn relative(from: &Path, to: &Path) -> Option<String> {
    let from: Vec<Component> = from.components().collect();
    let to: Vec<Component> = to.components().collect();
    if from.first() != to.first() {
        return None;
    }
    let common = from
        .iter()
        .zip(&to)
        .take_while(|(from, to)| from == to)
        .count();
    let mut names = vec![".."; from.len() - common];
    for component in &to[common..] {
        names.push(component.as_os_str().to_str()?);
    }
    Some(names.join("/"))
}

/// The build id of what the compiler wrote with the id left empty.
pub(super) fn build_id(draft: &Output) -> String {
    let mut hasher = blake3::Hasher::new();
    // Each field after its length, so no two tables or file sets read the
    // same.
    let mut field = |bytes: &[u8]| {
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    field(&(draft.routes.len() as u64).to_le_bytes());
    for route in &draft.routes {
        field(route.method().as_bytes());
        field(route.path().as_bytes());
        field(route.action().as_bytes());
    }
    for (name, contents) in &draft.files {
        field(name.as_bytes());
        field(contents.as_bytes());
    }
    hasher.finalize().to_hex()[..16].to_owned()
}

/// A path beside `out`, named after it and this process.
fn sibling(out: &Path, what: &str) -> PathBuf {
    let name = out
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    out.with_file_name(format!(".{name}.{what}-{}", std::process::id()))
}

fn text(path: &Path) -> Result<String, Failure> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Failure(format!("not a UTF-8 path: {}", path.display())))
}

/// Writes the generated files into `partial`, a fresh directory.
fn write_partial(partial: &Path, output: &Output) -> Result<(), Failure> {
    let failed =
        |error: std::io::Error| Failure(format!("cannot write {}: {error}", partial.display()));
    if partial.exists() {
        fs::remove_dir_all(partial).map_err(failed)?;
    }
    fs::create_dir(partial).map_err(failed)?;
    for (name, contents) in &output.files {
        fs::write(partial.join(name), contents).map_err(failed)?;
    }
    Ok(())
}

/// Puts `partial` in `out`'s place. An `out` that exists must be an
/// artifact or empty; it is removed once `partial` is in place, and when
/// that fails, it is returned with why.
fn replace(out: &Path, partial: &Path, name: &str) -> Result<Option<(PathBuf, String)>, Failure> {
    let refuse = |reason: String| {
        let _ = fs::remove_dir_all(partial);
        Err(Failure(reason))
    };
    let old = match fs::symlink_metadata(out) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return refuse(format!("cannot read {name}: {error}")),
        Ok(metadata) if !metadata.is_dir() => {
            return refuse(format!("{name} exists and is not a directory"));
        }
        Ok(_) => {
            let empty = match fs::read_dir(out) {
                Ok(mut entries) => entries.next().is_none(),
                Err(error) => return refuse(format!("cannot read {name}: {error}")),
            };
            if !empty && !out.join(MANIFEST_FILE).is_file() {
                return refuse(format!(
                    "{name} exists and is not an artifact (it has no {MANIFEST_FILE}): sea build replaces only an artifact or an empty directory"
                ));
            }
            let old = sibling(out, "sea-old");
            if let Err(error) = fs::rename(out, &old) {
                return refuse(format!("cannot move {name} aside: {error}"));
            }
            Some(old)
        }
    };
    if let Err(error) = fs::rename(partial, out) {
        if let Some(old) = &old {
            let _ = fs::rename(old, out);
        }
        return refuse(format!("cannot move the new artifact to {name}: {error}"));
    }
    Ok(old.and_then(|old| match fs::remove_dir_all(&old) {
        Ok(()) => None,
        Err(error) => Some((old, error.to_string())),
    }))
}

/// `diagnostic`, reported on a file of `partial`, with that file named
/// where it would have been written, in `out` as the user wrote it.
fn in_output(mut diagnostic: Diagnostic, root: &Path, partial: &Path, out: &str) -> Diagnostic {
    let rename = |file: &mut String| {
        if let Ok(rest) = root.join(&*file).strip_prefix(partial) {
            *file = format!(
                "{}/{}",
                out.trim_end_matches(['/', '\\']),
                rest.to_string_lossy().replace('\\', "/")
            );
        }
    };
    rename(&mut diagnostic.file);
    for label in &mut diagnostic.labels {
        rename(&mut label.file);
    }
    diagnostic
}

/// A compiler problem as a diagnostic: an error, at its place in the
/// source, with its related places. A problem with no place (the
/// application has no route) has no location. The text report, the only
/// one `sea build` writes, does not show the tool.
fn diagnostic(problem: Problem) -> Diagnostic {
    let mut labels = Vec::new();
    if !problem.place.file.is_empty() {
        labels.push(Label {
            primary: true,
            file: problem.place.file.clone(),
            range: problem.place.range,
            message: None,
        });
    }
    labels.extend(problem.related.into_iter().map(|(place, what)| Label {
        primary: false,
        file: place.file,
        range: place.range,
        message: Some(what),
    }));
    Diagnostic {
        tool: Tool::Analyze,
        severity: Severity::Error,
        code: Some(problem.code.to_owned()),
        message: problem.message,
        file: problem.place.file,
        range: problem.place.range,
        labels,
        help: problem.help,
        notes: Vec::new(),
    }
}

/// `sea build ARGS`: builds, prints what is reported, and returns the
/// exit code.
pub fn main(args: &[String]) -> u8 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("usage: {USAGE}");
        return 0;
    }
    let options = match Options::parse(args) {
        Ok(options) => options,
        Err(reason) => {
            eprintln!("sea build: {reason}\nusage: {USAGE}");
            return 2;
        }
    };
    match run(&options, Path::new(".")) {
        Ok(Built::Written {
            build,
            routes,
            reported,
            left,
        }) => {
            if !reported.is_empty() {
                print!("{}", report::write(Format::Text, &reported));
            }
            if let Some((old, why)) = left {
                eprintln!(
                    "sea build: the old artifact was moved to {} and could not be removed: {why}",
                    old.display()
                );
            }
            println!(
                "built {build} in {}: {routes} {}",
                options.out,
                if routes == 1 { "route" } else { "routes" }
            );
            0
        }
        Ok(Built::Stopped { stop, reported }) => {
            print!("{}", report::write(Format::Text, &reported));
            eprintln!(
                "sea build: {}; nothing was written",
                match stop {
                    Stop::Check => "the application does not pass the check",
                    Stop::Compile => "the application cannot be compiled",
                    Stop::Generated => "the generated PHP does not pass the check",
                }
            );
            1
        }
        Err(Failure(reason)) => {
            eprintln!("sea build: {reason}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use ocean_analyzer::Range;
    use ocean_analyzer::model::Place;
    use ocean_artifact::Route;

    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn options_parse_with_defaults() {
        assert_eq!(
            parse(&[]),
            Ok(Options {
                out: "build".to_owned(),
                profile: None,
                includes: Vec::new(),
            })
        );
        assert_eq!(
            parse(&[
                "--out",
                "dist",
                "--profile",
                "dev",
                "--include",
                "a",
                "--include",
                "b"
            ]),
            Ok(Options {
                out: "dist".to_owned(),
                profile: Some("dev".to_owned()),
                includes: vec!["a".to_owned(), "b".to_owned()],
            })
        );
        assert_eq!(parse(&["--out"]), Err("--out needs a value".to_owned()));
        assert_eq!(parse(&["--fix"]), Err("unknown option `--fix`".to_owned()));
        assert_eq!(parse(&["src"]), Err("unexpected argument `src`".to_owned()));
    }

    #[test]
    fn the_autoloader_is_named_from_the_artifact() {
        let root = std::env::temp_dir();
        let autoload = root.join("app/vendor/autoload.php");
        assert_eq!(
            relative(&root.join("app/build"), &autoload).as_deref(),
            Some("../vendor/autoload.php")
        );
        assert_eq!(
            relative(&root.join("app/out/nested/build"), &autoload).as_deref(),
            Some("../../../vendor/autoload.php")
        );
        assert_eq!(
            relative(&root.join("elsewhere"), &autoload).as_deref(),
            Some("../app/vendor/autoload.php")
        );
        assert_eq!(
            relative(Path::new("relative"), Path::new("/absolute")),
            None
        );
    }

    fn output(routes: &[(&str, &str)], container: &str) -> Output {
        Output {
            routes: routes
                .iter()
                .map(|(path, action)| Route::new("GET", path, action).expect("a route"))
                .collect(),
            files: vec![("Container.php", container.to_owned())],
        }
    }

    #[test]
    fn the_build_id_follows_what_is_written() {
        let one = build_id(&output(&[("/a", "App\\A"), ("/b", "App\\B")], "<?php"));
        assert_eq!(one.len(), 16);
        assert!(one.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(
            one,
            build_id(&output(&[("/a", "App\\A"), ("/b", "App\\B")], "<?php"))
        );
        for other in [
            // Two routes' Actions swapped: the runtime would send each to
            // the other's code.
            output(&[("/a", "App\\B"), ("/b", "App\\A")], "<?php"),
            output(&[("/a", "App\\A")], "<?php"),
            output(&[("/a", "App\\A"), ("/b", "App\\B")], "<?php "),
        ] {
            assert_ne!(one, build_id(&other));
        }
    }

    #[test]
    fn a_problem_without_a_place_has_no_location() {
        let problem = Problem::new("no-route", &Place::default(), "No route.").help("Add one.");
        let without = diagnostic(problem);
        assert_eq!(
            (
                without.file.as_str(),
                without.labels.len(),
                without.help.as_deref()
            ),
            ("", 0, Some("Add one."))
        );
        assert_eq!(
            report::write(Format::Text, &[(Outcome::Error, without)]),
            "error[no-route]: No route.\n   = help: Add one.\n\n1 error, 0 warnings\n"
        );

        let place = |line| Place {
            file: "src/A.php".to_owned(),
            range: Range {
                line,
                column: 1,
                end_line: line,
                end_column: 4,
            },
        };
        let problem =
            Problem::new("duplicate-route", &place(3), "Twice.").related(&place(9), "The first.");
        assert_eq!(
            report::write(Format::Text, &[(Outcome::Error, diagnostic(problem))]),
            "error[duplicate-route]: Twice.\n  --> src/A.php:3:1\n  --> src/A.php:9:1: The first.\n\n1 error, 0 warnings\n"
        );
    }
}
