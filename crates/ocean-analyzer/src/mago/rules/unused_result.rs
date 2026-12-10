//! `unused-result`: a value of type `Result` must not be discarded.
//!
//! Errors are values in Ocean, so a discarded `Result` is an ignored error.
//! The rule is type-based: it applies to any expression statement whose
//! inferred type includes `Ocean\Result` (or a subtype), whoever declared
//! the function, unlike `#[\NoDiscard]`, which has to be put on every
//! function. `(void)` does not count as using the value: discarding a
//! `Result` on purpose takes `#[Allow('unused-result', reason: '...')]`.

use mago_analyzer::plugin::{HookContext, HookResult, Provider, ProviderMeta, StatementHook};
use mago_codex::metadata::CodebaseMetadata;
use mago_codex::ttype::TType;
use mago_codex::ttype::atomic::TAtomic;
use mago_codex::ttype::atomic::object::TObject;
use mago_codex::ttype::union::TUnion;
use mago_reporting::{Annotation, Issue};
use mago_span::HasSpan;
use mago_syntax::cst::{Expression, Statement, UnaryPrefix, UnaryPrefixOperator};

use super::{Findings, is_allowed};
use crate::Lint;

/// The class whose values must be used.
const RESULT_CLASS: &str = "Ocean\\Result";

static META: ProviderMeta = ProviderMeta::new(
    "ocean-unused-result",
    "Unused Result",
    "Reports a discarded value of type Ocean\\Result",
);

#[derive(Debug)]
pub struct UnusedResult {
    findings: Findings,
}

impl UnusedResult {
    pub const fn new(findings: Findings) -> Self {
        Self { findings }
    }
}

impl Provider for UnusedResult {
    fn meta() -> &'static ProviderMeta {
        &META
    }
}

impl StatementHook for UnusedResult {
    fn after_statement(
        &self,
        statement: &Statement<'_>,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        let Statement::Expression(statement) = statement else {
            return Ok(());
        };
        let (expression, void_cast) = match unparenthesized(statement.expression) {
            // The value is stored, so it is used.
            Expression::Assignment(_) => return Ok(()),
            Expression::UnaryPrefix(UnaryPrefix {
                operator: UnaryPrefixOperator::VoidCast(..),
                operand,
            }) => (unparenthesized(operand), true),
            expression => (expression, false),
        };
        let Some(inferred) = context.get_expression_type(expression) else {
            return Ok(());
        };
        if !holds_result(inferred, context.codebase())
            || is_allowed(context.scope(), Lint::UnusedResult)
        {
            return Ok(());
        }

        let issue = Issue::error("A `Result` is discarded, so its error is ignored.")
            .with_code(Lint::UnusedResult.code())
            .with_annotation(
                Annotation::primary(statement.span())
                    .with_message(format!("This `{}` is never used.", inferred.get_id())),
            )
            .with_help(if void_cast {
                "`(void)` does not make discarding a `Result` explicit enough; handle the error, or add #[Allow('unused-result', reason: '...')] to the function."
            } else {
                "Handle the result (`match`, return it, or pass it on), or add #[Allow('unused-result', reason: '...')] to the function."
            });
        self.findings.push(issue);

        Ok(())
    }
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
