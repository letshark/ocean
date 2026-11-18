//! Command-line configuration.

use std::net::SocketAddr;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::PathBuf;
use std::str::FromStr;
use std::thread;
use std::time::Duration;

use crate::ipc::pool::DEFAULT_REQUEST_TIMEOUT;
use crate::log;

/// The usage line printed with every argument error.
pub const USAGE: &str = "usage: ocean-runtime [--listen=ADDR] [--threads=N] [--drain-timeout=SECONDS] \
     [--log-format=json|text] [--tls-cert=PEM --tls-key=PEM] \
     [--worker=SCRIPT [--php=PATH] [--workers=N] [--request-timeout=SECONDS] [--max-worker-rss=MIB]] \
     | --version";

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
}

/// How to serve.
#[derive(Debug, PartialEq, Eq)]
pub struct Config {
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
    /// The PHP workers; `None` without `--worker`, when only the runtime's
    /// own routes are served.
    pub workers: Option<WorkerConfig>,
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
    /// The worker script each PHP process runs.
    pub script: PathBuf,
    /// The PHP CLI binary; `php` on the PATH by default.
    pub php: PathBuf,
    /// Worker processes; the number of available CPUs by default.
    pub count: NonZeroUsize,
    /// Longest one request may take in a worker before it is killed.
    pub request_timeout: Duration,
    /// Resident memory in bytes a worker may reach before it is replaced.
    pub max_rss: Option<u64>,
}

/// Flags that only make sense with `--worker`.
const WORKER_FLAGS: [&str; 4] = [
    "--php",
    "--workers",
    "--request-timeout",
    "--max-worker-rss",
];

impl Command {
    /// Parses `--version` alone, or the serve flags in [`USAGE`]; anything
    /// else is an error.
    ///
    /// # Errors
    ///
    /// A message naming the unknown argument, the invalid value, or the
    /// worker flag given without `--worker`.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let args: Vec<String> = args.into_iter().collect();
        if let [only] = args.as_slice()
            && (only == "--version" || only == "-V")
        {
            return Ok(Self::Version);
        }

        let cpus = thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
        let mut config = Config {
            listen: DEFAULT_LISTEN,
            threads: cpus,
            drain_timeout: DEFAULT_DRAIN_TIMEOUT,
            log_format: log::Format::default(),
            tls: None,
            workers: None,
        };
        let (mut tls_cert, mut tls_key) = (None, None);
        let mut script = None;
        let mut workers = WorkerConfig {
            script: PathBuf::new(),
            php: PathBuf::from(DEFAULT_PHP),
            count: cpus,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            max_rss: None,
        };
        let mut worker_flag = None;

        for arg in &args {
            let Some((name, value)) = arg.split_once('=') else {
                return Err(format!("unknown argument {arg:?}"));
            };
            if WORKER_FLAGS.contains(&name) {
                worker_flag = Some(name);
            }
            match name {
                "--listen" => config.listen = parse(name, value)?,
                "--threads" => config.threads = at_least_one(name, value)?,
                "--drain-timeout" => {
                    config.drain_timeout = Duration::from_secs(parse(name, value)?);
                }
                "--log-format" => config.log_format = parse(name, value)?,
                "--tls-cert" => tls_cert = Some(PathBuf::from(non_empty(name, value)?)),
                "--tls-key" => tls_key = Some(PathBuf::from(non_empty(name, value)?)),
                "--worker" => script = Some(PathBuf::from(non_empty(name, value)?)),
                "--php" => workers.php = PathBuf::from(non_empty(name, value)?),
                "--workers" => workers.count = at_least_one(name, value)?,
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

        config.tls = match (tls_cert, tls_key) {
            (Some(cert), Some(key)) => Some(TlsFiles { cert, key }),
            (Some(_), None) => return Err("--tls-cert needs --tls-key=PEM".to_owned()),
            (None, Some(_)) => return Err("--tls-key needs --tls-cert=PEM".to_owned()),
            (None, None) => None,
        };
        match (script, worker_flag) {
            (Some(script), _) => config.workers = Some(WorkerConfig { script, ..workers }),
            (None, Some(flag)) => return Err(format!("{flag} needs --worker=SCRIPT")),
            (None, None) => {}
        }
        Ok(Self::Serve(config))
    }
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
        let config = serve_config(&[]);
        assert_eq!(config.listen, "0.0.0.0:8080".parse().unwrap());
        assert!(config.threads.get() >= 1);
        assert_eq!(config.drain_timeout, Duration::from_secs(5));
        assert_eq!(config.log_format, log::Format::Json);
        assert_eq!(config.tls, None);
        assert_eq!(config.workers, None);

        let workers = serve_config(&["--worker=w.php"]).workers.unwrap();
        assert_eq!(workers.script, PathBuf::from("w.php"));
        assert_eq!(workers.php, PathBuf::from("php"));
        assert_eq!(workers.count, config.threads);
        assert_eq!(workers.request_timeout, Duration::from_secs(30));
        assert_eq!(workers.max_rss, None);
    }

    #[test]
    fn explicit_values() {
        let config = serve_config(&[
            "--listen=127.0.0.1:9000",
            "--threads=3",
            "--drain-timeout=0",
            "--log-format=text",
            "--tls-cert=/etc/ocean/cert.pem",
            "--tls-key=/etc/ocean/key.pem",
            "--worker=/srv/worker.php",
            "--php=/usr/local/bin/php",
            "--workers=2",
            "--request-timeout=5",
            "--max-worker-rss=256",
        ]);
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
            Some(WorkerConfig {
                script: PathBuf::from("/srv/worker.php"),
                php: PathBuf::from("/usr/local/bin/php"),
                count: NonZeroUsize::new(2).unwrap(),
                request_timeout: Duration::from_secs(5),
                max_rss: Some(256 * 1024 * 1024),
            })
        );
        assert_eq!(
            serve_config(&["--listen=[::1]:80"]).listen,
            "[::1]:80".parse().unwrap()
        );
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
            (&["--worker="], "--worker: empty"),
            (&["--tls-cert=c.pem"], "--tls-cert needs --tls-key=PEM"),
            (&["--tls-key=k.pem"], "--tls-key needs --tls-cert=PEM"),
            (&["--tls-cert=", "--tls-key=k.pem"], "--tls-cert: empty"),
            (
                &["--log-format=yaml"],
                "--log-format \"yaml\": expected json or text",
            ),
            (
                &["--worker=w.php", "--workers=0"],
                "--workers \"0\": must be at least 1",
            ),
            (
                &["--worker=w.php", "--request-timeout=0"],
                "--request-timeout",
            ),
            (
                &["--worker=w.php", "--max-worker-rss=0"],
                "--max-worker-rss",
            ),
            (&["--worker=w.php", "--php="], "--php: empty"),
            (&["--workers=2"], "--workers needs --worker=SCRIPT"),
            (
                &["--max-worker-rss=64"],
                "--max-worker-rss needs --worker=SCRIPT",
            ),
            (&["--verbose"], "unknown argument"),
            (&["--verbose=1"], "unknown argument"),
            (&["serve"], "unknown argument"),
        ] {
            let error = parse_args(args).unwrap_err();
            assert!(error.contains(mentions), "{args:?}: {error}");
        }
    }
}
