//! What the scheduler's tests observe and release builds do not expose.

use ext_php_rs::prelude::*;

use crate::tickets;

/// Registers this module's functions.
pub fn register(module: ModuleBuilder) -> ModuleBuilder {
    module.function(wrap_function!(live_operations))
}

/// Returns how many operation futures are alive on the runtime: a
/// cancelled operation must be dropped before `cancel()` returns, not just
/// forgotten (ADR-0004 point 2).
#[php_function]
#[php(name = "ocean_probe_live_operations")]
#[must_use]
pub fn live_operations() -> usize {
    tickets::live::count()
}
