//! The adapter: the only module that names Mago (ADR-0008). It configures
//! Mago for PHP 8.5, loads a project through Mago's orchestrator, runs the
//! analyzer (with Ocean's rules, [`rules`]) or the linter on a thread pool
//! of its own, and turns Mago's issues into [`Diagnostic`]s.
//!
//! This is the setup ADR-0008 records as reporting exactly what the `mago`
//! CLI reports, issue for issue, on the fixture corpus and on 7,685 files
//! of Laravel and Symfony.

use std::borrow::Cow;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use mago_analyzer::code::IssueCode;
use mago_analyzer::plugin::create_registry_with_plugins;
use mago_database::DatabaseReader;
use mago_linter::rule::AnyRule;
use mago_orchestrator::service::analysis::AnalysisService;
use mago_orchestrator::service::lint::LintMode;
use mago_orchestrator::{Orchestrator, OrchestratorConfiguration};
use mago_php_version::PHPVersion;
use mago_prelude::Prelude;
use mago_reporting::{AnnotationKind, Issue, Level};
use mago_span::Span;

use crate::{CheckError, Diagnostic, Label, Project, Range, Severity, Tool};

mod rules;

/// The prelude `build.rs` built.
static PRELUDE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/prelude.bin"));

/// Stack size of the analysis threads, the `mago` CLI's: the analysis
/// recurses deeply.
const THREAD_STACK: usize = 12 * 1024 * 1024;

/// Checks PHP projects. Mago parallelizes with rayon; each analyzer owns
/// the pool its checks run on, so nothing global is configured and two
/// analyzers do not share threads.
#[derive(Debug)]
pub struct Analyzer {
    pool: rayon::ThreadPool,
}

impl Analyzer {
    /// An analyzer with `threads` threads, one per CPU when `None`.
    ///
    /// # Errors
    ///
    /// [`CheckError::Threads`] when the threads cannot be started.
    pub fn new(threads: Option<NonZeroUsize>) -> Result<Self, CheckError> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.map_or(0, NonZeroUsize::get))
            .stack_size(THREAD_STACK)
            .thread_name(|index| format!("ocean-analyzer-{index}"))
            .build()
            .map_err(|error| CheckError::Threads(error.to_string()))?;
        Ok(Self { pool })
    }

    /// Checks `project`, whose paths are relative to `workspace`, with
    /// `tool`. [`Tool::Analyze`] also runs Ocean's rules ([`crate::Lint`]).
    /// The diagnostics come sorted by file, line and code.
    ///
    /// # Errors
    ///
    /// [`CheckError`] when the check cannot run; issues in the code are
    /// diagnostics, not errors.
    pub fn check(
        &self,
        workspace: &Path,
        project: &Project,
        tool: Tool,
    ) -> Result<Vec<Diagnostic>, CheckError> {
        self.pool.install(|| check(workspace, project, tool))
    }
}

/// [`Analyzer::check`], on the current rayon pool.
fn check(workspace: &Path, project: &Project, tool: Tool) -> Result<Vec<Diagnostic>, CheckError> {
    let orchestrator = Orchestrator::new(configuration(project));
    let (database, issues) = match tool {
        Tool::Analyze => {
            // Decoding the prelude and reading the project's files are
            // independent; overlapping them hides most of the decoding
            // time, as the `mago` CLI does.
            let (prelude, database) = std::thread::scope(|scope| {
                let prelude = scope.spawn(|| Prelude::decode(PRELUDE));
                let database = orchestrator.load_database(workspace, true, None, None);
                (prelude.join(), database)
            });
            let Prelude {
                database: prelude,
                metadata,
                symbol_references,
            } = prelude
                .map_err(|_| CheckError::Prelude("decoding panicked".to_owned()))?
                .map_err(|error| CheckError::Prelude(error.to_string()))?;
            let mut database = database.map_err(|error| CheckError::Load(error.to_string()))?;
            database.merge_base(prelude);
            let config = &orchestrator.config;
            // Mago's default plugins, as its orchestrator would create
            // them, and Ocean's rules, which report into `findings`.
            let mut registry = create_registry_with_plugins(
                &config.analyzer_plugins,
                config.disable_default_analyzer_plugins,
            );
            let findings = rules::Findings::default();
            rules::register(&mut registry, &findings);
            let mut issues: Vec<Issue> = AnalysisService::new(
                database.read_only(),
                metadata,
                symbol_references,
                config.analyzer_settings.clone(),
                config.parser_settings,
                config.use_progress_bars,
                Arc::new(registry),
            )
            .run_issues()
            .map_err(|error| CheckError::Run(error.to_string()))?
            .into_iter()
            .collect();
            // Mago's `#[\NoDiscard]` report goes where `unused-result`
            // speaks for the statement, whether that finding is then
            // allowed or not.
            let ocean = findings.take();
            issues.retain(|issue| !rules::repeats(issue, &ocean));
            issues.extend(rules::resolve(ocean, &database.read_only()));
            (database, issues)
        }
        Tool::Lint => {
            let database = orchestrator
                .load_database(workspace, false, None, None)
                .map_err(|error| CheckError::Load(error.to_string()))?;
            let issues: Vec<Issue> = orchestrator
                .get_lint_service(database.read_only())
                .lint(LintMode::Full, None)
                .map_err(|error| CheckError::Run(error.to_string()))?
                .into_iter()
                .collect();
            (database, issues)
        }
    };
    let files = database.read_only();
    let mut diagnostics: Vec<Diagnostic> = issues
        .into_iter()
        .map(|issue| diagnostic(&files, tool, issue))
        .collect();
    diagnostics.sort_by(|a, b| {
        (&a.file, a.range, &a.code, &a.message).cmp(&(&b.file, b.range, &b.code, &b.message))
    });
    Ok(diagnostics)
}

/// Every code Mago's analyzer and linter can report, as this Mago version
/// has them; the linter's rules count whether enabled or not.
pub fn codes() -> Vec<&'static str> {
    let settings = mago_linter::settings::Settings {
        php_version: PHPVersion::PHP85,
        ..mago_linter::settings::Settings::default()
    };
    IssueCode::all()
        .iter()
        .map(IssueCode::as_str)
        .chain(
            AnyRule::get_all_for(&settings, None, true)
                .iter()
                .map(|(rule, _)| rule.code()),
        )
        .collect()
}

/// Mago's settings for PHP 8.5, as ADR-0008 settled them: the analyzer
/// with its defaults; the linter without the rules about file layout (file
/// name, one class per file) and named literal arguments, and with
/// camelCase function names. Lint levels from `ocean.toml` replace this
/// choice with `sea check`.
#[expect(
    clippy::default_trait_access,
    reason = "glob, parser, guard and formatter settings stay at their defaults; naming their types would add four direct dependencies"
)]
fn configuration(project: &Project) -> OrchestratorConfiguration<'static> {
    let php_version = PHPVersion::PHP85;
    let mut linter_settings = mago_linter::settings::Settings {
        php_version,
        ..Default::default()
    };
    let rules = &mut linter_settings.rules;
    rules.file_name.enabled = false;
    rules.single_class_per_file.enabled = false;
    rules.literal_named_argument.enabled = false;
    rules.function_name.config.camel = true;

    OrchestratorConfiguration {
        php_version,
        paths: project.paths.clone(),
        includes: project.includes.clone(),
        patches: Vec::new(),
        excludes: Vec::new(),
        extensions: vec!["php"],
        glob: Default::default(),
        parser_settings: Default::default(),
        analyzer_settings: mago_analyzer::settings::Settings::new(php_version),
        linter_settings,
        guard_settings: Default::default(),
        formatter_settings: Default::default(),
        disable_default_analyzer_plugins: false,
        analyzer_plugins: Vec::new(),
        use_progress_bars: false,
        use_colors: false,
    }
}

/// `issue` with its labels, the primary one first, located by file name,
/// lines and columns. The diagnostic's own place is its primary label's
/// (or its first label's, when none is primary).
fn diagnostic(files: &impl DatabaseReader, tool: Tool, issue: Issue) -> Diagnostic {
    let mut annotations = issue.annotations;
    annotations.sort_by_key(|annotation| annotation.kind != AnnotationKind::Primary);
    let labels: Vec<Label> = annotations
        .into_iter()
        .filter_map(|annotation| {
            let (file, range) = locate(files, annotation.span)?;
            Some(Label {
                primary: annotation.kind == AnnotationKind::Primary,
                file,
                range,
                message: annotation.message.map(Cow::into_owned),
            })
        })
        .collect();
    let (file, range) = labels
        .first()
        .map(|label| (label.file.clone(), label.range))
        .unwrap_or_default();
    Diagnostic {
        tool,
        severity: match issue.level {
            Level::Note => Severity::Note,
            Level::Help => Severity::Help,
            Level::Warning => Severity::Warning,
            Level::Error => Severity::Error,
        },
        code: issue.code,
        message: issue.message.into_owned(),
        file,
        range,
        labels,
        help: issue.help.map(Cow::into_owned),
        notes: issue.notes.into_iter().map(Cow::into_owned).collect(),
    }
}

/// The file name (with `/`) and the range of `span`.
fn locate(files: &impl DatabaseReader, span: Span) -> Option<(String, Range)> {
    let file = files.get(&span.file_id).ok()?;
    let position = |offset: u32| {
        let line = file.line_number(offset);
        let start = file.get_line_start_offset(line).unwrap_or(offset) as usize;
        let before = file
            .contents
            .get(start..offset as usize)
            .unwrap_or_default();
        // Characters, not bytes: count every byte that starts one.
        let characters = before.iter().filter(|&&byte| byte & 0xC0 != 0x80).count();
        (
            line + 1,
            u32::try_from(characters)
                .unwrap_or(u32::MAX)
                .saturating_add(1),
        )
    };
    let (line, column) = position(span.start.offset);
    let (end_line, end_column) = position(span.end.offset);
    Some((
        String::from_utf8_lossy(&file.name).replace('\\', "/"),
        Range {
            line,
            column,
            end_line,
            end_column,
        },
    ))
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use mago_database::ReadDatabase;
    use mago_database::file::File;
    use mago_span::{Position, Span};

    use super::locate;
    use crate::Range;

    #[test]
    fn columns_count_characters_and_ranges_end_after_the_span() {
        let file = File::ephemeral(
            Cow::Borrowed(b"app\\a.php"),
            Cow::Borrowed("<?php\n$é = 'ü'; f();\n".as_bytes()),
        );
        let id = file.id;
        let database = ReadDatabase::single(file);
        // `f()` starts after `$é = 'ü'; `: 10 characters, 12 bytes.
        let start = u32::try_from("<?php\n$é = 'ü'; ".len()).expect("small");
        let span = Span::new(id, Position::new(start), Position::new(start + 3));

        assert_eq!(
            locate(&database, span),
            Some((
                "app/a.php".to_owned(),
                Range {
                    line: 2,
                    column: 11,
                    end_line: 2,
                    end_column: 14
                }
            ))
        );
    }
}
