use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_sea");

#[test]
fn prints_the_version() {
    for flag in ["--version", "-V"] {
        let out = Command::new(BIN).arg(flag).output().expect("binary runs");
        assert!(out.status.success(), "{flag}: {:?}", out.status);
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("sea {}\n", env!("CARGO_PKG_VERSION")),
        );
    }
}

#[test]
fn help_prints_the_usage() {
    for flag in ["--help", "-h"] {
        let out = Command::new(BIN).arg(flag).output().expect("binary runs");
        assert!(out.status.success(), "{flag}: {:?}", out.status);
        assert!(out.stderr.is_empty(), "{flag}");
        assert!(
            String::from_utf8_lossy(&out.stdout).starts_with(
                "usage: sea --version\n       sea build [--out DIR] \
                 [--profile dev] [--include PATH]...\n       sea check "
            ),
            "{flag}"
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
