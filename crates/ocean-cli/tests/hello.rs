//! `sea check` on the hello app: its own code and its hand-written
//! artifact, the shape `sea build` will generate, pass with no setting
//! (gate 1: what the build writes must pass the check). The framework's
//! `src/` gives the declarations, as `vendor/` will.

use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_sea");

#[test]
fn the_hello_app_passes_sea_check() {
    let hello = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/apps/hello");
    assert!(
        !hello.join("ocean.toml").exists(),
        "the defaults are what is checked"
    );
    let out = Command::new(BIN)
        .args(["check", "src", "artifact", "--include", "../../../src"])
        .current_dir(&hello)
        .output()
        .expect("sea runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        (
            out.status.code(),
            stdout.as_ref(),
            String::from_utf8_lossy(&out.stderr).as_ref()
        ),
        (Some(0), "0 errors, 0 warnings\n", ""),
    );
}
