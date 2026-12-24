//! `sea dev`: builds the application, runs the runtime on the artifact,
//! and builds again on every change (plan step 15).
//!
//! ```text
//! sea dev [--poll] [--out DIR] [--include PATH]... [--runtime PATH] [-- RUNTIME ARGS...]
//! ```
//!
//! Each build is `sea build --profile dev`, gate 1 included, and is
//! reported as `sea build` reports it. Then, by the build id:
//! - the id the runtime serves (only method bodies changed): the PHP
//!   workers are reloaded with SIGHUP, so they load the code anew;
//! - another id (routes, constructors, `#[Env]`): the runtime is restarted
//!   on the new artifact; the port is closed while its workers boot;
//! - no id (the build failed): the runtime keeps serving the artifact it
//!   has, which the failed build left in place.
//!
//! When the runtime is not running (the first build failed, or it stopped),
//! the next build that writes an artifact starts it.
//!
//! What is watched is what a build reads: the trees `src`, the `--include`
//! paths and `vendor/composer`, which Composer rewrites on every install,
//! update and dump, and `ocean.toml`. A tree that does not exist is watched
//! for, through the nearest directory on its way that does, and watched
//! once it appears; one removed or replaced is watched again. In the trees
//! every change counts but one to a file that exists and is not PHP: a
//! path that is gone may have been a directory (`src/Admin.v2`). The
//! output, and what a build writes beside it, never counts. A change
//! starts a build once no other came for [`QUIET`]; changes during a build
//! start another after it.
//!
//! `--poll` looks for changes every [`POLL_EVERY`] instead of asking the
//! kernel, for file systems that do not report them: `/mnt/c` under WSL 2,
//! a bind mount from Windows or macOS under Docker Desktop (ADR-0017). It
//! reads every watched file each time, as modification times alone miss a
//! save in the second of the last look.
//!
//! The runtime is `--runtime`, or `ocean-runtime` beside `sea`, or on the
//! `PATH` when there is none there. It is started in the application's
//! root with `--artifact` set to the output, the arguments after `--`,
//! and `--log-format=text` unless they name a format. It runs in its own
//! process group, so Ctrl-C reaches `sea dev` alone, which stops it with
//! SIGTERM and waits for it to drain. Signals are sent with the shell's
//! `kill` (POSIX), so `sea` needs no unsafe code to send them.
//!
//! Exit code: 0 when stopped by SIGINT, SIGTERM or SIGHUP; 2 when it cannot
//! run (arguments, the root, watching, starting the runtime).

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use std::{fmt, io};

use notify::{Config, Event, EventKind, PollWatcher, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::process::{Child, Command};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::build::command::{self as build, Built};
use crate::check::Failure;

pub const USAGE: &str =
    "sea dev [--poll] [--out DIR] [--include PATH]... [--runtime PATH] [-- RUNTIME ARGS...]";

/// The profile every build of `sea dev` uses.
const PROFILE: &str = "dev";

/// How long a change waits for others before the build starts: an editor
/// saving a file, or a tool writing several, makes more than one.
const QUIET: Duration = Duration::from_millis(100);

/// How often `--poll` looks for changes.
const POLL_EVERY: Duration = Duration::from_millis(500);

/// How long the runtime gets to drain and exit after SIGTERM before it is
/// killed: its drain timeout and its workers' stop timeout by default
/// (5 s and 2 s), with room.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// The runtime's binary.
const RUNTIME: &str = "ocean-runtime";

/// The configuration file, in the root.
const CONFIG: &str = "ocean.toml";

/// What the build reads, relative to the root, besides `--include` paths
/// and [`CONFIG`]: the classes, and the files Composer rewrites.
const SOURCES: [&str; 2] = ["src", "vendor/composer"];

/// The options of one `sea dev`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The artifact directory, as for `sea build`.
    pub out: String,
    pub includes: Vec<String>,
    /// Look for changes on a timer instead of asking the kernel.
    pub poll: bool,
    /// The runtime's binary, when given.
    pub runtime: Option<String>,
    /// The arguments after `--`, for the runtime.
    pub runtime_args: Vec<String>,
}

impl Options {
    /// Reads `args`, the arguments after `dev`.
    ///
    /// # Errors
    ///
    /// A message naming the argument that is wrong.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let (ours, theirs) = match args.iter().position(|arg| arg == "--") {
            Some(at) => (&args[..at], &args[at + 1..]),
            None => (args, &[][..]),
        };
        let mut options = Self {
            out: "build".to_owned(),
            includes: Vec::new(),
            poll: false,
            runtime: None,
            runtime_args: theirs.to_vec(),
        };
        let mut ours = ours.iter();
        while let Some(arg) = ours.next() {
            let mut value = |name: &str| {
                ours.next()
                    .cloned()
                    .ok_or_else(|| format!("{name} needs a value"))
            };
            match arg.as_str() {
                "--poll" => options.poll = true,
                "--out" => options.out = value("--out")?,
                "--include" => options.includes.push(value("--include")?),
                "--runtime" => options.runtime = Some(value("--runtime")?),
                flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}`")),
                other => return Err(format!("unexpected argument `{other}`")),
            }
        }
        if let Some(arg) = options
            .runtime_args
            .iter()
            .find(|arg| arg.starts_with("--artifact"))
        {
            return Err(format!(
                "`{arg}`: sea dev runs the runtime on the output, --out"
            ));
        }
        Ok(options)
    }

    fn build(&self) -> build::Options {
        build::Options {
            out: self.out.clone(),
            profile: Some(PROFILE.to_owned()),
            includes: self.includes.clone(),
        }
    }

    /// The runtime's arguments, for an artifact at `artifact`.
    fn runtime_args(&self, artifact: &Path) -> Vec<OsString> {
        let mut flag = OsString::from("--artifact=");
        flag.push(artifact);
        let mut args = vec![flag];
        if !self
            .runtime_args
            .iter()
            .any(|arg| arg.starts_with("--log-format"))
        {
            args.push("--log-format=text".into());
        }
        args.extend(self.runtime_args.iter().map(OsString::from));
        args
    }
}

/// What a build means for the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// None runs: start one on the artifact.
    Start,
    /// It serves this build already: reload its workers.
    Reload,
    /// It serves another build: restart it on this one.
    Restart,
    /// The build wrote nothing: leave the runtime as it is.
    Keep,
}

/// What to do after a build: `serving` is the build the runtime serves
/// (none when it does not run), `built` the one the build wrote (none when
/// it failed).
fn next(serving: Option<&str>, built: Option<&str>) -> Next {
    match (serving, built) {
        (_, None) => Next::Keep,
        (None, Some(_)) => Next::Start,
        (Some(serving), Some(built)) if serving == built => Next::Reload,
        (Some(_), Some(_)) => Next::Restart,
    }
}

/// What a change that counts is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    /// In a tree, or to [`CONFIG`].
    Within,
    /// To a tree or a directory on its way: one appeared, went or was
    /// replaced, so what is watched is looked at again.
    Layout,
}

/// `path` without `.` and `..`, as events name it: `root.join("../lib")`
/// is reported as `lib` beside the root.
fn lexical(path: &Path) -> PathBuf {
    let mut lexical = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other),
        }
    }
    lexical
}

/// The trees a build in `root` with `includes` reads, each once.
fn trees(root: &Path, includes: &[String]) -> Vec<PathBuf> {
    let mut trees: Vec<PathBuf> = Vec::new();
    for tree in SOURCES
        .iter()
        .map(|source| root.join(source))
        .chain(includes.iter().map(|include| root.join(include)))
        .map(|path| lexical(&path))
    {
        if !trees.contains(&tree) {
            trees.push(tree);
        }
    }
    trees
}

/// How `tree` is watched: itself, recursively, when it exists; otherwise
/// the nearest directory on its way that exists, not recursively, for it
/// to appear (none when that is `root`, which is watched so already).
fn watch_for(tree: &Path, root: &Path) -> Option<(PathBuf, RecursiveMode)> {
    if tree.exists() {
        return Some((tree.to_path_buf(), RecursiveMode::Recursive));
    }
    tree.ancestors()
        .skip(1)
        .find(|dir| dir.is_dir())
        .filter(|dir| *dir != root)
        .map(|dir| (dir.to_path_buf(), RecursiveMode::NonRecursive))
}

/// Whether `path` is the output `out`, in it, or what a build writes beside
/// it: `.<out>.sea-lock`, `.<out>.sea-build-*`, `.<out>.sea-old-*`.
fn written(path: &Path, out: &Path) -> bool {
    if path.starts_with(out) {
        return true;
    }
    if let (Some(parent), Some(name), Some(out_name)) =
        (path.parent(), path.file_name(), out.file_name())
        && Some(parent) == out.parent()
    {
        let mut prefix = OsString::from(".");
        prefix.push(out_name);
        prefix.push(".sea-");
        return name
            .to_string_lossy()
            .starts_with(&*prefix.to_string_lossy());
    }
    false
}

/// What a change to `path` is, if it may change what a build writes: in
/// the root, [`CONFIG`]; a tree of `trees` or a directory on its way; in a
/// tree, anything but a file that exists and is not PHP, as a path that is
/// gone may have been a directory. Never the root or above it, whose times
/// change whenever a build replaces the output, nor the output `out` and
/// what a build writes beside it.
fn classify(path: &Path, root: &Path, out: &Path, trees: &[PathBuf]) -> Option<Change> {
    if root.starts_with(path) {
        return None;
    }
    if path.parent() == Some(root) && path.file_name().is_some_and(|name| name == CONFIG) {
        return Some(Change::Within);
    }
    if written(path, out) {
        return None;
    }
    if trees.iter().any(|tree| tree.starts_with(path)) {
        return Some(Change::Layout);
    }
    let in_tree = trees.iter().any(|tree| path.starts_with(tree));
    let php = path.extension().is_some_and(|extension| extension == "php");
    (in_tree && (php || !path.is_file())).then_some(Change::Within)
}

/// What `event` is, if a change that counts: reading a file (the build
/// reads every one) is none.
fn change(event: &Event, root: &Path, out: &Path, trees: &[PathBuf]) -> Option<Change> {
    if matches!(event.kind, EventKind::Access(_)) {
        return None;
    }
    event
        .paths
        .iter()
        .filter_map(|path| classify(path, root, out, trees))
        .max()
}

/// Whether `error` is about a path that went while it was looked at, as
/// the poll watcher reads each one: its removal is a change of its own,
/// so there is nothing to say.
fn gone(error: &notify::Error) -> bool {
    match &error.kind {
        notify::ErrorKind::PathNotFound => true,
        notify::ErrorKind::Io(io) => io.kind() == io::ErrorKind::NotFound,
        _ => false,
    }
}

/// Watches `tree`, or the way to it, unless `taken` holds that already:
/// what it watches, if anything.
fn watch_tree(
    watcher: &mut dyn Watcher,
    tree: &Path,
    root: &Path,
    taken: &[PathBuf],
) -> notify::Result<Option<PathBuf>> {
    // A directory that goes between the look and the watch: look again,
    // a few times.
    let mut gone = None;
    for _ in 0..3 {
        let Some((path, mode)) = watch_for(tree, root) else {
            return Ok(None);
        };
        if taken.contains(&path) {
            return Ok(None);
        }
        match watcher.watch(&path, mode) {
            Ok(()) => return Ok(Some(path)),
            Err(error) if !path.exists() => gone = Some(error),
            Err(error) => return Err(error),
        }
    }
    gone.map_or(Ok(None), Err)
}

/// What `sea dev` watches: the root, for [`CONFIG`] and the trees and
/// directories that appear in it, and each tree or the way to it.
struct Watching {
    watcher: Box<dyn Watcher>,
    root: PathBuf,
    trees: Vec<PathBuf>,
    /// What is watched besides the root, for the trees.
    through: Vec<PathBuf>,
    /// Whether each tree existed at the last look.
    present: Vec<bool>,
}

impl Watching {
    /// Starts watching what a build of `options` in `root` reads; each
    /// change that counts is sent on `changes`.
    fn start(
        options: &Options,
        root: &Path,
        changes: UnboundedSender<Change>,
    ) -> notify::Result<Self> {
        let trees = trees(root, &options.includes);
        let handler = {
            let (root, out, trees) = (
                root.to_path_buf(),
                lexical(&root.join(&options.out)),
                trees.clone(),
            );
            move |event: notify::Result<Event>| match event {
                Ok(event) => {
                    if let Some(change) = change(&event, &root, &out, &trees) {
                        // Closed only once sea dev stops.
                        let _ = changes.send(change);
                    }
                }
                Err(error) if gone(&error) => {}
                Err(error) => eprintln!("sea dev: watching: {error}"),
            }
        };
        let mut watcher: Box<dyn Watcher> = if options.poll {
            // Contents compared too: the poll watcher keeps modification
            // times in whole seconds, so a save in the second of the last
            // scan would be missed.
            Box::new(PollWatcher::new(
                handler,
                Config::default()
                    .with_poll_interval(POLL_EVERY)
                    .with_compare_contents(true),
            )?)
        } else {
            Box::new(RecommendedWatcher::new(handler, Config::default())?)
        };
        // The root itself only for CONFIG and the way to the trees: see
        // `classify`.
        watcher.watch(root, RecursiveMode::NonRecursive)?;
        let mut watching = Self {
            watcher,
            root: root.to_path_buf(),
            trees,
            through: Vec::new(),
            present: Vec::new(),
        };
        watching.look()?;
        Ok(watching)
    }

    /// Watches each tree, or the way to it, anew: a watch ends with the
    /// directory it is on, so one removed or replaced since is not left
    /// unwatched.
    fn look(&mut self) -> notify::Result<()> {
        for path in self.through.drain(..) {
            // Its directory may be gone, and its watch with it.
            let _ = self.watcher.unwatch(&path);
        }
        self.present.clear();
        let mut failed = Ok(());
        for tree in &self.trees {
            match watch_tree(self.watcher.as_mut(), tree, &self.root, &self.through) {
                Ok(Some(path)) => self.through.push(path),
                Ok(None) => {}
                Err(error) => {
                    if failed.is_ok() {
                        failed = Err(error);
                    }
                }
            }
            self.present.push(tree.exists());
        }
        failed
    }

    /// Looks again, after a change to the trees or the way to them, and
    /// says which appeared and went.
    fn refresh(&mut self) {
        let before = self.present.clone();
        if let Err(error) = self.look() {
            eprintln!("sea dev: watching: {error}");
        }
        for ((tree, was), is) in self.trees.iter().zip(before).zip(&self.present) {
            match (was, *is) {
                (false, true) => println!("sea dev: watching {}", self.name(tree)),
                (true, false) => println!(
                    "sea dev: {} is gone: watching for it to be created",
                    self.name(tree)
                ),
                _ => {}
            }
        }
    }

    /// `tree` as the user named it, under the root.
    fn name(&self, tree: &Path) -> String {
        tree.strip_prefix(&self.root)
            .unwrap_or(tree)
            .display()
            .to_string()
    }

    /// Says what is watched, and what will be once created.
    fn announce(&self, poll: bool) {
        let names = |present: bool| {
            self.trees
                .iter()
                .zip(&self.present)
                .filter(|(_, is)| **is == present)
                .map(|(tree, _)| self.name(tree))
                .collect::<Vec<_>>()
        };
        let mut watched = names(true);
        watched.push(CONFIG.to_owned());
        let mut line = format!("sea dev: watching {}", watched.join(", "));
        let missing = names(false);
        if !missing.is_empty() {
            line.push_str("; ");
            line.push_str(&missing.join(", "));
            line.push_str(" once created");
        }
        if poll {
            line.push_str("; polling");
        }
        println!("{line} (Ctrl-C stops)");
    }
}

/// Waits until no change came for [`QUIET`]: the largest of `first` and the
/// changes that came meanwhile.
async fn quiet(first: Change, changes: &mut UnboundedReceiver<Change>) -> Change {
    let mut largest = first;
    while let Ok(Some(change)) = tokio::time::timeout(QUIET, changes.recv()).await {
        largest = largest.max(change);
    }
    largest
}

/// The runtime's binary: `flag`, or `ocean-runtime` beside `sea`, or on the
/// `PATH`.
fn runtime_program(flag: Option<&str>) -> PathBuf {
    if let Some(path) = flag {
        return PathBuf::from(path);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(RUNTIME)))
        .filter(|beside| beside.is_file())
        .unwrap_or_else(|| PathBuf::from(RUNTIME))
}

/// Sends `signal`, a name `kill -s` takes, to process `pid`, with the
/// shell's `kill`.
async fn send(pid: u32, signal: &str) -> io::Result<()> {
    let status = Command::new("sh")
        .args([
            "-c",
            "kill -s \"$1\" \"$2\"",
            "sh",
            signal,
            &pid.to_string(),
        ])
        .stdin(Stdio::null())
        .status()
        .await?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "kill -s {signal} {pid} failed: {status}"
        )))
    }
}

/// The runtime `sea dev` started, and the build it serves.
struct Running {
    child: Child,
    build: String,
}

impl Running {
    /// Starts `program` with `args` in `root`, in its own process group.
    fn start(program: &Path, args: &[OsString], root: &Path, build: String) -> io::Result<Self> {
        let child = Command::new(program)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::null())
            .process_group(0)
            // If sea dev ends without stopping it (a panic), it goes too.
            .kill_on_drop(true)
            .spawn()?;
        Ok(Self { child, build })
    }

    /// Reloads its workers.
    async fn reload(&self) -> io::Result<()> {
        match self.child.id() {
            Some(pid) => send(pid, "HUP").await,
            None => Err(io::Error::other("the runtime exited")),
        }
    }

    /// Stops it with SIGTERM and waits for it to exit, up to
    /// [`STOP_TIMEOUT`]; kills it after that.
    async fn stop(mut self) {
        if let Some(pid) = self.child.id()
            && let Err(error) = send(pid, "TERM").await
        {
            eprintln!("sea dev: {error}");
        }
        if tokio::time::timeout(STOP_TIMEOUT, self.child.wait())
            .await
            .is_err()
        {
            eprintln!(
                "sea dev: the runtime did not stop within {}s: killing it",
                STOP_TIMEOUT.as_secs()
            );
            let _ = self.child.kill().await;
        }
    }
}

/// Completes when the runtime exits; never when none runs.
async fn exited(runtime: &mut Option<Running>) -> io::Result<ExitStatus> {
    match runtime {
        Some(running) => running.child.wait().await,
        None => std::future::pending().await,
    }
}

/// SIGINT, SIGTERM and SIGHUP, which stop `sea dev`.
struct Stop {
    interrupt: Signal,
    terminate: Signal,
    hangup: Signal,
}

impl Stop {
    fn listen() -> io::Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
            hangup: signal(SignalKind::hangup())?,
        })
    }

    /// Completes on the first of them.
    async fn received(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
            _ = self.hangup.recv() => {}
        }
    }
}

/// Why `sea dev` cannot go on.
struct Fatal(String);

impl fmt::Display for Fatal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How `sea dev` runs the runtime.
struct Launch<'a> {
    program: PathBuf,
    args: Vec<OsString>,
    root: &'a Path,
}

impl Launch<'_> {
    /// Acts on a build that wrote `built` (none: it failed), as [`next`]
    /// decides.
    async fn after(&self, runtime: &mut Option<Running>, built: Option<&str>) -> Result<(), Fatal> {
        let serving = runtime.as_ref().map(|running| running.build.as_str());
        match next(serving, built) {
            Next::Keep => {
                if let Some(serving) = serving {
                    println!("sea dev: the runtime keeps serving build {serving}");
                }
            }
            Next::Reload => {
                println!("sea dev: the build is unchanged: reloading the PHP workers");
                if let Some(running) = runtime
                    && let Err(error) = running.reload().await
                {
                    eprintln!("sea dev: cannot reload the workers: {error}");
                }
            }
            Next::Start | Next::Restart => {
                let built = built.unwrap_or_default().to_owned();
                if let Some(running) = runtime.take() {
                    println!(
                        "sea dev: build {built} replaces build {}: restarting the runtime",
                        running.build
                    );
                    running.stop().await;
                } else {
                    println!("sea dev: starting the runtime on build {built}");
                }
                let started = Running::start(&self.program, &self.args, self.root, built).map_err(
                    |error| Fatal(format!("cannot start {}: {error}", self.program.display())),
                )?;
                *runtime = Some(started);
            }
        }
        Ok(())
    }
}

/// `sea dev` in `root` until a signal stops it.
async fn serve(options: &Options, root: &Path) -> Result<(), Fatal> {
    // Before the first build, so Ctrl-C during it stops sea dev cleanly.
    let mut stop = Stop::listen().map_err(|error| Fatal(format!("signals: {error}")))?;
    let (sender, mut changes) = unbounded_channel();
    // Watching before the first build: a change during it is not missed.
    let mut watching = Watching::start(options, root, sender)
        .map_err(|error| Fatal(format!("cannot watch: {error}")))?;
    watching.announce(options.poll);
    let launch = Launch {
        program: runtime_program(options.runtime.as_deref()),
        args: options.runtime_args(&root.join(&options.out)),
        root,
    };

    let mut runtime: Option<Running> = None;
    loop {
        // One build; a signal meanwhile stops sea dev, the build left to
        // finish in the background (its lock goes with the process).
        let (build_options, build_root) = (options.build(), root.to_path_buf());
        let mut building =
            tokio::task::spawn_blocking(move || build::run(&build_options, &build_root));
        let result = tokio::select! {
            () = stop.received() => break,
            joined = &mut building => joined
                .unwrap_or_else(|error| Err(Failure(format!("the build stopped: {error}")))),
        };
        build::show("sea dev", &options.out, &result);
        let built = match &result {
            Ok(Built::Written { build, .. }) => Some(build.as_str()),
            _ => None,
        };
        launch.after(&mut runtime, built).await?;

        // Until a change, a signal, or the runtime's end.
        loop {
            tokio::select! {
                () = stop.received() => {
                    if let Some(running) = runtime.take() {
                        println!("sea dev: stopping the runtime");
                        running.stop().await;
                    }
                    return Ok(());
                }
                status = exited(&mut runtime) => {
                    let status = status
                        .map_or_else(|error| error.to_string(), |status| status.to_string());
                    runtime = None;
                    println!("sea dev: the runtime stopped ({status}); the next build starts it");
                }
                Some(change) = changes.recv() => {
                    if quiet(change, &mut changes).await == Change::Layout {
                        watching.refresh();
                    }
                    break;
                }
            }
        }
    }
    if let Some(running) = runtime.take() {
        println!("sea dev: stopping the runtime");
        running.stop().await;
    }
    Ok(())
}

/// `sea dev ARGS`: runs until a signal stops it, and returns the exit code.
pub fn main(args: &[String]) -> u8 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("usage: {USAGE}");
        return 0;
    }
    let options = match Options::parse(args) {
        Ok(options) => options,
        Err(reason) => {
            eprintln!("sea dev: {reason}\nusage: {USAGE}");
            return 2;
        }
    };
    let root = match std::fs::canonicalize(".") {
        Ok(root) => root,
        Err(error) => {
            eprintln!("sea dev: the current directory: {error}");
            return 2;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("sea dev: {error}");
            return 2;
        }
    };
    let served = runtime.block_on(serve(&options, &root));
    // A build a signal interrupted is not waited for.
    runtime.shutdown_background();
    match served {
        Ok(()) => 0,
        Err(fatal) => {
            eprintln!("sea dev: {fatal}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use notify::event::{AccessKind, CreateKind, ModifyKind, RenameMode};

    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn options_parse_with_defaults_and_the_runtime_s_after_the_separator() {
        assert_eq!(
            parse(&[]),
            Ok(Options {
                out: "build".to_owned(),
                includes: Vec::new(),
                poll: false,
                runtime: None,
                runtime_args: Vec::new(),
            })
        );
        assert_eq!(
            parse(&[
                "--poll",
                "--out",
                "dist",
                "--include",
                "lib",
                "--runtime",
                "/opt/ocean-runtime",
                "--",
                "--listen=127.0.0.1:9000",
                "--workers=2",
            ]),
            Ok(Options {
                out: "dist".to_owned(),
                includes: vec!["lib".to_owned()],
                poll: true,
                runtime: Some("/opt/ocean-runtime".to_owned()),
                runtime_args: vec![
                    "--listen=127.0.0.1:9000".to_owned(),
                    "--workers=2".to_owned()
                ],
            })
        );
        assert_eq!(parse(&["--out"]), Err("--out needs a value".to_owned()));
        assert_eq!(
            parse(&["--profile", "dev"]),
            Err("unknown option `--profile`".to_owned())
        );
        assert_eq!(parse(&["src"]), Err("unexpected argument `src`".to_owned()));
        assert_eq!(
            parse(&["--", "--artifact=other"]),
            Err("`--artifact=other`: sea dev runs the runtime on the output, --out".to_owned())
        );
    }

    #[test]
    fn the_runtime_gets_the_output_and_text_logs_unless_told_otherwise() {
        let args = |runtime_args: &[&str]| {
            let options = Options {
                runtime_args: runtime_args.iter().map(|arg| (*arg).to_owned()).collect(),
                ..parse(&[]).expect("the defaults")
            };
            options
                .runtime_args(Path::new("/app/build"))
                .into_iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(&["--workers=2"]),
            ["--artifact=/app/build", "--log-format=text", "--workers=2"]
        );
        assert_eq!(
            args(&["--log-format=json"]),
            ["--artifact=/app/build", "--log-format=json"]
        );
    }

    #[test]
    fn the_build_id_decides_between_reload_and_restart() {
        assert_eq!(next(None, None), Next::Keep);
        assert_eq!(next(Some("a"), None), Next::Keep);
        assert_eq!(next(None, Some("a")), Next::Start);
        assert_eq!(next(Some("a"), Some("a")), Next::Reload);
        assert_eq!(next(Some("a"), Some("b")), Next::Restart);
    }

    /// A fresh directory, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("ocean-sea-dev-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("a directory");
            Self(path)
        }

        fn dirs(&self, paths: &[&str]) {
            for path in paths {
                std::fs::create_dir_all(self.0.join(path)).expect("a directory");
            }
        }

        fn files(&self, paths: &[&str]) {
            for path in paths {
                std::fs::write(self.0.join(path), "").expect("a file");
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_counts_is_what_a_build_reads() {
        let scratch = Scratch::new("counts");
        scratch.dirs(&["src/Orders", "src/Admin.v2", "vendor/composer"]);
        scratch.files(&[
            "README.md",
            "src/notes.txt",
            "src/.Hello.php.swp",
            "src/4913",
            "vendor/autoload.php",
        ]);
        let root = scratch.0.as_path();
        let trees = trees(root, &["../shared".to_owned()]);
        let out = root.join("build");
        let at = |path: &str| classify(&lexical(&root.join(path)), root, &out, &trees);

        // In a tree: a PHP file, a directory with a dot in its name or
        // without, and a path that is gone, which may have been one.
        for path in [
            "ocean.toml",
            "src/Hello.php",
            "src/Orders",
            "src/Admin.v2",
            "src/Gone.v2",
            "src/gone.txt",
            "vendor/composer/autoload_classmap.php",
            "../shared/Extra.php",
        ] {
            assert_eq!(at(path), Some(Change::Within), "{path}");
        }
        // A tree, or a directory on its way.
        for path in ["src", "vendor", "vendor/composer", "../shared"] {
            assert_eq!(at(path), Some(Change::Layout), "{path}");
        }
        // The root and above it, the root's other files, a file that
        // exists and is not PHP, what is on no tree's way, the output.
        for path in [
            "",
            "..",
            "README.md",
            "composer.json",
            "src/notes.txt",
            "src/.Hello.php.swp",
            "src/4913",
            "vendor/autoload.php",
            "vendor/bin",
            "build",
            "build/Routes.php",
            ".build.sea-lock",
        ] {
            assert_eq!(at(path), None, "{path}");
        }
        // An output in a tree, and what a build writes beside one
        // elsewhere.
        assert_eq!(
            classify(
                &root.join("src/build/manifest.json"),
                root,
                &root.join("src/build"),
                &trees
            ),
            None
        );
        assert_eq!(
            classify(
                &root.join("out/.build.sea-build-1"),
                root,
                &root.join("out/build"),
                &trees
            ),
            None
        );
    }

    #[test]
    fn reading_a_file_is_no_change() {
        let root = Path::new("/app");
        let out = Path::new("/app/build");
        let trees = trees(root, &[]);
        let of = |kind, paths: &[&str]| {
            let event = paths.iter().fold(Event::new(kind), |event, path| {
                event.add_path(PathBuf::from(path))
            });
            change(&event, root, out, &trees)
        };
        let hello = ["/app/src/Hello.php"];
        assert_eq!(of(EventKind::Access(AccessKind::Any), &hello), None);
        assert_eq!(
            of(EventKind::Modify(ModifyKind::Any), &hello),
            Some(Change::Within)
        );
        assert_eq!(
            of(EventKind::Create(CreateKind::File), &hello),
            Some(Change::Within)
        );
        assert_eq!(
            of(
                EventKind::Modify(ModifyKind::Any),
                &["/app/build/Routes.php"]
            ),
            None
        );
        // A tree appearing, by name or by a rename: the largest change of
        // its paths.
        assert_eq!(
            of(EventKind::Create(CreateKind::Folder), &["/app/vendor"]),
            Some(Change::Layout)
        );
        assert_eq!(
            of(
                EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
                &["/app/src.old", "/app/src"]
            ),
            Some(Change::Layout)
        );
    }

    #[test]
    fn a_tree_is_watched_or_the_way_to_it() {
        let scratch = Scratch::new("watched");
        scratch.dirs(&["src", "vendor"]);
        let root = scratch.0.as_path();
        let trees = trees(root, &["src".to_owned(), "./lib/../lib/extra".to_owned()]);
        assert_eq!(
            trees,
            [
                root.join("src"),
                root.join("vendor/composer"),
                root.join("lib/extra")
            ]
        );
        assert_eq!(
            watch_for(&trees[0], root),
            Some((root.join("src"), RecursiveMode::Recursive))
        );
        // Not yet created: the nearest directory on its way, for it to
        // appear in; none when that is the root, watched already.
        assert_eq!(
            watch_for(&trees[1], root),
            Some((root.join("vendor"), RecursiveMode::NonRecursive))
        );
        assert_eq!(watch_for(&trees[2], root), None);
    }

    #[test]
    fn a_path_gone_while_looked_at_is_no_error_to_report() {
        assert!(gone(&notify::Error::io(io::ErrorKind::NotFound.into())));
        assert!(gone(&notify::Error::path_not_found()));
        assert!(!gone(&notify::Error::io(
            io::ErrorKind::PermissionDenied.into()
        )));
        assert!(!gone(&notify::Error::generic("inotify")));
    }
}
