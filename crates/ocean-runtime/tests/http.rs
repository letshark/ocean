//! The HTTP server on an ephemeral port: routes answered by the runtime,
//! keep-alive, and graceful shutdown.

mod common;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use common::{closed_within, get, send};
use ocean_runtime::http::{self, App, Drain};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

struct Server {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<Drain>,
}

impl Server {
    async fn start(drain_timeout: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bound");
        let addr = listener.local_addr().expect("an address");
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(http::serve(
            listener,
            App::default(),
            None,
            drain_timeout,
            async {
                let _ = stopped.await;
            },
        ));
        Self { addr, stop, task }
    }

    async fn connect(&self) -> TcpStream {
        TcpStream::connect(self.addr).await.expect("connected")
    }

    /// Starts the shutdown and waits for `serve()` to return.
    async fn stop(self, within: Duration) -> Drain {
        self.stop.send(()).expect("serve() is running");
        tokio::time::timeout(within, self.task)
            .await
            .expect("serve() returned in time")
            .expect("serve() did not panic")
    }
}

#[tokio::test]
async fn healthz_answers_on_a_kept_alive_connection() {
    let server = Server::start(Duration::from_secs(5)).await;
    let mut stream = server.connect().await;

    let ok = get(&mut stream, "/healthz").await;
    assert_eq!(ok.status, 200);
    assert_eq!(ok.header("content-type"), ["text/plain; charset=utf-8"]);
    assert_eq!(ok.body, b"ok\n");

    // The same connection serves the next requests.
    let head = send(&mut stream, "HEAD", "/healthz").await;
    assert_eq!(head.status, 200);
    assert_eq!(head.header("content-length"), ["3"]);

    let post = send(&mut stream, "POST", "/healthz").await;
    assert_eq!(post.status, 405);
    assert_eq!(post.header("allow"), ["GET, HEAD"]);

    // Without workers: other paths are 404, and the runtime is ready.
    assert_eq!(get(&mut stream, "/").await.status, 404);
    assert_eq!(get(&mut stream, "/readyz").await.status, 200);
    assert_eq!(get(&mut stream, "/healthz?probe=1").await.status, 200);

    assert_eq!(server.stop(Duration::from_secs(2)).await, Drain::Complete);
}

#[tokio::test]
async fn shutdown_closes_idle_connections_and_stops_accepting() {
    let server = Server::start(Duration::from_secs(5)).await;
    let addr = server.addr;
    let mut idle = server.connect().await;
    assert_eq!(get(&mut idle, "/healthz").await.status, 200);

    // An idle keep-alive connection does not hold the shutdown up to the
    // drain timeout.
    let started = Instant::now();
    assert_eq!(server.stop(Duration::from_secs(2)).await, Drain::Complete);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );

    assert!(
        closed_within(&mut idle, Duration::from_secs(1)).await,
        "idle connection still open"
    );
    assert!(
        TcpStream::connect(addr).await.is_err(),
        "listener still accepting after shutdown"
    );
}

#[tokio::test]
async fn the_drain_timeout_bounds_the_shutdown() {
    let drain_timeout = Duration::from_millis(300);
    let server = Server::start(drain_timeout).await;

    // A client that stops in the middle of its request head.
    let mut stuck = server.connect().await;
    stuck
        .write_all(b"GET /healthz HTTP/1.1\r\nhost: test\r\n")
        .await
        .expect("written");
    // Let the server read what was sent.
    tokio::time::sleep(Duration::from_millis(50)).await;

    let started = Instant::now();
    let drain = server.stop(Duration::from_secs(2)).await;
    let elapsed = started.elapsed();
    assert!(
        elapsed < drain_timeout + Duration::from_millis(500),
        "{drain:?} after {elapsed:?}"
    );
}
