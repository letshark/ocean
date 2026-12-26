//! The `ocean` PHP extension (ADR-0021): Rust inside each PHP worker.
//!
//! This first version only reports its version. The scheduler's tickets,
//! the worker's socket and the drivers follow (v0.2 plan, phases B and D).
//!
//! Its PHP surface lives in `Ocean\Ext\` and is internal: applications use
//! the framework's classes, which wrap it. Every PHP name is set
//! explicitly, because ext-php-rs converts names to snake case by default
//! (spike S1, finding 4).

use std::panic;

use ext_php_rs::prelude::*;

mod panic_hook;
#[cfg(feature = "probes")]
mod probe;

/// The extension's name, as `extension_loaded()` and `phpversion()` take
/// it.
const NAME: &str = "ocean";

/// The workspace version: Ocean's version (ADR-0021 point 2).
const VERSION: &str = env!("CARGO_PKG_VERSION");

const SUCCESS: i32 = 0;
const FAILURE: i32 = -1;

/// Returns the extension's version, which is Ocean's.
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
        .function(wrap_function!(version));
    #[cfg(feature = "probes")]
    let module = probe::register(module);
    module
}

/// Module startup: installs the panic hook, then registers what the
/// probes need.
///
/// ext-php-rs does not catch panics here (spike S1, finding 6), so this
/// function does; a failure stops PHP from loading the extension.
extern "C" fn startup(_type: i32, _module_number: i32) -> i32 {
    let started = panic::catch_unwind(|| {
        panic_hook::install();
        #[cfg(feature = "probes")]
        let registered = probe::startup();
        #[cfg(not(feature = "probes"))]
        let registered = true;
        registered
    });
    match started {
        Ok(true) => SUCCESS,
        Ok(false) | Err(_) => FAILURE,
    }
}
