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
fn rejects_other_arguments() {
    for args in [&[][..], &["serve"], &["--version", "extra"]] {
        let out = Command::new(BIN).args(args).output().expect("binary runs");
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).starts_with("usage: "),
            "{args:?}"
        );
    }
}
