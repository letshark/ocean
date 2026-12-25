//! The compiler of `sea build` (plan step 14): from the application model
//! the analysis read ([`ocean_analyzer::model`]) to the artifact's route
//! table and generated PHP, `Container.php`, `Routes.php` and
//! `worker.php`, in the namespace `OceanBuild`.
//!
//! It reads the model only: whatever cannot be compiled exactly is a
//! [`Problem`], placed in the application's source, and nothing is
//! generated. The model is sound only when the analysis reports no error,
//! so the build compiles only then (gate 1).
//!
//! What it generates is plain PHP that `sea check` can type: no
//! reflection, no lookup by name, every argument passed by name. It
//! passes the check, but for Mago's size rules ([`SIZE_RULES`]).

pub mod command;
mod graph;
mod php;
mod routes;
#[cfg(test)]
mod tests;
mod version;

use ocean_analyzer::model::{Class, Place};
use ocean_analyzer::{Diagnostic, Tool};
use ocean_artifact::Route;

/// The namespace of the generated classes, one for every application.
pub const NAMESPACE: &str = "OceanBuild";

/// Mago's size rules, which the check of the generated PHP passes over.
/// The generated classes grow with the application, a member for each
/// service and an arm for each Action, and the check is there to find
/// what the compiler wrote wrong, not how much. Fixed by Ocean, not by
/// `ocean.toml`. Sorted.
pub const SIZE_RULES: [&str; 8] = [
    "cyclomatic-complexity",
    "excessive-nesting",
    "excessive-parameter-list",
    "halstead",
    "kan-defect",
    "too-many-enum-cases",
    "too-many-methods",
    "too-many-properties",
];

/// Whether `diagnostic`, reported on the generated PHP, is one of
/// [`SIZE_RULES`]: every other report on it fails the build.
pub fn is_size_report(diagnostic: &Diagnostic) -> bool {
    diagnostic.tool == Tool::Lint
        && diagnostic
            .code
            .as_deref()
            .is_some_and(|code| SIZE_RULES.contains(&code))
}

/// The codes of the compiler's [`Problem`]s. Each is always an error, so
/// `ocean.toml` refuses a level for one. Sorted.
pub const CODES: [&str; 15] = [
    "dependency-cycle",
    "duplicate-binding",
    "duplicate-route",
    "invalid-binding",
    "invalid-env",
    "invalid-route",
    "no-route",
    "reserved-namespace",
    "route-action",
    "route-argument",
    "route-parameter",
    "shared-state",
    "unbound-interface",
    "unbuildable-class",
    "unbuildable-parameter",
];

/// The Request class an Action or a service may ask for.
const REQUEST: &str = "Ocean\\Http\\Request";

/// The Response class every Action returns.
const RESPONSE: &str = "Ocean\\Http\\Response";

/// What the compiler needs besides the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The build id, written into `Routes.php`.
    pub build: String,
    /// The Composer autoloader, relative to the artifact directory, with
    /// `/` between names.
    pub autoload: String,
}

/// What a build writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The manifest's route table; a route's id is its index.
    pub routes: Vec<Route>,
    /// Each generated file: its name in the artifact directory and its
    /// contents.
    pub files: Vec<(&'static str, String)>,
}

/// Why the application cannot be compiled, where its source says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Such as `unbound-interface`.
    pub code: &'static str,
    pub message: String,
    pub place: Place,
    /// Other places the problem involves, each with what it is there.
    pub related: Vec<(Place, String)>,
    pub help: Option<String>,
}

impl Problem {
    fn new(code: &'static str, place: &Place, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            place: place.clone(),
            related: Vec::new(),
            help: None,
        }
    }

    fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    fn related(mut self, place: &Place, what: impl Into<String>) -> Self {
        self.related.push((place.clone(), what.into()));
        self
    }
}

/// Compiles the application whose classes are `classes`.
///
/// # Errors
///
/// Every [`Problem`] found, sorted by place; nothing is generated then.
pub fn compile(classes: &[Class], options: &Options) -> Result<Output, Vec<Problem>> {
    let mut problems = Vec::new();
    for class in classes.iter().filter(|class| in_namespace(&class.name)) {
        problems.push(
            Problem::new(
                "reserved-namespace",
                &class.place,
                format!(
                    "`{}` is in the namespace {NAMESPACE}, where sea build writes its own classes.",
                    class.name
                ),
            )
            .help("Move it to the application's own namespace."),
        );
    }
    let table = routes::table(classes, &mut problems);
    let graph = graph::Graph::resolve(classes, &table, &mut problems);
    if !problems.is_empty() {
        problems.sort_by(|a, b| (&a.place, a.code).cmp(&(&b.place, b.code)));
        problems.dedup();
        return Err(problems);
    }
    let names = php::Names::new(&graph);
    Ok(Output {
        routes: table.iter().map(|entry| entry.route.clone()).collect(),
        files: vec![
            ("Container.php", php::container(&graph, &names)),
            (
                "Routes.php",
                php::routes(&table, &graph, &names, &options.build),
            ),
            ("worker.php", php::worker(&graph, &options.autoload)),
        ],
    })
}

/// Whether the class `name` is in [`NAMESPACE`] or below it, compared
/// without ASCII case, as PHP compares names.
fn in_namespace(name: &str) -> bool {
    name.split_once('\\')
        .is_some_and(|(first, _)| first.eq_ignore_ascii_case(NAMESPACE))
}

/// `App\Orders\Show` as `Show`.
fn short(name: &str) -> &str {
    name.rsplit('\\').next().unwrap_or(name)
}
