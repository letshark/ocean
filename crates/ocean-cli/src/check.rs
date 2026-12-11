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

use std::num::NonZeroUsize;
use std::path::Path;

use ocean_analyzer::{Analyzer, Diagnostic, Project, Tool};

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
    let config = match std::fs::read_to_string(root.join("ocean.toml")) {
        Ok(text) => Config::parse(&text).map_err(|error| Failure(error.to_string()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(error) => return Err(Failure(format!("cannot read ocean.toml: {error}"))),
    };
    let levels = config
        .levels(options.profile.as_deref())
        .map_err(|error| Failure(error.to_string()))?;
    for path in options.paths.iter().chain(&options.includes) {
        if !root.join(path).exists() {
            return Err(Failure(format!("no such path: {path}")));
        }
    }
    // A path is either checked or read for declarations: Mago would let an
    // include win and check nothing there.
    for include in &options.includes {
        if let Some(path) = options
            .paths
            .iter()
            .find(|path| overlap(root, path, include))
        {
            return Err(Failure(format!(
                "--include {include} overlaps the checked path {path}: a path is either checked or read for declarations"
            )));
        }
    }
    let mut includes = options.includes.clone();
    if root.join("vendor").is_dir()
        && !includes
            .iter()
            .any(|include| overlap(root, include, "vendor"))
        && !options
            .paths
            .iter()
            .any(|path| overlap(root, path, "vendor"))
    {
        includes.push("vendor".to_owned());
    }
    let project = Project {
        paths: options.paths.clone(),
        includes,
    };

    let analyzer = Analyzer::new(options.threads).map_err(|error| Failure(error.to_string()))?;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    for tool in [Tool::Analyze, Tool::Lint] {
        diagnostics.extend(
            analyzer
                .check(root, &project, tool)
                .map_err(|error| Failure(error.to_string()))?,
        );
    }
    let mut reported: Vec<Reported> = diagnostics
        .into_iter()
        .filter_map(|diagnostic| Some((levels.outcome(&diagnostic)?, diagnostic)))
        .collect();
    reported.sort_by(|(_, a), (_, b)| {
        (&a.file, a.range, &a.code, &a.message).cmp(&(&b.file, b.range, &b.code, &b.message))
    });
    Ok(reported)
}

/// Whether `a` and `b` (relative to `root`) are the same path or one holds
/// the other, compared after `.` and `..` are applied.
fn overlap(root: &Path, a: &str, b: &str) -> bool {
    let normal = |path: &str| {
        let mut parts: Vec<std::path::Component<'_>> = Vec::new();
        for component in Path::new(path).components() {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir
                    if parts
                        .last()
                        .is_some_and(|last| matches!(last, std::path::Component::Normal(_))) =>
                {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
        root.join(parts.iter().collect::<std::path::PathBuf>())
    };
    let (a, b) = (normal(a), normal(b));
    a.starts_with(&b) || b.starts_with(&a)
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
        let root = Path::new("/app");
        assert!(overlap(root, "src", "src"));
        assert!(overlap(root, "src", "./src/"));
        assert!(overlap(root, "src", "src/../src"));
        assert!(overlap(root, "src/Domain", "src"));
        assert!(overlap(root, ".", "vendor"));
        assert!(!overlap(root, "src", "vendor"));
        assert!(!overlap(root, "src", "../../src"));
        assert!(!overlap(root, "src", "srcs"));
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
