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
use mago_database::file::{File, FileType};
use mago_linter::rule::AnyRule;
use mago_orchestrator::service::analysis::AnalysisService;
use mago_orchestrator::service::lint::LintMode;
use mago_orchestrator::{Orchestrator, OrchestratorConfiguration};
use mago_php_version::PHPVersion;
use mago_prelude::Prelude;
use mago_reporting::{AnnotationKind, Issue, Level};
use mago_span::Span;

use crate::{Analysis, CheckError, Diagnostic, Label, Project, Range, Severity, Tool};

mod model;
mod pragmas;
mod rules;

/// The prelude `build.rs` built.
static PRELUDE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/prelude.bin"));

/// The `ocean` extension's declarations (ADR-0021), as this version of
/// Ocean ships them in its package, and the name they go by in the
/// analysis.
static STUBS: &[u8] = include_bytes!("../../../../stubs/ocean.php");
const STUBS_NAME: &str = "<sea>/stubs/ocean.php";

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
        self.pool
            .install(|| check(workspace, project, tool))
            .map(|analysis| analysis.diagnostics)
    }

    /// Analyzes `project`, as [`Self::check`] with [`Tool::Analyze`], and
    /// reads the model of its classes ([`crate::model`]) in the same pass.
    ///
    /// # Errors
    ///
    /// [`CheckError`] when the analysis cannot run.
    pub fn analyze(&self, workspace: &Path, project: &Project) -> Result<Analysis, CheckError> {
        self.pool
            .install(|| check(workspace, project, Tool::Analyze))
    }
}

/// [`Analyzer::check`], on the current rayon pool; [`Tool::Lint`] reads no
/// model.
fn check(workspace: &Path, project: &Project, tool: Tool) -> Result<Analysis, CheckError> {
    if project.paths.is_empty() {
        return Err(CheckError::Nothing);
    }
    let orchestrator = Orchestrator::new(configuration(project));
    let collector = model::Collector::default();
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
            let pragmas = pragmas::neutralize(&mut database);
            database.merge_base(prelude);
            // Read for declarations as vendor/ is, in every analysis: the
            // framework calls the extension, with or without a vendor/,
            // and sea's copy is the one its version runs with.
            database.add(File::new(
                Cow::Borrowed(STUBS_NAME.as_bytes()),
                FileType::Vendored,
                None,
                Cow::Borrowed(STUBS),
            ));
            let config = &orchestrator.config;
            // Mago's default plugins, as its orchestrator would create
            // them, and Ocean's rules, which report into `findings`.
            let mut registry = create_registry_with_plugins(
                &config.analyzer_plugins,
                config.disable_default_analyzer_plugins,
            );
            let findings = rules::Findings::default();
            rules::register(&mut registry, &findings);
            collector.register(&mut registry);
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
            issues.extend(pragmas);
            issues.extend(collector.misplaced());
            (database, issues)
        }
        Tool::Lint => {
            let mut database = orchestrator
                .load_database(workspace, false, None, None)
                .map_err(|error| CheckError::Load(error.to_string()))?;
            // Neutralized for the linter too; the analysis reports them.
            pragmas::neutralize(&mut database);
            let issues: Vec<Issue> = orchestrator
                .get_lint_service(database.read_only())
                .lint(LintMode::Full, None)
                .map_err(|error| CheckError::Run(error.to_string()))?
                .into_iter()
                .collect();
            (database, issues)
        }
    };
    if database.files_with_type(FileType::Host).next().is_none() {
        return Err(CheckError::Nothing);
    }
    let files = database.read_only();
    let mut diagnostics: Vec<Diagnostic> = issues
        .into_iter()
        .map(|issue| diagnostic(&files, workspace, tool, issue))
        .collect();
    diagnostics.sort_by(|a, b| {
        (&a.file, a.range, &a.code, &a.message).cmp(&(&b.file, b.range, &b.code, &b.message))
    });
    Ok(Analysis {
        diagnostics,
        classes: collector.finish(&files, workspace),
    })
}

/// Mago's linter rules Ocean switches off (ADR-0008): file layout (the file
/// name, one class per file) and named literal arguments. The one list:
/// the linter is configured from it, and `ocean.toml` refuses a level for
/// these codes, which would do nothing.
pub const OFF: [&str; 3] = [
    "file-name",
    "single-class-per-file",
    "literal-named-argument",
];

/// The codes of a file the parser cannot read: `syntax` (the lexer's) and
/// `parse`. The analysis and the linter parse each file alike, so both
/// report them.
const PARSE_CODES: [&str; 2] = ["syntax", "parse"];

/// The code of Mago's semantic check (a `final abstract` class, a
/// duplicate parameter), which the analysis and the linter both run.
const SEMANTICS: &str = "semantics";

/// The codes both tools report alike, by kind: the parser's, the semantic
/// check's.
const SHARED_CODES: [&[&str]; 2] = [&PARSE_CODES, &[SEMANTICS]];

/// Codes that are always errors, whatever `ocean.toml` says, so a level
/// for one is refused (ADR-0002): the parser's ([`PARSE_CODES`]) and the
/// semantic check's ([`SEMANTICS`]), which are no rule's;
/// `no-missing-format-argument`, a linter rule at Mago's error level whose
/// report is a call that throws `ArgumentCountError`, as the analysis's
/// `too-few-arguments` is; and Ocean's own errors.
pub const ALWAYS_ERRORS: [&str; 7] = [
    PARSE_CODES[0],
    PARSE_CODES[1],
    SEMANTICS,
    "no-missing-format-argument",
    rules::INVALID_ALLOW,
    pragmas::COMMENT_PRAGMA,
    model::MISPLACED_ATTRIBUTE,
];

/// `diagnostics` of both tools on one project, without the linter's
/// reports of a kind of [`SHARED_CODES`] in a file the analysis reports
/// that kind in: the same parser's or semantic check's errors, which would
/// be reported twice.
#[must_use]
pub fn without_repeated_errors(diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    let kind = |diagnostic: &Diagnostic| {
        let code = diagnostic.code.as_deref()?;
        SHARED_CODES.iter().position(|codes| codes.contains(&code))
    };
    let analyzed: std::collections::BTreeSet<(usize, &str)> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.tool == Tool::Analyze)
        .filter_map(|diagnostic| Some((kind(diagnostic)?, diagnostic.file.as_str())))
        .collect();
    let repeated: Vec<bool> = diagnostics
        .iter()
        .map(|diagnostic| {
            diagnostic.tool == Tool::Lint
                && kind(diagnostic)
                    .is_some_and(|kind| analyzed.contains(&(kind, diagnostic.file.as_str())))
        })
        .collect();
    diagnostics
        .into_iter()
        .zip(repeated)
        .filter_map(|(diagnostic, repeated)| (!repeated).then_some(diagnostic))
        .collect()
}

/// The codes of this Mago version, as `ocean.toml` meets them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Codes {
    /// What the analyzer and the linter, as Ocean runs them, can report.
    pub reported: Vec<&'static str>,
    /// The linter's rules Ocean runs, among [`Self::reported`]: not what
    /// the linter reports of a file it cannot parse.
    pub rules: Vec<&'static str>,
    /// Linter rules that do not run in Ocean: [`OFF`], and the rules Mago
    /// itself leaves off by default or for lack of an integration.
    pub not_run: Vec<&'static str>,
}

/// The analyzer's codes and the linter's rules, as Ocean runs them.
pub fn codes() -> Codes {
    let settings = linter_settings();
    let run: Vec<&'static str> = AnyRule::get_all_for(&settings, None, false)
        .iter()
        .map(|(rule, _)| rule.code())
        .collect();
    let not_run = AnyRule::get_all_for(&settings, None, true)
        .iter()
        .map(|(rule, _)| rule.code())
        .filter(|code| !run.contains(code))
        .collect();
    Codes {
        reported: IssueCode::all()
            .iter()
            .map(IssueCode::as_str)
            .chain(run.iter().copied())
            .collect(),
        rules: run,
        not_run,
    }
}

/// Switches off the linter rule `code`; false for a code not listed here.
fn switch_off(rules: &mut mago_linter::settings::RulesSettings, code: &str) -> bool {
    match code {
        "file-name" => rules.file_name.enabled = false,
        "single-class-per-file" => rules.single_class_per_file.enabled = false,
        "literal-named-argument" => rules.literal_named_argument.enabled = false,
        _ => return false,
    }
    true
}

/// The linter's settings for PHP 8.5: Mago's defaults, without [`OFF`],
/// and with camelCase function names.
fn linter_settings() -> mago_linter::settings::Settings {
    let mut settings = mago_linter::settings::Settings {
        php_version: PHPVersion::PHP85,
        ..mago_linter::settings::Settings::default()
    };
    for code in OFF {
        switch_off(&mut settings.rules, code);
    }
    settings.rules.function_name.config.camel = true;
    settings
}

/// Mago's settings for PHP 8.5, as ADR-0008 settled them: the analyzer
/// with its defaults, the linter as [`linter_settings`] has it.
#[expect(
    clippy::default_trait_access,
    reason = "glob, parser, guard and formatter settings stay at their defaults; naming their types would add four direct dependencies"
)]
fn configuration(project: &Project) -> OrchestratorConfiguration<'static> {
    let php_version = PHPVersion::PHP85;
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
        linter_settings: linter_settings(),
        guard_settings: Default::default(),
        formatter_settings: Default::default(),
        disable_default_analyzer_plugins: false,
        analyzer_plugins: Vec::new(),
        use_progress_bars: false,
        use_colors: false,
    }
}

/// `issue` with its labels, the primary one first, located by file name
/// (relative to `workspace`), lines and columns. The diagnostic's own place
/// is its primary label's (or its first label's, when none is primary).
fn diagnostic(
    files: &impl DatabaseReader,
    workspace: &Path,
    tool: Tool,
    issue: Issue,
) -> Diagnostic {
    let mut annotations = issue.annotations;
    annotations.sort_by_key(|annotation| annotation.kind != AnnotationKind::Primary);
    let labels: Vec<Label> = annotations
        .into_iter()
        .filter_map(|annotation| {
            let (file, range) = locate(files, annotation.span)?;
            let file = relative(&file, workspace);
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

/// Whether `text` is one string literal without interpolation, `'a'` or
/// `"a"`: not `'a' . 'b'`, which starts and ends with a quote too, nor
/// `"$a"`. Attribute arguments the build or `#[Allow]` reads must be one.
fn is_string_literal(text: &[u8]) -> bool {
    let Some((&quote, rest)) = text.split_first() else {
        return false;
    };
    if quote != b'\'' && quote != b'"' {
        return false;
    }
    let mut bytes = rest.iter();
    while let Some(&byte) = bytes.next() {
        if byte == b'\\' {
            bytes.next();
        } else if byte == quote {
            return bytes.next().is_none();
        } else if byte == b'$' && quote == b'"' {
            return false;
        }
    }
    false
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

/// `name` relative to `workspace`. Mago names a file inside the workspace
/// relative to it, and one outside (an `--include` such as `../src`)
/// absolute; this writes the second relative too (`../src/A.php`), so
/// every path of a report has one form. When no relative path can be
/// written (another drive), `name` stays as it is.
fn relative(name: &str, workspace: &Path) -> String {
    /// `path`'s components with `.` dropped and `..` applied.
    fn normal(path: &Path) -> Vec<std::path::Component<'_>> {
        let mut parts = Vec::new();
        for component in path.components() {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
        parts
    }
    let path = Path::new(name);
    if !path.is_absolute() {
        return name.to_owned();
    }
    let Ok(base) = std::path::absolute(workspace) else {
        return name.to_owned();
    };
    let (base, path) = (normal(&base), normal(path));
    let common = base.iter().zip(&path).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return name.to_owned();
    }
    let mut parts: Vec<String> = vec!["..".to_owned(); base.len() - common];
    parts.extend(
        path[common..]
            .iter()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use mago_database::ReadDatabase;
    use mago_database::file::File;
    use mago_span::{Position, Span};

    use super::{
        ALWAYS_ERRORS, AnyRule, OFF, codes, is_string_literal, linter_settings, locate, relative,
        switch_off, without_repeated_errors,
    };
    use crate::{Analyzer, CheckError, Diagnostic, Project, Range, Severity, Tool};

    #[test]
    fn the_codes_that_are_always_errors_are_mago_s_and_ocean_s() {
        let codes = codes();
        // A linter rule Ocean runs.
        assert!(codes.rules.contains(&"no-missing-format-argument"));
        // No rule's, nor the analyzer's: not reported as codes to set.
        for code in ["syntax", "parse", "semantics"] {
            assert!(!codes.reported.contains(&code), "{code}");
            assert!(!codes.not_run.contains(&code), "{code}");
        }
        // Ocean's own, which no Mago code is.
        for code in &ALWAYS_ERRORS[4..] {
            assert!(!codes.reported.contains(code), "{code}");
        }
    }

    #[test]
    fn the_linter_s_shared_errors_go_where_the_analysis_reports_them() {
        let report = |tool: Tool, code: &str, file: &str| Diagnostic {
            tool,
            severity: Severity::Error,
            code: Some(code.to_owned()),
            message: String::new(),
            file: file.to_owned(),
            range: Range::default(),
            labels: Vec::new(),
            help: None,
            notes: Vec::new(),
        };
        let kept = without_repeated_errors(vec![
            report(Tool::Analyze, "parse", "src/A.php"),
            report(Tool::Lint, "parse", "src/A.php"),
            report(Tool::Lint, "syntax", "src/A.php"),
            report(Tool::Lint, "semantics", "src/A.php"),
            report(Tool::Lint, "no-eval", "src/A.php"),
            report(Tool::Analyze, "syntax", "src/B.php"),
            report(Tool::Lint, "parse", "src/B.php"),
            report(Tool::Lint, "parse", "src/C.php"),
            report(Tool::Analyze, "semantics", "src/D.php"),
            report(Tool::Lint, "semantics", "src/D.php"),
            report(Tool::Lint, "semantics", "src/D.php"),
            report(Tool::Lint, "parse", "src/D.php"),
        ]);
        let kept: Vec<(Tool, &str, &str)> = kept
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic.tool,
                    diagnostic.code.as_deref().unwrap_or_default(),
                    diagnostic.file.as_str(),
                )
            })
            .collect();
        assert_eq!(
            kept,
            [
                (Tool::Analyze, "parse", "src/A.php"),
                // Another kind than the analysis reports in A: it stays.
                (Tool::Lint, "semantics", "src/A.php"),
                (Tool::Lint, "no-eval", "src/A.php"),
                (Tool::Analyze, "syntax", "src/B.php"),
                // The analysis reports nothing of C: the linter's stays.
                (Tool::Lint, "parse", "src/C.php"),
                (Tool::Analyze, "semantics", "src/D.php"),
                (Tool::Lint, "parse", "src/D.php"),
            ]
        );
    }

    #[test]
    fn every_rule_ocean_switches_off_does_not_run() {
        let mut rules = mago_linter::settings::Settings::default().rules;
        for code in OFF {
            assert!(switch_off(&mut rules, code), "{code} has no switch");
        }
        let codes = codes();
        for code in OFF {
            assert!(codes.not_run.contains(&code), "{code} runs");
            assert!(!codes.reported.contains(&code), "{code} is reported");
        }
        // The settings switch nothing else off.
        let all = AnyRule::get_all_for(&linter_settings(), None, true).len();
        let run = AnyRule::get_all_for(&linter_settings(), None, false).len();
        assert_eq!(all - run, codes.not_run.len());
    }

    #[test]
    fn a_string_literal_is_one_quoted_string() {
        for literal in ["'a'", "\"a\"", "''", "'it\\'s'", "\"\\$a\"", "'$a'"] {
            assert!(is_string_literal(literal.as_bytes()), "{literal}");
        }
        for other in [
            "'a' . 'b'",
            "\"a\" . \"b\"",
            "\"$a\"",
            "\"{$a}\"",
            "'a",
            "'",
            "a",
            "PATH",
            "'a'b",
            "",
        ] {
            assert!(!is_string_literal(other.as_bytes()), "{other}");
        }
    }

    #[test]
    fn a_project_with_no_php_file_to_check_is_refused() {
        let workspace =
            std::env::temp_dir().join(format!("ocean-analyzer-nothing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&workspace);
        std::fs::create_dir_all(workspace.join("src")).expect("a directory");
        std::fs::write(workspace.join("src/notes.txt"), "not PHP").expect("a file");
        std::fs::create_dir_all(workspace.join("lib")).expect("a directory");
        std::fs::write(workspace.join("lib/A.php"), "<?php\n").expect("a file");
        let analyzer = Analyzer::new(None).expect("threads");
        let project = |paths: &[&str]| Project {
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            includes: vec!["lib".to_owned()],
        };
        for tool in [Tool::Analyze, Tool::Lint] {
            assert_eq!(
                analyzer.check(&workspace, &project(&["src"]), tool),
                Err(CheckError::Nothing)
            );
            assert_eq!(
                analyzer.check(&workspace, &project(&[]), tool),
                Err(CheckError::Nothing)
            );
        }
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn a_path_outside_the_workspace_is_written_relative_to_it() {
        let workspace = std::env::current_dir().expect("a working directory");
        let outside = workspace.join("../lib/A.php");
        assert_eq!(
            relative(&outside.to_string_lossy(), &workspace),
            "../lib/A.php"
        );
        let inside = workspace.join("src/B.php");
        assert_eq!(relative(&inside.to_string_lossy(), &workspace), "src/B.php");
        assert_eq!(relative("src/C.php", &workspace), "src/C.php");
    }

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
