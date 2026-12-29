//! The `ocean` PHP extension (ADR-0021): Rust inside each PHP worker.
//!
//! It reports its version, and runs the scheduler's operations: tokio on
//! the PHP thread, operations identified by tickets, and one `wait()` that
//! collects every finished one (ADR-0004). The operations so far are a
//! timer and the worker's channel to the runtime; the drivers follow (v0.2
//! plan, phase D).
//!
//! Its PHP surface lives in `Ocean\Ext\` and is internal: applications use
//! the framework's classes, which wrap it. Every PHP name is set
//! explicitly, because ext-php-rs converts names to snake case by default
//! (spike S1, finding 4).

use std::panic;

use ext_php_rs::prelude::*;

mod channel;
mod error;
mod fd;
mod panic_hook;
#[cfg(feature = "probes")]
mod probe;
mod runtime;
mod tickets;

/// The extension's name, as `extension_loaded()` and `phpversion()` take
/// it.
const NAME: &str = "ocean";

/// The workspace version: Ocean's version (ADR-0021 point 2).
const VERSION: &str = env!("CARGO_PKG_VERSION");

const SUCCESS: i32 = 0;
const FAILURE: i32 = -1;

/// Returns the extension's version, which is Ocean's.
///
/// It touches nothing that belongs to a process, so unlike the other
/// functions it works in a forked child too.
#[php_function]
#[php(name = "Ocean\\Ext\\version")]
#[must_use]
pub fn version() -> String {
    VERSION.to_owned()
}

#[php_module]
pub fn get_module(module: ModuleBuilder) -> ModuleBuilder {
    let module = module
        .name(NAME)
        .version(VERSION)
        .startup_function(startup)
        .shutdown_function(shutdown)
        .function(wrap_function!(version));
    let module = tickets::register(module);
    let module = channel::register(module);
    #[cfg(feature = "probes")]
    let module = probe::register(module);
    module
}

/// Module startup: installs the panic hook, then registers the exception
/// class and what the probes need.
///
/// ext-php-rs does not catch panics here (spike S1, finding 6), so this
/// function does; a failure stops PHP from loading the extension.
extern "C" fn startup(_type: i32, _module_number: i32) -> i32 {
    let started = panic::catch_unwind(|| {
        panic_hook::install();
        let registered = error::startup();
        #[cfg(feature = "probes")]
        let registered = registered && probe::startup();
        registered
    });
    match started {
        Ok(true) => SUCCESS,
        Ok(false) | Err(_) => FAILURE,
    }
}

/// Module shutdown: stops the runtime within 500 ms, or leaks it in a
/// forked child (ADR-0021 point 6). Catches panics, as startup does.
extern "C" fn shutdown(_type: i32, _module_number: i32) -> i32 {
    match panic::catch_unwind(runtime::shutdown) {
        Ok(()) => SUCCESS,
        Err(_) => FAILURE,
    }
}
