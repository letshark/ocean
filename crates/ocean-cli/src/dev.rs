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
//! What is watched is what a build reads: `src`, the `--include` paths,
//! `ocean.toml`, and `vendor/composer`, which Composer rewrites on every
//! install, update and dump, each as it exists when `sea dev` starts. In
//! the directories, a change to a PHP file or to a name without an
//! extension (a directory) counts; the output, and what a build writes
//! beside it, never. A change starts a build once no other came for
//! [`QUIET`]; changes during a build start another after it.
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
use std::path::{Path, PathBuf};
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

/// What is watched, and how, under `root` (the paths that exist).
fn watched(root: &Path, includes: &[String]) -> Vec<(PathBuf, RecursiveMode)> {
    // The root itself only for CONFIG: see `counts`.
    let mut paths = vec![(root.to_path_buf(), RecursiveMode::NonRecursive)];
    paths.extend(
        SOURCES
            .iter()
            .map(|source| root.join(source))
            .chain(includes.iter().map(|include| root.join(include)))
            .filter(|path| path.exists())
            .map(|path| (path, RecursiveMode::Recursive)),
    );
    paths
}

/// Whether a change to `path` may change what a build writes: in the root,
/// only [`CONFIG`]; elsewhere, a PHP file or a name without an extension,
/// but for the output `out` and what a build writes beside it. Not the root
/// itself, whose time changes whenever a build replaces the output.
fn counts(path: &Path, root: &Path, out: &Path) -> bool {
    if path == root {
        return false;
    }
    if path.parent() == Some(root) {
        return path.file_name().is_some_and(|name| name == CONFIG);
    }
    if path.starts_with(out) {
        return false;
    }
    // `.<out>.sea-lock`, `.<out>.sea-build-*`, `.<out>.sea-old-*`.
    if let (Some(parent), Some(name), Some(out_name)) =
        (path.parent(), path.file_name(), out.file_name())
        && Some(parent) == out.parent()
    {
        let mut prefix = OsString::from(".");
        prefix.push(out_name);
        prefix.push(".sea-");
        if name
            .to_string_lossy()
            .starts_with(&*prefix.to_string_lossy())
        {
            return false;
        }
    }
    path.extension().is_none_or(|extension| extension == "php")
}

/// Whether `event` is a change that counts: reading a file (the build
/// reads every one) is none.
fn is_change(event: &Event, root: &Path, out: &Path) -> bool {
    !matches!(event.kind, EventKind::Access(_))
        && event.paths.iter().any(|path| counts(path, root, out))
}

/// Starts watching `paths`; each change that counts sends `()` on `changes`.
fn watch(
    paths: &[(PathBuf, RecursiveMode)],
    poll: bool,
    root: PathBuf,
    out: PathBuf,
    changes: UnboundedSender<()>,
) -> notify::Result<Box<dyn Watcher>> {
    let handler = move |event: notify::Result<Event>| match event {
        Ok(event) => {
            if is_change(&event, &root, &out) {
                // Closed only once sea dev stops.
                let _ = changes.send(());
            }
        }
        Err(error) => eprintln!("sea dev: watching: {error}"),
    };
    let mut watcher: Box<dyn Watcher> = if poll {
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
    for (path, mode) in paths {
        watcher.watch(path, *mode)?;
    }
    Ok(watcher)
}

/// Waits until no change came for [`QUIET`].
async fn quiet(changes: &mut UnboundedReceiver<()>) {
    while let Ok(Some(())) = tokio::time::timeout(QUIET, changes.recv()).await {}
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

/// Starts watching what a build of `options` in `root` reads, and says
/// what.
fn start_watching(
    options: &Options,
    root: &Path,
    changes: UnboundedSender<()>,
) -> Result<Box<dyn Watcher>, Fatal> {
    let paths = watched(root, &options.includes);
    let watcher = watch(
        &paths,
        options.poll,
        root.to_path_buf(),
        root.join(&options.out),
        changes,
    )
    .map_err(|error| Fatal(format!("cannot watch: {error}")))?;
    let names: Vec<String> = paths
        .iter()
        .skip(1)
        .map(|(path, _)| {
            path.strip_prefix(root)
                .unwrap_or(path)
                .display()
                .to_string()
        })
        .chain([CONFIG.to_owned()])
        .collect();
    println!(
        "sea dev: watching {}{} (Ctrl-C stops)",
        names.join(", "),
        if options.poll { ", polling" } else { "" }
    );
    Ok(watcher)
}

/// `sea dev` in `root` until a signal stops it.
async fn serve(options: &Options, root: &Path) -> Result<(), Fatal> {
    // Before the first build, so Ctrl-C during it stops sea dev cleanly.
    let mut stop = Stop::listen().map_err(|error| Fatal(format!("signals: {error}")))?;
    let (sender, mut changes) = unbounded_channel();
    // Watching before the first build: a change during it is not missed.
    let _watcher = start_watching(options, root, sender)?;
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
                Some(()) = changes.recv() => {
                    quiet(&mut changes).await;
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
    use notify::event::{AccessKind, CreateKind, ModifyKind};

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

    #[test]
    fn what_counts_is_what_a_build_reads() {
        let root = Path::new("/app");
        let out = Path::new("/app/build");
        for path in [
            "/app/ocean.toml",
            "/app/src/Hello.php",
            "/app/src/Orders",
            "/app/vendor/composer/autoload_classmap.php",
            "/app/lib/Extra.php",
        ] {
            assert!(counts(Path::new(path), root, out), "{path}");
        }
        for path in [
            "/app",
            "/app/README.md",
            "/app/composer.json",
            "/app/build",
            "/app/.build.sea-lock",
            "/app/src/.Hello.php.swp",
            "/app/src/notes.txt",
            "/app/src/build/manifest.json",
            "/app/out/build/Container.php",
        ] {
            let out = if path.starts_with("/app/src/build") {
                Path::new("/app/src/build")
            } else if path.starts_with("/app/out") {
                Path::new("/app/out/build")
            } else {
                out
            };
            assert!(!counts(Path::new(path), root, out), "{path}");
        }
        // What a build writes beside an output elsewhere.
        assert!(!counts(
            Path::new("/app/out/.build.sea-build-1"),
            root,
            Path::new("/app/out/build")
        ));
    }

    #[test]
    fn reading_a_file_is_no_change() {
        let root = Path::new("/app");
        let out = Path::new("/app/build");
        let event = |kind| Event::new(kind).add_path(PathBuf::from("/app/src/Hello.php"));
        assert!(!is_change(
            &event(EventKind::Access(AccessKind::Any)),
            root,
            out
        ));
        assert!(is_change(
            &event(EventKind::Modify(ModifyKind::Any)),
            root,
            out
        ));
        assert!(is_change(
            &event(EventKind::Create(CreateKind::File)),
            root,
            out
        ));
        assert!(!is_change(
            &Event::new(EventKind::Modify(ModifyKind::Any))
                .add_path(PathBuf::from("/app/build/Routes.php")),
            root,
            out
        ));
    }

    #[test]
    fn the_watched_paths_are_those_that_exist() {
        let root =
            std::env::temp_dir().join(format!("ocean-sea-dev-watched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("src");
        std::fs::create_dir_all(root.join("lib")).expect("lib");
        let paths = watched(&root, &["lib".to_owned(), "missing".to_owned()]);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            paths
                .iter()
                .map(|(path, mode)| (
                    path.strip_prefix(&root)
                        .expect("under the root")
                        .to_path_buf(),
                    *mode
                ))
                .collect::<Vec<_>>(),
            [
                (PathBuf::new(), RecursiveMode::NonRecursive),
                (PathBuf::from("src"), RecursiveMode::Recursive),
                (PathBuf::from("lib"), RecursiveMode::Recursive),
            ]
        );
    }
}
