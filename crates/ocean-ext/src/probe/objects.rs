//! PHP objects created in Rust: a namespaced, final, readonly value class.
//!
//! All PHP names (class, properties, methods) are set explicitly instead of
//! relying on ext-php-rs case conversion.

use std::sync::atomic::{AtomicUsize, Ordering};

use ext_php_rs::flags::ClassFlags;
use ext_php_rs::prelude::*;

const SALUTATION: &str = "Selamat datang";

/// Number of `Greeting` values alive in Rust. Test instrumentation: it proves
/// that PHP drops the Rust data when the last reference to an object goes
/// away, which `memory_get_usage()` cannot show because Rust does not
/// allocate through the Zend memory manager.
static LIVE_GREETINGS: AtomicUsize = AtomicUsize::new(0);

/// Registers this module's classes and functions.
pub fn register(module: ModuleBuilder) -> ModuleBuilder {
    module
        .class::<Greeting>()
        .function(wrap_function!(greet))
        .function(wrap_function!(greet_all))
        .function(wrap_function!(describe))
        .function(wrap_function!(live_greetings))
}

/// Properties are exposed through getters only. `#[php(prop)]` fields always
/// get a setter, so PHP could overwrite them even on a readonly class.
#[php_class]
#[php(name = "Ocean\\Ext\\Probe\\Greeting")]
#[php(readonly)]
#[php(flags = ClassFlags::Final.union(ClassFlags::NoDynamicProperties))]
pub struct Greeting {
    salutation: String,
    name: String,
    message: String,
}

#[php_impl]
impl Greeting {
    pub fn __construct(salutation: String, name: String) -> Self {
        let message = format!("{salutation}, {name}!");
        LIVE_GREETINGS.fetch_add(1, Ordering::Relaxed);
        Self {
            salutation,
            name,
            message,
        }
    }

    #[php(getter, name = "salutation")]
    #[must_use]
    pub fn salutation(&self) -> String {
        self.salutation.clone()
    }

    #[php(getter, name = "name")]
    #[must_use]
    pub fn name(&self) -> String {
        self.name.clone()
    }

    #[php(getter, name = "message")]
    #[must_use]
    pub fn message(&self) -> String {
        self.message.clone()
    }

    /// Returns a new instance with the same salutation instead of mutating
    /// this one.
    #[php(name = "withName")]
    #[must_use]
    pub fn with_name(&self, name: String) -> Self {
        Self::__construct(self.salutation.clone(), name)
    }

    #[php(name = "shout")]
    #[must_use]
    pub fn shout(&self) -> String {
        self.message.to_uppercase()
    }
}

// A separate impl block: everything in the `#[php_impl]` block is exported.
impl Drop for Greeting {
    fn drop(&mut self) {
        LIVE_GREETINGS.fetch_sub(1, Ordering::Relaxed);
    }
}

#[php_function]
#[php(name = "ocean_probe_greet")]
#[must_use]
pub fn greet(name: String) -> Greeting {
    Greeting::__construct(SALUTATION.to_owned(), name)
}

/// Returns a list of objects, as an ORM query would.
#[php_function]
#[php(name = "ocean_probe_greet_all")]
#[must_use]
pub fn greet_all(names: Vec<String>) -> Vec<Greeting> {
    names.into_iter().map(greet).collect()
}

/// Accepts an object created by Rust or by PHP `new`.
#[php_function]
#[php(name = "ocean_probe_describe")]
#[must_use]
pub fn describe(greeting: &Greeting) -> String {
    format!("{} -> {}", greeting.name, greeting.message)
}

/// Returns how many `Greeting` values are alive in Rust.
#[php_function]
#[php(name = "ocean_probe_live_greetings")]
#[must_use]
pub fn live_greetings() -> usize {
    LIVE_GREETINGS.load(Ordering::Relaxed)
}
