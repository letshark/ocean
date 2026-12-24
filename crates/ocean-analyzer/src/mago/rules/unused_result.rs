//! `unused-result`: a value of type `Result` must not be discarded.
//!
//! Errors are values in Ocean, so a discarded `Result` is an ignored error.
//! The rule is type-based: it applies to any expression statement whose
//! inferred type includes `Ocean\Result` (or a subtype), whoever declared
//! the function, unlike `#[\NoDiscard]`, which has to be put on every
//! function. `(void)` does not count as using the value: discarding a
//! `Result` on purpose takes `#[Allow('unused-result', reason: '...')]`.

use mago_analyzer::plugin::HookContext;
use mago_codex::metadata::CodebaseMetadata;
use mago_codex::ttype::TType;
use mago_codex::ttype::atomic::TAtomic;
use mago_codex::ttype::atomic::object::TObject;
use mago_codex::ttype::union::TUnion;
use mago_reporting::{Annotation, Issue};
use mago_span::HasSpan;
use mago_syntax::cst::{Expression, Statement, UnaryPrefix, UnaryPrefixOperator};

use super::{Findings, allow_help};
use crate::Lint;

/// The class whose values must be used.
const RESULT_CLASS: &str = "Ocean\\Result";

/// Reports `statement` when it discards a `Result`.
pub fn statement(statement: &Statement<'_>, context: &HookContext<'_, '_>, findings: &Findings) {
    let Statement::Expression(statement) = statement else {
        return;
    };
    let (expression, void_cast) = match unparenthesized(statement.expression) {
        // The value is stored, so it is used.
        Expression::Assignment(_) => return,
        Expression::UnaryPrefix(UnaryPrefix {
            operator: UnaryPrefixOperator::VoidCast(..),
            operand,
        }) => (unparenthesized(operand), true),
        expression => (expression, false),
    };
    let Some(inferred) = context.get_expression_type(expression) else {
        return;
    };
    if !holds_result(inferred, context.codebase()) {
        return;
    }

    let handle = if void_cast {
        "`(void)` does not make discarding a `Result` explicit enough: handle the error,"
    } else {
        "Handle the result (`match`, return it, or pass it on),"
    };
    findings.push(
        context.scope(),
        Lint::UnusedResult,
        Issue::warning("A `Result` is discarded, so its error is ignored.")
            .with_annotation(
                Annotation::primary(statement.span())
                    .with_message(format!("This `{}` is never used.", inferred.get_id())),
            )
            .with_help(format!("{handle} {}", allow_help(Lint::UnusedResult))),
    );
}

fn unparenthesized<'a, 'arena>(mut expression: &'a Expression<'arena>) -> &'a Expression<'arena> {
    while let Expression::Parenthesized(inner) = expression {
        expression = inner.expression;
    }

    expression
}

/// Whether any type in `union` is `Result` or a subtype of it.
fn holds_result(union: &TUnion, codebase: &CodebaseMetadata) -> bool {
    union.types.iter().any(|atomic| match atomic {
        TAtomic::Object(TObject::Named(named)) => {
            codebase.is_instance_of(named.name.as_bytes(), RESULT_CLASS.as_bytes())
        }
        _ => false,
    })
}
