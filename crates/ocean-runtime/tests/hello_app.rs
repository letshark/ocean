//! An application end to end: `tests/apps/hello`, Actions with `#[Route]`
//! and an order slice in Action-Domain-Responder form, served from the
//! artifact `sea build` wrote (`tests/apps/hello/artifact`; `sea`'s build
//! tests hold it equal to what `sea build` writes, byte for byte). The
//! runtime matches the route, PHP takes the Action of that route id from
//! the compiled container (booted from the environment at worker start)
//! and calls it with typed parameters (and the Request, for an Action that
//! asks), and the Responder's answer goes back. Needs `php` on the PATH,
//! with the `ocean` extension loaded at this version (ADR-0021), and the
//! Composer autoloader at the repository root, which the app's own
//! `vendor/autoload.php` loads.

mod common;

use std::time::Duration;

use common::{Artifact, BIN, Runtime, events, find, get, logged, read_reply, send_body};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Where `sea build` wrote the hello app's artifact.
const BUILT: &str = "tests/apps/hello/artifact";

/// The environment the hello app's `#[Env]` parameters read.
const ENV: &[(&str, &str)] = &[("HELLO_GREETING", "Hello"), ("HELLO_MAX_QUANTITY", "100")];

/// The runtime binary on `artifact`, with the given environment (and none
/// of `ENV` beyond it) passed on to its workers.
fn command(artifact: &Artifact, env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(BIN);
    command
        .arg(artifact.arg())
        .args(["--threads=1", "--workers=1"]);
    for (name, _) in ENV {
        command.env_remove(name);
    }
    command.envs(env.iter().copied());
    command
}

async fn start() -> Runtime {
    let artifact = Artifact::built(BUILT);
    Runtime::spawn(command(&artifact, ENV), artifact).await
}

/// Runs the binary until it gives up starting, and returns its log.
async fn failed_start(mut command: Command) -> String {
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        command
            .arg("--listen=127.0.0.1:0")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("the runtime gives up within 15 s")
    .expect("the binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    stderr
}

#[tokio::test(flavor = "multi_thread")]
async fn actions_answer_their_routes_with_typed_parameters() {
    let runtime = start().await;
    let mut stream = runtime.connect().await;

    for (path, status, body) in [
        // The greeting from the environment, the name from this request:
        // a request-scoped service, built per request.
        ("/hello", 200, "Hello from an Action"),
        ("/hello?name=Ocean", 200, "Hello from Ocean"),
        ("/hello", 200, "Hello from an Action"),
        ("/orders/42", 200, r#"{"id":42,"quantity":2}"#),
        ("/orders/0042", 200, r#"{"id":42,"quantity":2}"#),
        // The same Action on its second route.
        ("/o/42", 200, r#"{"id":42,"quantity":2}"#),
        // Each OrderError case, answered by the Responder.
        ("/orders/7", 410, "order 7 was cancelled"),
        ("/orders/1", 404, "order 1 not found"),
        ("/tags/caf%C3%A9/3", 200, "tag café, page 3"),
    ] {
        let reply = get(&mut stream, path).await;
        assert_eq!(
            (reply.status, reply.text().as_str()),
            (status, body),
            "{path}"
        );
    }
    let order = get(&mut stream, "/orders/42").await;
    assert_eq!(order.header("content-type"), ["application/json"]);
    // The request-scoped Responder reads this request's Accept header.
    stream
        .write_all(b"GET /orders/42 HTTP/1.1\r\nhost: test\r\naccept: text/plain\r\n\r\n")
        .await
        .expect("request written");
    let text = read_reply(&mut stream, true).await;
    assert_eq!(
        (text.status, text.text().as_str()),
        (200, "order 42: 2 items")
    );
    // And the next request, without it, gets JSON again.
    let again = get(&mut stream, "/orders/42").await;
    assert_eq!(again.header("content-type"), ["application/json"]);
    // A parameter that does not fit its type never reaches the Action: the
    // runtime's 404, not the Responder's.
    let not_int = get(&mut stream, "/orders/x").await;
    assert_eq!(
        (not_int.status, not_int.text().as_str()),
        (404, "Not Found\n")
    );

    // An Action that reads the body, through the Request.
    let placed = send_body(&mut stream, "POST", "/orders", br#"{"quantity":3}"#).await;
    assert_eq!(
        (placed.status, placed.text().as_str()),
        (201, r#"{"id":100,"quantity":3}"#)
    );
    assert_eq!(placed.header("location"), ["/orders/100"]);
    for (body, status) in [
        (&b"not json"[..], 400),
        (br#"{"quantity":0}"#, 422),
        (br#"{"count":3}"#, 422),
    ] {
        let reply = send_body(&mut stream, "POST", "/orders", body).await;
        assert_eq!(reply.status, status, "{}", String::from_utf8_lossy(body));
    }

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_refuses_to_serve_another_build() {
    // The built worker script and route table, under a manifest that names
    // another build.
    let built =
        ocean_artifact::Artifact::load(Artifact::built(BUILT).dir.clone()).expect("the artifact");
    let routes: Vec<(&str, &str, &str)> = built
        .manifest()
        .routes
        .iter()
        .map(|route| (route.method(), route.path(), route.action()))
        .collect();
    let artifact = Artifact::for_app(&format!("{BUILT}/worker.php"), "another", &routes);
    let stderr = failed_start(command(&artifact, ENV)).await;
    assert!(
        stderr.contains(&format!(
            "it loaded build {}, the runtime serves build another",
            built.manifest().build
        )),
        "{stderr}"
    );
}

/// PHP without the `ocean` extension (`php -n`, no ini file): the worker
/// names it and the version it needs, before it boots the container, and
/// the runtime does not start serving (ADR-0021). The other tests run with
/// the extension loaded at this version, so a check that refused it would
/// fail them.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_without_the_extension_does_not_start() {
    use std::os::unix::fs::PermissionsExt as _;

    let version = ocean_artifact::OCEAN_VERSION;
    let wrapper = Artifact::empty();
    let php = wrapper.dir.join("php-without-ini");
    std::fs::write(&php, "#!/bin/sh\nexec php -n \"$@\"\n").expect("the wrapper is written");
    std::fs::set_permissions(&php, std::fs::Permissions::from_mode(0o755))
        .expect("the wrapper is executable");

    let artifact = Artifact::built(BUILT);
    let mut command = command(&artifact, ENV);
    command.arg(format!("--php={}", php.display()));
    let stderr = failed_start(command).await;
    let line = format!(
        "ocean-worker: cannot start: the ocean extension is not loaded, and letshark/ocean \
         {version} needs it at version {version}; load it with extension=ocean (Ocean's images do)"
    );
    let said = find(&stderr, &line);
    assert_eq!(said.len(), 1, "{line}\n{stderr}");
    assert_eq!(said[0]["level"], "ERROR", "{stderr}");
    assert_eq!(said[0]["target"], "php", "{stderr}");
    // Before the container boots: the environment is complete here, and no
    // other line comes from the worker.
    assert!(
        !events(&stderr).iter().any(|event| event["message"]
            .as_str()
            .is_some_and(|text| text.contains("cannot boot"))),
        "{stderr}"
    );
    assert_eq!(find(&stderr, "worker did not boot").len(), 1, "{stderr}");
    assert!(!logged(&stderr, "listening"), "{stderr}");
}

/// Variables `#[Env]` parameters need are missing or malformed: the
/// container does not boot, the worker names every one of them, and the
/// runtime does not start serving.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_without_its_environment_does_not_boot() {
    const NO_GREETING: &str =
        "ocean-worker: cannot boot: the environment variable HELLO_GREETING is not set";
    const NO_MAX: &str =
        "ocean-worker: cannot boot: the environment variable HELLO_MAX_QUANTITY is not set";
    const BAD_MAX: &str = "ocean-worker: cannot boot: the environment variable \
                           HELLO_MAX_QUANTITY is not an integer written plainly (digits, an \
                           optional leading -, no leading zero, within 64 bits)";
    for (env, why) in [
        (&[("HELLO_MAX_QUANTITY", "100")][..], &[NO_GREETING][..]),
        (
            &[("HELLO_GREETING", "Hello"), ("HELLO_MAX_QUANTITY", "08")],
            &[BAD_MAX],
        ),
        // Both at once: one start names both.
        (&[], &[NO_GREETING, NO_MAX]),
    ] {
        let artifact = Artifact::built(BUILT);
        let stderr = failed_start(command(&artifact, env)).await;
        for line in why {
            let said = find(&stderr, line);
            assert_eq!(said.len(), 1, "{line}\n{stderr}");
            assert_eq!(said[0]["level"], "ERROR", "{stderr}");
            assert_eq!(said[0]["target"], "php", "{stderr}");
        }
        assert_eq!(find(&stderr, "worker did not boot").len(), 1, "{stderr}");
        assert!(!logged(&stderr, "listening"), "{stderr}");
    }
}
