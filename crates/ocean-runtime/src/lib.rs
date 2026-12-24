//! The Ocean runtime: serves HTTP and hands requests to PHP worker
//! processes (ADR-0001, ADR-0015).

// Workers are reached over Unix socket pairs, forked and stopped with
// signals; Windows runs the runtime under WSL 2 or Docker (ADR-0017).
#[cfg(not(unix))]
compile_error!("ocean-runtime runs on Unix only; on Windows, use WSL 2 or Docker (ADR-0017)");

pub mod config;
pub mod health;
pub mod http;
pub mod ipc;
pub mod log;
pub mod router;
pub mod tls;
