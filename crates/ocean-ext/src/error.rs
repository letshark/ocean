//! Errors the extension's functions throw.
//!
//! A failed *operation* is not one of them: it is a result, delivered by
//! `wait()` like any other (ADR-0004; the drivers bring the first ones).
//! These are thrown at the call, before anything starts: an invalid
//! argument as PHP's own `ValueError`, everything else as
//! `Ocean\Ext\ExtensionException` with a stable code per kind.

use std::{fmt, io};

use ext_php_rs::builders::ClassBuilder;
use ext_php_rs::exception::PhpException;
use ext_php_rs::flags::ClassFlags;
use ext_php_rs::zend::{ClassEntry, ce};

/// Thrown for every [`ExtensionError`] but [`ExtensionError::Argument`].
pub const EXTENSION_EXCEPTION: &str = "Ocean\\Ext\\ExtensionException";

/// Registers the exception class, from the module's startup function,
/// which catches panics. Returns whether it was registered.
///
/// Built with `ClassBuilder`, not `#[php_class]`, so it keeps the native
/// `Exception` object handler: file, line and trace (spike S1, finding 5).
pub fn startup() -> bool {
    ClassBuilder::new(EXTENSION_EXCEPTION)
        .extends((ce::exception, "\\Exception"))
        .flags(ClassFlags::Final)
        .registration(|_, _| {})
        .register()
        .is_ok()
}

#[derive(Debug)]
pub enum ExtensionError {
    /// The runtime belongs to the process this one was forked from
    /// (ADR-0021 point 6).
    Forked { owner: u32, current: u32 },
    /// The tokio runtime could not be started.
    Runtime(io::Error),
    /// A result could not be converted to a PHP value.
    Convert(String),
    /// A channel's descriptor is not open, or cannot be read and written
    /// asynchronously.
    Channel(io::Error),
    /// An argument outside its range: the function's PHP name, the
    /// argument's position and name, and what it must be.
    Argument {
        function: &'static str,
        position: u8,
        name: &'static str,
        rule: &'static str,
    },
}

impl ExtensionError {
    /// Stable code per kind, so PHP can `match` on `getCode()`. The
    /// stubs (`stubs/ocean.php`) list them.
    fn code(&self) -> i32 {
        match self {
            Self::Forked { .. } => 1,
            Self::Runtime(_) => 2,
            Self::Convert(_) => 3,
            Self::Channel(_) => 4,
            Self::Argument { .. } => 0,
        }
    }
}

impl fmt::Display for ExtensionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forked { owner, current } => write!(
                f,
                "the ocean extension's runtime belongs to process {owner} and cannot be used \
                 in process {current}, which was forked from it"
            ),
            Self::Runtime(error) => write!(f, "cannot start the tokio runtime: {error}"),
            Self::Convert(reason) => write!(f, "cannot convert a result to PHP: {reason}"),
            Self::Channel(error) => write!(f, "cannot open the channel: {error}"),
            // PHP's own wording for an argument out of range.
            Self::Argument {
                function,
                position,
                name,
                rule,
            } => write!(f, "{function}(): Argument #{position} (${name}) {rule}"),
        }
    }
}

impl From<ExtensionError> for PhpException {
    fn from(error: ExtensionError) -> Self {
        let class = match error {
            ExtensionError::Argument { .. } => ce::value_error(),
            // Registered at startup; had that failed, the extension would
            // not have loaded, so the fallback is never expected.
            _ => ClassEntry::try_find(EXTENSION_EXCEPTION).unwrap_or_else(ce::exception),
        };
        let code = error.code();
        Self::new(error.to_string(), code, class)
    }
}
