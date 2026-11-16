//! `ocean-runtime`: serves HTTP until SIGTERM or SIGINT, then lets open
//! connections finish (ADR-0001, ADR-0015).

use std::process::ExitCode;
use std::sync::Arc;

use ocean_runtime::config::{Command, Config, USAGE, WorkerConfig};
use ocean_runtime::http::{self, App, Drain};
use ocean_runtime::ipc::pool::{DEFAULT_STOP_TIMEOUT, Pool, PoolOptions, WorkerCommand};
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

        // The workers boot before the port opens, so the first request
        // already finds them ready.
        let pool = if let Some(workers) = &config.workers {
            let Some(pool) = start_pool(workers).await else {
                return ExitCode::FAILURE;
            };
            Some(pool)
        } else {
            eprintln!("ocean-runtime: no --worker given; only the runtime's own routes are served");
            None
        };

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

        let drain = http::serve(
            listener,
            App::new(pool.clone()),
            config.drain_timeout,
            shutdown,
        )
        .await;
        if drain == Drain::TimedOut {
            eprintln!(
                "ocean-runtime: connections still open after {:?} were dropped",
                config.drain_timeout
            );
        }
        // Requests are drained, so the workers are idle: stop them.
        if let Some(pool) = pool {
            pool.shutdown(DEFAULT_STOP_TIMEOUT).await;
        }
        eprintln!("ocean-runtime: stopped");
        ExitCode::SUCCESS
    })
}

/// Starts the PHP workers and waits until all are ready; `None`, after
/// logging why, if one cannot be started.
async fn start_pool(workers: &WorkerConfig) -> Option<Arc<Pool>> {
    if workers.max_rss.is_some() && !cfg!(target_os = "linux") {
        eprintln!("ocean-runtime: --max-worker-rss is checked on Linux only; it is ignored here");
    }
    let command = WorkerCommand {
        program: workers.php.clone(),
        args: vec![workers.script.clone().into_os_string()],
    };
    let options = PoolOptions {
        request_timeout: workers.request_timeout,
        max_rss: workers.max_rss,
        ..PoolOptions::new(workers.count)
    };
    match Pool::start(command, options).await {
        Ok(pool) => {
            eprintln!(
                "ocean-runtime: {} PHP {} ready ({})",
                workers.count,
                if workers.count.get() == 1 {
                    "worker"
                } else {
                    "workers"
                },
                workers.script.display()
            );
            Some(pool)
        }
        Err(error) => {
            eprintln!("ocean-runtime: {error}");
            None
        }
    }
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
