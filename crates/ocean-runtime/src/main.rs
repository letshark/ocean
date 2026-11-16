//! `ocean-runtime`: serves HTTP until SIGTERM or SIGINT, then lets open
//! connections finish (ADR-0001, ADR-0015).

use std::process::ExitCode;

use ocean_runtime::config::{Command, Config, USAGE};
use ocean_runtime::http::{self, Drain};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use tokio::signal::unix::{SignalKind, signal};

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

        let drain = http::serve(listener, config.drain_timeout, shutdown_signal()).await;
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

/// Completes on SIGTERM (what `docker stop` sends) or SIGINT (Ctrl-C).
async fn shutdown_signal() {
    let terminate = async {
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
            }
            Err(error) => {
                eprintln!("ocean-runtime: cannot listen for SIGTERM: {error}");
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        () = terminate => {}
        result = tokio::signal::ctrl_c() => {
            if let Err(error) = result {
                eprintln!("ocean-runtime: cannot listen for SIGINT: {error}");
            }
        }
    }
    eprintln!("ocean-runtime: shutting down");
}
