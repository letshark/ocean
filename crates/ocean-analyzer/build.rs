//! Builds Mago's prelude (the declarations of PHP's functions, classes and
//! extensions) once, at build time, and stores it encoded in `OUT_DIR`, so
//! a check only decodes it instead of parsing the stubs on every run, as
//! the `mago` CLI does.

use std::path::Path;

use mago_prelude::Prelude;

/// Parsing the stubs recurses deeply; the `mago` CLI's build script uses
/// the same stack.
const STACK: usize = 36 * 1024 * 1024;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out_dir = std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR for build scripts");
    let prelude = std::thread::Builder::new()
        .name("prelude".into())
        .stack_size(STACK)
        .spawn(Prelude::build)
        .expect("the prelude thread starts")
        .join()
        .expect("building the prelude does not panic");
    let encoded = prelude.encode().expect("the prelude encodes");
    std::fs::write(Path::new(&out_dir).join("prelude.bin"), encoded).expect("OUT_DIR is writable");
}
