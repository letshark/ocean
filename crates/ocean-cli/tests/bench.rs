//! The benchmark application, `bench/app`, built with `sea build` and run
//! by the runtime the workspace builds (beside `sea`): it answers `/hello`
//! and `/json` with exactly the bodies in `bench/expected`, which every
//! stack the benchmark gate compares must answer. Needs `php` on the PATH
//! and the Composer autoloader at the repository root.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_sea");

/// Longest wait for the runtime to listen; a hang fails the test instead.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository")
}

/// The runtime stopped when the test ends, however it ends.
struct Runtime(Child);

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The address of the runtime's "listening" event, read from `lines`.
fn listening(lines: &Receiver<String>) -> String {
    let mut seen = Vec::new();
    loop {
        let Ok(line) = lines.recv_timeout(STEP_TIMEOUT) else {
            panic!(
                "no listening event within {STEP_TIMEOUT:?}:\n{}",
                seen.join("\n")
            );
        };
        if let Ok(event) = serde_json::from_str::<Value>(&line)
            && event["message"] == "listening"
        {
            return event["address"].as_str().expect("an address").to_owned();
        }
        seen.push(line);
    }
}

/// `GET path` on `address`: the status line and the body.
fn get(address: &str, path: &str) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(address).expect("connected");
    stream
        .set_read_timeout(Some(STEP_TIMEOUT))
        .expect("a timeout");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .expect("sent");
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).expect("read");
    let end = reply
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("a head");
    let head = String::from_utf8_lossy(&reply[..end]).into_owned();
    let status = head.lines().next().unwrap_or_default().to_owned();
    (status, reply[end + 4..].to_vec())
}

#[test]
fn the_benchmark_application_answers_what_every_stack_must() {
    let repository = repository();
    let app = repository.join("bench/app");
    let out = std::env::temp_dir().join(format!("ocean-bench-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let built = Command::new(BIN)
        .arg("build")
        .args(["--out", &out.to_string_lossy()])
        .args(["--include", &repository.join("src").to_string_lossy()])
        .current_dir(&app)
        .output()
        .expect("sea runs");
    assert!(
        built.status.success(),
        "{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );

    let mut child = Command::new(Path::new(BIN).with_file_name("ocean-runtime"))
        .arg(format!("--artifact={}", out.display()))
        .args(["--listen=127.0.0.1:0", "--workers=1", "--log-format=json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the runtime runs: build the workspace (cargo test --workspace)");
    let (sender, lines) = channel();
    for stream in [
        Box::new(child.stdout.take().expect("stdout")) as Box<dyn Read + Send>,
        Box::new(child.stderr.take().expect("stderr")),
    ] {
        let sender = sender.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
    }
    let _runtime = Runtime(child);
    let address = listening(&lines);

    for (path, file) in [("/hello", "hello.txt"), ("/json", "json.json")] {
        let expected =
            std::fs::read(repository.join("bench/expected").join(file)).expect("the expected body");
        let (status, body) = get(&address, path);
        assert_eq!(status, "HTTP/1.1 200 OK", "{path}");
        assert!(
            body == expected,
            "{path}: {:?}, not {:?}",
            String::from_utf8_lossy(&body),
            String::from_utf8_lossy(&expected)
        );
    }
    let _ = std::fs::remove_dir_all(&out);
}
