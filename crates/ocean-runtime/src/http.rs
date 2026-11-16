//! The HTTP/1.1 server, on hyper. Routes the runtime answers itself:
//!
//! | Route | Answer |
//! | --- | --- |
//! | `GET`/`HEAD /healthz` | `200 ok`: the runtime is alive |
//! | any other method on `/healthz` | `405`, with `allow: GET, HEAD` |
//! | anything else | `404`, until worker dispatch arrives |

use std::convert::Infallible;
use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::header::{ALLOW, CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use hyper_util::server::graceful::GracefulShutdown;
use tokio::net::TcpListener;

/// Pause after a failed `accept()` (for example too many open files), so
/// the loop does not spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(10);

const TEXT: HeaderValue = HeaderValue::from_static("text/plain; charset=utf-8");

/// How the open connections ended once shutdown started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drain {
    /// Every connection finished within the drain timeout.
    Complete,
    /// Some connections were still open when the drain timeout ran out;
    /// they are dropped.
    TimedOut,
}

/// Serves HTTP/1.1 on `listener` until `shutdown` completes. Then it stops
/// accepting, closes idle keep-alive connections, and gives requests in
/// flight up to `drain_timeout` to finish.
pub async fn serve(
    listener: TcpListener,
    drain_timeout: Duration,
    shutdown: impl Future<Output = ()>,
) -> Drain {
    let graceful = GracefulShutdown::new();
    let mut shutdown = pin!(shutdown);

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let stream = match accepted {
                    Ok((stream, _)) => stream,
                    Err(error) => {
                        eprintln!("ocean-runtime: accept failed: {error}");
                        tokio::time::sleep(ACCEPT_BACKOFF).await;
                        continue;
                    }
                };
                // Small responses: send them at once instead of waiting for
                // Nagle's algorithm.
                if let Err(error) = stream.set_nodelay(true) {
                    eprintln!("ocean-runtime: set_nodelay failed: {error}");
                }
                let connection = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service_fn(handle));
                let connection = graceful.watch(connection);
                tokio::spawn(async move {
                    // Clients closing or resetting connections is normal.
                    let _ = connection.await;
                });
            }
            () = &mut shutdown => break,
        }
    }

    drop(listener);
    tokio::select! {
        () = graceful.shutdown() => Drain::Complete,
        () = tokio::time::sleep(drain_timeout) => Drain::TimedOut,
    }
}

async fn handle(request: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    Ok(route(request.method(), request.uri().path()))
}

fn route(method: &Method, path: &str) -> Response<Full<Bytes>> {
    match path {
        "/healthz" if method == Method::GET || method == Method::HEAD => {
            text(StatusCode::OK, "ok\n")
        }
        "/healthz" => {
            let mut response = text(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed\n");
            response
                .headers_mut()
                .insert(ALLOW, HeaderValue::from_static("GET, HEAD"));
            response
        }
        _ => text(StatusCode::NOT_FOUND, "Not Found\n"),
    }
}

fn text(status: StatusCode, body: &'static str) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from_static(body.as_bytes())));
    *response.status_mut() = status;
    response.headers_mut().insert(CONTENT_TYPE, TEXT);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        assert_eq!(route(&Method::GET, "/healthz").status(), StatusCode::OK);
        assert_eq!(route(&Method::HEAD, "/healthz").status(), StatusCode::OK);

        let post = route(&Method::POST, "/healthz");
        assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(post.headers()[ALLOW], "GET, HEAD");

        for path in ["/", "/healthz/", "/HEALTHZ", "/readyz", "/healthz.json"] {
            assert_eq!(
                route(&Method::GET, path).status(),
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
    }
}
