//! `ocean-runtime health` against a running runtime, as a container's
//! `HEALTHCHECK` runs it: silent and 0 while `/readyz` answers 200, one
//! line on stderr and 1 otherwise. Needs `php` on the PATH.

mod common;

use std::process::Output;

use common::{BIN, Runtime};

const ARGS: &[&str] = &["--threads=1", "--workers=1"];

/// The binary in health mode with `args`, as Docker runs it.
async fn health(args: &[String]) -> Output {
    tokio::process::Command::new(BIN)
        .arg("health")
        .args(args)
        .output()
        .await
        .expect("the binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn passes_while_the_workers_serve_and_fails_once_the_runtime_stops() {
    let runtime = Runtime::start("test-worker.php", ARGS).await;
    let address = format!("--address={}", runtime.addr);

    let ready = health(std::slice::from_ref(&address)).await;
    assert_eq!(ready.status.code(), Some(0), "{}", stderr(&ready));
    assert_eq!(
        (stdout(&ready), stderr(&ready)),
        (String::new(), String::new())
    );

    let alive = health(&[address.clone(), "--path=/healthz".to_owned()]).await;
    assert_eq!(alive.status.code(), Some(0), "{}", stderr(&alive));

    let missing = health(&[address.clone(), "--path=/missing".to_owned()]).await;
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(stdout(&missing), "");
    assert_eq!(
        stderr(&missing),
        format!(
            "ocean-runtime health: http://{}/missing: answered 404\n",
            runtime.addr
        )
    );

    let stopped_at = runtime.addr;
    runtime.signal("TERM");
    let (clean, log) = runtime.wait().await;
    assert!(clean, "{log}");
    let gone = health(&[format!("--address={stopped_at}")]).await;
    assert_eq!(gone.status.code(), Some(1));
    assert!(
        stderr(&gone).starts_with(&format!(
            "ocean-runtime health: http://{stopped_at}/readyz: cannot connect: "
        )),
        "{}",
        stderr(&gone)
    );
}

#[tokio::test]
async fn a_bad_flag_is_a_usage_error() {
    let output = health(&["--path=readyz".to_owned()]).await;
    assert_eq!(output.status.code(), Some(2));
    let text = stderr(&output);
    assert!(
        text.starts_with("ocean-runtime: invalid --path \"readyz\""),
        "{text}"
    );
    assert!(
        text.contains("\n       ocean-runtime health [--address=ADDR] [--path=PATH]\n"),
        "{text}"
    );
}
