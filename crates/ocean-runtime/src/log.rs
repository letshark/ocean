//! Structured logging on stderr with `tracing` (v0.1 plan, decision 7).
//!
//! Every line the runtime writes after its command line is parsed is an
//! event: JSON, one object per line, by default, for log collectors; plain
//! text with `--log-format=text`, for people. A worker's stderr becomes
//! events as well (target `php`, with the worker's pid), and so does a panic
//! (target `panic`), so nothing reaches stderr unstructured.

use std::backtrace::{Backtrace, BacktraceStatus};
use std::fmt;
use std::str::FromStr;

use tracing::Subscriber;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::fmt::MakeWriter;

/// How log events are written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Format {
    /// One JSON object per line, its fields at the top level.
    #[default]
    Json,
    /// One line of text per event: time, level, target, message, fields.
    Text,
}

impl FromStr for Format {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "json" => Ok(Self::Json),
            "text" => Ok(Self::Text),
            _ => Err("expected json or text".to_owned()),
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Json => "json",
            Self::Text => "text",
        })
    }
}

/// Writes events in `format` to stderr and logs panics as events, for the
/// rest of the process.
///
/// # Errors
///
/// A message if a global subscriber is already installed.
pub fn init(format: Format) -> Result<(), String> {
    tracing::subscriber::set_global_default(subscriber(format, std::io::stderr))
        .map_err(|error| format!("cannot install the logger: {error}"))?;
    install_panic_hook();
    Ok(())
}

/// The subscriber [`init`] installs, writing to `writer`; tests pass a
/// buffer.
pub fn subscriber<W>(format: Format, writer: W) -> Box<dyn Subscriber + Send + Sync>
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let builder = tracing_subscriber::fmt()
        .with_writer(writer)
        .with_max_level(LevelFilter::INFO)
        .with_ansi(false);
    match format {
        Format::Json => Box::new(
            builder
                .json()
                .flatten_event(true)
                .with_current_span(false)
                .with_span_list(false)
                .finish(),
        ),
        Format::Text => Box::new(builder.finish()),
    }
}

/// Replaces the default panic message on stderr with an error event (target
/// `panic`): the message, where it happened, the thread, and the backtrace
/// when `RUST_BACKTRACE` asks for one. A panic in a connection's task
/// closes that connection only; tokio catches it, and the runtime keeps
/// serving.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let message = info.payload_as_str().unwrap_or("a panic without a message");
        let location = info
            .location()
            .map_or_else(|| "unknown".to_owned(), ToString::to_string);
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("unnamed");
        let backtrace = Backtrace::capture();
        if backtrace.status() == BacktraceStatus::Captured {
            tracing::error!(
                target: "panic",
                %thread,
                %location,
                backtrace = %backtrace,
                "{message}"
            );
        } else {
            tracing::error!(target: "panic", %thread, %location, "{message}");
        }
    }));
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::{Arc, Mutex, PoisonError};

    use super::*;

    /// A writer the tests read back.
    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Buffer {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned()
        }
    }

    fn logged(format: Format, log: impl FnOnce()) -> String {
        let buffer = Buffer::default();
        let writer = buffer.clone();
        let subscriber = subscriber(format, move || writer.clone());
        tracing::subscriber::with_default(subscriber, log);
        buffer.text()
    }

    #[test]
    fn formats_parse_and_print() {
        assert_eq!("json".parse(), Ok(Format::Json));
        assert_eq!("text".parse(), Ok(Format::Text));
        assert!("JSON".parse::<Format>().is_err());
        assert_eq!(Format::default(), Format::Json);
        assert_eq!(Format::Text.to_string(), "text");
    }

    #[test]
    fn json_is_one_flat_object_per_line() {
        let log = logged(Format::Json, || {
            tracing::info!(address = "127.0.0.1:8080", threads = 2, "listening");
            tracing::warn!(target: "php", worker = 41, "a line \"quoted\"\nand a second one");
            tracing::debug!("below the level, not written");
        });
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 2, "{log}");
        assert!(
            lines[0].starts_with(r#"{"timestamp":""#) && lines[0].ends_with('}'),
            "{log}"
        );
        assert!(
            lines[0].contains(r#""level":"INFO","message":"listening","address":"127.0.0.1:8080","threads":2,"target":"ocean_runtime::log::tests""#),
            "{log}"
        );
        assert!(
            lines[1].contains(r#""level":"WARN","message":"a line \"quoted\"\nand a second one","worker":41,"target":"php""#),
            "{log}"
        );
    }

    #[test]
    fn text_is_readable() {
        let log = logged(Format::Text, || {
            tracing::info!(address = "127.0.0.1:8080", "listening");
        });
        assert!(
            log.ends_with(
                " INFO ocean_runtime::log::tests: listening address=\"127.0.0.1:8080\"\n"
            ),
            "{log:?}"
        );
        assert!(!log.contains('{'), "{log:?}");
    }
}
