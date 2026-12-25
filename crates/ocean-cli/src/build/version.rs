//! The version of `letshark/ocean` an application installed, which
//! `sea build` checks against its own (ADR-0018 point 6).
//!
//! The runtime runs only an artifact built by exactly its own version,
//! and the artifact holds code generated against the PHP classes in
//! `vendor/`. A `letshark/ocean` of another version would build an
//! artifact whose PHP is not the runtime's. Composer records what it
//! installed in `vendor/composer/installed.json`: the version there must
//! be exactly `sea`'s, but for the `v` of a Git tag (`v0.1.1`). A branch
//! (`0.x-dev`) is another version too.
//!
//! No `installed.json`, or no `letshark/ocean` in it, passes: Ocean's own
//! tests and an autoloader Composer did not write have none, and without
//! Ocean's classes the analysis fails anyway.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use ocean_artifact::OCEAN_VERSION;
use serde_json::Value;

use crate::check::Failure;

/// What Composer installed, relative to the application's root.
pub const INSTALLED: &str = "vendor/composer/installed.json";

/// Ocean's Composer package.
const PACKAGE: &str = "letshark/ocean";

/// Checks the `letshark/ocean` installed at `root` against `sea`'s
/// version.
///
/// # Errors
///
/// [`Failure`] when it is another version, naming both and the two ways
/// out, or when `installed.json` cannot be read.
pub fn check(root: &Path) -> Result<(), Failure> {
    let text = match fs::read_to_string(root.join(INSTALLED)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Failure(format!("cannot read {INSTALLED}: {error}"))),
    };
    match installed(&text)? {
        Some(version) => matches(&version, OCEAN_VERSION),
        None => Ok(()),
    }
}

/// The version of `letshark/ocean` in `installed.json`'s `text`, when it
/// is listed.
fn installed(text: &str) -> Result<Option<String>, Failure> {
    let unreadable = |why: &str| {
        Failure(format!(
            "{INSTALLED} cannot be read: {why}; run composer install"
        ))
    };
    let value: Value =
        serde_json::from_str(text).map_err(|error| unreadable(&error.to_string()))?;
    let packages = value
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| unreadable("it has no `packages` list, as Composer 2 writes"))?;
    let Some(package) = packages
        .iter()
        .find(|package| package.get("name").and_then(Value::as_str) == Some(PACKAGE))
    else {
        return Ok(None);
    };
    package
        .get("version")
        .and_then(Value::as_str)
        .map(|version| Some(version.to_owned()))
        .ok_or_else(|| unreadable(&format!("{PACKAGE} has no version")))
}

/// The `installed` version against `sea`'s own.
fn matches(installed: &str, own: &str) -> Result<(), Failure> {
    let version = installed.strip_prefix('v').unwrap_or(installed);
    if version == own {
        return Ok(());
    }
    let install = format!("Install {PACKAGE} {own} (composer update {PACKAGE}:{own})");
    // A branch has no sea of its own to build with.
    let fix = if is_release(version) {
        format!("{install}, or build with sea {version} (in Docker, OCEAN_VERSION={version})")
    } else {
        install
    };
    Err(Failure(format!(
        "{PACKAGE} {installed} is installed ({INSTALLED}), and this is sea {own}: \
         they must be the same version. {fix}"
    )))
}

/// Whether `version` names a release (`0.1.1`, `0.2.0-beta.1`), not a
/// branch (`0.x-dev`, `dev-main`).
fn is_release(version: &str) -> bool {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `installed.json` listing `packages`, each `(name, version)`.
    fn listing(packages: &[(&str, &str)]) -> String {
        let packages: Vec<Value> = packages
            .iter()
            .map(|(name, version)| serde_json::json!({ "name": name, "version": version }))
            .collect();
        serde_json::json!({ "packages": packages, "dev": true, "dev-package-names": [] })
            .to_string()
    }

    #[test]
    fn the_version_is_read_from_composer_s_list() {
        let text = listing(&[("psr/log", "3.0.0"), (PACKAGE, "v0.1.1")]);
        assert_eq!(installed(&text), Ok(Some("v0.1.1".to_owned())));
        assert_eq!(installed(&listing(&[("psr/log", "3.0.0")])), Ok(None));
        assert_eq!(installed(&listing(&[])), Ok(None));
    }

    #[test]
    fn what_is_not_composer_s_list_is_refused() {
        let message = |why: &str| {
            Err(Failure(format!(
                "vendor/composer/installed.json cannot be read: {why}; run composer install"
            )))
        };
        assert_eq!(
            installed("{\"packages\": ["),
            message("EOF while parsing a list at line 1 column 14")
        );
        assert_eq!(
            installed("[]"),
            message("it has no `packages` list, as Composer 2 writes")
        );
        assert_eq!(
            installed(r#"{"packages": [{"name": "letshark/ocean"}]}"#),
            message("letshark/ocean has no version")
        );
    }

    #[test]
    fn only_the_same_version_passes_with_or_without_the_tag_s_v() {
        assert_eq!(matches("0.1.1", "0.1.1"), Ok(()));
        assert_eq!(matches("v0.1.1", "0.1.1"), Ok(()));
        assert_eq!(matches("v0.2.0-beta.1", "0.2.0-beta.1"), Ok(()));
        assert!(matches("vv0.1.1", "0.1.1").is_err());
        assert!(matches("0.1.1.0", "0.1.1").is_err());
    }

    #[test]
    fn another_release_names_both_ways_out() {
        let fix = "they must be the same version. Install letshark/ocean 0.1.1 \
                   (composer update letshark/ocean:0.1.1)";
        for (installed, version) in [("v0.1.0", "0.1.0"), ("0.2.0", "0.2.0")] {
            assert_eq!(
                matches(installed, "0.1.1"),
                Err(Failure(format!(
                    "letshark/ocean {installed} is installed (vendor/composer/installed.json), \
                     and this is sea 0.1.1: {fix}, or build with sea {version} \
                     (in Docker, OCEAN_VERSION={version})"
                )))
            );
        }
    }

    #[test]
    fn a_branch_is_another_version_with_one_way_out() {
        for branch in ["0.x-dev", "dev-main"] {
            assert_eq!(
                matches(branch, "0.1.1"),
                Err(Failure(format!(
                    "letshark/ocean {branch} is installed (vendor/composer/installed.json), \
                     and this is sea 0.1.1: they must be the same version. Install \
                     letshark/ocean 0.1.1 (composer update letshark/ocean:0.1.1)"
                )))
            );
        }
    }

    #[test]
    fn releases_and_branches() {
        for release in ["0.1.1", "10.20.30", "0.2.0-beta.1", "1.0.0+build.5"] {
            assert!(is_release(release), "{release}");
        }
        for branch in [
            "0.x-dev",
            "dev-main",
            "0.1",
            "0.1.x-dev",
            "0.1.1.0",
            "",
            ".1.1",
        ] {
            assert!(!is_release(branch), "{branch}");
        }
    }

    #[test]
    fn no_installed_json_passes() {
        let root = std::env::temp_dir().join(format!("ocean-sea-version-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("a directory");
        let result = check(&root);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(result, Ok(()));
    }
}
