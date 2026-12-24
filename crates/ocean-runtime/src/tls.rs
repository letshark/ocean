//! TLS with rustls (v0.1 plan, decision 5): certificate and key from PEM
//! files, the aws-lc-rs provider, TLS 1.2 and 1.3, and the post-quantum key
//! exchange X25519MLKEM768 preferred. ALPN offers HTTP/2 first, then
//! HTTP/1.1. Certificates from ACME come later.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{error, fmt};

use rustls::ServerConfig;
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;

/// ALPN identifier of HTTP/2.
pub const H2: &[u8] = b"h2";

/// ALPN identifier of HTTP/1.1.
pub const HTTP_1_1: &[u8] = b"http/1.1";

/// Why the TLS configuration cannot be built.
#[derive(Debug)]
pub enum TlsError {
    /// The certificate file cannot be read, or holds no PEM certificate.
    Certificate(PathBuf, String),
    /// The key file cannot be read, or holds no PEM private key.
    Key(PathBuf, String),
    /// rustls refused the pair, for example a key that does not match the
    /// certificate.
    Config(rustls::Error),
}

impl fmt::Display for TlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Certificate(path, reason) => {
                write!(
                    f,
                    "cannot load the certificate {}: {reason}",
                    path.display()
                )
            }
            Self::Key(path, reason) => {
                write!(f, "cannot load the key {}: {reason}", path.display())
            }
            Self::Config(error) => write!(f, "invalid certificate and key: {error}"),
        }
    }
}

impl error::Error for TlsError {}

/// The acceptor for `cert` (a PEM chain, leaf first) and `key` (a PEM
/// private key in PKCS #8, PKCS #1 or SEC1 form).
///
/// # Errors
///
/// [`TlsError`] naming the file or the reason rustls gave.
pub fn acceptor(cert: &Path, key: &Path) -> Result<TlsAcceptor, TlsError> {
    let chain = CertificateDer::pem_file_iter(cert)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| TlsError::Certificate(cert.to_owned(), error.to_string()))?;
    if chain.is_empty() {
        return Err(TlsError::Certificate(
            cert.to_owned(),
            "no certificate in the file".to_owned(),
        ));
    }
    let key_der = PrivateKeyDer::from_pem_file(key)
        .map_err(|error| TlsError::Key(key.to_owned(), error.to_string()))?;
    server_config(chain, key_der).map(|config| TlsAcceptor::from(Arc::new(config)))
}

/// The server configuration for a certificate chain and its key.
///
/// # Errors
///
/// [`TlsError::Config`] when rustls refuses them.
pub fn server_config(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<ServerConfig, TlsError> {
    let mut config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(TlsError::Config)?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(TlsError::Config)?;
    config.alpn_protocols = vec![H2.to_vec(), HTTP_1_1.to_vec()];
    Ok(config)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use rustls::NamedGroup;

    use super::*;

    /// A fresh self-signed certificate for localhost, as PEM.
    fn generated() -> (String, String) {
        let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
            .expect("a certificate");
        (certified.cert.pem(), certified.signing_key.serialize_pem())
    }

    /// Writes `contents` to a new file in the temporary directory.
    fn file(name: &str, contents: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("ocean-tls-{}-{name}", std::process::id()));
        std::fs::File::create(&path)
            .and_then(|mut file| file.write_all(contents.as_bytes()))
            .expect("written");
        path
    }

    #[test]
    fn offers_h2_then_http_1_1_and_prefers_the_post_quantum_exchange() {
        let (cert, key) = generated();
        let config = server_config(
            vec![CertificateDer::from_pem_slice(cert.as_bytes()).expect("PEM")],
            PrivateKeyDer::from_pem_slice(key.as_bytes()).expect("PEM"),
        )
        .expect("valid");
        assert_eq!(
            config.alpn_protocols,
            [b"h2".to_vec(), b"http/1.1".to_vec()]
        );
        let groups: Vec<NamedGroup> = config
            .crypto_provider()
            .kx_groups
            .iter()
            .map(|group| group.name())
            .collect();
        assert_eq!(
            groups.first(),
            Some(&NamedGroup::X25519MLKEM768),
            "{groups:?}"
        );
    }

    #[test]
    fn loads_pem_files_and_names_what_is_wrong() {
        let (cert, key) = generated();
        let (_, other_key) = generated();
        let cert_file = file("cert.pem", &cert);
        let key_file = file("key.pem", &key);
        let other_key_file = file("other-key.pem", &other_key);
        let empty_file = file("empty.pem", "");
        let missing = Path::new("/nonexistent/cert.pem");

        assert!(acceptor(&cert_file, &key_file).is_ok());
        let message = |cert: &Path, key: &Path| match acceptor(cert, key) {
            Ok(_) => panic!("{} and {} were accepted", cert.display(), key.display()),
            Err(error) => error.to_string(),
        };
        assert!(
            message(missing, &key_file)
                .starts_with("cannot load the certificate /nonexistent/cert.pem: ")
        );
        assert_eq!(
            message(&empty_file, &key_file),
            format!(
                "cannot load the certificate {}: no certificate in the file",
                empty_file.display()
            )
        );
        assert!(message(&cert_file, &empty_file).starts_with("cannot load the key "));
        assert!(message(&cert_file, &cert_file).starts_with("cannot load the key "));
        assert!(
            message(&cert_file, &other_key_file).starts_with("invalid certificate and key: "),
            "{}",
            message(&cert_file, &other_key_file)
        );

        for path in [cert_file, key_file, other_key_file, empty_file] {
            let _ = std::fs::remove_file(path);
        }
    }
}
