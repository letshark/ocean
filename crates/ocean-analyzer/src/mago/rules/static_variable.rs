//! `static-variable`: a `static` variable in a function or method.
//!
//! A worker is one PHP process that answers request after request. A
//! `static` variable keeps its value from one call to the next, so it keeps
//! it from one request to the next: one request's data can reach another
//! request's answer, and the value grows or goes stale for as long as the
//! worker lives. State belongs in a service of the scope it needs: built
//! per request (`#[RequestScoped]`), or built once per worker and
//! immutable. Keeping a value on purpose (a cache that is the same for
//! every request) takes `#[Allow('static-variable', reason: '...')]`.

use mago_analyzer::plugin::{HookContext, HookResult, Provider, ProviderMeta, StatementHook};
use mago_reporting::{Annotation, Issue};
use mago_span::HasSpan;
use mago_syntax::cst::Statement;

use super::{Findings, is_allowed};
use crate::Lint;

static META: ProviderMeta = ProviderMeta::new(
    "ocean-static-variable",
    "Static variable",
    "Reports static variables, which keep their value across requests",
);

#[derive(Debug)]
pub struct StaticVariable {
    findings: Findings,
}

impl StaticVariable {
    pub const fn new(findings: Findings) -> Self {
        Self { findings }
    }
}

impl Provider for StaticVariable {
    fn meta() -> &'static ProviderMeta {
        &META
    }
}

impl StatementHook for StaticVariable {
    fn after_statement(
        &self,
        statement: &Statement<'_>,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        let Statement::Static(declaration) = statement else {
            return Ok(());
        };
        if is_allowed(context.scope(), Lint::StaticVariable) {
            return Ok(());
        }
        let names: Vec<String> = declaration
            .items
            .iter()
            .map(|item| String::from_utf8_lossy(item.variable().name).into_owned())
            .collect();

        self.findings.push(
            Issue::error(format!(
                "`static {}` keeps its value from one request to the next.",
                names.join(", ")
            ))
            .with_code(Lint::StaticVariable.code())
            .with_annotation(
                Annotation::primary(declaration.span())
                    .with_message("Every request this worker answers shares this value."),
            )
            .with_help(
                "Keep the state in a service of the scope it needs (#[RequestScoped], or built once per worker and immutable), or add #[Allow('static-variable', reason: '...')] to the function.",
            ),
        );

        Ok(())
    }
}
