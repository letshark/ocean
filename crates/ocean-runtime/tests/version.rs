use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_ocean-runtime");

#[test]
fn prints_the_version() {
    for flag in ["--version", "-V"] {
        let out = Command::new(BIN).arg(flag).output().expect("binary runs");
        assert!(out.status.success(), "{flag}: {:?}", out.status);
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("ocean-runtime {}\n", env!("CARGO_PKG_VERSION")),
        );
    }
}

#[test]
fn rejects_bad_arguments_before_serving() {
    for args in [
        &[][..],
        &["serve"],
        &["--version", "extra"],
        &["--threads=0"],
        &["--listen=nope"],
    ] {
        let out = Command::new(BIN).args(args).output().expect("binary runs");
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.starts_with("ocean-runtime: "), "{args:?}: {stderr}");
        assert!(
            stderr.contains("\nusage: ocean-runtime"),
            "{args:?}: {stderr}"
        );
    }
}
