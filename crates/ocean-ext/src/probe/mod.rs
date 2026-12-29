//! The conformance probes of spike S1, built with the `probes` feature
//! only (ADR-0021 point 1).
//!
//! They pin how this version of ext-php-rs converts scalars and arrays,
//! builds objects, throws exceptions and handles panics, including where
//! it deviates from native PHP. `phpt/probe` runs them; an ext-php-rs
//! upgrade passes those tests first, and any change of behaviour shows up
//! there as a diff to review.

use ext_php_rs::prelude::*;

mod channel;
mod errors;
mod objects;
mod scheduler;
mod types;

/// Registers the probes' functions and classes.
pub fn register(module: ModuleBuilder) -> ModuleBuilder {
    let module = types::register(module);
    let module = objects::register(module);
    let module = scheduler::register(module);
    let module = channel::register(module);
    errors::register(module)
}

/// What the probes register at module startup. Returns whether it worked.
pub fn startup() -> bool {
    errors::startup()
}
