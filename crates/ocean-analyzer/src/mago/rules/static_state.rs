//! `static-state`: state that outlives the request.
//!
//! A worker is one PHP process that answers request after request. Two
//! things keep a value from one request to the next there:
//! - a `static` variable in a function, method or closure;
//! - a static property written while code runs: assigned, appended to,
//!   incremented, unset, or bound by reference, directly or through an
//!   array element or an object it holds (`self::$cache[$key] = ...`).
//!
//! One request's data can then reach another request's answer, and the
//! value grows or goes stale for as long as the worker lives. State
//! belongs in a service of the scope it needs: built per request
//! (`#[RequestScoped]`), or built once per worker and immutable. A write
//! that is right where it is (at boot, or a cache the same for every
//! request) takes `#[Allow('static-state', reason: '...')]`; a constructor
//! is no exception, as it may run per request too.
//!
//! Code outside any function is not checked: an application's files are
//! loaded once per worker, so file-level code runs once, not per request.
//! `global` and `$GLOBALS` are Mago's `no-global`.

use mago_analyzer::plugin::HookContext;
use mago_reporting::{Annotation, Issue};
use mago_span::HasSpan;
use mago_syntax::cst::{
    Access, Expression, Statement, StaticPropertyAccess, UnaryPostfix, UnaryPrefix,
    UnaryPrefixOperator, Variable,
};

use super::{Findings, allow_help};
use crate::Lint;

/// What to do instead, before the allowance.
const KEEP: &str = "Keep the state in a service of the scope it needs (#[RequestScoped], or built once per worker and immutable),";

/// Reports a `static` variable, or an `unset()` of a static property.
pub fn statement(statement: &Statement<'_>, context: &HookContext<'_, '_>, findings: &Findings) {
    if context.scope().get_function_like().is_none() {
        return;
    }
    match statement {
        Statement::Static(declaration) => {
            let names: Vec<String> = declaration
                .items
                .iter()
                .map(|item| String::from_utf8_lossy(item.variable().name).into_owned())
                .collect();
            findings.push(
                context.scope(),
                Lint::StaticState,
                Issue::warning(format!(
                    "`static {}` keeps its value from one request to the next.",
                    names.join(", ")
                ))
                .with_annotation(
                    Annotation::primary(declaration.span())
                        .with_message("Every request this worker answers shares this value."),
                )
                .with_help(format!("{KEEP} {}", allow_help(Lint::StaticState))),
            );
        }
        Statement::Unset(unset) => {
            for value in &unset.values {
                if let Some(property) = static_property(value) {
                    report_write(context, findings, property, value.span());
                }
            }
        }
        _ => {}
    }
}

/// Reports a write to a static property: an assignment to it (or by
/// reference from it), an increment or a decrement.
pub fn expression(expression: &Expression<'_>, context: &HookContext<'_, '_>, findings: &Findings) {
    // Match the kind first: this runs for every expression.
    let written = match expression {
        Expression::Assignment(assignment) => static_property(assignment.lhs).or_else(|| {
            match assignment.rhs {
                // `$alias = &self::$cache` lets `$alias` write it.
                Expression::UnaryPrefix(UnaryPrefix {
                    operator: UnaryPrefixOperator::Reference(_),
                    operand,
                }) => static_property(operand),
                _ => None,
            }
        }),
        Expression::UnaryPrefix(UnaryPrefix {
            operator: UnaryPrefixOperator::PreIncrement(_) | UnaryPrefixOperator::PreDecrement(_),
            operand,
        })
        | Expression::UnaryPostfix(UnaryPostfix { operand, .. }) => static_property(operand),
        _ => None,
    };
    let Some(property) = written else {
        return;
    };
    if context.scope().get_function_like().is_none() {
        return;
    }
    report_write(context, findings, property, expression.span());
}

fn report_write(
    context: &HookContext<'_, '_>,
    findings: &Findings,
    property: &StaticPropertyAccess<'_>,
    span: mago_span::Span,
) {
    findings.push(
        context.scope(),
        Lint::StaticState,
        Issue::warning(format!(
            "Writing `{}` keeps a value from one request to the next.",
            describe(property)
        ))
        .with_annotation(
            Annotation::primary(span)
                .with_message("Every request this worker answers shares this property."),
        )
        .with_help(format!("{KEEP} {}", allow_help(Lint::StaticState))),
    );
}

/// The static property `expression` writes to, through array elements
/// and properties of what it holds: `self::$cache`, `self::$cache[$key]`,
/// `self::$cache[]`, `self::$registry->items`.
fn static_property<'a, 'arena>(
    expression: &'a Expression<'arena>,
) -> Option<&'a StaticPropertyAccess<'arena>> {
    match expression {
        Expression::Access(Access::StaticProperty(property)) => Some(property),
        Expression::Access(Access::Property(access)) => static_property(access.object),
        Expression::Access(Access::NullSafeProperty(access)) => static_property(access.object),
        Expression::ArrayAccess(access) => static_property(access.array),
        Expression::ArrayAppend(append) => static_property(append.array),
        Expression::Parenthesized(inner) => static_property(inner.expression),
        _ => None,
    }
}

/// `self::$cache`, as written.
fn describe(property: &StaticPropertyAccess<'_>) -> String {
    let class = match property.class {
        Expression::Self_(_) => "self".to_owned(),
        Expression::Static(_) => "static".to_owned(),
        Expression::Parent(_) => "parent".to_owned(),
        Expression::Identifier(identifier) => {
            String::from_utf8_lossy(identifier.value()).into_owned()
        }
        _ => "...".to_owned(),
    };
    let name = match &property.property {
        Variable::Direct(variable) => String::from_utf8_lossy(variable.name).into_owned(),
        _ => "$...".to_owned(),
    };
    format!("{class}::{name}")
}
