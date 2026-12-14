//! The binary boots only from a valid artifact (plan gate 1): a missing,
//! malformed, older or mismatched artifact, or one without its worker
//! script, fails the start with exit code 1 before any worker boots. A
//! worker that loaded another build is refused too. A relative artifact
//! directory is found from the working directory, as
//! `--artifact=build` in an image's working directory is. Needs `php` on
//! the PATH and the Composer autoloader at the repository root.

mod common;

use std::time::Duration;

use common::{Artifact, BIN, Runtime, find, get, logged};
use ocean_artifact::{MANIFEST_FILE, OCEAN_VERSION};
use tokio::process::Command;

/// Runs the binary on `artifact` and returns the "cannot load the
/// artifact" error it exits with. A runtime that starts instead is killed
/// when the time limit drops it.
async fn refused(artifact: &Artifact) -> String {
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        Command::new(BIN)
            .args(["--listen=127.0.0.1:0", "--workers=1", &artifact.arg()])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("the runtime gives up within 15 s")
    .expect("the binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    let failure = find(&stderr, "cannot load the artifact");
    assert_eq!(failure.len(), 1, "{stderr}");
    assert_eq!(failure[0]["level"], "ERROR", "{stderr}");
    // Checked before the workers boot.
    assert!(!logged(&stderr, "worker started"), "{stderr}");
    assert!(!logged(&stderr, "listening"), "{stderr}");
    failure[0]["error"]
        .as_str()
        .expect("the error is a string")
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_artifact_fails_the_start_with_exit_code_1() {
    // Nothing built.
    let empty = Artifact::empty();
    assert_eq!(
        refused(&empty).await,
        format!(
            "no artifact in {}: manifest.json not found; build one with sea build",
            empty.dir.display()
        )
    );

    let artifact = Artifact::running("test-worker.php");
    let manifest = artifact.dir.join(MANIFEST_FILE);
    let at = artifact.dir.display();
    for (text, starts_with) in [
        (
            r#"{"format": 0}"#.to_owned(),
            format!("the artifact in {at} has format 0, older than format 1 "),
        ),
        (
            r#"{"format": 2}"#.to_owned(),
            format!("the artifact in {at} has format 2, newer than format 1 "),
        ),
        (
            r#"{"format": 1, "ocean": "0.0.9", "worker": "worker.php"}"#.to_owned(),
            format!(
                "the artifact in {at} was built by Ocean 0.0.9, this is Ocean {OCEAN_VERSION}; "
            ),
        ),
        (
            "{".to_owned(),
            format!("invalid artifact manifest {}: ", manifest.display()),
        ),
        (
            format!(
                r#"{{"format": 1, "ocean": "{OCEAN_VERSION}", "build": "test", "worker": "../worker.php", "routes": []}}"#
            ),
            format!(
                "invalid artifact manifest {}: the worker \"../worker.php\" is not a path inside",
                manifest.display()
            ),
        ),
        (
            format!(
                r#"{{"format": 1, "ocean": "{OCEAN_VERSION}", "build": "test", "worker": "gone.php", "routes": []}}"#
            ),
            format!(
                "the worker script {} is missing or not a file",
                artifact.dir.join("gone.php").display()
            ),
        ),
        (
            format!(
                r#"{{"format": 1, "ocean": "{OCEAN_VERSION}", "build": "test", "worker": "worker.php"}}"#
            ),
            format!(
                "invalid artifact manifest {}: no \"routes\" field",
                manifest.display()
            ),
        ),
        (
            format!(
                r#"{{"format": 1, "ocean": "{OCEAN_VERSION}", "build": "test", "worker": "worker.php", "routes": [{{"method": "GET", "path": "/healthz", "action": "App\\Health"}}]}}"#
            ),
            format!(
                "invalid artifact manifest {}: route 0 (GET /healthz): the path \"/healthz\" is answered by the runtime",
                manifest.display()
            ),
        ),
    ] {
        std::fs::write(&manifest, &text).expect("manifest written");
        let error = refused(&artifact).await;
        assert!(error.starts_with(&starts_with), "{text}: {error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relative_artifact_is_found_from_the_working_directory() {
    let artifact = Artifact::running("test-worker.php");
    let parent = artifact.dir.parent().expect("a parent").to_owned();
    let name = artifact
        .dir
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    let mut command = Command::new(BIN);
    command
        .current_dir(&parent)
        .arg(format!("--artifact={name}"))
        .args(["--threads=1", "--workers=1"]);
    let runtime = Runtime::spawn(command, artifact).await;

    let startup = runtime.startup_log.concat();
    let ready = find(&startup, "PHP workers ready");
    assert_eq!(ready.len(), 1, "{startup}");
    assert_eq!(ready[0]["artifact"], name, "{startup}");
    assert_eq!(
        ready[0]["script"],
        format!("{name}/worker.php"),
        "{startup}"
    );

    let mut stream = runtime.connect().await;
    let hello = get(&mut stream, "/hello").await;
    assert_eq!(
        (hello.status, hello.text().as_str()),
        (200, "Hello, World!")
    );

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

/// A worker that dies of a PHP error while it loads, before it sends its
/// output to stderr: PHP's message is logged as the worker's, and the
/// start fails because the worker exited, not because its stdout held
/// something that is not a frame.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_fails_to_load_is_logged_with_php_s_error() {
    let artifact = Artifact::running_after("undefined_boot_function();", "test-worker.php");
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        Command::new(BIN)
            .args(["--listen=127.0.0.1:0", "--workers=1", &artifact.arg()])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("the runtime gives up within 15 s")
    .expect("the binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    let said: Vec<_> = common::events(&stderr)
        .into_iter()
        .filter(|event| {
            event["message"].as_str().is_some_and(|message| {
                message.contains("Call to undefined function undefined_boot_function()")
            })
        })
        .collect();
    assert!(!said.is_empty(), "{stderr}");
    assert!(
        said.iter().all(|event| event["target"] == "php"),
        "{stderr}"
    );
    let failure = find(&stderr, "cannot start the PHP workers");
    assert_eq!(failure.len(), 1, "{stderr}");
    assert_eq!(
        failure[0]["error"], "PHP worker did not boot: it exited before reporting ready",
        "{stderr}"
    );
}

/// A worker that loaded another build than the artifact's (ADR-0015) is
/// refused: here the worker script announces "other", the manifest "test".
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_of_another_build_fails_the_start() {
    let artifact = Artifact::running_after("$build = 'other';", "test-worker.php");
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        Command::new(BIN)
            .args(["--listen=127.0.0.1:0", "--workers=1", &artifact.arg()])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("the runtime gives up within 15 s")
    .expect("the binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    let failure = find(&stderr, "cannot start the PHP workers");
    assert_eq!(failure.len(), 1, "{stderr}");
    assert_eq!(
        failure[0]["error"],
        "PHP worker did not boot: it loaded build other, the runtime serves build test",
        "{stderr}"
    );
    // At the start nothing changed under the runtime: the artifact does not
    // hold together.
    assert_eq!(
        failure[0]["hint"],
        "the artifact's manifest and its worker code come from different builds: rebuild the \
         artifact",
        "{stderr}"
    );
    assert!(!logged(&stderr, "listening"), "{stderr}");
}
