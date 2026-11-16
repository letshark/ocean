//! `ocean-runtime`: serves HTTP until SIGTERM or SIGINT, then lets open
//! connections finish (ADR-0001, ADR-0015).

use std::process::ExitCode;

use ocean_runtime::config::{Command, Config, USAGE};
use ocean_runtime::http::{self, Drain};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use tokio::signal::unix::{Signal, SignalKind, signal};

/// Exit code for a bad command line, as `sea` uses.
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    match Command::from_args(std::env::args().skip(1)) {
        Ok(Command::Version) => {
            println!("ocean-runtime {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(Command::Serve(config)) => serve(&config),
        Err(message) => {
            eprintln!("ocean-runtime: {message}\n{USAGE}");
            ExitCode::from(EXIT_USAGE)
        }
    }
}

fn serve(config: &Config) -> ExitCode {
    let runtime = match Builder::new_multi_thread()
        .worker_threads(config.threads.get())
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("ocean-runtime: cannot start the tokio runtime: {error}");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async {
        // Installed before anything else, so a SIGTERM or SIGINT that comes
        // right after the "listening" line drains the runtime instead of
        // killing it with the signal's default action.
        let shutdown = shutdown_signal(
            listen_for("SIGTERM", SignalKind::terminate()),
            listen_for("SIGINT", SignalKind::interrupt()),
        );
        let listener = match TcpListener::bind(config.listen).await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("ocean-runtime: cannot listen on {}: {error}", config.listen);
                return ExitCode::FAILURE;
            }
        };
        match listener.local_addr() {
            Ok(addr) => eprintln!(
                "ocean-runtime: listening on {addr} with {} {}",
                config.threads,
                if config.threads.get() == 1 {
                    "thread"
                } else {
                    "threads"
                }
            ),
            Err(error) => eprintln!("ocean-runtime: listening, address unknown: {error}"),
        }

        let drain = http::serve(listener, config.drain_timeout, shutdown).await;
        match drain {
            Drain::Complete => eprintln!("ocean-runtime: stopped"),
            Drain::TimedOut => eprintln!(
                "ocean-runtime: stopped; connections still open after {:?} were dropped",
                config.drain_timeout
            ),
        }
        ExitCode::SUCCESS
    })
}

/// Installs the handler for `kind` now. `None`, after logging why, if it
/// cannot be installed.
fn listen_for(name: &str, kind: SignalKind) -> Option<Signal> {
    match signal(kind) {
        Ok(stream) => Some(stream),
        Err(error) => {
            eprintln!("ocean-runtime: cannot listen for {name}: {error}");
            None
        }
    }
}

/// Completes on SIGTERM (what `docker stop` sends) or SIGINT (Ctrl-C). The
/// handlers are installed by the caller, before this future is first
/// polled.
async fn shutdown_signal(terminate: Option<Signal>, interrupt: Option<Signal>) {
    async fn received(signal: Option<Signal>) {
        match signal {
            Some(mut signal) => {
                signal.recv().await;
            }
            None => std::future::pending().await,
        }
    }
    tokio::select! {
        () = received(terminate) => {}
        () = received(interrupt) => {}
    }
    eprintln!("ocean-runtime: shutting down");
}
