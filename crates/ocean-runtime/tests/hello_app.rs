//! An application end to end: `tests/apps/hello`, three Actions with
//! `#[Route]`, served from its artifact (`tests/apps/hello/artifact`, in the
//! shape `sea build` will generate) with the manifest written from the same
//! route list. The runtime matches the route, PHP calls the Action of that
//! route id with typed parameters. Needs `php` on the PATH and the Composer
//! autoloader at the repository root.

mod common;

use common::{Artifact, Runtime, get};

/// The table `sea build` would compile from the attributes, in the order of
/// `tests/apps/hello/artifact/Routes.php`.
const ROUTES: &[(&str, &str, &str)] = &[
    ("GET", "/hello", "Ocean\\TestApps\\Hello\\Hello"),
    (
        "GET",
        "/orders/{id:int}",
        "Ocean\\TestApps\\Hello\\Orders\\ShowOrder",
    ),
    (
        "GET",
        "/o/{id:int}",
        "Ocean\\TestApps\\Hello\\Orders\\ShowOrder",
    ),
    (
        "GET",
        "/tags/{tag}/{page:int}",
        "Ocean\\TestApps\\Hello\\Tags\\ShowTagPage",
    ),
];

async fn start() -> Runtime {
    let artifact = Artifact::for_app("tests/apps/hello/artifact/worker.php", "hello-1", ROUTES);
    Runtime::start_artifact(artifact, &["--threads=1", "--workers=1"]).await
}

#[tokio::test(flavor = "multi_thread")]
async fn actions_answer_their_routes_with_typed_parameters() {
    let runtime = start().await;
    let mut stream = runtime.connect().await;

    for (path, body) in [
        ("/hello", "Hello from an Action"),
        ("/orders/42", "order 42 (int)"),
        ("/orders/007", "order 7 (int)"),
        // The same Action on its second route.
        ("/o/-3", "order -3 (int)"),
        ("/tags/caf%C3%A9/3", "tag café, page 3"),
    ] {
        let reply = get(&mut stream, path).await;
        assert_eq!((reply.status, reply.text().as_str()), (200, body), "{path}");
    }
    // A parameter that does not fit its type never reaches the Action.
    assert_eq!(get(&mut stream, "/orders/x").await.status, 404);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_refuses_to_serve_another_build() {
    let artifact = Artifact::for_app("tests/apps/hello/artifact/worker.php", "hello-2", ROUTES);
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio::process::Command::new(common::BIN)
            .args(["--listen=127.0.0.1:0", "--workers=1", &artifact.arg()])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("the runtime gives up within 15 s")
    .expect("the binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("it loaded build hello-1, the runtime serves build hello-2"),
        "{stderr}"
    );
}
