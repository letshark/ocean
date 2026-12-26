//! Rust panics as one line on stderr (spike S1, finding 7).
//!
//! ext-php-rs turns a panic inside a PHP call into a PHP `Error`, but
//! Rust's default hook first prints the panic over several lines. The
//! runtime logs a worker's stderr line by line, so one panic would become
//! several unrelated log events. This hook writes it as one line instead.

use std::any::Any;
use std::io::Write;
use std::panic::{self, PanicHookInfo};

/// Replaces the process's panic hook. Called once, at module startup.
pub fn install() {
    panic::set_hook(Box::new(|info| {
        let line = format_panic(info);
        // Nothing can be done if stderr is gone; the panic still unwinds.
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }));
}

/// The panic's location and message as one line: line breaks in the
/// message are written as `\n`.
fn format_panic(info: &PanicHookInfo<'_>) -> String {
    let location = info.location().map_or_else(
        || "an unknown location".to_owned(),
        |location| format!("{}:{}", location.file(), location.line()),
    );
    let message = payload_text(info.payload());
    format!("ocean: Rust panic at {location}: {message}")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

/// The panic's message: `panic!` gives a `&str` or a `String`; any other
/// payload has no text.
fn payload_text(payload: &(dyn Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text
    } else {
        "(a payload that is not text)"
    }
}
