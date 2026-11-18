//! The build artifact `sea build` writes and the runtime boots from: a
//! directory with a versioned manifest, `manifest.json`, next to the
//! generated files it names.
//!
//! The runtime refuses an artifact it cannot read, of another format, or
//! built by another version of Ocean (plan gate 1), so it never serves
//! code the build did not check. The manifest names the worker script and
//! holds the route table ([`route`]); the container joins it with the step
//! that compiles it.
//!
//! This crate is shared by `sea`, which also runs on Windows, so it stays
//! portable (ADR-0017).

pub mod route;

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub use route::{ParamKind, Route, Segment};

/// The manifest's format. Once v0.1.0 is released, any change to the
/// manifest raises it; until then the format is still being written and
/// stays 1.
pub const FORMAT: u64 = 1;

/// The version of Ocean, shared by `sea` and the runtime (ADR-0011). An
/// artifact is only run by the runtime of the version that built it.
pub const OCEAN_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The manifest's file name inside the artifact directory.
pub const MANIFEST_FILE: &str = "manifest.json";

/// What an artifact holds. Its format and Ocean version are not fields:
/// [`write`] stamps the current ones and [`Artifact::load`] checks them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// Identifies this build: 1 to 64 letters, digits, `.`, `_` or `-`.
    /// The generated PHP holds it too, and a worker that loaded another
    /// build is refused (ADR-0015).
    pub build: String,
    /// The PHP script each worker runs: a path inside the artifact
    /// directory, with `/` between names on every platform.
    pub worker: String,
    /// The routes PHP answers; a route's id is its index. Any other request
    /// gets 404 or 405 from the runtime.
    pub routes: Vec<Route>,
}

/// A loaded artifact: its directory and its checked manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    dir: PathBuf,
    manifest: Manifest,
    worker_script: PathBuf,
}

/// Why an artifact cannot be loaded or written.
#[derive(Debug)]
pub enum Error {
    /// The directory has no manifest: nothing was built there.
    Missing(PathBuf),
    /// The manifest or the directory cannot be read or written.
    Io(PathBuf, io::Error),
    /// The manifest is not one this version reads.
    Invalid(PathBuf, String),
    /// The manifest has another format.
    Format {
        /// The artifact directory.
        dir: PathBuf,
        /// The format found in the manifest.
        found: u64,
    },
    /// The artifact was built by another version of Ocean.
    Version {
        /// The artifact directory.
        dir: PathBuf,
        /// The version that built it.
        built_by: String,
    },
    /// The worker script is missing or not a file.
    Worker(PathBuf),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(dir) => write!(
                f,
                "no artifact in {}: {MANIFEST_FILE} not found; build one with sea build",
                dir.display()
            ),
            Self::Io(path, error) => write!(f, "cannot access {}: {error}", path.display()),
            Self::Invalid(path, reason) => {
                write!(f, "invalid artifact manifest {}: {reason}", path.display())
            }
            Self::Format { dir, found } if *found < FORMAT => write!(
                f,
                "the artifact in {} has format {found}, older than format {FORMAT} which \
                 this version of Ocean reads; rebuild it with sea build",
                dir.display()
            ),
            Self::Format { dir, found } => write!(
                f,
                "the artifact in {} has format {found}, newer than format {FORMAT} which \
                 this version of Ocean reads; run it with the runtime of the Ocean that \
                 built it",
                dir.display()
            ),
            Self::Version { dir, built_by } => write!(
                f,
                "the artifact in {} was built by Ocean {built_by}, this is Ocean \
                 {OCEAN_VERSION}; rebuild it with sea {OCEAN_VERSION}",
                dir.display()
            ),
            Self::Worker(path) => write!(
                f,
                "the worker script {} is missing or not a file",
                path.display()
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(_, error) => Some(error),
            _ => None,
        }
    }
}

impl Artifact {
    /// Reads and checks the artifact in `dir`: the manifest's format first,
    /// so an artifact of another format is named as such even when its
    /// fields differ, then the Ocean version, the fields, the routes, and
    /// that the worker script is a file in the directory.
    ///
    /// # Errors
    ///
    /// [`Error`] says what is wrong, naming the file.
    pub fn load(dir: impl Into<PathBuf>) -> Result<Self, Error> {
        let dir = dir.into();
        let path = dir.join(MANIFEST_FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Error::Missing(dir));
            }
            Err(error) => return Err(Error::Io(path, error)),
        };
        let invalid = |reason: String| Error::Invalid(path.clone(), reason);

        let Value::Object(mut fields) =
            serde_json::from_slice(&bytes).map_err(|error| invalid(error.to_string()))?
        else {
            return Err(invalid("not a JSON object".to_owned()));
        };
        let format = fields
            .remove("format")
            .ok_or_else(|| invalid("no \"format\" field".to_owned()))?
            .as_u64()
            .ok_or_else(|| invalid("the \"format\" field is not a whole number".to_owned()))?;
        if format != FORMAT {
            return Err(Error::Format { dir, found: format });
        }
        let built_by = string(&mut fields, "ocean").map_err(invalid)?;
        if built_by != OCEAN_VERSION {
            return Err(Error::Version { dir, built_by });
        }
        let build = string(&mut fields, "build").map_err(invalid)?;
        let worker = string(&mut fields, "worker").map_err(invalid)?;
        let routes = routes(fields.remove("routes")).map_err(invalid)?;
        if let Some(name) = fields.keys().next() {
            return Err(invalid(format!("unknown field {name:?}")));
        }

        check_build(&build).map_err(invalid)?;
        let worker_script = inside(&dir, &worker).map_err(invalid)?;
        route::check_table(&routes).map_err(invalid)?;
        if !worker_script.is_file() {
            return Err(Error::Worker(worker_script));
        }
        Ok(Self {
            dir,
            manifest: Manifest {
                build,
                worker,
                routes,
            },
            worker_script,
        })
    }

    /// The directory the artifact was loaded from, as given.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The checked manifest.
    #[must_use]
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The worker script's path: inside [`Self::dir`], so relative when the
    /// directory was given relative.
    #[must_use]
    pub fn worker_script(&self) -> &Path {
        &self.worker_script
    }
}

/// Writes `manifest` to `dir`, stamped with [`FORMAT`] and
/// [`OCEAN_VERSION`]. The file is written beside the manifest and then
/// renamed over it, so a reader finds the old manifest or the new one,
/// never part of one. `sea build` writes it last, after the files it
/// names.
///
/// # Errors
///
/// [`Error::Invalid`] for a worker path that is not inside the artifact or
/// two routes for the same requests, [`Error::Io`] when the file cannot be
/// written.
pub fn write(dir: &Path, manifest: &Manifest) -> Result<(), Error> {
    let path = dir.join(MANIFEST_FILE);
    let invalid = |reason: String| Error::Invalid(path.clone(), reason);
    check_build(&manifest.build).map_err(invalid)?;
    inside(dir, &manifest.worker).map_err(invalid)?;
    route::check_table(&manifest.routes).map_err(invalid)?;
    let routes: Vec<Value> = manifest
        .routes
        .iter()
        .map(|route| {
            json!({
                "action": route.action(),
                "method": route.method(),
                "path": route.path(),
            })
        })
        .collect();
    // Keys in alphabetical order, which is also how serde_json sorts them,
    // so the file reads the same with or without its preserve_order.
    let mut text = serde_json::to_string_pretty(&json!({
        "build": manifest.build,
        "format": FORMAT,
        "ocean": OCEAN_VERSION,
        "routes": routes,
        "worker": manifest.worker,
    }))
    .map_err(|error| Error::Invalid(path.clone(), error.to_string()))?;
    text.push('\n');

    // On disk before the rename, so the new name never points at a file
    // whose contents a crash could still lose.
    let partial = dir.join(format!("{MANIFEST_FILE}.partial"));
    let written = File::create(&partial)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&partial, &path));
    written.map_err(|error| {
        let _ = fs::remove_file(&partial);
        Error::Io(path, error)
    })
}

/// The `routes` field: a list of objects with exactly a `method`, a `path`
/// and an `action`, each a valid [`Route`].
fn routes(field: Option<Value>) -> Result<Vec<Route>, String> {
    let Some(field) = field else {
        return Err("no \"routes\" field".to_owned());
    };
    let Value::Array(entries) = field else {
        return Err("the \"routes\" field is not a list".to_owned());
    };
    entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let Value::Object(mut fields) = entry else {
                return Err(format!("route {index} is not an object"));
            };
            let method = string(&mut fields, "method");
            let path = string(&mut fields, "path");
            let action = string(&mut fields, "action");
            // Named by method and path whenever both read: once sea build
            // writes the table from attributes, the index is not something
            // a person wrote.
            let route = match (&method, &path) {
                (Ok(method), Ok(path)) => format!("route {index} ({method} {path})"),
                _ => format!("route {index}"),
            };
            let in_route = |reason: String| format!("{route}: {reason}");
            let (method, path, action) = (
                method.map_err(in_route)?,
                path.map_err(in_route)?,
                action.map_err(in_route)?,
            );
            if let Some(name) = fields.keys().next() {
                return Err(in_route(format!("unknown field {name:?}")));
            }
            Route::new(&method, &path, &action).map_err(in_route)
        })
        .collect()
}

/// A build id: 1 to 64 letters, digits, `.`, `_` or `-`, so it reads the
/// same in JSON, PHP and a log line.
fn check_build(build: &str) -> Result<(), String> {
    let fits = (1..=64).contains(&build.len())
        && build
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
    if fits {
        Ok(())
    } else {
        Err(format!(
            "the build id \"{build}\" is not 1 to 64 ASCII letters, digits, \".\", \"_\" or \"-\""
        ))
    }
}

/// Takes the string field `name` out of `fields`.
fn string(fields: &mut Map<String, Value>, name: &str) -> Result<String, String> {
    match fields.remove(name) {
        Some(Value::String(value)) => Ok(value),
        Some(_) => Err(format!("the {name:?} field is not a string")),
        None => Err(format!("no {name:?} field")),
    }
}

/// `relative`, a path with `/` between names, joined to `dir`. Refused when
/// it could leave `dir` or means different things on different platforms:
/// empty, absolute, with an empty, `.` or `..` name, or with `\` or `:`.
///
/// The check is on the path as written, which catches a wrong manifest. A
/// symbolic link in the artifact is followed wherever it points: the
/// artifact names generated files and is not a sandbox, since its worker
/// script loads the application from outside it anyway.
fn inside(dir: &Path, relative: &str) -> Result<PathBuf, String> {
    let names: Vec<&str> = relative.split('/').collect();
    let portable = !relative.contains(['\\', ':', '\0'])
        && names
            .iter()
            .all(|name| !name.is_empty() && *name != "." && *name != "..");
    if !portable {
        return Err(format!(
            "the worker \"{relative}\" is not a path inside the artifact with / between names"
        ));
    }
    let mut path = dir.to_path_buf();
    path.extend(names);
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A fresh directory, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "ocean-artifact-unit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("a temporary directory");
            Self(dir)
        }

        /// Writes `text` as the manifest, bypassing [`write`].
        fn manifest(&self, text: &str) {
            fs::write(self.0.join(MANIFEST_FILE), text).expect("manifest written");
        }

        fn file(&self, relative: &str) {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
            fs::write(path, "<?php\n").expect("file written");
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn error(dir: &TempDir) -> String {
        Artifact::load(&dir.0)
            .expect_err("the artifact is refused")
            .to_string()
    }

    /// A manifest without routes.
    fn worker(path: &str) -> Manifest {
        Manifest {
            build: "test".to_owned(),
            worker: path.to_owned(),
            routes: Vec::new(),
        }
    }

    #[test]
    fn writes_then_loads() {
        let dir = TempDir::new();
        dir.file("php/worker.php");
        let manifest = Manifest {
            build: "2026.11-b_1".to_owned(),
            worker: "php/worker.php".to_owned(),
            routes: vec![
                Route::new("GET", "/orders/{id:int}", "App\\Orders\\ShowOrder").expect("valid"),
                Route::new("POST", "/orders", "App\\Orders\\PlaceOrder").expect("valid"),
            ],
        };
        write(&dir.0, &manifest).expect("written");

        // Readable, stable, and nothing left beside it.
        let text = fs::read_to_string(dir.0.join(MANIFEST_FILE)).expect("readable");
        assert_eq!(
            text,
            format!(
                r#"{{
  "build": "2026.11-b_1",
  "format": 1,
  "ocean": "{OCEAN_VERSION}",
  "routes": [
    {{
      "action": "App\\Orders\\ShowOrder",
      "method": "GET",
      "path": "/orders/{{id:int}}"
    }},
    {{
      "action": "App\\Orders\\PlaceOrder",
      "method": "POST",
      "path": "/orders"
    }}
  ],
  "worker": "php/worker.php"
}}
"#
            )
        );
        let names: Vec<_> = fs::read_dir(&dir.0)
            .expect("listable")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");

        let artifact = Artifact::load(&dir.0).expect("loaded");
        assert_eq!(artifact.manifest(), &manifest);
        assert_eq!(artifact.dir(), dir.0);
        assert_eq!(
            artifact.worker_script(),
            dir.0.join("php").join("worker.php")
        );

        // Written again over the old one.
        dir.file("other.php");
        let other = worker("other.php");
        write(&dir.0, &other).expect("rewritten");
        assert_eq!(Artifact::load(&dir.0).expect("loaded").manifest(), &other);
    }

    #[test]
    fn a_missing_artifact_says_how_to_build_one() {
        let dir = TempDir::new();
        assert_eq!(
            error(&dir),
            format!(
                "no artifact in {}: manifest.json not found; build one with sea build",
                dir.0.display()
            )
        );
        let gone = dir.0.join("nonexistent");
        assert!(matches!(Artifact::load(&gone), Err(Error::Missing(path)) if path == gone));
    }

    #[test]
    fn another_format_or_version_is_refused_before_the_fields_are_read() {
        let dir = TempDir::new();
        dir.file("worker.php");

        dir.manifest(r#"{"format": 0, "routes": "an older layout"}"#);
        let at = dir.0.display();
        assert_eq!(
            error(&dir),
            format!(
                "the artifact in {at} has format 0, older than format 1 which this version \
                 of Ocean reads; rebuild it with sea build"
            )
        );
        dir.manifest(r#"{"format": 2}"#);
        assert!(error(&dir).contains(&format!(
            "the artifact in {at} has format 2, newer than format 1"
        )));

        dir.manifest(r#"{"format": 1, "ocean": "0.0.9", "worker": 7}"#);
        assert_eq!(
            error(&dir),
            format!(
                "the artifact in {at} was built by Ocean 0.0.9, this is Ocean \
                 {OCEAN_VERSION}; rebuild it with sea {OCEAN_VERSION}"
            )
        );
    }

    #[test]
    fn a_malformed_manifest_names_what_is_wrong() {
        let dir = TempDir::new();
        dir.file("worker.php");
        let versions = format!(r#""format": 1, "ocean": "{OCEAN_VERSION}""#);
        let current = format!(r#"{versions}, "build": "b1""#);
        for (text, reason) in [
            ("{\"format\": 1,".to_owned(), "EOF while parsing"),
            ("[1]".to_owned(), "not a JSON object"),
            ("{}".to_owned(), "no \"format\" field"),
            (
                r#"{"format": "1"}"#.to_owned(),
                "the \"format\" field is not a whole number",
            ),
            (
                r#"{"format": 1.0}"#.to_owned(),
                "the \"format\" field is not a whole number",
            ),
            (r#"{"format": 1}"#.to_owned(), "no \"ocean\" field"),
            (
                r#"{"format": 1, "ocean": 5}"#.to_owned(),
                "the \"ocean\" field is not a string",
            ),
            (format!("{{{versions}}}"), "no \"build\" field"),
            (
                format!(r#"{{{versions}, "build": 1}}"#),
                "the \"build\" field is not a string",
            ),
            (
                format!(r#"{{{versions}, "build": "a b", "worker": "worker.php", "routes": []}}"#),
                "the build id \"a b\" is not 1 to 64 ASCII letters, digits",
            ),
            (
                format!(r#"{{{versions}, "build": "", "worker": "worker.php", "routes": []}}"#),
                "the build id \"\" is not",
            ),
            (
                format!(
                    r#"{{{versions}, "build": "{}", "worker": "worker.php", "routes": []}}"#,
                    "x".repeat(65)
                ),
                "is not 1 to 64",
            ),
            (format!("{{{current}}}"), "no \"worker\" field"),
            (
                format!(r#"{{{current}, "worker": true}}"#),
                "the \"worker\" field is not a string",
            ),
            (
                format!(r#"{{{current}, "worker": "worker.php"}}"#),
                "no \"routes\" field",
            ),
            (
                format!(r#"{{{current}, "worker": "worker.php", "routes": {{}}}}"#),
                "the \"routes\" field is not a list",
            ),
            (
                format!(r#"{{{current}, "worker": "worker.php", "routes": [[]]}}"#),
                "route 0 is not an object",
            ),
            (
                format!(
                    r#"{{{current}, "worker": "worker.php", "routes": [{{"method": "GET"}}]}}"#
                ),
                "route 0: no \"path\" field",
            ),
            (
                format!(
                    r#"{{{current}, "worker": "worker.php", "routes": [{{"method": "GET", "path": "/", "action": "A", "name": "home"}}]}}"#
                ),
                "route 0 (GET /): unknown field \"name\"",
            ),
            (
                format!(
                    r#"{{{current}, "worker": "worker.php", "routes": [{{"method": "GET", "path": "/", "action": "A"}}, {{"method": "GET", "path": "x", "action": "A"}}]}}"#
                ),
                "route 1 (GET x): the path \"x\" does not start with /",
            ),
            (
                format!(
                    r#"{{{current}, "worker": "worker.php", "routes": [{{"method": "GET", "path": "/{{a}}", "action": "A"}}, {{"method": "GET", "path": "/{{b}}", "action": "B"}}]}}"#
                ),
                "route 1 (GET /{b}) answers the same requests as route 0 (GET /{a})",
            ),
            (
                format!(r#"{{{current}, "worker": "worker.php", "routes": [], "extra": 1}}"#),
                "unknown field \"extra\"",
            ),
        ] {
            dir.manifest(&text);
            let message = error(&dir);
            let prefix = format!(
                "invalid artifact manifest {}: ",
                dir.0.join(MANIFEST_FILE).display()
            );
            assert!(message.starts_with(&prefix), "{text}: {message}");
            assert!(message.contains(reason), "{text}: {message}");
        }
    }

    #[test]
    fn the_worker_stays_inside_the_artifact() {
        let dir = TempDir::new();
        dir.file("worker.php");
        for worker in [
            "",
            "/worker.php",
            "../worker.php",
            "php/../worker.php",
            "./worker.php",
            "php//worker.php",
            "php/",
            "php\\worker.php",
            "C:worker.php",
            "worker.php\0",
        ] {
            let written = write(&dir.0, &self::worker(worker))
                .expect_err(worker)
                .to_string();
            assert!(
                written.contains("is not a path inside the artifact"),
                "{written}"
            );

            dir.manifest(
                &json!({ "format": 1, "ocean": OCEAN_VERSION, "build": "b1", "worker": worker, "routes": [] })
                    .to_string(),
            );
            let loaded = error(&dir);
            assert!(
                loaded.contains("is not a path inside the artifact"),
                "{loaded}"
            );
        }
    }

    #[test]
    fn the_worker_script_must_exist() {
        let dir = TempDir::new();
        fs::create_dir(dir.0.join("php")).expect("a directory");
        for worker in ["worker.php", "php"] {
            write(&dir.0, &self::worker(worker)).expect("written");
            assert_eq!(
                error(&dir),
                format!(
                    "the worker script {} is missing or not a file",
                    dir.0.join(worker).display()
                )
            );
        }
    }

    /// The path check is on the path as written; a link is followed (see
    /// `inside`).
    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_in_the_artifact_is_followed() {
        let dir = TempDir::new();
        let outside = TempDir::new();
        outside.file("app.php");
        std::os::unix::fs::symlink(outside.0.join("app.php"), dir.0.join("worker.php"))
            .expect("a link");
        let manifest = worker("worker.php");
        write(&dir.0, &manifest).expect("written");
        assert_eq!(
            Artifact::load(&dir.0).expect("loaded").manifest(),
            &manifest
        );
    }

    #[test]
    fn two_routes_for_the_same_requests_are_not_written() {
        let dir = TempDir::new();
        let route = |path| Route::new("GET", path, "A").expect("valid");
        let manifest = Manifest {
            routes: vec![route("/{a:int}"), route("/{b:int}")],
            ..worker("worker.php")
        };
        let error = write(&dir.0, &manifest).expect_err("refused").to_string();
        assert!(error.contains("answers the same requests"), "{error}");
        assert!(!dir.0.join(MANIFEST_FILE).exists());
    }
}
