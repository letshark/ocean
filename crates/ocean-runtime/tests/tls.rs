//! The binary with `--tls-cert` and `--tls-key`: HTTPS with HTTP/1.1 or
//! HTTP/2 chosen through ALPN, TLS 1.3 with the post-quantum key exchange,
//! TLS 1.2 still accepted, no plain HTTP on the TLS port, a graceful
//! shutdown over HTTP/2, and a start that fails on a wrong certificate or
//! key. Each run uses a fresh self-signed certificate for `localhost`.
//! Needs `php` on the PATH and the Composer autoloader at the repository
//! root.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use common::{BIN, Runtime, find, get, logged};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http2;
use hyper::{Request, Version};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::crypto::{SupportedKxGroup, aws_lc_rs};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, NamedGroup, ProtocolVersion, RootCertStore, SupportedProtocolVersion};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

/// A self-signed certificate for `localhost`, written to PEM files that are
/// removed on drop.
struct Certificate {
    cert: PathBuf,
    key: PathBuf,
    der: CertificateDer<'static>,
}

impl Certificate {
    fn generate(name: &str) -> Self {
        let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
            .expect("a certificate");
        let dir = std::env::temp_dir();
        let prefix = format!("ocean-tls-test-{}-{name}", std::process::id());
        let cert = dir.join(format!("{prefix}-cert.pem"));
        let key = dir.join(format!("{prefix}-key.pem"));
        std::fs::write(&cert, certified.cert.pem()).expect("certificate written");
        std::fs::write(&key, certified.signing_key.serialize_pem()).expect("key written");
        Self {
            cert,
            key,
            der: certified.cert.der().clone(),
        }
    }

    fn args(&self) -> [String; 2] {
        [
            format!("--tls-cert={}", self.cert.display()),
            format!("--tls-key={}", self.key.display()),
        ]
    }
}

impl Drop for Certificate {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.cert);
        let _ = std::fs::remove_file(&self.key);
    }
}

fn worker_arg() -> String {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test-worker.php");
    format!("--worker={}", script.display())
}

async fn start(certificate: &Certificate) -> Runtime {
    let [cert, key] = certificate.args();
    let worker = worker_arg();
    let runtime = Runtime::start(&[
        "--threads=2",
        "--workers=1",
        "--drain-timeout=5",
        &cert,
        &key,
        &worker,
    ])
    .await;
    assert_eq!(
        runtime.listening["scheme"], "https",
        "{}",
        runtime.listening
    );
    runtime
}

/// A TLS connection to the runtime that trusts `certificate`, offers
/// `alpn` and allows `versions`.
async fn connect(
    runtime: &Runtime,
    certificate: &Certificate,
    alpn: &[&[u8]],
    versions: &[&'static SupportedProtocolVersion],
) -> TlsStream<TcpStream> {
    let mut roots = RootCertStore::empty();
    roots.add(certificate.der.clone()).expect("a root");
    let mut config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_protocol_versions(versions)
        .expect("valid versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|protocol| protocol.to_vec()).collect();
    let tcp = runtime.connect().await;
    let name = ServerName::try_from("localhost").expect("a server name");
    tokio::time::timeout(
        Duration::from_secs(10),
        TlsConnector::from(Arc::new(config)).connect(name, tcp),
    )
    .await
    .expect("the handshake within 10 s")
    .expect("the handshake succeeds")
}

/// An HTTP/2 client on a TLS connection that negotiated `h2`.
async fn http2_client(stream: TlsStream<TcpStream>) -> http2::SendRequest<Full<Bytes>> {
    let (sender, connection) = http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
        .await
        .expect("the HTTP/2 handshake");
    tokio::spawn(connection);
    sender
}

/// Sends one HTTP/2 request and returns its status, version and body.
async fn send_h2(
    sender: &mut http2::SendRequest<Full<Bytes>>,
    method: &str,
    path: &str,
    body: &'static [u8],
) -> (u16, Version, String) {
    let request = Request::builder()
        .method(method)
        .uri(format!("https://localhost{path}"))
        .body(Full::new(Bytes::from_static(body)))
        .expect("a request");
    let response = tokio::time::timeout(Duration::from_secs(10), sender.send_request(request))
        .await
        .expect("an answer within 10 s")
        .expect("an answer");
    let status = response.status().as_u16();
    let version = response.version();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("the body")
        .to_bytes();
    (status, version, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn https_serves_http_1_1_and_http_2_by_alpn() {
    let certificate = Certificate::generate("alpn");
    let runtime = start(&certificate).await;

    // HTTP/1.1, chosen through ALPN, over TLS 1.3 with the post-quantum
    // key exchange (plan decision 5).
    let mut https = connect(&runtime, &certificate, &[b"http/1.1"], rustls::ALL_VERSIONS).await;
    {
        let (_, session) = https.get_ref();
        assert_eq!(session.alpn_protocol(), Some(&b"http/1.1"[..]));
        assert_eq!(session.protocol_version(), Some(ProtocolVersion::TLSv1_3));
        assert_eq!(
            session
                .negotiated_key_exchange_group()
                .map(SupportedKxGroup::name),
            Some(NamedGroup::X25519MLKEM768)
        );
    }
    let hello = get(&mut https, "/hello").await;
    assert_eq!(
        (hello.status, hello.text().as_str()),
        (200, "Hello, World!")
    );
    assert_eq!(get(&mut https, "/healthz").await.status, 200);

    // A client without ALPN gets HTTP/1.1.
    let mut plain_alpn = connect(&runtime, &certificate, &[], rustls::ALL_VERSIONS).await;
    assert_eq!(plain_alpn.get_ref().1.alpn_protocol(), None);
    assert_eq!(get(&mut plain_alpn, "/hello").await.status, 200);

    // HTTP/2, chosen through ALPN, through to PHP and back.
    let h2 = connect(
        &runtime,
        &certificate,
        &[b"h2", b"http/1.1"],
        rustls::ALL_VERSIONS,
    )
    .await;
    assert_eq!(h2.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
    let mut sender = http2_client(h2).await;
    assert_eq!(
        send_h2(&mut sender, "GET", "/hello", b"").await,
        (200, Version::HTTP_2, "Hello, World!".to_owned())
    );
    assert_eq!(
        send_h2(&mut sender, "POST", "/echo", b"over h2").await,
        (200, Version::HTTP_2, "over h2".to_owned())
    );
    assert_eq!(
        send_h2(&mut sender, "GET", "/healthz", b"").await,
        (200, Version::HTTP_2, "ok\n".to_owned())
    );

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    assert!(logged(&log, "stopped"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_1_2_is_still_accepted() {
    let certificate = Certificate::generate("tls12");
    let runtime = start(&certificate).await;

    let mut https = connect(
        &runtime,
        &certificate,
        &[b"http/1.1"],
        &[&rustls::version::TLS12],
    )
    .await;
    assert_eq!(
        https.get_ref().1.protocol_version(),
        Some(ProtocolVersion::TLSv1_2)
    );
    assert_eq!(get(&mut https, "/hello").await.status, 200);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_http_on_the_tls_port_gets_no_answer() {
    let certificate = Certificate::generate("plain");
    let runtime = start(&certificate).await;

    let mut tcp = runtime.connect().await;
    tcp.write_all(b"GET /hello HTTP/1.1\r\nhost: localhost\r\n\r\n")
        .await
        .expect("written");
    // rustls answers with a TLS alert, then closes: never with HTTP.
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), tcp.read_to_end(&mut answer))
        .await
        .expect("the connection is closed within 5 s")
        .expect("readable");
    assert!(
        !answer.starts_with(b"HTTP/"),
        "{}",
        String::from_utf8_lossy(&answer)
    );
    // A TLS record of type alert (21).
    assert_eq!(answer.first(), Some(&21), "{answer:?}");

    // The runtime still serves TLS afterwards.
    let mut https = connect(&runtime, &certificate, &[], rustls::ALL_VERSIONS).await;
    assert_eq!(get(&mut https, "/healthz").await.status, 200);

    runtime.signal("TERM");
    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_finishes_http2_requests() {
    let certificate = Certificate::generate("drain");
    let runtime = start(&certificate).await;
    let h2 = connect(&runtime, &certificate, &[b"h2"], rustls::ALL_VERSIONS).await;
    let mut sender = http2_client(h2).await;

    // A request in flight when SIGTERM arrives still gets its answer.
    let in_flight =
        tokio::spawn(async move { send_h2(&mut sender, "GET", "/sleep?ms=500", b"").await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    runtime.signal("TERM");
    assert_eq!(
        in_flight.await.expect("no panic"),
        (200, Version::HTTP_2, "slept".to_owned())
    );

    let (success, log) = runtime.wait().await;
    assert!(success, "{log}");
    assert!(logged(&log, "stopped"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_certificate_or_key_fails_the_start_with_exit_code_1() {
    let certificate = Certificate::generate("wrong");
    let other = Certificate::generate("other");
    let worker = worker_arg();
    for (cert, key, mentions) in [
        (
            Path::new("/nonexistent/cert.pem"),
            certificate.key.as_path(),
            "cannot load the certificate /nonexistent/cert.pem: ",
        ),
        (
            certificate.cert.as_path(),
            Path::new("/nonexistent/key.pem"),
            "cannot load the key /nonexistent/key.pem: ",
        ),
        (
            certificate.cert.as_path(),
            other.key.as_path(),
            "invalid certificate and key: ",
        ),
    ] {
        let output = tokio::time::timeout(
            Duration::from_secs(15),
            Command::new(BIN)
                .arg("--listen=127.0.0.1:0")
                .arg(format!("--tls-cert={}", cert.display()))
                .arg(format!("--tls-key={}", key.display()))
                .arg(&worker)
                .output(),
        )
        .await
        .expect("the runtime gives up within 15 s")
        .expect("the binary runs");
        assert_eq!(output.status.code(), Some(1), "{mentions}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let failure = find(&stderr, "cannot set up TLS");
        assert_eq!(failure.len(), 1, "{stderr}");
        assert_eq!(failure[0]["level"], "ERROR", "{stderr}");
        assert!(
            failure[0]["error"]
                .as_str()
                .is_some_and(|error| error.starts_with(mentions)),
            "{stderr}"
        );
        // Checked before the workers boot.
        assert!(!logged(&stderr, "worker started"), "{stderr}");
        assert!(!logged(&stderr, "listening"), "{stderr}");
    }
}
