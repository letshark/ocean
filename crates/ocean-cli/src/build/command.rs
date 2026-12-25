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
//! Before gate 1, the `letshark/ocean` Composer installed must be exactly
//! `sea`'s version ([`super::version`]); another version cannot run the
//! build.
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
//! when it is an artifact (its `manifest.json` is Ocean's) or empty, and
//! one that is not is refused before anything else is done. Where
//! the output cannot be moved (a directory of a lower image layer, under
//! overlayfs), its files are replaced in place, the manifest last, with a
//! marker ([`REPLACING`]) in it meanwhile, so a build stopped there leaves
//! an output the next one replaces.
//!
//! One build at a time writes an output: a lock file beside it
//! (`.<out>.sea-lock`, released when the process ends, however it ends)
//! holds the others off, and whoever holds it removes what a build killed
//! midway left beside the output. One thing it moves back instead: the old
//! artifact a build killed between its two renames had moved aside, while
//! the output is missing.
//!
//! The build id is the first 16 hex characters of the blake3 hash of the
//! route table and the generated files as they read with the id left
//! empty: builds that write the same share an id, and builds that do not,
//! never (but by a hash collision).
//!
//! Exit code: 0 when built, 1 when gate 1 stops the build, 2 when it
//! cannot run (arguments, `ocean.toml`, a missing path or autoloader,
//! another version of `letshark/ocean`, the file system, the analysis
//! itself).

use std::fs;
use std::path::{Component, Path, PathBuf};

use ocean_analyzer::levels::{Levels, Outcome};
use ocean_analyzer::model::Class;
use ocean_analyzer::{Analyzer, Diagnostic, Label, Severity, Tool};
use ocean_artifact::{MANIFEST_FILE, Manifest};

use super::{Options as Compile, Output, Problem, compile, is_size_report, version};
use crate::check::{self, Failure};
use crate::report::{self, Format, Reported};

pub const USAGE: &str = "sea build [--out DIR] [--profile dev] [--include PATH]...";

/// Where the application's classes are.
const SOURCE: &str = "src";

/// Composer's autoloader, relative to the application's root.
const AUTOLOAD: &str = "vendor/autoload.php";

/// The worker script, in the artifact.
const WORKER: &str = "worker.php";

/// In an artifact being replaced in place: written before the old files
/// go and removed after the new manifest is in, so an output a build was
/// stopped in the middle of is still `sea build`'s to replace.
const REPLACING: &str = ".sea-replacing";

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
/// missing path or autoloader, another version of `letshark/ocean`, the
/// file system, the analysis.
pub fn run(options: &Options, root: &Path) -> Result<Built, Failure> {
    let levels = check::levels(root, options.profile.as_deref())?;
    let root = resolve(root, ".")?;
    let autoload = root.join(AUTOLOAD);
    if !autoload.is_file() {
        return Err(Failure(format!(
            "no Composer autoloader at {AUTOLOAD}: run composer install"
        )));
    }
    // Before anything is written: a letshark/ocean of another version
    // would build an artifact the runtime refuses.
    version::check(&root)?;
    let out = output(&root, &options.out)?;
    let worker_autoload = relative(&out, &autoload).ok_or_else(|| {
        Failure(format!(
            "--out {}: the artifact must be on the same file system root as the application",
            options.out
        ))
    })?;
    // Before the lock is taken and leftovers go: an output this build
    // would refuse at the end is refused now, with nothing changed.
    check_output(&out, &options.out).map_err(Failure)?;
    let _lock = Lock::take(&out, &options.out)?;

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

/// The name of a path beside `out`, named after it: `.<out>.<what>`.
fn beside_name(out: &Path, what: &str) -> String {
    let name = out
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    format!(".{name}.{what}")
}

/// A path beside `out`, named after it: `.<out>.<what>`.
fn beside(out: &Path, what: &str) -> PathBuf {
    out.with_file_name(beside_name(out, what))
}

/// A directory beside `out`, named after it and this process.
fn sibling(out: &Path, what: &str) -> PathBuf {
    beside(out, &format!("{what}-{}", std::process::id()))
}

/// The lock on an output, held for a whole build; its file is removed
/// when it is dropped, and the lock is released then or when the process
/// ends.
struct Lock {
    path: PathBuf,
    _file: fs::File,
}

impl Lock {
    /// Takes the lock on `out`, moves back an old artifact a build moved
    /// aside ([`restore`]), then removes what else earlier builds that did
    /// not finish left beside it. `name` is `out` as the user wrote it.
    fn take(out: &Path, name: &str) -> Result<Self, Failure> {
        let path = beside(out, "sea-lock");
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| Failure(format!("cannot lock {name}: {error}")))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(Failure(format!("another sea build is writing {name}")));
            }
            Err(fs::TryLockError::Error(error)) => {
                return Err(Failure(format!("cannot lock {name}: {error}")));
            }
        }
        let lock = Self { path, _file: file };
        restore(out, name)?;
        // Held: whatever else is named like this build's own directories
        // is what a build that did not finish left.
        let prefixes = [beside_name(out, "sea-build-"), beside_name(out, "sea-old-")];
        for entry in beside_entries(out)? {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if prefixes
                .iter()
                .any(|prefix| file_name.starts_with(prefix.as_str()))
            {
                // A directory as this build makes them, or anything else
                // by that name: a file, or a symlink, removed itself.
                let removed = match entry.file_type() {
                    Ok(kind) if kind.is_dir() => fs::remove_dir_all(entry.path()),
                    _ => fs::remove_file(entry.path()),
                };
                removed.map_err(|error| {
                    Failure(format!(
                        "cannot remove {}, left by a sea build that did not finish: {error}",
                        entry.path().display()
                    ))
                })?;
            }
        }
        Ok(lock)
    }
}

/// The entries of the directory `out` is in.
fn beside_entries(out: &Path) -> Result<Vec<fs::DirEntry>, Failure> {
    let parent = out.parent().unwrap_or(out);
    let entries = fs::read_dir(parent)
        .map_err(|error| Failure(format!("cannot read {}: {error}", parent.display())))?;
    Ok(entries.flatten().collect())
}

/// When `out` is missing, moves back the old artifact a build left beside
/// it (`.<out>.sea-old-*`): one killed after it moved the output aside and
/// before the new artifact took its place. A build stopped afterwards then
/// leaves the application with the artifact it had. A directory by that
/// name that `sea build` would not have moved aside (not empty, not an
/// artifact) is not moved back; more than one artifact is for the user to
/// choose from.
fn restore(out: &Path, name: &str) -> Result<(), Failure> {
    match fs::symlink_metadata(out) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Ok(()),
    }
    let prefix = beside_name(out, "sea-old-");
    let mut moved: Vec<PathBuf> = beside_entries(out)?
        .into_iter()
        .filter(|entry| {
            entry.file_name().to_string_lossy().starts_with(&prefix)
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
                && is_replaceable(&entry.path()).unwrap_or(false)
        })
        .map(|entry| entry.path())
        .collect();
    moved.sort();
    match moved.as_slice() {
        [] => Ok(()),
        [old] => fs::rename(old, out).map_err(|error| {
            Failure(format!(
                "cannot move {} back to {name}, where a sea build that did not finish had moved it from: {error}",
                old.display()
            ))
        }),
        several => Err(Failure(format!(
            "{name} is missing, and sea builds that did not finish left more than one artifact beside it ({}): move the one to keep to {name}, remove the others, and build again",
            several
                .iter()
                .map(|old| old.file_name().unwrap_or_default().to_string_lossy())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Removed before the handle closes, so the lock is held until the
        // name is gone.
        let _ = fs::remove_file(&self.path);
    }
}

/// Whether `path` is a manifest Ocean wrote, of any format or version: a
/// JSON object with a whole-number `format` and a string `ocean`. A web
/// app's `manifest.json` is not one.
fn is_ocean_manifest(path: &Path) -> bool {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|manifest| manifest["format"].is_u64() && manifest["ocean"].is_string())
}

/// Whether `dir` is one `sea build` replaces: empty, an artifact, or one a
/// build was stopped in the middle of replacing in place.
fn is_replaceable(dir: &Path) -> std::io::Result<bool> {
    Ok(fs::read_dir(dir)?.next().is_none()
        || is_ocean_manifest(&dir.join(MANIFEST_FILE))
        || dir.join(REPLACING).is_file())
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

/// Whether `out` exists, when `sea build` may replace it: missing, or a
/// directory that [`is_replaceable`]. Otherwise, why not.
fn check_output(out: &Path, name: &str) -> Result<bool, String> {
    match fs::symlink_metadata(out) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot read {name}: {error}")),
        Ok(metadata) if !metadata.is_dir() => Err(format!("{name} exists and is not a directory")),
        Ok(_) => match is_replaceable(out) {
            Ok(true) => Ok(true),
            Ok(false) => Err(format!(
                "{name} exists and is not an artifact (it has no {MANIFEST_FILE} of Ocean's): sea build replaces only an artifact or an empty directory"
            )),
            Err(error) => Err(format!("cannot read {name}: {error}")),
        },
    }
}

/// Puts `partial` in `out`'s place. An `out` that exists must be one
/// [`check_output`] accepts, as it was before the lock; it is removed once `partial` is in place, and when
/// that fails, it is returned with why. Where `out` cannot be moved to
/// another directory, its files are replaced in place.
fn replace(out: &Path, partial: &Path, name: &str) -> Result<Option<(PathBuf, String)>, Failure> {
    let refuse = |reason: String| {
        let _ = fs::remove_dir_all(partial);
        Err(Failure(reason))
    };
    let old = match check_output(out, name) {
        Err(reason) => return refuse(reason),
        Ok(false) => None,
        Ok(true) => {
            let old = sibling(out, "sea-old");
            match fs::rename(out, &old) {
                Ok(()) => {}
                // A directory of a lower image layer, under overlayfs.
                Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
                    return match replace_in_place(out, partial) {
                        Ok(()) => Ok(None),
                        Err(error) => refuse(format!(
                            "cannot replace {name} in place: {error}; it is left without its manifest: remove it and build again"
                        )),
                    };
                }
                Err(error) => return refuse(format!("cannot move {name} aside: {error}")),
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

/// Replaces the files of `out`, an artifact or an empty directory, with
/// those of `partial`, in place, and removes `partial`. The old manifest
/// goes first and the new one comes last, so the directory is never read
/// as an artifact while it is part old, part new.
fn replace_in_place(out: &Path, partial: &Path) -> std::io::Result<()> {
    // Before anything goes: an output this build stops in the middle of
    // is still one the next build may replace.
    fs::write(
        out.join(REPLACING),
        "sea build is replacing this artifact; the next sea build finishes it.\n",
    )?;
    match fs::remove_file(out.join(MANIFEST_FILE)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    for entry in fs::read_dir(out)? {
        let entry = entry?;
        if entry.file_name() == REPLACING {
            continue;
        }
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    for entry in fs::read_dir(partial)? {
        let entry = entry?;
        if entry.file_name() != MANIFEST_FILE {
            fs::rename(entry.path(), out.join(entry.file_name()))?;
        }
    }
    fs::rename(partial.join(MANIFEST_FILE), out.join(MANIFEST_FILE))?;
    fs::remove_file(out.join(REPLACING))?;
    fs::remove_dir(partial)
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
    show("sea build", &options.out, &run(&options, Path::new(".")))
}

/// Prints what a build to `out` did, its lines that are not the report
/// prefixed with `command`, and returns its exit code: 0 when it wrote the
/// artifact, 1 when gate 1 stopped it, 2 when it could not run.
pub fn show(command: &str, out: &str, result: &Result<Built, Failure>) -> u8 {
    match result {
        Ok(Built::Written {
            build,
            routes,
            reported,
            left,
        }) => {
            if !reported.is_empty() {
                print!("{}", report::write(Format::Text, reported));
            }
            if let Some((old, why)) = left {
                eprintln!(
                    "{command}: the old artifact was moved to {} and could not be removed: {why}",
                    old.display()
                );
            }
            println!(
                "built {build} in {out}: {routes} {}",
                if *routes == 1 { "route" } else { "routes" }
            );
            0
        }
        Ok(Built::Stopped { stop, reported }) => {
            print!("{}", report::write(Format::Text, reported));
            eprintln!(
                "{command}: {}; nothing was written",
                match stop {
                    Stop::Check => "the application does not pass the check",
                    Stop::Compile => "the application cannot be compiled",
                    Stop::Generated => "the generated PHP does not pass the check",
                }
            );
            1
        }
        Err(Failure(reason)) => {
            eprintln!("{command}: {reason}");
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

    /// A fresh directory holding `files`.
    fn directory(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ocean-sea-command-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a directory");
        for (file, contents) in files {
            fs::write(dir.join(file), contents).expect("a file");
        }
        dir
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("a directory")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn only_ocean_s_manifest_makes_an_artifact() {
        let dir = directory(
            "manifests",
            &[
                (
                    "ocean.json",
                    r#"{"format": 1, "ocean": "0.1.0", "build": "b"}"#,
                ),
                ("older.json", r#"{"format": 0, "ocean": "0.0.1"}"#),
                (
                    "pwa.json",
                    r#"{"name": "App", "start_url": "/", "icons": []}"#,
                ),
                ("format-only.json", r#"{"format": 1}"#),
                ("text.json", "not json"),
            ],
        );
        let found: Vec<(&str, bool)> = [
            "ocean.json",
            "older.json",
            "pwa.json",
            "format-only.json",
            "text.json",
            "missing.json",
        ]
        .into_iter()
        .map(|file| (file, is_ocean_manifest(&dir.join(file))))
        .collect();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(
            found,
            [
                ("ocean.json", true),
                ("older.json", true),
                ("pwa.json", false),
                ("format-only.json", false),
                ("text.json", false),
                ("missing.json", false),
            ]
        );
    }

    #[test]
    fn an_artifact_is_replaced_in_place_the_manifest_last() {
        let out = directory(
            "in-place-out",
            &[
                ("manifest.json", "old manifest"),
                ("Container.php", "old container"),
                ("Stale.php", "from an older build"),
            ],
        );
        fs::create_dir(out.join("nested")).expect("a directory");
        let partial = directory(
            "in-place-partial",
            &[
                ("manifest.json", "new manifest"),
                ("Container.php", "new container"),
                ("Routes.php", "new routes"),
            ],
        );
        replace_in_place(&out, &partial).expect("replaced");
        let (names, manifest, container) = (
            entries(&out),
            fs::read_to_string(out.join("manifest.json")).expect("a manifest"),
            fs::read_to_string(out.join("Container.php")).expect("a file"),
        );
        let partial_left = partial.exists();
        let _ = fs::remove_dir_all(&out);
        assert_eq!(names, ["Container.php", "Routes.php", "manifest.json"]);
        assert_eq!(
            (manifest.as_str(), container.as_str()),
            ("new manifest", "new container")
        );
        assert!(!partial_left);
    }

    #[test]
    fn an_in_place_replacement_stopped_midway_is_finished_by_the_next_build() {
        let out = directory(
            "midway-out",
            &[
                ("manifest.json", r#"{"format": 1, "ocean": "0.1.0"}"#),
                ("Container.php", "old container"),
            ],
        );
        // Stopped before its manifest is in: the new one is missing.
        let broken = directory("midway-broken", &[("Container.php", "new container")]);
        assert!(replace_in_place(&out, &broken).is_err());
        let stopped = entries(&out);
        let _ = fs::remove_dir_all(&broken);

        let partial = directory(
            "midway-partial",
            &[
                ("manifest.json", "new manifest"),
                ("Container.php", "new container"),
                ("Routes.php", "new routes"),
            ],
        );
        let replaced = replace(&out, &partial, "out");
        let finished = entries(&out);
        let _ = fs::remove_dir_all(&out);
        assert_eq!(stopped, [".sea-replacing", "Container.php"]);
        assert!(replaced.is_ok(), "{replaced:?}");
        assert_eq!(finished, ["Container.php", "Routes.php", "manifest.json"]);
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
