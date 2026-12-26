//! `sea dev` on an application in a temporary directory, with the runtime
//! the workspace builds (`target/<profile>/ocean-runtime`, beside `sea`):
//! a method body changed reloads the workers, a route added restarts the
//! runtime, a build that fails leaves it serving, a tree created or
//! replaced while it runs is watched, and a signal stops both.
//! Needs `php` on the PATH, with the `ocean` extension loaded at this
//! version (ADR-0021), and the Composer autoloader at the repository root.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_sea");

/// Longest wait for any single step; a hang fails the test instead.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);

/// The application's autoloader: Ocean's, through the repository's, and the
/// application's classes, `App\` in `src/`.
const AUTOLOAD: &str = r"<?php

declare(strict_types=1);

require 'REPOSITORY/vendor/autoload.php';

spl_autoload_register(static function (string $class): void {
    if (str_starts_with($class, 'App\\')) {
        require __DIR__ . '/../src/' . str_replace('\\', '/', substr($class, 4)) . '.php';
    }
});
";

/// Added to [`AUTOLOAD`], and asked first: `App\X` in
/// `src/<directory>/X.php` too.
const IN_A_DIRECTORY: &str = r"
spl_autoload_register(static function (string $class): void {
    foreach (glob(__DIR__ . '/../src/*/' . substr($class, 4) . '.php') ?: [] as $file) {
        require $file;
        return;
    }
}, true, true);
";

/// What sea dev says before it reloads the workers: after its "built"
/// line, on the same stream, where the runtime's own "reloading" line may
/// be read before both.
const RELOADING: &str = "sea dev: the build is unchanged: reloading the PHP workers";

/// A file the parser cannot read.
const BROKEN: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction oops(: int\n{\n    return 1;\n}\n";

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository")
}

/// The runtime the workspace built, beside `sea`.
fn runtime() -> PathBuf {
    let path = Path::new(BIN).with_file_name("ocean-runtime");
    assert!(
        path.is_file(),
        "{} is missing: build the workspace (cargo test --workspace)",
        path.display()
    );
    path
}

/// An Action answering GET `path` with `text`.
fn action(class: &str, path: &str, text: &str) -> String {
    format!(
        "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nuse Ocean\\Http\\Response;\nuse Ocean\\Routing\\Route;\n\n#[Route('GET', '{path}')]\nfinal readonly class {class}\n{{\n    public function __invoke(): Response\n    {{\n        return Response::text('{text}');\n    }}\n}}\n"
    )
}

/// A fresh application directory with one Action, `GET /hello`.
fn application(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("ocean-sea-dev-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let autoload = AUTOLOAD.replace("REPOSITORY", &repository().to_string_lossy());
    for (path, contents) in [
        ("vendor/autoload.php", autoload),
        ("src/Hello.php", action("Hello", "/hello", "one")),
    ] {
        write(&root, path, &contents);
    }
    root
}

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
    std::fs::write(path, contents).expect("a file");
}

/// Sends `signal` to `pid` with the shell's `kill`.
fn signal(pid: u32, signal: &str) {
    let status = Command::new("sh")
        .args([
            "-c",
            "kill -s \"$1\" \"$2\"",
            "sh",
            signal,
            &pid.to_string(),
        ])
        .status()
        .expect("sh runs");
    assert!(status.success(), "kill -s {signal} {pid}");
}

/// `sea dev` running, its output read line by line, both streams.
struct Dev {
    child: Child,
    lines: Receiver<String>,
    seen: Vec<String>,
}

impl Dev {
    /// `sea dev ARGS` in `root`, on the workspace's runtime, with one
    /// worker on a free port and JSON logs.
    fn start(root: &Path, args: &[&str]) -> Self {
        let mut child = Command::new(BIN)
            .arg("dev")
            .args(args)
            .args(["--include", &repository().join("src").to_string_lossy()])
            .args(["--runtime", &runtime().to_string_lossy()])
            .args([
                "--",
                "--listen=127.0.0.1:0",
                "--workers=1",
                "--log-format=json",
            ])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("sea runs");
        let (sender, lines) = channel();
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        for stream in [Box::new(stdout) as Box<dyn Read + Send>, Box::new(stderr)] {
            let sender = sender.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    if sender.send(line).is_err() {
                        return;
                    }
                }
            });
        }
        Self {
            child,
            lines,
            seen: Vec::new(),
        }
    }

    /// Where the next lines start.
    fn mark(&self) -> usize {
        self.seen.len()
    }

    /// The first line from `since` on that `wanted` accepts, waiting for it.
    fn wait_for(&mut self, since: usize, what: &str, wanted: impl Fn(&str) -> bool) -> String {
        if let Some(line) = self.seen[since..].iter().find(|line| wanted(line)) {
            return line.clone();
        }
        let deadline = Instant::now() + STEP_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    self.seen.push(line.clone());
                    if wanted(&line) {
                        return line;
                    }
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    panic!(
                        "no {what} within {STEP_TIMEOUT:?}:\n{}",
                        self.seen.join("\n")
                    )
                }
            }
        }
    }

    /// The first line from `since` on that holds `text`.
    fn wait_for_text(&mut self, since: usize, text: &str) -> String {
        self.wait_for(since, text, |line| line.contains(text))
    }

    /// The address of the first "listening" event from `since` on.
    fn address(&mut self, since: usize) -> String {
        let line = self.wait_for(since, "listening event", |line| {
            serde_json::from_str::<Value>(line).is_ok_and(|event| event["message"] == "listening")
        });
        let event: Value = serde_json::from_str(&line).expect("JSON");
        event["address"].as_str().expect("an address").to_owned()
    }

    /// Lines read so far, waiting `for_` for more first.
    fn drain(&mut self, for_: Duration) -> &[String] {
        let deadline = Instant::now() + for_;
        while let Ok(line) = self
            .lines
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            self.seen.push(line);
        }
        &self.seen
    }

    fn count(&self, text: &str) -> usize {
        self.seen.iter().filter(|line| line.contains(text)).count()
    }

    /// Stops it with `name` and waits for it to exit: its status and its
    /// whole output.
    fn stop(mut self, name: &str) -> (ExitStatus, String) {
        signal(self.child.id(), name);
        let status = wait(&mut self.child).expect("sea dev exits within the step timeout");
        // Its output ends once the runtime it started is gone too.
        while let Ok(line) = self.lines.recv_timeout(STEP_TIMEOUT) {
            self.seen.push(line);
        }
        (status, self.seen.join("\n"))
    }
}

impl Drop for Dev {
    /// A test that failed midway still stops sea dev, which stops the
    /// runtime.
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            signal(self.child.id(), "TERM");
            if wait(&mut self.child).is_none() {
                let _ = self.child.kill();
            }
        }
    }
}

/// Waits for `child` to exit, up to the step timeout.
fn wait(child: &mut Child) -> Option<ExitStatus> {
    let deadline = Instant::now() + STEP_TIMEOUT;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

/// `GET path` on `address`: status and body, or nothing when it cannot be
/// sent or read.
fn get(address: &str, path: &str) -> Option<(u16, String)> {
    let mut stream = TcpStream::connect(address).ok()?;
    stream.set_read_timeout(Some(STEP_TIMEOUT)).ok()?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).ok()?;
    let reply = String::from_utf8_lossy(&reply).into_owned();
    let status = reply.split(' ').nth(1)?.parse().ok()?;
    let body = reply.split_once("\r\n\r\n")?.1.to_owned();
    Some((status, body))
}

/// Polls `GET path` until it answers 200 with `body`.
fn answers(address: &str, path: &str, body: &str) {
    let deadline = Instant::now() + STEP_TIMEOUT;
    let mut last = None;
    while Instant::now() < deadline {
        last = get(address, path);
        if last
            .as_ref()
            .is_some_and(|(status, got)| *status == 200 && got == body)
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("GET {path} on {address} never answered {body:?}: last {last:?}");
}

#[test]
fn a_change_reloads_the_workers_or_restarts_the_runtime() {
    let root = application("changes");
    let mut dev = Dev::start(&root, &[]);
    let address = dev.address(0);
    answers(&address, "/hello", "one");

    // A method body: the same build, so the workers are reloaded and the
    // runtime keeps its port.
    let mark = dev.mark();
    write(&root, "src/Hello.php", &action("Hello", "/hello", "two"));
    dev.wait_for_text(mark, RELOADING);
    answers(&address, "/hello", "two");
    // A build does not set off another: what it reads and writes is no
    // change.
    let builds = dev.count("built ");
    dev.drain(Duration::from_millis(1500));
    assert_eq!(dev.count("built "), builds, "{}", dev.seen.join("\n"));

    // A route: another build, so the runtime is restarted on it.
    let mark = dev.mark();
    write(&root, "src/Bye.php", &action("Bye", "/bye", "bye"));
    dev.wait_for_text(mark, "restarting the runtime");
    let address = dev.address(mark);
    answers(&address, "/bye", "bye");
    answers(&address, "/hello", "two");

    // A build that fails: the runtime keeps serving.
    let mark = dev.mark();
    write(&root, "src/Broken.php", BROKEN);
    dev.wait_for_text(mark, "the runtime keeps serving build");
    dev.wait_for_text(
        mark,
        "sea dev: the application does not pass the check; nothing was written",
    );
    answers(&address, "/hello", "two");

    // Fixed: the build is the one served, so the workers are reloaded.
    let mark = dev.mark();
    std::fs::remove_file(root.join("src/Broken.php")).expect("removed");
    dev.wait_for_text(mark, RELOADING);
    answers(&address, "/bye", "bye");

    let (status, log) = dev.stop("INT");
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(status.code(), Some(0), "{log}");
    assert!(log.contains("sea dev: stopping the runtime"), "{log}");
    // Each runtime drained and stopped on SIGTERM: the first for the
    // restart, the second for the stop.
    let events: Vec<Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let shutdowns: Vec<&Value> = events
        .iter()
        .filter(|event| event["message"] == "shutting down")
        .collect();
    assert_eq!(shutdowns.len(), 2, "{log}");
    assert!(
        shutdowns.iter().all(|event| event["signal"] == "SIGTERM"),
        "{log}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event["message"] == "stopped")
            .count(),
        2,
        "{log}"
    );
}

#[test]
fn polling_sees_a_change_too() {
    let root = application("poll");
    let mut dev = Dev::start(&root, &["--poll"]);
    let address = dev.address(0);
    answers(&address, "/hello", "one");
    dev.wait_for_text(0, "polling");

    // The same size and, put back, the same modification time: only the
    // contents tell, as for a save in the second of the last look.
    let mark = dev.mark();
    let file = root.join("src/Hello.php");
    let modified = std::fs::metadata(&file)
        .and_then(|metadata| metadata.modified())
        .expect("a modification time");
    write(&root, "src/Hello.php", &action("Hello", "/hello", "two"));
    std::fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|opened| opened.set_modified(modified))
        .expect("the time put back");
    dev.wait_for_text(mark, RELOADING);
    answers(&address, "/hello", "two");
    let builds = dev.count("built ");
    dev.drain(Duration::from_millis(1500));
    assert_eq!(dev.count("built "), builds, "{}", dev.seen.join("\n"));

    let (status, log) = dev.stop("TERM");
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(status.code(), Some(0), "{log}");
}

#[test]
fn a_tree_created_or_replaced_later_is_watched() {
    let root = application("later");
    std::fs::remove_dir_all(root.join("src")).expect("src removed");
    let mut dev = Dev::start(&root, &[]);
    dev.wait_for_text(0, "; src, vendor/composer once created");
    dev.wait_for_text(0, "no such path");

    // src created: watched from then on, and built.
    let mark = dev.mark();
    write(&root, "src/Hello.php", &action("Hello", "/hello", "one"));
    dev.wait_for_text(mark, "sea dev: watching src");
    dev.wait_for_text(mark, "starting the runtime on build");
    let address = dev.address(mark);
    answers(&address, "/hello", "one");
    let mark = dev.mark();
    write(&root, "src/Hello.php", &action("Hello", "/hello", "two"));
    dev.wait_for_text(mark, RELOADING);
    answers(&address, "/hello", "two");

    // src replaced at once, as a checkout or a sync does: the watch on the
    // old one ended with it, so the new one is watched.
    let mark = dev.mark();
    std::fs::remove_dir_all(root.join("src")).expect("src removed");
    write(&root, "src/Hello.php", &action("Hello", "/hello", "three"));
    dev.wait_for_text(mark, RELOADING);
    answers(&address, "/hello", "three");
    let mark = dev.mark();
    write(&root, "src/Hello.php", &action("Hello", "/hello", "four"));
    dev.wait_for_text(mark, RELOADING);
    answers(&address, "/hello", "four");

    // vendor/composer created in vendor, as `composer dump-autoload` does,
    // then written again.
    let mark = dev.mark();
    write(
        &root,
        "vendor/composer/autoload_classmap.php",
        "<?php\n\nreturn [];\n",
    );
    dev.wait_for_text(mark, "sea dev: watching vendor/composer");
    dev.wait_for_text(mark, RELOADING);
    let mark = dev.mark();
    write(
        &root,
        "vendor/composer/autoload_classmap.php",
        "<?php\n\nreturn [];\n\n",
    );
    dev.wait_for_text(mark, RELOADING);

    // A directory with a dot in its name, moved into src and out: a
    // route added and gone, so the runtime is restarted each time. The
    // autoloader finds `App\X` in a directory of src too; it is no file a
    // build reads, so writing it builds nothing.
    let autoload = AUTOLOAD.replace("REPOSITORY", &repository().to_string_lossy());
    write(&root, "vendor/autoload.php", &(autoload + IN_A_DIRECTORY));
    write(
        &root,
        "Admin.v2/Admin.php",
        &action("Admin", "/admin", "admin"),
    );
    let mark = dev.mark();
    std::fs::rename(root.join("Admin.v2"), root.join("src/Admin.v2")).expect("moved in");
    dev.wait_for_text(mark, "restarting the runtime");
    let address = dev.address(mark);
    answers(&address, "/admin", "admin");
    let mark = dev.mark();
    std::fs::rename(root.join("src/Admin.v2"), root.join("Admin.v2")).expect("moved out");
    dev.wait_for_text(mark, "restarting the runtime");
    let address = dev.address(mark);
    answers(&address, "/hello", "four");
    assert_eq!(get(&address, "/admin").map(|(status, _)| status), Some(404));

    let (status, log) = dev.stop("TERM");
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(status.code(), Some(0), "{log}");
}

#[test]
fn a_first_build_that_fails_starts_no_runtime_until_one_passes() {
    let root = application("first");
    write(&root, "src/Broken.php", BROKEN);
    let mut dev = Dev::start(&root, &[]);
    dev.wait_for_text(0, "nothing was written");

    let mark = dev.mark();
    std::fs::remove_file(root.join("src/Broken.php")).expect("removed");
    dev.wait_for_text(mark, "starting the runtime on build");
    let address = dev.address(mark);
    answers(&address, "/hello", "one");

    let (status, log) = dev.stop("TERM");
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(status.code(), Some(0), "{log}");
}
