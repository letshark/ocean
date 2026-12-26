//! Scalar and array conversions across the Rust <-> PHP boundary.
//!
//! The echo functions return their input unchanged, so a test can check that
//! a value survives the round trip PHP -> Rust -> PHP without loss.

use ext_php_rs::prelude::*;

/// Registers this module's functions. `wrap_function!` only accepts a bare
/// function name, so registration lives next to the functions.
pub fn register(module: ModuleBuilder) -> ModuleBuilder {
    module
        .function(wrap_function!(echo_int))
        .function(wrap_function!(echo_float))
        .function(wrap_function!(echo_bool))
        .function(wrap_function!(echo_string))
        .function(wrap_function!(echo_nullable_int))
        .function(wrap_function!(echo_int_list))
        .function(wrap_function!(word_lengths))
}

#[php_function]
#[php(name = "ocean_probe_echo_int")]
#[must_use]
pub fn echo_int(value: i64) -> i64 {
    value
}

#[php_function]
#[php(name = "ocean_probe_echo_float")]
#[must_use]
pub fn echo_float(value: f64) -> f64 {
    value
}

#[php_function]
#[php(name = "ocean_probe_echo_bool")]
#[must_use]
pub fn echo_bool(value: bool) -> bool {
    value
}

#[php_function]
#[php(name = "ocean_probe_echo_string")]
#[must_use]
pub fn echo_string(value: String) -> String {
    value
}

#[php_function]
#[php(name = "ocean_probe_echo_nullable_int")]
#[must_use]
pub fn echo_nullable_int(value: Option<i64>) -> Option<i64> {
    value
}

#[php_function]
#[php(name = "ocean_probe_echo_int_list")]
#[must_use]
pub fn echo_int_list(values: Vec<i64>) -> Vec<i64> {
    values
}

/// Maps each word to its length in characters, keeping input order.
///
/// Returns `Vec<(K, V)>` rather than `HashMap` because a PHP array is
/// ordered and `HashMap` would shuffle the keys.
#[php_function]
#[php(name = "ocean_probe_word_lengths")]
#[must_use]
pub fn word_lengths(words: Vec<String>) -> Vec<(String, usize)> {
    words
        .into_iter()
        .map(|word| {
            let length = word.chars().count();
            (word, length)
        })
        .collect()
}
