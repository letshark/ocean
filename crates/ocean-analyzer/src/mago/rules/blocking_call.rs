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
//! - a method provider for the listed methods (PDO, mysqli, `SoapClient`),
//!   which Mago calls with the declaring class, so subclasses are covered,
//!   static ones (`PDO::connect()`) too;
//! - the expression hook ([`expression`]) for instantiations of a
//!   connecting class, named or anonymous (`new PDO(...)`,
//!   `new class(...) extends PDO {}`), of a file class on a URL
//!   (`new SplFileObject('https://...')`), for first-class callables made
//!   from a blocking function or method (`sleep(...)`, `$pdo->query(...)`),
//!   which block wherever they end up being called, and for the backtick
//!   operator.

use mago_analyzer::plugin::{
    FunctionReturnTypeProvider, FunctionTarget, HookContext, InvocationInfo,
    MethodReturnTypeProvider, MethodTarget, Provider, ProviderContext, ProviderMeta,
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
use mago_syntax::cst::{Argument, CompositeString, Expression, Instantiation, PartialApplication};

use super::{Findings, allow_help};
use crate::Lint;
use crate::blocking::{
    CONNECTING_CLASSES, FUNCTIONS, METHODS, OPENING_CLASSES, Wait, When, function, is_network_url,
    method_of,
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

fn report(findings: &Findings, scope: &ScopeContext<'_>, span: Span, what: &str, wait: Wait) {
    findings.push(
        scope,
        Lint::BlockingCall,
        Issue::warning(format!(
            "`{what}` blocks the worker's thread: it {}.",
            wait.describe()
        ))
        .with_annotation(
            Annotation::primary(span)
                .with_message("Every request waiting for this worker waits while this runs."),
        )
        .with_help(format!(
            "Move the work out of the request, {}",
            allow_help(Lint::BlockingCall)
        )),
    );
}

/// The function and method providers.
#[derive(Debug)]
pub struct BlockingCall {
    findings: Findings,
}

impl BlockingCall {
    pub const fn new(findings: Findings) -> Self {
        Self { findings }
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
            report(
                &self.findings,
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
        let codebase = context.codebase();
        let entry = method_of(class_name, method_name, |class, parent| {
            codebase.is_instance_of(class, parent)
        })?;
        report(
            &self.findings,
            context.scope(),
            invocation.span(),
            &method_name_of(codebase, class_name, method_name),
            entry.wait,
        );

        None
    }
}

/// Reports an instantiation that connects or opens a URL, a first-class
/// callable made from a blocking function or method, and the backtick
/// operator.
pub fn expression(expression: &Expression<'_>, context: &HookContext<'_, '_>, findings: &Findings) {
    // Match the kind first: this runs for every expression.
    let found = match expression {
        Expression::Instantiation(instantiation) => context
            .get_expression_type(expression)
            .and_then(|instance| instantiates(instance, Some(instantiation), context)),
        Expression::AnonymousClass(_) => context
            .get_expression_type(expression)
            .and_then(|instance| instantiates(instance, None, context)),
        Expression::PartialApplication(
            PartialApplication::Function(_)
            | PartialApplication::Method(_)
            | PartialApplication::StaticMethod(_),
        ) => context
            .get_expression_type(expression)
            .and_then(|callable| blocking_source(callable, context.codebase())),
        Expression::CompositeString(CompositeString::ShellExecute(_)) => {
            Some(("`...` (backtick operator)".to_owned(), Wait::Process))
        }
        _ => None,
    };
    if let Some((what, wait)) = found {
        report(findings, context.scope(), expression.span(), &what, wait);
    }
}

/// What a `new` of `instance` blocks on, if anything: a connecting class
/// or a subclass (named or anonymous), or a file class given a literal
/// URL.
fn instantiates(
    instance: &TUnion,
    instantiation: Option<&Instantiation<'_>>,
    context: &HookContext<'_, '_>,
) -> Option<(String, Wait)> {
    let codebase = context.codebase();
    instance.types.iter().find_map(|atomic| {
        let TAtomic::Object(TObject::Named(named)) = atomic else {
            return None;
        };
        let name = named.name.as_bytes();
        let declared = codebase
            .get_class_like(name)
            .map_or(name, |class| class.original_name.as_bytes());
        let declared = String::from_utf8_lossy(declared);
        let shown = if instantiation.is_none() || declared.contains("@anonymous") {
            "new class".to_owned()
        } else {
            format!("new {declared}()")
        };
        if let Some((class, wait)) = CONNECTING_CLASSES
            .iter()
            .copied()
            .find(|(class, _)| codebase.is_instance_of(name, class.as_bytes()))
        {
            let what = if declared.eq_ignore_ascii_case(class) {
                shown
            } else {
                format!("{shown} (a {class})")
            };
            return Some((what, wait));
        }
        let arguments = OPENING_CLASSES
            .iter()
            .find(|(class, _)| codebase.is_instance_of(name, class.as_bytes()))
            .map(|(_, arguments)| *arguments)?;
        let instantiation = instantiation?;
        let on_url = arguments.iter().any(|(position, argument)| {
            constructor_argument(instantiation, *position, argument)
                .and_then(|argument| context.get_expression_type(argument))
                .and_then(TUnion::get_single_literal_string_value)
                .is_some_and(is_network_url)
        });
        on_url.then_some((shown, Wait::Network))
    })
}

/// The constructor argument at `position`, or named `name`.
fn constructor_argument<'a, 'arena>(
    instantiation: &'a Instantiation<'arena>,
    position: usize,
    name: &str,
) -> Option<&'a Expression<'arena>> {
    let arguments = &instantiation.argument_list.as_ref()?.arguments;
    arguments
        .iter()
        .find_map(|argument| match argument {
            Argument::Named(named) if named.name.value == name.as_bytes() => Some(named.value),
            _ => None,
        })
        .or_else(|| match arguments.iter().nth(position)? {
            Argument::Positional(positional) => Some(positional.value),
            Argument::Named(_) => None,
        })
}

/// The always-blocking function or the blocking method a first-class
/// callable was made from, if any. A URL-dependent function is left out:
/// its argument is not known yet.
fn blocking_source(callable: &TUnion, codebase: &CodebaseMetadata) -> Option<(String, Wait)> {
    callable.types.iter().find_map(|atomic| {
        let source = match atomic {
            TAtomic::Callable(TCallable::Alias(identifier)) => identifier,
            TAtomic::Callable(TCallable::Signature(signature)) => signature.source.as_ref()?,
            _ => return None,
        };
        match source {
            FunctionLikeIdentifier::Function(name) => {
                let entry = function(name.as_bytes()).filter(|entry| entry.when == When::Always)?;
                Some((
                    format!("{}(...)", String::from_utf8_lossy(name.as_bytes())),
                    entry.wait,
                ))
            }
            FunctionLikeIdentifier::Method(class, method) => {
                let entry = method_of(class.as_bytes(), method.as_bytes(), |class, parent| {
                    codebase.is_instance_of(class, parent)
                })?;
                let shown = method_name_of(codebase, class.as_bytes(), method.as_bytes());
                Some((format!("{}(...)", shown.trim_end_matches("()")), entry.wait))
            }
            FunctionLikeIdentifier::Closure(..) => None,
        }
    })
}

/// `Class::method()` as declared: Mago passes lowercase names.
fn method_name_of(codebase: &CodebaseMetadata, class: &[u8], method: &[u8]) -> String {
    let class_name = codebase
        .get_class_like(class)
        .map_or(class, |class| class.original_name.as_bytes());
    let method_name = codebase
        .get_method(class, method)
        .map_or(method, |method| method.original_name.as_bytes());
    format!(
        "{}::{}()",
        String::from_utf8_lossy(class_name),
        String::from_utf8_lossy(method_name)
    )
}
