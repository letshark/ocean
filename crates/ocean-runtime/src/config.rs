//! Command-line configuration.

use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::str::FromStr;
use std::thread;
use std::time::Duration;

/// The usage line printed with every argument error.
pub const USAGE: &str =
    "usage: ocean-runtime [--listen=ADDR] [--threads=N] [--drain-timeout=SECONDS] | --version";

const DEFAULT_LISTEN: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 8080);

/// Default time open connections get to finish once shutdown starts. It
/// stays below Docker's default stop timeout of 10 s (ADR-0016), so the
/// runtime exits before Docker kills it.
const DEFAULT_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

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
}

impl Command {
    /// Parses `--version` alone, or any of `--listen=ADDR`, `--threads=N`
    /// and `--drain-timeout=SECONDS`; anything else is an error.
    ///
    /// # Errors
    ///
    /// A message naming the unknown argument or the invalid value.
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let args: Vec<String> = args.into_iter().collect();
        if let [only] = args.as_slice()
            && (only == "--version" || only == "-V")
        {
            return Ok(Self::Version);
        }

        let mut config = Config {
            listen: DEFAULT_LISTEN,
            threads: thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
            drain_timeout: DEFAULT_DRAIN_TIMEOUT,
        };
        for arg in &args {
            let Some((name, value)) = arg.split_once('=') else {
                return Err(format!("unknown argument {arg:?}"));
            };
            match name {
                "--listen" => config.listen = parse(name, value)?,
                "--threads" => {
                    config.threads = NonZeroUsize::new(parse(name, value)?)
                        .ok_or_else(|| format!("invalid {name} {value:?}: must be at least 1"))?;
                }
                "--drain-timeout" => {
                    config.drain_timeout = Duration::from_secs(parse(name, value)?);
                }
                _ => return Err(format!("unknown argument {arg:?}")),
            }
        }
        Ok(Self::Serve(config))
    }
}

fn parse<T: FromStr<Err: std::fmt::Display>>(name: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|error| format!("invalid {name} {value:?}: {error}"))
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
    }

    #[test]
    fn explicit_values() {
        let config = serve_config(&[
            "--listen=127.0.0.1:9000",
            "--threads=3",
            "--drain-timeout=0",
        ]);
        assert_eq!(config.listen, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(config.threads.get(), 3);
        assert_eq!(config.drain_timeout, Duration::ZERO);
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
            (&["--verbose"], "unknown argument"),
            (&["--verbose=1"], "unknown argument"),
            (&["serve"], "unknown argument"),
        ] {
            let error = parse_args(args).unwrap_err();
            assert!(error.contains(mentions), "{args:?}: {error}");
        }
    }
}
