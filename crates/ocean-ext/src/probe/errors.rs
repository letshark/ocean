//! Errors across the boundary: a Rust error enum becomes a typed PHP
//! exception, and a Rust panic must not take the PHP process down.

use std::fmt;

use ext_php_rs::builders::ClassBuilder;
use ext_php_rs::exception::PhpException;
use ext_php_rs::flags::ClassFlags;
use ext_php_rs::prelude::*;
use ext_php_rs::zend::{ClassEntry, ce};

/// Thrown for every [`PortError`]; the variant is in the exception code.
const PORT_EXCEPTION: &str = "Ocean\\Ext\\Probe\\PortException";

/// Registers this module's functions.
pub fn register(module: ModuleBuilder) -> ModuleBuilder {
    module
        .function(wrap_function!(parse_port))
        .function(wrap_function!(panic_with))
}

/// Registers the exception class, from the module's startup function,
/// which catches panics. Returns whether it was registered.
///
/// It is built with `ClassBuilder` instead of `#[php_class]`: a
/// `#[php_class]` replaced the engine's `create_object` handler, so its
/// exceptions got no file, line or stack trace and could not be created
/// with `new` in PHP (spike S1, finding 5). Without an override the class
/// inherits the native `Exception` handler.
pub fn startup() -> bool {
    ClassBuilder::new(PORT_EXCEPTION)
        .extends((ce::exception, "\\Exception"))
        .flags(ClassFlags::Final)
        .registration(|_, _| {})
        .register()
        .is_ok()
}

#[derive(Debug, PartialEq, Eq)]
pub enum PortError {
    Empty,
    NotANumber(String),
    OutOfRange(u64),
}

impl PortError {
    /// Stable code per variant, so PHP can `match` on `getCode()`.
    fn code(&self) -> i32 {
        match self {
            Self::Empty => 1,
            Self::NotANumber(_) => 2,
            Self::OutOfRange(_) => 3,
        }
    }
}

impl fmt::Display for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("port is empty"),
            Self::NotANumber(value) => write!(f, "port {value:?} is not a number"),
            Self::OutOfRange(port) => write!(f, "port {port} is outside 1..=65535"),
        }
    }
}

impl From<PortError> for PhpException {
    fn from(error: PortError) -> Self {
        // The class is registered at startup; if that failed the extension
        // would not have loaded, so the fallback is never expected.
        let class = ClassEntry::try_find(PORT_EXCEPTION).unwrap_or_else(ce::exception);
        let code = error.code();
        Self::new(error.to_string(), code, class)
    }
}

/// Parses a TCP port; an `Err` is thrown in PHP as `PortException`.
#[php_function]
#[php(name = "ocean_probe_parse_port")]
pub fn parse_port(value: String) -> Result<u16, PortError> {
    if value.is_empty() {
        return Err(PortError::Empty);
    }
    let port: u64 = value.parse().map_err(|_| PortError::NotANumber(value))?;
    match u16::try_from(port) {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(PortError::OutOfRange(port)),
    }
}

/// Panics on purpose, to prove a panic surfaces in PHP as an `Error`.
///
/// # Panics
///
/// Always.
#[php_function]
#[php(name = "ocean_probe_panic")]
pub fn panic_with(message: &str) {
    panic!("{message}");
}
