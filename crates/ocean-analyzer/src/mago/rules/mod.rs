//! Ocean's rules, run inside Mago's analyzer as plugins, so they see the
//! types and names Mago resolves instead of text (ADR-0008).
//!
//! Each reports its own code, a [`Lint`]. Mago's plugin issue codes are a
//! closed enum, so the rules keep their findings in [`Findings`] and the
//! adapter merges them after the analysis. Mago's suppression pragmas do
//! not apply to them: Ocean allows a lint only with `#[Allow]`.
//!
//! A finding carries the `#[Allow]` attributes that name its lint where it
//! is; whether one of them really allows it is decided after the analysis
//! ([`resolve`]), with the source at hand: the lint must be written as a
//! string literal and the reason must be a non-empty string. An allowance
//! that does not check allows nothing.
//!
//! The rules share one statement hook and one expression hook: Mago calls
//! a hook for every statement or expression of every file, so each hook
//! registered costs analysis time whatever it matches.

use std::sync::{Arc, Mutex, PoisonError};

use mago_analyzer::plugin::{
    ExpressionHook, HookContext, HookResult, PluginRegistry, Provider, ProviderMeta, StatementHook,
};
use mago_codex::context::ScopeContext;
use mago_codex::metadata::attribute::AttributeMetadata;
use mago_codex::metadata::function_like::FunctionLikeKind;
use mago_database::DatabaseReader;
use mago_reporting::{Annotation, Issue};
use mago_span::Span;
use mago_syntax::cst::{Expression, Statement};

use crate::Lint;

mod blocking_call;
mod static_state;
mod unused_result;

/// The attribute that allows one lint inside a function, method or class:
/// `#[Allow('unused-result', reason: '...')]` (`src/Lint/Allow.php`).
const ALLOW_ATTRIBUTE: &str = "Ocean\\Lint\\Allow";

/// The code of an `#[Allow]` Ocean refuses: its lint is not written as a
/// string literal. Mago checks the rest of the attribute's types.
const INVALID_ALLOW: &str = "invalid-allow";

/// Mago's own codes for a discarded call to a `#[\NoDiscard]` function or
/// method.
const NO_DISCARD_CODES: [&str; 2] = ["unused-function-call", "unused-method-call"];

/// An `#[Allow]` that may name a finding's lint, where the finding is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Allowance {
    /// The finding's lint.
    lint: Lint,
    /// The lint argument's value: it allows the lint only if the source
    /// there is a string literal of exactly its name.
    value: Span,
    /// Whether the reason is a non-empty string.
    reason: bool,
}

/// A finding of one of Ocean's rules, and the allowances that may cover
/// it.
#[derive(Debug, Clone)]
pub struct Finding {
    issue: Issue,
    allowances: Vec<Allowance>,
}

/// Findings of Ocean's rules. The analyzer runs files on several threads,
/// hence the mutex.
#[derive(Debug, Clone, Default)]
pub struct Findings(Arc<Mutex<Vec<Finding>>>);

impl Findings {
    /// Records `issue` of `lint`, with the allowances for `lint` in
    /// `scope`.
    fn push(&self, scope: &ScopeContext<'_>, lint: Lint, issue: Issue) {
        let finding = Finding {
            issue: issue.with_code(lint.code()),
            allowances: allowances(scope, lint),
        };
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(finding);
    }

    /// Takes every finding, once per code and location: the analyzer may
    /// analyze a statement more than once (loops are analyzed until their
    /// types settle).
    pub fn take(&self) -> Vec<Finding> {
        let mut findings =
            std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        let key = |finding: &Finding| (finding.issue.code.clone(), primary_span(&finding.issue));
        findings.sort_by_key(|finding| key(finding));
        findings.dedup_by(|a, b| key(a) == key(b));
        findings
    }
}

/// Registers every Ocean rule; they report into `findings`.
pub fn register(registry: &mut PluginRegistry, findings: &Findings) {
    registry.register_statement_hook(Statements(findings.clone()));
    registry.register_expression_hook(Expressions(findings.clone()));
    registry.register_function_provider(blocking_call::BlockingCall::new(findings.clone()));
    registry.register_method_provider(blocking_call::BlockingCall::new(findings.clone()));
}

/// Whether `issue` is Mago's report of a discarded `#[\NoDiscard]` call on
/// a statement that discards a `Result`. `Result::ok()` and the other
/// methods returning a `Result` carry `#[\NoDiscard]` for PHP's own
/// warning; `unused-result` speaks for that statement, reported or
/// allowed. A `#[\NoDiscard]` call of another type stays Mago's.
pub fn repeats(issue: &Issue, ocean: &[Finding]) -> bool {
    if !issue
        .code
        .as_deref()
        .is_some_and(|code| NO_DISCARD_CODES.contains(&code))
    {
        return false;
    }
    let Some(call) = primary_span(issue) else {
        return false;
    };
    ocean
        .iter()
        .filter(|finding| finding.issue.code.as_deref() == Some(Lint::UnusedResult.code()))
        .filter_map(|finding| primary_span(&finding.issue))
        .any(|statement| {
            statement.file_id == call.file_id
                && statement.start.offset <= call.start.offset
                && call.end.offset <= statement.end.offset
        })
}

/// The issues to report: each finding no valid allowance covers, and an
/// `invalid-allow` for each allowance whose lint is not a string literal
/// (it allows nothing).
pub fn resolve(findings: Vec<Finding>, files: &impl DatabaseReader) -> Vec<Issue> {
    let source = |span: Span| {
        files.get(&span.file_id).ok().map(|file| {
            file.contents
                .get(span.start.offset as usize..span.end.offset as usize)
                .unwrap_or_default()
                .to_vec()
        })
    };
    let mut issues = Vec::new();
    let mut refused: Vec<Span> = Vec::new();
    for finding in findings {
        let written: Vec<(&Allowance, Option<Vec<u8>>)> = finding
            .allowances
            .iter()
            .map(|allowance| (allowance, source(allowance.value)))
            .collect();
        if written.iter().any(|(allowance, text)| {
            allowance.reason
                && text
                    .as_deref()
                    .is_some_and(|text| names(text, allowance.lint))
        }) {
            continue;
        }
        for (allowance, text) in written {
            let literal = text.as_deref().is_some_and(is_string_literal);
            if !literal && !refused.contains(&allowance.value) {
                refused.push(allowance.value);
                issues.push(
                    Issue::error("The lint named in `#[Allow]` must be a string literal.")
                        .with_code(INVALID_ALLOW)
                        .with_annotation(
                            Annotation::primary(allowance.value).with_message(
                                "This is not read as a lint's name, so the attribute allows nothing.",
                            ),
                        )
                        .with_help(
                            "Write the lint's name, as in #[Allow('unused-result', reason: '...')].",
                        ),
                );
            }
        }
        issues.push(finding.issue);
    }
    issues
}

/// Whether `text` is a quoted string, without interpolation.
fn is_string_literal(text: &[u8]) -> bool {
    text.len() >= 2
        && (text.starts_with(b"'") && text.ends_with(b"'")
            || text.starts_with(b"\"") && text.ends_with(b"\"") && !text.contains(&b'$'))
}

/// Whether `text` is a string literal of exactly `lint`'s name.
fn names(text: &[u8], lint: Lint) -> bool {
    is_string_literal(text) && &text[1..text.len() - 1] == lint.code().as_bytes()
}

fn primary_span(issue: &Issue) -> Option<Span> {
    issue
        .annotations
        .iter()
        .find(|annotation| annotation.is_primary())
        .map(|annotation| annotation.span)
}

/// The help every rule ends with: how to allow it, and where.
fn allow_help(lint: Lint) -> String {
    format!(
        "or add #[Allow('{}', reason: '...')] to the function or its class (a closure needs its own).",
        lint.code()
    )
}

/// The `#[Allow]` attributes naming `lint` that cover code in `scope`:
/// those of the innermost function, method, closure or arrow function,
/// and, for a method, those of its class. A class's allowance covers its
/// methods' bodies, not closures inside them: a closure needs its own.
fn allowances(scope: &ScopeContext<'_>, lint: Lint) -> Vec<Allowance> {
    let function = scope.get_function_like();
    let class = match function.map(|function| &function.kind) {
        Some(FunctionLikeKind::Method) => scope.get_class_like(),
        _ => None,
    };
    function
        .map_or(&[][..], |function| function.attributes.as_slice())
        .iter()
        .chain(class.map_or(&[][..], |class| class.attributes.as_slice()))
        .filter_map(|attribute| allowance(attribute, lint))
        .collect()
}

/// `attribute` as an allowance of `lint`, when it is `#[Allow]` naming
/// it, positionally or as `lint:`. Names are resolved by Mago, so an alias
/// or a full name works.
fn allowance(attribute: &AttributeMetadata, lint: Lint) -> Option<Allowance> {
    if !attribute
        .name
        .as_bytes()
        .eq_ignore_ascii_case(ALLOW_ATTRIBUTE.as_bytes())
    {
        return None;
    }
    let argument = |position: usize, name: &[u8]| {
        attribute
            .arguments
            .iter()
            .enumerate()
            .find(|(index, argument)| match argument.name {
                Some(named) => named.as_bytes() == name,
                None => *index == position,
            })
    };
    let (_, named) = argument(0, b"lint")?;
    // Another lint's name is not this lint's allowance. A value whose type
    // is not a known string (a constant, say) may be meant for it: it is
    // kept, to be refused by [`resolve`] for not being a literal.
    if named
        .value_type
        .as_ref()
        .and_then(|value| value.get_single_literal_string_value())
        .is_some_and(|name| name != lint.code().as_bytes())
    {
        return None;
    }
    let reason = argument(1, b"reason")
        .and_then(|(_, reason)| reason.value_type.as_ref())
        .and_then(|value| value.get_single_literal_string_value())
        .is_some_and(|reason| !reason.is_empty());
    Some(Allowance {
        lint,
        value: named.value_span?,
        reason,
    })
}

static STATEMENTS: ProviderMeta = ProviderMeta::new(
    "ocean-statements",
    "Ocean's statement rules",
    "unused-result and static-state",
);

static EXPRESSIONS: ProviderMeta = ProviderMeta::new(
    "ocean-expressions",
    "Ocean's expression rules",
    "blocking-call and static-state",
);

/// Every rule that looks at statements.
#[derive(Debug)]
struct Statements(Findings);

impl Provider for Statements {
    fn meta() -> &'static ProviderMeta {
        &STATEMENTS
    }
}

impl StatementHook for Statements {
    fn after_statement(
        &self,
        statement: &Statement<'_>,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        unused_result::statement(statement, context, &self.0);
        static_state::statement(statement, context, &self.0);
        Ok(())
    }
}

/// Every rule that looks at expressions; each matches the expression's
/// kind before any other work.
#[derive(Debug)]
struct Expressions(Findings);

impl Provider for Expressions {
    fn meta() -> &'static ProviderMeta {
        &EXPRESSIONS
    }
}

impl ExpressionHook for Expressions {
    fn after_expression(
        &self,
        expression: &Expression<'_>,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        blocking_call::expression(expression, context, &self.0);
        static_state::expression(expression, context, &self.0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(code: &str, start: u32, end: u32) -> Finding {
        Finding {
            issue: issue(code, start, end),
            allowances: Vec::new(),
        }
    }

    fn issue(code: &str, start: u32, end: u32) -> Issue {
        Issue::error("message")
            .with_code(code)
            .with_annotation(Annotation::primary(Span::dummy(start, end)))
    }

    #[test]
    fn take_keeps_one_finding_per_code_and_location() {
        let findings = Findings::default();
        for (code, start) in [
            ("unused-result", 10),
            ("unused-result", 10),
            ("unused-result", 20),
            ("blocking-call", 10),
        ] {
            findings
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(finding(code, start, start + 4));
        }

        assert_eq!(findings.take().len(), 3);
        assert!(findings.take().is_empty(), "take() empties the findings");
    }

    #[test]
    fn only_a_quoted_name_names_a_lint() {
        assert!(names(b"'unused-result'", Lint::UnusedResult));
        assert!(names(b"\"unused-result\"", Lint::UnusedResult));
        assert!(!names(b"LINT", Lint::UnusedResult));
        assert!(!names(b"self::LINT", Lint::UnusedResult));
        assert!(!names(b"'blocking-call'", Lint::UnusedResult));
        assert!(!names(b"\"{$lint}\"", Lint::UnusedResult));
        assert!(!names(b"'", Lint::UnusedResult));
    }

    #[test]
    fn a_no_discard_call_inside_a_discarded_result_repeats_it() {
        let ocean = [
            finding("unused-result", 10, 30),
            finding("blocking-call", 40, 60),
        ];

        assert!(repeats(&issue("unused-method-call", 10, 29), &ocean));
        assert!(repeats(&issue("unused-function-call", 12, 20), &ocean));
        // Elsewhere, or another of Mago's codes: kept.
        assert!(!repeats(&issue("unused-method-call", 40, 50), &ocean));
        assert!(!repeats(&issue("unused-method-call", 5, 29), &ocean));
        assert!(!repeats(&issue("invalid-argument", 12, 20), &ocean));
    }
}
