//! `sea check`: static analysis only, no build (ADR-0002, ADR-0008).
//!
//! ```text
//! sea check [--format text|json|github] [--profile dev] [--threads N]
//!           [--include PATH]... [PATH]...
//! ```
//!
//! Run from the application's root, where `ocean.toml` is (none: every
//! default). Checks `PATH`s (default `src`) with Mago's analyzer, Ocean's
//! rules and Mago's linter; `--include` paths, and `vendor` when it
//! exists, only provide declarations. Lint levels come from `ocean.toml`.
//!
//! Exit code: 0 when nothing is reported as an error, 1 when something
//! is, 2 when the check cannot run (arguments, `ocean.toml`, a missing
//! path, the analysis itself).

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use ocean_analyzer::levels::Levels;
use ocean_analyzer::{Analyzer, Diagnostic, Project, Tool, without_repeated_errors};

use crate::config::Config;
use crate::report::{self, Format, Reported};

pub const USAGE: &str = "sea check [--format text|json|github] [--profile dev] [--threads N] [--include PATH]... [PATH]...";

/// The options of one `sea check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub format: Format,
    pub profile: Option<String>,
    pub threads: Option<NonZeroUsize>,
    pub paths: Vec<String>,
    pub includes: Vec<String>,
}

impl Options {
    /// Reads `args`, the arguments after `check`.
    ///
    /// # Errors
    ///
    /// A message naming the argument that is wrong.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            format: Format::Text,
            profile: None,
            threads: None,
            paths: Vec::new(),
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
                "--format" => options.format = value("--format")?.parse()?,
                "--profile" => options.profile = Some(value("--profile")?),
                "--threads" => {
                    let threads = value("--threads")?;
                    options.threads =
                        Some(threads.parse().map_err(|_| {
                            format!("--threads `{threads}` is not a positive number")
                        })?);
                }
                "--include" => options.includes.push(value("--include")?),
                flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}`")),
                path => options.paths.push(path.to_owned()),
            }
        }
        if options.paths.is_empty() {
            options.paths.push("src".to_owned());
        }
        Ok(options)
    }
}

/// Why a check did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure(pub String);

/// Checks the application at `root` and returns what is reported, in
/// order.
///
/// # Errors
///
/// [`Failure`] when `ocean.toml` is not valid, a path does not exist, or
/// the analysis cannot run.
pub fn run(options: &Options, root: &Path) -> Result<Vec<Reported>, Failure> {
    let levels = levels(root, options.profile.as_deref())?;
    let project = project(root, &options.paths, &options.includes)?;

    let analyzer = Analyzer::new(options.threads).map_err(|error| Failure(error.to_string()))?;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    for tool in [Tool::Analyze, Tool::Lint] {
        diagnostics.extend(
            analyzer
                .check(root, &project, tool)
                .map_err(|error| Failure(error.to_string()))?,
        );
    }
    Ok(reported(&levels, diagnostics))
}

/// The lint levels of the application at `root`, from its `ocean.toml`
/// (none: every default), under `profile`.
///
/// # Errors
///
/// [`Failure`] when `ocean.toml` cannot be read or is not valid, or the
/// profile is unknown.
pub fn levels(root: &Path, profile: Option<&str>) -> Result<Levels, Failure> {
    let config = match std::fs::read_to_string(root.join("ocean.toml")) {
        Ok(text) => Config::parse(&text).map_err(|error| Failure(error.to_string()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(error) => return Err(Failure(format!("cannot read ocean.toml: {error}"))),
    };
    config
        .levels(profile)
        .map_err(|error| Failure(error.to_string()))
}

/// `diagnostics`, of both tools on one project, as `levels` report them,
/// in order (file, place, code, message); those a level allows are left
/// out, and so is the linter's report of a parse or semantic error the
/// analysis reports too.
pub fn reported(levels: &Levels, diagnostics: Vec<Diagnostic>) -> Vec<Reported> {
    let mut reported: Vec<Reported> = without_repeated_errors(diagnostics)
        .into_iter()
        .filter_map(|diagnostic| Some((levels.outcome(&diagnostic)?, diagnostic)))
        .collect();
    reported.sort_by(|(_, a), (_, b)| {
        (&a.file, a.range, &a.code, &a.message).cmp(&(&b.file, b.range, &b.code, &b.message))
    });
    reported
}

/// The project Mago reads: `paths` checked, `includes` and `vendor` read
/// for declarations, every path relative to `root` and passed as it is on
/// disk, so that no file is both checked and included.
///
/// A path is either checked or read for declarations: an include that is,
/// holds or is inside a checked path is refused, however either is
/// spelled, since Mago would let one win by how specific the spelling
/// looks. `vendor` is read for declarations unless a checked path is
/// inside it; a checked path that holds it, such as `.`, is checked
/// around it. Each checked path must hold a PHP file, and a file named
/// directly must be one: Mago would read any file named to it.
pub fn project(root: &Path, paths: &[String], includes: &[String]) -> Result<Project, Failure> {
    /// Each of `paths` as written, and as it is on disk.
    fn resolve_all<'a>(
        root: &Path,
        paths: &'a [String],
    ) -> Result<Vec<(&'a str, PathBuf)>, Failure> {
        paths
            .iter()
            .map(|path| Ok((path.as_str(), resolve(&root.join(path), path)?)))
            .collect()
    }
    let (paths, includes) = (resolve_all(root, paths)?, resolve_all(root, includes)?);
    for (name, include) in &includes {
        if let Some((path, _)) = paths.iter().find(|(_, path)| overlap(path, include)) {
            return Err(Failure(format!(
                "--include {name} overlaps the checked path {path}: a path is either checked or read for declarations"
            )));
        }
    }
    let mut declarations: Vec<PathBuf> = includes.into_iter().map(|(_, path)| path).collect();

    // Where `vendor` is, and what it is when it is a symlink: left out of
    // the checked paths, unless one is inside it.
    let mut holes = Vec::new();
    let vendor = resolve(root, ".")?.join("vendor");
    if vendor.is_dir() {
        let resolved = resolve(&vendor, "vendor")?;
        if !paths
            .iter()
            .any(|(_, path)| path.starts_with(&vendor) || path.starts_with(&resolved))
        {
            holes = vec![vendor.clone(), resolved];
            declarations.push(vendor);
        }
    }
    let mut checked = Vec::new();
    for (name, path) in paths {
        if path.is_file() && path.extension().is_none_or(|extension| extension != "php") {
            return Err(Failure(format!("{name} is not a PHP file")));
        }
        let pieces = if holes.iter().any(|hole| hole.starts_with(&path)) {
            without(&path, &holes)?
        } else {
            vec![path]
        };
        let mut seen = HashSet::new();
        if !pieces
            .iter()
            .any(|piece| holds_php(piece, &holes, &mut seen))
        {
            return Err(Failure(format!(
                "nothing to check in {name}: it holds no PHP file"
            )));
        }
        checked.extend(pieces);
    }
    let text = |paths: Vec<PathBuf>| {
        paths
            .into_iter()
            .map(|path| {
                path.into_os_string().into_string().map_err(|path| {
                    Failure(format!("not a UTF-8 path: {}", path.to_string_lossy()))
                })
            })
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(Project {
        paths: text(checked)?,
        includes: text(declarations)?,
    })
}

/// `path` as it is on disk: absolute, with `.`, `..` and symlinks
/// resolved. `name` is how the user wrote it.
fn resolve(path: &Path, name: &str) -> Result<PathBuf, Failure> {
    std::fs::canonicalize(path).map_err(|error| {
        Failure(if error.kind() == std::io::ErrorKind::NotFound {
            format!("no such path: {name}")
        } else {
            format!("cannot read {name}: {error}")
        })
    })
}

/// Whether `a` and `b` are the same path or one holds the other.
fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// What Mago would read in `dir` but `holes`, as resolved paths: its
/// directories and `.php` files, and the entries of those that hold a
/// hole, down to the holes.
fn without(dir: &Path, holes: &[PathBuf]) -> Result<Vec<PathBuf>, Failure> {
    let unreadable =
        |error: std::io::Error| Failure(format!("cannot read {}: {error}", dir.display()));
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(unreadable)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()
        .map_err(unreadable)?;
    entries.sort();
    let mut kept = Vec::new();
    for entry in entries {
        // A broken symlink holds nothing to read.
        let Ok(resolved) = std::fs::canonicalize(&entry) else {
            continue;
        };
        // A hole, or a symlink into one, which would be both checked and
        // included.
        if holes
            .iter()
            .any(|hole| entry.starts_with(hole) || resolved.starts_with(hole))
        {
            continue;
        }
        if holes.iter().any(|hole| hole.starts_with(&resolved)) {
            kept.extend(without(&resolved, holes)?);
        } else if resolved.is_dir()
            || entry
                .extension()
                .is_some_and(|extension| extension == "php")
        {
            // Mago reads a file it is given by name whatever it is, and
            // only `.php` files in a directory it walks.
            kept.push(resolved);
        }
    }
    Ok(kept)
}

/// Whether Mago would read a PHP file at `path`: a `.php` file, or one in
/// a directory under it, symlinks followed as Mago follows them, `holes`
/// left out. `seen` holds the directories already walked.
fn holds_php(path: &Path, holes: &[PathBuf], seen: &mut HashSet<PathBuf>) -> bool {
    let Ok(resolved) = std::fs::canonicalize(path) else {
        return false;
    };
    if holes.iter().any(|hole| resolved.starts_with(hole)) {
        return false;
    }
    if !resolved.is_dir() {
        return path.extension().is_some_and(|extension| extension == "php");
    }
    if !seen.insert(resolved.clone()) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(&resolved) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| holds_php(&entry.path(), holes, seen))
}

/// `sea check ARGS`: prints the report and returns the exit code.
pub fn main(args: &[String]) -> u8 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("usage: {USAGE}");
        return 0;
    }
    let options = match Options::parse(args) {
        Ok(options) => options,
        Err(reason) => {
            eprintln!("sea check: {reason}\nusage: {USAGE}");
            return 2;
        }
    };
    match run(&options, Path::new(".")) {
        Ok(reported) => {
            print!("{}", report::write(options.format, &reported));
            u8::from(report::counts(&reported).0 > 0)
        }
        Err(Failure(reason)) => {
            eprintln!("sea check: {reason}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn options_parse_with_defaults() {
        assert_eq!(
            parse(&[]),
            Ok(Options {
                format: Format::Text,
                profile: None,
                threads: None,
                paths: vec!["src".to_owned()],
                includes: Vec::new(),
            })
        );
        let options = parse(&[
            "--format",
            "json",
            "--profile",
            "dev",
            "--threads",
            "4",
            "--include",
            "stubs",
            "app",
            "lib",
        ])
        .expect("valid");
        assert_eq!(options.format, Format::Json);
        assert_eq!(options.profile.as_deref(), Some("dev"));
        assert_eq!(options.threads, NonZeroUsize::new(4));
        assert_eq!(options.paths, ["app", "lib"]);
        assert_eq!(options.includes, ["stubs"]);
    }

    #[test]
    fn paths_overlap_when_one_holds_the_other() {
        let path = Path::new;
        assert!(overlap(path("/app/src"), path("/app/src")));
        assert!(overlap(path("/app/src/Domain"), path("/app/src")));
        assert!(overlap(path("/app/src"), path("/app/src/Domain")));
        assert!(overlap(path("/app"), path("/app/vendor")));
        assert!(!overlap(path("/app/src"), path("/app/vendor")));
        assert!(!overlap(path("/app/src"), path("/app/srcs")));
    }

    #[test]
    fn bad_options_are_named() {
        assert_eq!(
            parse(&["--format"]),
            Err("--format needs a value".to_owned())
        );
        assert_eq!(
            parse(&["--format", "sarif"]),
            Err("unknown format `sarif` (text, json or github)".to_owned())
        );
        assert_eq!(
            parse(&["--threads", "0"]),
            Err("--threads `0` is not a positive number".to_owned())
        );
        assert_eq!(parse(&["--fix"]), Err("unknown option `--fix`".to_owned()));
    }
}
