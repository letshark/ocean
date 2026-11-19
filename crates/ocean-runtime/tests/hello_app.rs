//! An application end to end: `tests/apps/hello`, Actions with `#[Route]`
//! and an order slice in Action-Domain-Responder form, served from its
//! artifact (`tests/apps/hello/artifact`, in the shape `sea build` will
//! generate) with the manifest written from the same route list. The
//! runtime matches the route, PHP calls the Action of that route id with
//! typed parameters (and the Request, for an Action that asks), and the
//! Responder's answer goes back. Needs `php` on the PATH and the Composer
//! autoloader at the repository root.

mod common;

use common::{Artifact, Runtime, get, send_body};

/// The table `sea build` would compile from the attributes, in the order of
/// `tests/apps/hello/artifact/Routes.php`.
const ROUTES: &[(&str, &str, &str)] = &[
    ("GET", "/hello", "Ocean\\TestApps\\Hello\\Hello"),
    (
        "GET",
        "/orders/{id:int}",
        "Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderAction",
    ),
    (
        "GET",
        "/o/{id:int}",
        "Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderAction",
    ),
    (
        "GET",
        "/tags/{tag}/{page:int}",
        "Ocean\\TestApps\\Hello\\Tags\\ShowTagPage",
    ),
    (
        "POST",
        "/orders",
        "Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderAction",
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

    for (path, status, body) in [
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
