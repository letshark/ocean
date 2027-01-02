//! Command-line configuration.

use std::net::SocketAddr;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::PathBuf;
use std::str::FromStr;
use std::thread;
use std::time::Duration;

use crate::health;
use crate::ipc::pool::{DEFAULT_CONCURRENCY, DEFAULT_REQUEST_TIMEOUT};
use crate::log;

/// The usage lines printed with every argument error.
pub const USAGE: &str = "usage: ocean-runtime --artifact=DIR [--listen=ADDR] [--threads=N] \
     [--drain-timeout=SECONDS] [--log-format=json|text] [--tls-cert=PEM --tls-key=PEM] \
     [--php=PATH] [--workers=N] [--worker-concurrency=N] [--request-timeout=SECONDS] \
     [--max-worker-rss=MIB]\n       \
     ocean-runtime health [--address=ADDR] [--path=PATH]\n       \
     ocean-runtime --version";

const DEFAULT_LISTEN: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 8080);

/// Default time open connections get to finish once shutdown starts. With
/// the 2 s the workers then get to stop, it stays below Docker's default
/// stop timeout of 10 s (ADR-0016), so the runtime exits before Docker
/// kills it.
const DEFAULT_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

const DEFAULT_PHP: &str = "php";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Print the version and exit.
    Version,
    /// Serve HTTP until SIGTERM or SIGINT.
    Serve(Config),
    /// Check a running runtime once, and exit.
    Health(health::Check),
}

/// How to serve.
#[derive(Debug, PartialEq, Eq)]
pub struct Config {
    /// The directory `sea build` wrote; the runtime does not start without
    /// a valid artifact there (plan gate 1).
    pub artifact: PathBuf,
    /// Address the HTTP server binds to; `0.0.0.0:8080` by default.
    pub listen: SocketAddr,
    /// tokio worker threads; the number of available CPUs by default.
    pub threads: NonZeroUsize,
    /// Time open connections get to finish once shutdown starts.
    pub drain_timeout: Duration,
    /// How log events are written; JSON by default.
    pub log_format: log::Format,
    /// The certificate and key to serve HTTPS with; plain HTTP without.
    pub tls: Option<TlsFiles>,
    /// How to run the PHP workers; the script comes from the artifact.
    pub workers: WorkerConfig,
}

/// PEM files for TLS.
#[derive(Debug, PartialEq, Eq)]
pub struct TlsFiles {
    /// The certificate chain, leaf first.
    pub cert: PathBuf,
    /// The private key of the leaf certificate.
    pub key: PathBuf,
}

/// How to run the PHP workers.
#[derive(Debug, PartialEq, Eq)]
pub struct WorkerConfig {
    /// The PHP CLI binary; `php` on the PATH by default.
    pub php: PathBuf,
    /// Worker processes; the number of available CPUs by default.
    pub count: NonZeroUsize,
    /// Requests in flight on one worker at most; 100 by default.
    pub concurrency: NonZeroUsize,
    /// Longest one request may wait for a worker, and then for its answer,
    /// before it is answered 504 and cancelled in the worker.
    pub request_timeout: Duration,
    /// Resident memory in bytes a worker may reach before it is replaced.
    pub max_rss: Option<u64>,
}

impl Command {
    /// Parses `--version` alone, `health` and its flags, or the serve
    /// flags in [`USAGE`]; anything else is an error.
    ///
    /// # Errors
    ///
    /// A message naming the unknown argument, the invalid value, or the
    /// missing `--artifact`.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let args: Vec<String> = args.into_iter().collect();
        if let [only] = args.as_slice()
            && (only == "--version" || only == "-V")
        {
            return Ok(Self::Version);
        }
        if let [first, rest @ ..] = args.as_slice()
            && first == "health"
        {
            return health_check(rest).map(Self::Health);
        }

        let cpus = thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
        let mut config = Config {
            artifact: PathBuf::new(),
            listen: DEFAULT_LISTEN,
            threads: cpus,
            drain_timeout: DEFAULT_DRAIN_TIMEOUT,
            log_format: log::Format::default(),
            tls: None,
            workers: WorkerConfig {
                php: PathBuf::from(DEFAULT_PHP),
                count: cpus,
                concurrency: DEFAULT_CONCURRENCY,
                request_timeout: DEFAULT_REQUEST_TIMEOUT,
                max_rss: None,
            },
        };
        let mut artifact = None;
        let (mut tls_cert, mut tls_key) = (None, None);
        let workers = &mut config.workers;

        for arg in &args {
            let Some((name, value)) = arg.split_once('=') else {
                return Err(format!("unknown argument {arg:?}"));
            };
            match name {
                "--artifact" => artifact = Some(PathBuf::from(non_empty(name, value)?)),
                "--listen" => config.listen = parse(name, value)?,
                "--threads" => config.threads = at_least_one(name, value)?,
                "--drain-timeout" => {
                    config.drain_timeout = Duration::from_secs(parse(name, value)?);
                }
                "--log-format" => config.log_format = parse(name, value)?,
                "--tls-cert" => tls_cert = Some(PathBuf::from(non_empty(name, value)?)),
                "--tls-key" => tls_key = Some(PathBuf::from(non_empty(name, value)?)),
                "--php" => workers.php = PathBuf::from(non_empty(name, value)?),
                "--workers" => workers.count = at_least_one(name, value)?,
                "--worker-concurrency" => workers.concurrency = at_least_one(name, value)?,
                "--request-timeout" => {
                    workers.request_timeout = Duration::from_secs(positive(name, value)?.get());
                }
                "--max-worker-rss" => {
                    workers.max_rss = Some(
                        positive(name, value)?
                            .get()
                            .checked_mul(1024 * 1024)
                            .ok_or_else(|| format!("invalid {name} {value:?}: too large"))?,
                    );
                }
                _ => return Err(format!("unknown argument {arg:?}")),
            }
        }

        config.artifact = artifact.ok_or("--artifact=DIR is required")?;
        config.tls = match (tls_cert, tls_key) {
            (Some(cert), Some(key)) => Some(TlsFiles { cert, key }),
            (Some(_), None) => return Err("--tls-cert needs --tls-key=PEM".to_owned()),
            (None, Some(_)) => return Err("--tls-key needs --tls-cert=PEM".to_owned()),
            (None, None) => None,
        };
        Ok(Self::Serve(config))
    }
}

/// The flags of `health`.
fn health_check(args: &[String]) -> Result<health::Check, String> {
    let mut check = health::Check {
        address: health::DEFAULT_ADDRESS,
        path: health::DEFAULT_PATH.to_owned(),
    };
    for arg in args {
        match arg.split_once('=') {
            Some(("--address", value)) => check.address = parse("--address", value)?,
            Some(("--path", value)) if health::valid_path(value) => {
                value.clone_into(&mut check.path);
            }
            Some(("--path", value)) => {
                return Err(format!(
                    "invalid --path {value:?}: expected a path starting with /, in visible ASCII"
                ));
            }
            _ => return Err(format!("unknown argument {arg:?} for health")),
        }
    }
    Ok(check)
}

fn parse<T: FromStr<Err: std::fmt::Display>>(name: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|error| format!("invalid {name} {value:?}: {error}"))
}

fn at_least_one(name: &str, value: &str) -> Result<NonZeroUsize, String> {
    NonZeroUsize::new(parse(name, value)?)
        .ok_or_else(|| format!("invalid {name} {value:?}: must be at least 1"))
}

fn positive(name: &str, value: &str) -> Result<NonZeroU64, String> {
    NonZeroU64::new(parse(name, value)?)
        .ok_or_else(|| format!("invalid {name} {value:?}: must be at least 1"))
}

fn non_empty<'a>(name: &str, value: &'a str) -> Result<&'a str, String> {
    if value.is_empty() {
        Err(format!("invalid {name}: empty"))
    } else {
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Command, String> {
        Command::from_args(args.iter().map(|arg| (*arg).to_owned()))
    }

    fn serve_config(args: &[&str]) -> Config {
        match parse_args(args) {
            Ok(Command::Serve(config)) => config,
            other => panic!("expected a serve config, got {other:?}"),
        }
    }

    #[test]
    fn version_alone() {
        assert_eq!(parse_args(&["--version"]), Ok(Command::Version));
        assert_eq!(parse_args(&["-V"]), Ok(Command::Version));
        assert!(parse_args(&["--version", "--threads=1"]).is_err());
    }

    #[test]
    fn defaults() {
        let config = serve_config(&["--artifact=build"]);
        assert_eq!(config.artifact, PathBuf::from("build"));
        assert_eq!(config.listen, "0.0.0.0:8080".parse().unwrap());
        assert!(config.threads.get() >= 1);
        assert_eq!(config.drain_timeout, Duration::from_secs(5));
        assert_eq!(config.log_format, log::Format::Json);
        assert_eq!(config.tls, None);
        assert_eq!(config.workers.php, PathBuf::from("php"));
        assert_eq!(config.workers.count, config.threads);
        assert_eq!(config.workers.concurrency.get(), 100);
        assert_eq!(config.workers.request_timeout, Duration::from_secs(30));
        assert_eq!(config.workers.max_rss, None);
    }

    #[test]
    fn explicit_values() {
        let config = serve_config(&[
            "--artifact=/srv/app/build",
            "--listen=127.0.0.1:9000",
            "--threads=3",
            "--drain-timeout=0",
            "--log-format=text",
            "--tls-cert=/etc/ocean/cert.pem",
            "--tls-key=/etc/ocean/key.pem",
            "--php=/usr/local/bin/php",
            "--workers=2",
            "--worker-concurrency=7",
            "--request-timeout=5",
            "--max-worker-rss=256",
        ]);
        assert_eq!(config.artifact, PathBuf::from("/srv/app/build"));
        assert_eq!(config.listen, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(config.threads.get(), 3);
        assert_eq!(config.drain_timeout, Duration::ZERO);
        assert_eq!(config.log_format, log::Format::Text);
        assert_eq!(
            config.tls,
            Some(TlsFiles {
                cert: PathBuf::from("/etc/ocean/cert.pem"),
                key: PathBuf::from("/etc/ocean/key.pem"),
            })
        );
        assert_eq!(
            config.workers,
            WorkerConfig {
                php: PathBuf::from("/usr/local/bin/php"),
                count: NonZeroUsize::new(2).unwrap(),
                concurrency: NonZeroUsize::new(7).unwrap(),
                request_timeout: Duration::from_secs(5),
                max_rss: Some(256 * 1024 * 1024),
            }
        );
        assert_eq!(
            serve_config(&["--artifact=build", "--listen=[::1]:80"]).listen,
            "[::1]:80".parse().unwrap()
        );
    }

    #[test]
    fn the_artifact_is_required() {
        for (args, mentions) in [
            (&[][..], "--artifact=DIR is required"),
            (&["--threads=1"], "--artifact=DIR is required"),
            (&["--artifact="], "--artifact: empty"),
        ] {
            let error = parse_args(args).unwrap_err();
            assert!(error.contains(mentions), "{args:?}: {error}");
        }
    }

    #[test]
    fn rejects_bad_input() {
        for (args, mentions) in [
            (&["--threads=0"][..], "--threads \"0\": must be at least 1"),
            (&["--threads=many"], "--threads"),
            (&["--listen=nope"], "--listen"),
            (&["--listen=127.0.0.1"], "--listen"),
            (&["--drain-timeout=-1"], "--drain-timeout"),
            (&["--drain-timeout=1.5"], "--drain-timeout"),
            (&["--tls-cert=c.pem"], "--tls-cert needs --tls-key=PEM"),
            (&["--tls-key=k.pem"], "--tls-key needs --tls-cert=PEM"),
            (&["--tls-cert=", "--tls-key=k.pem"], "--tls-cert: empty"),
            (
                &["--log-format=yaml"],
                "--log-format \"yaml\": expected json or text",
            ),
            (&["--workers=0"], "--workers \"0\": must be at least 1"),
            (
                &["--worker-concurrency=0"],
                "--worker-concurrency \"0\": must be at least 1",
            ),
            (&["--request-timeout=0"], "--request-timeout"),
            (&["--max-worker-rss=0"], "--max-worker-rss"),
            (&["--php="], "--php: empty"),
            // The flag the artifact replaced.
            (&["--worker=w.php"], "unknown argument"),
            (&["--verbose"], "unknown argument"),
            (&["--verbose=1"], "unknown argument"),
            (&["serve"], "unknown argument"),
        ] {
            let mut with_artifact = vec!["--artifact=build"];
            with_artifact.extend_from_slice(args);
            let error = parse_args(&with_artifact).unwrap_err();
            assert!(error.contains(mentions), "{args:?}: {error}");
        }
    }

    #[test]
    fn health_checks_readyz_on_the_default_port() {
        assert_eq!(
            parse_args(&["health"]),
            Ok(Command::Health(health::Check {
                address: "127.0.0.1:8080".parse().unwrap(),
                path: "/readyz".to_owned(),
            }))
        );
        assert_eq!(
            parse_args(&["health", "--address=[::1]:9000", "--path=/healthz"]),
            Ok(Command::Health(health::Check {
                address: "[::1]:9000".parse().unwrap(),
                path: "/healthz".to_owned(),
            }))
        );
    }

    #[test]
    fn health_rejects_bad_input() {
        for (args, mentions) in [
            (&["--address=localhost:8080"][..], "invalid --address"),
            (&["--address=127.0.0.1"], "invalid --address"),
            (&["--path=readyz"], "invalid --path \"readyz\""),
            (&["--path=/a b"], "invalid --path"),
            (&["--path="], "invalid --path"),
            (
                &["--artifact=build"],
                "unknown argument \"--artifact=build\" for health",
            ),
            (&["--version"], "unknown argument"),
            (&["/readyz"], "unknown argument"),
        ] {
            let mut health = vec!["health"];
            health.extend_from_slice(args);
            let error = parse_args(&health).unwrap_err();
            assert!(error.contains(mentions), "{args:?}: {error}");
        }
        // Only as the first argument.
        assert!(parse_args(&["--artifact=build", "health"]).is_err());
    }
}
