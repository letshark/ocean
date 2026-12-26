//! Fails the build unless it targets PHP 8.5.12+ (ADR-0014), and emits the
//! `phpXY` cfg flags that ext-php-rs macros expand to: `#[php(readonly)]`
//! generates `#[cfg(php82)]` code inside this crate (spike S1, finding 11).

use std::env;
use std::process::Command;

const MIN_VERNUM: u32 = 80512;

const PHP_CFGS: [(&str, u32); 5] = [
    ("php81", 80100),
    ("php82", 80200),
    ("php83", 80300),
    ("php84", 80400),
    ("php85", 80500),
];

fn main() {
    println!("cargo::rerun-if-env-changed=PHP_CONFIG");
    let php_config = env::var("PHP_CONFIG").unwrap_or_else(|_| "php-config".to_owned());

    // Re-run when the PHP installation changes, not only when this file
    // does: bindings generated for one PHP must not be reused with another
    // (spike S1, finding 12).
    let include_dir = query(&php_config, "--include-dir");
    println!("cargo::rerun-if-changed={include_dir}/main/php_version.h");

    let vernum = query(&php_config, "--vernum");
    let vernum: u32 = vernum
        .parse()
        .unwrap_or_else(|e| panic!("unexpected `{php_config} --vernum` output {vernum:?}: {e}"));
    assert!(
        vernum >= MIN_VERNUM,
        "PHP vernum {vernum} is too old: Ocean requires PHP 8.5.12+ ({MIN_VERNUM})"
    );

    for (cfg, since) in PHP_CFGS {
        println!("cargo::rustc-check-cfg=cfg({cfg})");
        if vernum >= since {
            println!("cargo::rustc-cfg={cfg}");
        }
    }

    // On macOS the linker refuses a library with undefined symbols; the
    // engine's symbols are resolved when PHP loads the extension. For this
    // library only, so the workspace's binaries keep the default check.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo::rustc-cdylib-link-arg=-Wl,-undefined,dynamic_lookup");
    }
}

fn query(php_config: &str, arg: &str) -> String {
    let output = Command::new(php_config)
        .arg(arg)
        .output()
        .unwrap_or_else(|e| panic!("failed to run `{php_config} {arg}`: {e}"));
    assert!(
        output.status.success(),
        "`{php_config} {arg}` exited with {}",
        output.status
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}
