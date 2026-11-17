//! The panic hook: a panic becomes one error event instead of Rust's default
//! message on stderr, in plain code and in a tokio task. One test, because
//! the hook is global to the process.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use ocean_runtime::log::{self, Format};
use serde_json::Value;

/// A writer the test reads back.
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

#[test]
fn a_panic_is_one_error_event() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    let subscriber = log::subscriber(Format::Json, move || writer.clone());

    let (caught, task) = tracing::subscriber::with_default(subscriber, || {
        log::install_panic_hook();
        let caught = std::panic::catch_unwind(|| panic!("boom in plain code"));
        // A current-thread runtime runs the task on this thread, under the
        // subscriber above. tokio catches the panic and fails only the task.
        let task = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(async { tokio::spawn(async { panic!("boom in task {}", 7) }).await });
        // Back to the default hook, so a failed assertion below prints.
        drop(std::panic::take_hook());
        (caught, task)
    });
    assert!(caught.is_err());
    assert!(task.is_err_and(|error| error.is_panic()));

    let log = String::from_utf8_lossy(&buffer.0.lock().unwrap_or_else(PoisonError::into_inner))
        .into_owned();
    let events: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect();
    assert_eq!(events.len(), 2, "{log}");
    for (event, message) in events.iter().zip(["boom in plain code", "boom in task 7"]) {
        assert_eq!(event["level"], "ERROR", "{log}");
        assert_eq!(event["target"], "panic", "{log}");
        assert_eq!(event["message"], message, "{log}");
        assert!(
            event["location"]
                .as_str()
                .is_some_and(|location| location.contains("tests/panics.rs:")),
            "{log}"
        );
        assert!(event["thread"].is_string(), "{log}");
    }
}
