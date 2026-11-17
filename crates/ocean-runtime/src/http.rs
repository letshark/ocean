//! The HTTP/1.1 server, on hyper.
//!
//! | Route | Answer |
//! | --- | --- |
//! | `GET`/`HEAD /healthz` | `200 ok`: the runtime is alive |
//! | `GET`/`HEAD /readyz` | `200 ok` when at least one PHP worker is admitted (or none is configured), `503` otherwise |
//! | any other method on those two | `405`, with `allow: GET, HEAD` |
//! | anything else | a PHP worker, through the pool; `404` without workers |
//!
//! A worker's failure is the client's `502`, its timeout `504`, and a pool
//! that is shutting down `503`. Request bodies over [`MAX_BODY`] get `413`.

use std::convert::Infallible;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::Incoming;
use hyper::header::{ALLOW, CONTENT_TYPE, HeaderName, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use hyper_util::server::graceful::GracefulShutdown;
use tokio::net::TcpListener;
use tracing::{error, warn};

use crate::ipc::frame;
use crate::ipc::pool::{Pool, PoolError};

/// Largest request body passed to PHP.
pub const MAX_BODY: usize = 8 * 1024 * 1024;

/// Pause after a failed `accept()` (for example too many open files), so
/// the loop does not spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(10);

const TEXT: HeaderValue = HeaderValue::from_static("text/plain; charset=utf-8");

/// Headers a worker's response may not set: they describe one connection's
/// framing, which hyper derives from the body it actually sends.
const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "content-length",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// How the open connections ended once shutdown started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drain {
    /// Every connection finished within the drain timeout.
    Complete,
    /// Some connections were still open when the drain timeout ran out;
    /// they are dropped.
    TimedOut,
}

/// What requests are served with: the PHP worker pool, if there is one.
#[derive(Clone, Default)]
pub struct App {
    pool: Option<Arc<Pool>>,
}

impl App {
    #[must_use]
    pub fn new(pool: Option<Arc<Pool>>) -> Self {
        Self { pool }
    }

    /// Ready to take traffic: a worker is admitted, or none is configured.
    fn ready(&self) -> bool {
        self.pool.as_ref().is_none_or(|pool| pool.admitted() > 0)
    }

    async fn handle(self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        match request.uri().path() {
            "/healthz" => probe(request.method(), true),
            "/readyz" => probe(request.method(), self.ready()),
            _ => match self.pool {
                Some(pool) => php(&pool, request).await,
                None => text(StatusCode::NOT_FOUND, "Not Found\n"),
            },
        }
    }
}

/// Serves HTTP/1.1 on `listener` until `shutdown` completes. Then it stops
/// accepting, closes idle keep-alive connections, and gives requests in
/// flight up to `drain_timeout` to finish. The caller stops the pool
/// afterwards.
pub async fn serve(
    listener: TcpListener,
    app: App,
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
                        warn!(%error, "accept failed");
                        tokio::time::sleep(ACCEPT_BACKOFF).await;
                        continue;
                    }
                };
                // Small responses: send them at once instead of waiting for
                // Nagle's algorithm.
                if let Err(error) = stream.set_nodelay(true) {
                    warn!(%error, "set_nodelay failed");
                }
                let app = app.clone();
                let service = service_fn(move |request| {
                    let app = app.clone();
                    async move { Ok::<_, Infallible>(app.handle(request).await) }
                });
                let connection = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service);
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

/// `/healthz` and `/readyz`.
fn probe(method: &Method, ok: bool) -> Response<Full<Bytes>> {
    if method != Method::GET && method != Method::HEAD {
        let mut response = text(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed\n");
        response
            .headers_mut()
            .insert(ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }
    if ok {
        text(StatusCode::OK, "ok\n")
    } else {
        text(StatusCode::SERVICE_UNAVAILABLE, "not ready\n")
    }
}

async fn php(pool: &Arc<Pool>, request: Request<Incoming>) -> Response<Full<Bytes>> {
    let (parts, body) = request.into_parts();
    let body = match Limited::new(body, MAX_BODY).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) if error.downcast_ref::<LengthLimitError>().is_some() => {
            return text(StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large\n");
        }
        Err(_) => return text(StatusCode::BAD_REQUEST, "Bad Request\n"),
    };
    let request = frame::Request {
        method: Bytes::copy_from_slice(parts.method.as_str().as_bytes()),
        target: Bytes::copy_from_slice(
            parts
                .uri
                .path_and_query()
                .map_or("/", |target| target.as_str())
                .as_bytes(),
        ),
        headers: parts
            .headers
            .iter()
            .map(|(name, value)| {
                (
                    Bytes::copy_from_slice(name.as_str().as_bytes()),
                    Bytes::copy_from_slice(value.as_bytes()),
                )
            })
            .collect(),
        body,
    };

    // Not named `target`: that key is the event's own (its module).
    let method = String::from_utf8_lossy(&request.method);
    let uri = String::from_utf8_lossy(&request.target);
    match pool.handle(&request).await {
        Ok(response) => into_http(response).unwrap_or_else(|reason| {
            error!(%method, %uri, %reason, "invalid response from a worker, answering 502");
            text(StatusCode::BAD_GATEWAY, "Bad Gateway\n")
        }),
        Err(PoolError::Closed) => text(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable\n"),
        Err(PoolError::Timeout) => {
            error!(%method, %uri, "the worker timed out, answering 504");
            text(StatusCode::GATEWAY_TIMEOUT, "Gateway Timeout\n")
        }
        Err(error) => {
            error!(%method, %uri, %error, "the worker failed, answering 502");
            text(StatusCode::BAD_GATEWAY, "Bad Gateway\n")
        }
    }
}

/// Builds the HTTP response from a worker's response. Hop-by-hop headers
/// are dropped; a status outside 100-999 or an invalid header is refused.
fn into_http(response: frame::Response) -> Result<Response<Full<Bytes>>, String> {
    let status =
        StatusCode::from_u16(response.status).map_err(|_| format!("status {}", response.status))?;
    let mut http = Response::new(Full::new(response.body));
    *http.status_mut() = status;
    let headers = http.headers_mut();
    for (name, value) in response.headers {
        let name = HeaderName::from_bytes(&name).map_err(|_| format!("header name {name:?}"))?;
        if HOP_BY_HOP.contains(&name.as_str()) {
            continue;
        }
        let value = HeaderValue::from_maybe_shared(value)
            .map_err(|error| format!("header {name}: {error}"))?;
        headers.append(name, value);
    }
    Ok(http)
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
    fn probes() {
        assert_eq!(probe(&Method::GET, true).status(), StatusCode::OK);
        assert_eq!(probe(&Method::HEAD, true).status(), StatusCode::OK);
        assert_eq!(
            probe(&Method::GET, false).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        let post = probe(&Method::POST, true);
        assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(post.headers()[ALLOW], "GET, HEAD");
    }

    #[test]
    fn without_workers_the_runtime_is_ready() {
        assert!(App::default().ready());
    }

    fn worker_response(status: u16, headers: &[(&'static str, &'static [u8])]) -> frame::Response {
        frame::Response {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| {
                    (
                        Bytes::from_static(name.as_bytes()),
                        Bytes::from_static(value),
                    )
                })
                .collect(),
            body: Bytes::from_static(b"body"),
        }
    }

    #[test]
    fn a_worker_response_keeps_its_headers_but_not_hop_by_hop_ones() {
        let http = into_http(worker_response(
            201,
            &[
                ("set-cookie", b"a=1"),
                ("set-cookie", b"b=2"),
                ("content-length", b"999"),
                ("transfer-encoding", b"chunked"),
                ("connection", b"close"),
                ("x-raw", b"\xff"),
            ],
        ))
        .expect("valid");
        assert_eq!(http.status(), StatusCode::CREATED);
        let cookies: Vec<_> = http.headers().get_all("set-cookie").iter().collect();
        assert_eq!(cookies, ["a=1", "b=2"]);
        assert_eq!(http.headers()["x-raw"].as_bytes(), b"\xff");
        for name in ["content-length", "transfer-encoding", "connection"] {
            assert!(!http.headers().contains_key(name), "{name}");
        }
    }

    #[test]
    fn an_invalid_worker_response_is_refused() {
        assert!(into_http(worker_response(99, &[])).is_err());
        assert!(into_http(worker_response(1000, &[])).is_err());
        assert!(into_http(worker_response(200, &[("bad name", b"x")])).is_err());
        assert!(into_http(worker_response(200, &[("x-bad", b"a\nb")])).is_err());
    }
}
