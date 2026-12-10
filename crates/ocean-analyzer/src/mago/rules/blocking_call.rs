//! `blocking-call`: a call that blocks the worker's thread.
//!
//! A worker answers requests one after another, and from the async core on
//! (ADR-0004) many at once, each in a Fiber: a call that blocks holds up
//! every request waiting for that worker. What counts as blocking is data,
//! in [`crate::blocking`].
//!
//! The rule is attached to Mago at three points, so it follows Mago's name
//! resolution instead of matching text:
//! - a function provider for the listed functions: Mago calls it for every
//!   call it resolves to one of them, whether written `sleep()`,
//!   `\sleep()`, through `use function` or through a variable holding the
//!   name; a user function called `sleep` in a namespace is not matched;
//! - a method provider for the listed methods (PDO, mysqli), which Mago
//!   calls with the declaring class, so subclasses are covered;
//! - an expression hook for `new PDO(...)` / `new mysqli(...)` (they
//!   connect), for first-class callables such as `sleep(...)`, which would
//!   block wherever they end up being called, and for the backtick
//!   operator.

use mago_analyzer::plugin::{
    ExpressionHook, FunctionReturnTypeProvider, FunctionTarget, HookContext, HookResult,
    InvocationInfo, MethodReturnTypeProvider, MethodTarget, Provider, ProviderContext,
    ProviderMeta,
};
use mago_codex::context::ScopeContext;
use mago_codex::identifier::function_like::FunctionLikeIdentifier;
use mago_codex::metadata::CodebaseMetadata;
use mago_codex::ttype::atomic::TAtomic;
use mago_codex::ttype::atomic::callable::TCallable;
use mago_codex::ttype::atomic::object::TObject;
use mago_codex::ttype::union::TUnion;
use mago_reporting::{Annotation, Issue};
use mago_span::{HasSpan, Span};
use mago_syntax::cst::{CompositeString, Expression, PartialApplication};

use super::{Findings, is_allowed};
use crate::Lint;
use crate::blocking::{
    CONNECTING_CLASSES, FUNCTIONS, METHODS, Wait, When, function, is_network_url,
};

/// The names of [`FUNCTIONS`], in the form Mago's function provider takes.
static FUNCTION_NAMES: [&[u8]; FUNCTIONS.len()] = {
    let empty: &[u8] = b"";
    let mut names = [empty; FUNCTIONS.len()];
    let mut index = 0;
    while index < FUNCTIONS.len() {
        names[index] = FUNCTIONS[index].name.as_bytes();
        index += 1;
    }
    names
};

/// [`METHODS`], in the form Mago's method provider takes.
static METHOD_TARGETS: [MethodTarget; METHODS.len()] = {
    let mut targets = [MethodTarget::exact(b"", b""); METHODS.len()];
    let mut index = 0;
    while index < METHODS.len() {
        targets[index] = MethodTarget::exact(
            METHODS[index].class.as_bytes(),
            METHODS[index].method.as_bytes(),
        );
        index += 1;
    }
    targets
};

static META: ProviderMeta = ProviderMeta::new(
    "ocean-blocking-call",
    "Blocking call",
    "Reports calls that block the worker's thread",
);

#[derive(Debug)]
pub struct BlockingCall {
    findings: Findings,
}

impl BlockingCall {
    pub const fn new(findings: Findings) -> Self {
        Self { findings }
    }

    fn report(&self, scope: &ScopeContext<'_>, span: Span, what: &str, wait: Wait) {
        if is_allowed(scope, Lint::BlockingCall) {
            return;
        }
        self.findings.push(
            Issue::error(format!(
                "`{what}` blocks the worker's thread: it {}.",
                wait.describe()
            ))
            .with_code(Lint::BlockingCall.code())
            .with_annotation(
                Annotation::primary(span)
                    .with_message("Every request waiting for this worker waits while this runs."),
            )
            .with_help(
                "Move the work out of the request, or add #[Allow('blocking-call', reason: '...')] to the function.",
            ),
        );
    }
}

impl Provider for BlockingCall {
    fn meta() -> &'static ProviderMeta {
        &META
    }
}

impl FunctionReturnTypeProvider for BlockingCall {
    fn targets() -> FunctionTarget {
        FunctionTarget::exact_multiple(&FUNCTION_NAMES)
    }

    fn get_return_type(
        &self,
        context: &ProviderContext<'_, '_, '_>,
        invocation: &InvocationInfo<'_, '_, '_>,
    ) -> Option<TUnion> {
        let name = invocation.function_name();
        let entry = function(name.as_bytes())?;
        let blocks = match entry.when {
            When::Always => true,
            When::NetworkUrl(arguments) => arguments.iter().any(|(position, argument)| {
                invocation
                    .get_argument(*position, &[argument.as_bytes()])
                    .and_then(|argument| context.get_expression_type(argument))
                    .and_then(TUnion::get_single_literal_string_value)
                    .is_some_and(is_network_url)
            }),
        };
        if blocks {
            self.report(
                context.scope(),
                invocation.span(),
                &format!("{name}()"),
                entry.wait,
            );
        }

        // The return type stays Mago's own.
        None
    }
}

impl MethodReturnTypeProvider for BlockingCall {
    fn targets() -> &'static [MethodTarget] {
        &METHOD_TARGETS
    }

    fn get_return_type(
        &self,
        context: &ProviderContext<'_, '_, '_>,
        class_name: &[u8],
        method_name: &[u8],
        invocation: &InvocationInfo<'_, '_, '_>,
    ) -> Option<TUnion> {
        // Mago passes lowercase names; report them as declared.
        let codebase = context.codebase();
        let class = codebase
            .get_class_like(class_name)
            .map_or(class_name, |class| class.original_name.as_bytes());
        let method = codebase
            .get_method(class_name, method_name)
            .map_or(method_name, |method| method.original_name.as_bytes());
        let what = format!(
            "{}::{}()",
            String::from_utf8_lossy(class),
            String::from_utf8_lossy(method)
        );
        self.report(context.scope(), invocation.span(), &what, Wait::Database);

        None
    }
}

impl ExpressionHook for BlockingCall {
    fn after_expression(
        &self,
        expression: &Expression<'_>,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        // Match the kind first: the hook runs for every expression.
        let found = match expression {
            Expression::Instantiation(_) => context
                .get_expression_type(expression)
                .and_then(|instance| connecting_class(instance, context.codebase()))
                .map(|(class, connecting)| {
                    let what = if class.eq_ignore_ascii_case(connecting) {
                        format!("new {class}()")
                    } else {
                        format!("new {class}() (a {connecting})")
                    };
                    (what, Wait::Database)
                }),
            Expression::PartialApplication(PartialApplication::Function(_)) => context
                .get_expression_type(expression)
                .and_then(blocking_function_source)
                .map(|(function, wait)| (format!("{function}(...)"), wait)),
            Expression::CompositeString(CompositeString::ShellExecute(_)) => {
                Some(("`...` (backtick operator)".to_owned(), Wait::Process))
            }
            _ => None,
        };
        if let Some((what, wait)) = found {
            self.report(context.scope(), expression.span(), &what, wait);
        }

        Ok(())
    }
}

/// The class of `instance` as declared, and the connecting class it is or
/// extends.
fn connecting_class(
    instance: &TUnion,
    codebase: &CodebaseMetadata,
) -> Option<(String, &'static str)> {
    instance.types.iter().find_map(|atomic| {
        let TAtomic::Object(TObject::Named(named)) = atomic else {
            return None;
        };
        let name = named.name.as_bytes();
        let connecting = CONNECTING_CLASSES
            .iter()
            .copied()
            .find(|class| codebase.is_instance_of(name, class.as_bytes()))?;
        let declared = codebase
            .get_class_like(name)
            .map_or(name, |class| class.original_name.as_bytes());

        Some((String::from_utf8_lossy(declared).into_owned(), connecting))
    })
}

/// The always-blocking function a first-class callable was made from, if
/// any. A URL-dependent one is left out: its argument is not known yet.
fn blocking_function_source(callable: &TUnion) -> Option<(String, Wait)> {
    callable.types.iter().find_map(|atomic| {
        let source = match atomic {
            TAtomic::Callable(TCallable::Alias(identifier)) => identifier,
            TAtomic::Callable(TCallable::Signature(signature)) => signature.source.as_ref()?,
            _ => return None,
        };
        let FunctionLikeIdentifier::Function(name) = source else {
            return None;
        };
        let entry = function(name.as_bytes()).filter(|entry| entry.when == When::Always)?;

        Some((
            String::from_utf8_lossy(name.as_bytes()).into_owned(),
            entry.wait,
        ))
    })
}
