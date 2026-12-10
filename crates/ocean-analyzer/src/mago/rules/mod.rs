//! Ocean's rules, run inside Mago's analyzer as plugins, so they see the
//! types and names Mago resolves instead of text (ADR-0008).
//!
//! Each reports its own code, a [`Lint`]. Mago's plugin issue codes are a
//! closed enum, so the rules keep their findings in [`Findings`] and the
//! adapter merges them after the analysis. Mago's suppression pragmas do
//! not apply to them: Ocean allows a lint only with `#[Allow]`.

use std::sync::{Arc, Mutex, PoisonError};

use mago_analyzer::plugin::PluginRegistry;
use mago_codex::context::ScopeContext;
use mago_codex::metadata::attribute::AttributeMetadata;
use mago_reporting::Issue;
use mago_span::Span;

use crate::Lint;

mod blocking_call;
mod static_variable;
mod unused_result;

/// The attribute that allows one lint inside a function, method or class:
/// `#[Allow('unused-result', reason: '...')]` (`src/Lint/Allow.php`). Its
/// constructor's types make Mago check the lint name and require a
/// non-empty reason.
const ALLOW_ATTRIBUTE: &str = "Ocean\\Lint\\Allow";

/// Mago's own codes for a discarded call to a `#[\NoDiscard]` function or
/// method.
const NO_DISCARD_CODES: [&str; 2] = ["unused-function-call", "unused-method-call"];

/// Issues found by Ocean's rules. The analyzer runs files on several
/// threads, hence the mutex.
#[derive(Debug, Clone, Default)]
pub struct Findings(Arc<Mutex<Vec<Issue>>>);

impl Findings {
    fn push(&self, issue: Issue) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(issue);
    }

    /// Takes every finding, once per code and location: the analyzer may
    /// analyze a statement more than once (loops are analyzed until their
    /// types settle).
    pub fn take(&self) -> Vec<Issue> {
        let mut issues =
            std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        let key = |issue: &Issue| (issue.code.clone(), primary_span(issue));
        issues.sort_by_key(|issue| key(issue));
        issues.dedup_by(|a, b| key(a) == key(b));
        issues
    }
}

/// Registers every Ocean rule; they report into `findings`.
pub fn register(registry: &mut PluginRegistry, findings: &Findings) {
    registry.register_statement_hook(unused_result::UnusedResult::new(findings.clone()));
    registry.register_statement_hook(static_variable::StaticVariable::new(findings.clone()));
    registry.register_function_provider(blocking_call::BlockingCall::new(findings.clone()));
    registry.register_method_provider(blocking_call::BlockingCall::new(findings.clone()));
    registry.register_expression_hook(blocking_call::BlockingCall::new(findings.clone()));
}

/// Whether `issue` is Mago's report of a discarded `#[\NoDiscard]` call on
/// a statement that `unused-result` already reports. `Result::ok()` and
/// the other methods returning a `Result` carry `#[\NoDiscard]` for PHP's
/// own warning, so one discarded value would be reported twice.
pub fn repeats(issue: &Issue, ocean: &[Issue]) -> bool {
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
        .filter(|finding| finding.code.as_deref() == Some(Lint::UnusedResult.code()))
        .filter_map(primary_span)
        .any(|statement| {
            statement.file_id == call.file_id
                && statement.start.offset <= call.start.offset
                && call.end.offset <= statement.end.offset
        })
}

fn primary_span(issue: &Issue) -> Option<Span> {
    issue
        .annotations
        .iter()
        .find(|annotation| annotation.is_primary())
        .map(|annotation| annotation.span)
}

/// Whether the innermost function (a closure counts as one) or the
/// enclosing class carries `#[Allow(lint, ...)]`. An allowance on a method
/// does not cover a closure inside it: the closure needs its own.
fn is_allowed(scope: &ScopeContext<'_>, lint: Lint) -> bool {
    let function = scope
        .get_function_like()
        .map_or(&[][..], |function| function.attributes.as_slice());
    let class = scope
        .get_class_like()
        .map_or(&[][..], |class| class.attributes.as_slice());

    function
        .iter()
        .chain(class)
        .any(|attribute| allows(attribute, lint))
}

/// Whether `attribute` is `#[Allow]` naming `lint`, positionally or as
/// `lint:`. Names are resolved by Mago, so an alias or a full name works.
fn allows(attribute: &AttributeMetadata, lint: Lint) -> bool {
    attribute
        .name
        .as_bytes()
        .eq_ignore_ascii_case(ALLOW_ATTRIBUTE.as_bytes())
        && attribute
            .arguments
            .iter()
            .find(|argument| argument.name.is_none_or(|name| name.as_bytes() == b"lint"))
            .and_then(|argument| argument.value_type.as_ref())
            .and_then(|value| value.get_single_literal_string_value())
            == Some(lint.code().as_bytes())
}

#[cfg(test)]
mod tests {
    use mago_reporting::Annotation;

    use super::*;

    fn issue(code: &str, start: u32, end: u32) -> Issue {
        Issue::error("message")
            .with_code(code)
            .with_annotation(Annotation::primary(Span::dummy(start, end)))
    }

    #[test]
    fn take_keeps_one_issue_per_code_and_location() {
        let findings = Findings::default();
        findings.push(issue("unused-result", 10, 14));
        findings.push(issue("unused-result", 10, 14));
        findings.push(issue("unused-result", 20, 24));
        findings.push(issue("blocking-call", 10, 14));

        assert_eq!(findings.take().len(), 3);
        assert!(findings.take().is_empty(), "take() empties the findings");
    }

    #[test]
    fn a_no_discard_call_inside_an_unused_result_repeats_it() {
        let ocean = [
            issue("unused-result", 10, 30),
            issue("blocking-call", 40, 60),
        ];

        assert!(repeats(&issue("unused-method-call", 10, 29), &ocean));
        assert!(repeats(&issue("unused-function-call", 12, 20), &ocean));
        // Elsewhere, or another of Mago's codes: kept.
        assert!(!repeats(&issue("unused-method-call", 40, 50), &ocean));
        assert!(!repeats(&issue("unused-method-call", 5, 29), &ocean));
        assert!(!repeats(&issue("invalid-argument", 12, 20), &ocean));
    }
}
