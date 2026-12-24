//! The binary routes with the artifact's table: a path no route names gets
//! 404 from the runtime, a known path with another method 405 with
//! `allow`, `HEAD` is answered by the `GET` route, and a typed parameter
//! that does not fit is 404 too; only matched requests reach PHP, with
//! the route's id and its typed parameters (protocol version 2). Uses
//! `tests/fixtures/test-worker.php`, which itself answers every path it
//! knows, so a 404 or 405 here can only come from the runtime. Needs `php`
//! on the PATH and the Composer autoloader at the repository root.

mod common;

use common::{Artifact, Runtime, find, get, send, send_body};

/// The table: fewer routes than the fixture answers.
const ROUTES: &[(&str, &str)] = &[
    ("GET", "/hello"),
    ("POST", "/echo"),
    ("GET", "/orders/{id:int}"),
    ("GET", "/tags/{tag}/{page:int}"),
];

#[tokio::test(flavor = "multi_thread")]
async fn only_routed_requests_reach_php() {
    let artifact = Artifact::with_routes("", "test-worker.php", ROUTES);
    let runtime = Runtime::start_artifact(artifact, &["--threads=1", "--workers=1"]).await;
    let startup = runtime.startup_log.concat();
    assert_eq!(
        find(&startup, "PHP workers ready")[0]["routes"],
        4,
        "{startup}"
    );
    let mut stream = runtime.connect().await;

    // Routed: PHP answers.
    let hello = get(&mut stream, "/hello").await;
    assert_eq!(
        (hello.status, hello.text().as_str()),
        (200, "Hello, World!")
    );
    let echo = send_body(&mut stream, "POST", "/echo", b"body").await;
    assert_eq!((echo.status, echo.text().as_str()), (200, "body"));
    // The route id and the parameters reach PHP typed: the fixture answers
    // with them as JSON.
    let order = get(&mut stream, "/orders/42?expand=lines").await;
    assert_eq!((order.status, order.text().as_str()), (200, "[42]"));
    assert_eq!(order.header("x-route"), ["2"]);
    let negative = get(&mut stream, "/orders/-9223372036854775808").await;
    assert_eq!(negative.text(), "[-9223372036854775808]");
    let tag = get(&mut stream, "/tags/caf%C3%A9%2Fbar/7").await;
    assert_eq!(
        (tag.status, tag.text().as_str()),
        (200, r#"["café/bar",7]"#)
    );
    assert_eq!(tag.header("x-route"), ["3"]);

    // HEAD on the GET route: PHP answers, without a body.
    let head = send(&mut stream, "HEAD", "/hello").await;
    assert_eq!(head.status, 200);

    // Not routed: the fixture would answer /pid with 200, so a 404 is the
    // runtime's.
    for path in [
        "/pid",
        "/nope",
        "/hello/",
        "/orders/x",
        "/orders/",
        "/orders/1/2",
    ] {
        let reply = get(&mut stream, path).await;
        assert_eq!(reply.status, 404, "{path}");
        assert_eq!(reply.text(), "Not Found\n", "{path}");
        assert_eq!(
            reply.header("content-type"),
            ["text/plain; charset=utf-8"],
            "{path}"
        );
    }

    // A known path with another method.
    let post = send_body(&mut stream, "POST", "/hello", b"").await;
    assert_eq!(post.status, 405);
    assert_eq!(post.header("allow"), ["GET, HEAD"]);
    let get_echo = get(&mut stream, "/echo").await;
    assert_eq!(get_echo.status, 405);
    assert_eq!(get_echo.header("allow"), ["POST"]);

    // The runtime's own routes are not in the table and still answer.
    assert_eq!(get(&mut stream, "/healthz").await.status, 200);
    assert_eq!(get(&mut stream, "/readyz").await.status, 200);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_routes_only_the_runtime_answers() {
    let artifact = Artifact::with_routes("", "test-worker.php", &[]);
    let runtime = Runtime::start_artifact(artifact, &["--threads=1", "--workers=1"]).await;
    let mut stream = runtime.connect().await;
    assert_eq!(get(&mut stream, "/hello").await.status, 404);
    assert_eq!(get(&mut stream, "/").await.status, 404);
    assert_eq!(get(&mut stream, "/healthz").await.status, 200);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}
