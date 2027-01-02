//! `ocean-runtime`: serves HTTP until SIGTERM or SIGINT, then lets open
//! connections finish (ADR-0001, ADR-0015). SIGHUP reloads the PHP
//! workers: once a fresh one has booted, each is replaced by a fresh one
//! when it is idle, so the application's PHP is loaded anew and no request
//! is lost; code that does not boot leaves the workers serving.
//! `ocean-runtime health` checks a running runtime once ([`health`]).

use std::process::ExitCode;
use std::sync::Arc;

use bytes::Bytes;
use ocean_artifact::Artifact;
use ocean_runtime::config::{Command, Config, USAGE, WorkerConfig};
use ocean_runtime::http::{self, App, Drain};
use ocean_runtime::ipc::pool::{
    BootError, DEFAULT_STOP_TIMEOUT, EXTENSION_HINT, Pool, PoolError, PoolOptions, WorkerCommand,
};
use ocean_runtime::router::Router;
use ocean_runtime::{health, log, tls};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tracing::{error, info, warn};

/// Exit code for a bad command line, as `sea` uses.
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    // The version and a usage error are answers to the person typing the
    // command, so they stay plain text.
    match Command::from_args(std::env::args().skip(1)) {
        Ok(Command::Version) => {
            println!("ocean-runtime {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(Command::Serve(config)) => {
            if let Err(message) = log::init(config.log_format) {
                eprintln!("ocean-runtime: {message}");
                return ExitCode::FAILURE;
            }
            serve(&config)
        }
        // A container's health check: silent when it passes, one line on
        // stderr, which Docker keeps with the health state, when it fails.
        Ok(Command::Health(check)) => match health::run(&check, health::TIMEOUT) {
            Ok(()) => ExitCode::SUCCESS,
            Err(failure) => {
                eprintln!(
                    "ocean-runtime health: http://{}{}: {failure}",
                    check.address, check.path
                );
                ExitCode::FAILURE
            }
        },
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
            error!(%error, "cannot start the tokio runtime");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async {
        // Installed before anything else, so a SIGTERM or SIGINT that comes
        // right after the "listening" event drains the runtime instead of
        // killing it with the signal's default action.
        let shutdown = shutdown_signal(
            listen_for("SIGTERM", SignalKind::terminate()),
            listen_for("SIGINT", SignalKind::interrupt()),
        );
        // SIGHUP's default action ends the process too: one sent while the
        // workers boot reloads them once they are up.
        let hangup = listen_for("SIGHUP", SignalKind::hangup());

        // Nothing is served without an artifact the build checked (plan
        // gate 1).
        let artifact = match Artifact::load(&config.artifact) {
            Ok(artifact) => artifact,
            Err(error) => {
                error!(%error, "cannot load the artifact");
                return ExitCode::FAILURE;
            }
        };

        // Before the workers boot: a wrong file fails the start at once.
        let tls = match &config.tls {
            Some(files) => match tls::acceptor(&files.cert, &files.key) {
                Ok(acceptor) => Some(acceptor),
                Err(error) => {
                    error!(%error, "cannot set up TLS");
                    return ExitCode::FAILURE;
                }
            },
            None => None,
        };

        // The workers boot before the port opens, so the first request
        // already finds them ready.
        let Some(pool) = start_pool(&artifact, &config.workers).await else {
            return ExitCode::FAILURE;
        };
        if let Some(hangup) = hangup {
            tokio::spawn(reload_on(hangup, Arc::clone(&pool)));
        }

        let router = Arc::new(Router::new(&artifact.manifest().routes));

        let listener = match TcpListener::bind(config.listen).await {
            Ok(listener) => listener,
            Err(error) => {
                error!(address = %config.listen, %error, "cannot listen");
                return ExitCode::FAILURE;
            }
        };
        match listener.local_addr() {
            Ok(address) => info!(
                %address,
                scheme = if tls.is_some() { "https" } else { "http" },
                threads = config.threads.get(),
                "listening"
            ),
            Err(error) => warn!(%error, "listening, address unknown"),
        }

        let drain = http::serve(
            listener,
            App::new(Some(pool.clone()), router),
            tls,
            config.drain_timeout,
            shutdown,
        )
        .await;
        if drain == Drain::TimedOut {
            warn!(
                drain_timeout = ?config.drain_timeout,
                "connections still open after the drain timeout were dropped"
            );
        }
        // Requests are drained, so the workers are idle: stop them.
        pool.shutdown(DEFAULT_STOP_TIMEOUT).await;
        info!("stopped");
        ExitCode::SUCCESS
    })
}

/// Starts the PHP workers on the artifact's worker script and waits until
/// all are ready; `None`, after logging why, if one cannot be started.
async fn start_pool(artifact: &Artifact, workers: &WorkerConfig) -> Option<Arc<Pool>> {
    if workers.max_rss.is_some() && !cfg!(target_os = "linux") {
        warn!("--max-worker-rss is checked on Linux only; it is ignored here");
    }
    // stdout carries frames only (ADR-0015): an error PHP displays before
    // the worker script sends its output to stderr (a fatal error while
    // it loads the application) goes to stderr, and so to the log, too.
    let command = WorkerCommand {
        program: workers.php.clone(),
        args: vec![
            "-d".into(),
            "display_errors=stderr".into(),
            artifact.worker_script().as_os_str().to_owned(),
        ],
    };
    let options = PoolOptions {
        concurrency: workers.concurrency,
        request_timeout: workers.request_timeout,
        max_rss: workers.max_rss,
        ..PoolOptions::new(
            workers.count,
            Bytes::from(artifact.manifest().build.clone()),
        )
    };
    let script = artifact.worker_script().display();
    match Pool::start(command, options).await {
        Ok(pool) => {
            info!(
                workers = workers.count.get(),
                concurrency = workers.concurrency.get(),
                artifact = %artifact.dir().display(),
                build = %artifact.manifest().build,
                %script,
                routes = artifact.manifest().routes.len(),
                "PHP workers ready"
            );
            Some(pool)
        }
        Err(error @ PoolError::Boot(BootError::OtherBuild { .. })) => {
            // At the start nothing changed under the runtime: the artifact
            // itself does not hold together.
            error!(
                %script,
                %error,
                hint = "the artifact's manifest and its worker code come from different builds: rebuild the artifact",
                "cannot start the PHP workers"
            );
            None
        }
        Err(error @ PoolError::Boot(BootError::OtherExtension { .. })) => {
            error!(
                %script,
                %error,
                hint = EXTENSION_HINT,
                "cannot start the PHP workers"
            );
            None
        }
        Err(error) => {
            error!(%script, %error, "cannot start the PHP workers");
            None
        }
    }
}

/// Installs the handler for `kind` now. `None`, after logging why, if it
/// cannot be installed.
fn listen_for(name: &'static str, kind: SignalKind) -> Option<Signal> {
    match signal(kind) {
        Ok(stream) => Some(stream),
        Err(error) => {
            error!(signal = %name, %error, "cannot listen for the signal");
            None
        }
    }
}

/// Reloads the workers on each SIGHUP (what `sea dev` sends after a build
/// that changed only PHP the workers load), until the runtime exits.
async fn reload_on(mut hangup: Signal, pool: Arc<Pool>) {
    while hangup.recv().await.is_some() {
        // Before the lines of the workers it stops.
        info!(signal = "SIGHUP", "reloading the PHP workers");
        pool.reload();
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
    let name = tokio::select! {
        () = received(terminate) => "SIGTERM",
        () = received(interrupt) => "SIGINT",
    };
    info!(signal = %name, "shutting down");
}
