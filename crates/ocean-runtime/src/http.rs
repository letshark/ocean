//! The HTTP server, on hyper: HTTP/1.1, and over TLS also HTTP/2.
//!
//! | Route | Answer |
//! | --- | --- |
//! | `GET`/`HEAD /healthz` | `200 ok`: the runtime is alive |
//! | `GET`/`HEAD /readyz` | `200 ok` when at least one PHP worker is admitted (or none is configured), `503` otherwise |
//! | any other method on those two | `405`, with `allow: GET, HEAD` |
//! | a path and method a route names | a PHP worker, through the pool |
//! | a path a route names, another method | `405`, with the `allow` header |
//! | anything else | `404` |
//!
//! The routes come from the artifact; [`crate::router`] says how a request
//! is matched.
//!
//! A worker's failure is the client's `502`, its timeout `504`, and a pool
//! that is shutting down, or has no worker ready within the request
//! timeout, `503`. Request bodies over [`MAX_BODY`] get `413`.

use std::convert::Infallible;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::Incoming;
use hyper::header::{ALLOW, CONTENT_TYPE, HOST, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use hyper::server::conn::{http1, http2};
use hyper::service::{Service, service_fn};
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::graceful::{GracefulShutdown, Watcher};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tracing::{debug, error, warn};

use crate::ipc::frame::{self, Param};
use crate::ipc::pool::{Pool, PoolError};
use crate::router::{Found, Router};
use crate::tls;

/// Largest request body passed to PHP.
pub const MAX_BODY: usize = 8 * 1024 * 1024;

/// Pause after a failed `accept()` (for example too many open files), so
/// the loop does not spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(10);

/// Longest a client may take to complete the TLS handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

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

/// What requests are served with: the routes, and the PHP worker pool
/// that answers them, if there is one.
#[derive(Clone, Default)]
pub struct App {
    pool: Option<Arc<Pool>>,
    router: Arc<Router>,
    /// The last request id given to a worker request (ADR-0015).
    requests: Arc<AtomicU64>,
}

impl App {
    #[must_use]
    pub fn new(pool: Option<Arc<Pool>>, router: Arc<Router>) -> Self {
        Self {
            pool,
            router,
            requests: Arc::default(),
        }
    }

    /// Ready to take traffic: a worker is admitted, or none is configured.
    fn ready(&self) -> bool {
        self.pool.as_ref().is_none_or(|pool| pool.admitted() > 0)
    }

    async fn handle(self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        match request.uri().path() {
            "/healthz" => probe(request.method(), true),
            "/readyz" => probe(request.method(), self.ready()),
            path => match self.router.find(request.method(), path) {
                Found::Route { id, params } => match self.pool {
                    Some(pool) => {
                        let request_id = self.requests.fetch_add(1, Ordering::Relaxed) + 1;
                        php(&pool, request, request_id, id, params).await
                    }
                    None => text(StatusCode::NOT_FOUND, "Not Found\n"),
                },
                Found::MethodNotAllowed(allow) => {
                    let mut response = text(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed\n");
                    if let Ok(allow) = HeaderValue::from_str(&allow) {
                        response.headers_mut().insert(ALLOW, allow);
                    }
                    response
                }
                Found::NotFound => text(StatusCode::NOT_FOUND, "Not Found\n"),
            },
        }
    }
}

/// Serves `listener` until `shutdown` completes: plain HTTP/1.1, or with
/// `tls` HTTPS, where ALPN picks HTTP/2 or HTTP/1.1. Then it stops
/// accepting, closes idle keep-alive connections, and gives requests in
/// flight up to `drain_timeout` to finish. The caller stops the pool
/// afterwards.
pub async fn serve(
    listener: TcpListener,
    app: App,
    tls: Option<TlsAcceptor>,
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
                if let Some(acceptor) = &tls {
                    // The handshake runs in the connection's own task, so a
                    // slow client does not hold up the accept loop.
                    tokio::spawn(serve_tls(
                        acceptor.clone(),
                        stream,
                        app.clone(),
                        graceful.watcher(),
                    ));
                } else {
                    let connection = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service(app.clone()));
                    let connection = graceful.watch(connection);
                    tokio::spawn(async move {
                        // Clients closing or resetting connections is normal.
                        let _ = connection.await;
                    });
                }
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

/// One HTTPS connection: the handshake, then HTTP/2 if the client chose it
/// through ALPN, HTTP/1.1 otherwise. A failed handshake (a scanner, a
/// client that gives up, plain HTTP sent to this port) is routine and only
/// logged at debug level.
async fn serve_tls(acceptor: TlsAcceptor, stream: TcpStream, app: App, watcher: Watcher) {
    let stream = match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            debug!(%error, "TLS handshake failed");
            return;
        }
        Err(_) => {
            debug!("TLS handshake timed out");
            return;
        }
    };
    let h2 = stream.get_ref().1.alpn_protocol() == Some(tls::H2);
    let io = TokioIo::new(stream);
    // Clients closing or resetting connections is normal.
    if h2 {
        let connection =
            http2::Builder::new(TokioExecutor::new()).serve_connection(io, service(app));
        let _ = watcher.watch(connection).await;
    } else {
        let connection = http1::Builder::new().serve_connection(io, service(app));
        let _ = watcher.watch(connection).await;
    }
}

/// The hyper service of one connection.
fn service(
    app: App,
) -> impl Service<
    Request<Incoming>,
    Response = Response<Full<Bytes>>,
    Error = Infallible,
    Future: Send + 'static,
> + Clone
+ Send
+ 'static {
    service_fn(move |request| {
        let app = app.clone();
        async move { Ok::<_, Infallible>(app.handle(request).await) }
    })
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

/// Hands a routed request to a worker: `id` is its request id, `route` and
/// `params` what the router matched.
async fn php(
    pool: &Arc<Pool>,
    request: Request<Incoming>,
    id: u64,
    route: u32,
    params: Vec<Param>,
) -> Response<Full<Bytes>> {
    let (parts, body) = request.into_parts();
    let body = match Limited::new(body, MAX_BODY).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) if error.downcast_ref::<LengthLimitError>().is_some() => {
            return text(StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large\n");
        }
        Err(_) => return text(StatusCode::BAD_REQUEST, "Bad Request\n"),
    };
    let request = frame::Request {
        id,
        route,
        params,
        method: Bytes::copy_from_slice(parts.method.as_str().as_bytes()),
        target: Bytes::copy_from_slice(
            parts
                .uri
                .path_and_query()
                .map_or("/", |target| target.as_str())
                .as_bytes(),
        ),
        headers: worker_headers(&parts.headers, &parts.uri),
        body,
    };

    // Not named `target`: that key is the event's own (its module).
    let method = String::from_utf8_lossy(&request.method);
    let uri = String::from_utf8_lossy(&request.target);
    match pool.handle(&request).await {
        Ok(response) => into_http(response).unwrap_or_else(|reason| {
            error!(request = id, %method, %uri, %reason, "invalid response from a worker, answering 502");
            text(StatusCode::BAD_GATEWAY, "Bad Gateway\n")
        }),
        Err(PoolError::NoWorker) => {
            if let Some(refused) = pool.note_refused() {
                warn!(
                    request = id,
                    %method,
                    %uri,
                    refused,
                    "no PHP worker is ready, answering 503"
                );
            }
            let mut response = text(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable\n");
            if let Some(wait) = pool.retry_after() {
                // Whole seconds, at least 1: when the next worker may boot.
                let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
                response
                    .headers_mut()
                    .insert(RETRY_AFTER, HeaderValue::from(seconds.max(1)));
            }
            response
        }
        Err(PoolError::Closed) => text(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable\n"),
        Err(PoolError::Timeout) => {
            error!(request = id, %method, %uri, "the worker timed out, answering 504");
            text(StatusCode::GATEWAY_TIMEOUT, "Gateway Timeout\n")
        }
        Err(error) => {
            error!(request = id, %method, %uri, %error, "the worker failed, answering 502");
            text(StatusCode::BAD_GATEWAY, "Bad Gateway\n")
        }
    }
}

/// The request headers as the worker receives them. HTTP/2 carries the host
/// in the `:authority` pseudo-header rather than in `host`; it is passed on
/// as `host`, so PHP sees the same header over either protocol.
fn worker_headers(headers: &HeaderMap, uri: &Uri) -> Vec<(Bytes, Bytes)> {
    let mut pairs: Vec<(Bytes, Bytes)> = headers
        .iter()
        .map(|(name, value)| {
            (
                Bytes::copy_from_slice(name.as_str().as_bytes()),
                Bytes::copy_from_slice(value.as_bytes()),
            )
        })
        .collect();
    if !headers.contains_key(HOST)
        && let Some(authority) = uri.authority()
    {
        pairs.push((
            Bytes::from_static(b"host"),
            Bytes::copy_from_slice(authority.as_str().as_bytes()),
        ));
    }
    pairs
}

/// Builds the HTTP response from a worker's response. Hop-by-hop headers
/// are dropped; a status outside 100-599 or an invalid header is refused.
fn into_http(response: frame::Response) -> Result<Response<Full<Bytes>>, String> {
    // RFC 9110 defines 100 to 599; hyper would send any three digits.
    let status = StatusCode::from_u16(response.status)
        .ok()
        .filter(|status| status.as_u16() <= 599)
        .ok_or_else(|| format!("status {}", response.status))?;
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
            id: 1,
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
    fn http2_requests_pass_their_authority_as_host() {
        let mut headers = HeaderMap::new();
        headers.insert("accept", HeaderValue::from_static("*/*"));
        let uri: Uri = "https://example.test:8443/orders?id=1"
            .parse()
            .expect("a URI");
        assert_eq!(
            worker_headers(&headers, &uri),
            [
                (Bytes::from_static(b"accept"), Bytes::from_static(b"*/*")),
                (
                    Bytes::from_static(b"host"),
                    Bytes::from_static(b"example.test:8443")
                ),
            ]
        );

        // HTTP/1.1 sends host itself; it is not doubled.
        headers.insert(HOST, HeaderValue::from_static("example.test"));
        let pairs = worker_headers(&headers, &uri);
        assert_eq!(pairs.iter().filter(|(name, _)| name == "host").count(), 1);
        assert_eq!(
            worker_headers(&headers, &"/orders".parse().expect("a URI")).len(),
            2
        );
    }

    #[test]
    fn an_invalid_worker_response_is_refused() {
        assert!(into_http(worker_response(99, &[])).is_err());
        assert!(into_http(worker_response(600, &[])).is_err());
        assert!(into_http(worker_response(999, &[])).is_err());
        assert!(into_http(worker_response(1000, &[])).is_err());
        assert!(into_http(worker_response(599, &[])).is_ok());
        assert!(into_http(worker_response(200, &[("bad name", b"x")])).is_err());
        assert!(into_http(worker_response(200, &[("x-bad", b"a\nb")])).is_err());
    }
}
