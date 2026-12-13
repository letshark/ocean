//! The application model `sea build` reads: the hello app as it is
//! written, and the forms an attribute or a signature can take.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ocean_analyzer::model::{Argument, Class, Kind, Method, Parameter, Type};
use ocean_analyzer::{Analysis, Analyzer, Project};

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate is in crates/ of the repository")
}

fn analyze(workspace: &Path, includes: Vec<String>) -> Analysis {
    Analyzer::new(None)
        .expect("threads")
        .analyze(
            workspace,
            &Project {
                paths: vec!["src".to_owned()],
                includes,
            },
        )
        .expect("the analysis runs")
}

/// `class` in a few lines, every field the build reads.
fn summary(class: &Class) -> String {
    let mut out = class.name.clone();
    for (flag, name) in [
        (class.is_final, " final"),
        (class.is_readonly, " readonly"),
        (class.is_abstract, " abstract"),
    ] {
        if flag {
            out.push_str(name);
        }
    }
    if !class.interfaces.is_empty() {
        let _ = write!(out, " implements {}", class.interfaces.join(", "));
    }
    if class.request_scoped.is_some() {
        out.push_str(" request-scoped");
    }
    for route in &class.routes {
        let _ = write!(
            out,
            "\n  route {} {}",
            argument(&route.method),
            argument(&route.path)
        );
    }
    for binds in &class.binds {
        let _ = write!(out, "\n  binds {}", argument(binds));
    }
    if let Some(constructor) = &class.constructor {
        let _ = write!(out, "\n  new{}", method(class, constructor));
    }
    if let Some(invoke) = &class.invoke {
        let _ = write!(out, "\n  invoke{}", method(class, invoke));
    }
    out
}

fn method(class: &Class, method: &Method) -> String {
    let parameters: Vec<String> = method.parameters.iter().map(parameter).collect();
    let mut out = format!("({})", parameters.join(", "));
    if method.declared_in != class.name {
        let _ = write!(out, " in {}", method.declared_in);
    }
    for (flag, name) in [
        (!method.is_public, " not public"),
        (method.is_static, " static"),
        (method.is_abstract, " abstract"),
    ] {
        if flag {
            out.push_str(name);
        }
    }
    out
}

fn parameter(parameter: &Parameter) -> String {
    let ty = ty(&parameter.ty);
    let mut out = format!(
        "{}{}: {ty}",
        if parameter.is_by_reference { "&" } else { "" },
        parameter.name
    );
    if parameter.is_variadic {
        out.push_str("...");
    }
    if parameter.has_default {
        out.push_str(" = default");
    }
    if let Some(env) = &parameter.env {
        let _ = write!(out, " #[Env {}]", argument(env));
    }
    out
}

fn ty(ty: &Type) -> String {
    match ty {
        Type::None => "-".to_owned(),
        Type::Int => "int".to_owned(),
        Type::String => "string".to_owned(),
        Type::Named {
            name,
            kind: Kind::Unknown,
            ..
        } => format!("{name} (unknown)"),
        Type::Named {
            name,
            kind,
            in_application,
        } => format!(
            "{name} ({}, {})",
            format!("{kind:?}").to_lowercase(),
            if *in_application { "app" } else { "include" }
        ),
        Type::Other(written) => format!("other {written}"),
    }
}

fn argument(argument: &Argument) -> String {
    match argument {
        Argument::Value { value, .. } => value.clone(),
        Argument::NotLiteral { .. } => "<not literal>".to_owned(),
        Argument::Missing { .. } => "<missing>".to_owned(),
    }
}

fn class<'a>(analysis: &'a Analysis, name: &str) -> &'a Class {
    analysis
        .classes
        .iter()
        .find(|class| class.name == name)
        .unwrap_or_else(|| panic!("{name} is in the model"))
}

#[test]
fn the_hello_app_reads_as_it_is_written() {
    let analysis = analyze(
        &repository().join("tests/apps/hello"),
        vec!["../../../src".to_owned()],
    );
    assert_eq!(analysis.diagnostics, []);
    let names: Vec<&str> = analysis
        .classes
        .iter()
        .map(|class| class.name.as_str())
        .collect();
    // Classes only: not the interface, not the two enums.
    assert_eq!(
        names,
        [
            "Ocean\\TestApps\\Hello\\Greeter",
            "Ocean\\TestApps\\Hello\\Hello",
            "Ocean\\TestApps\\Hello\\Orders\\Domain\\Order",
            "Ocean\\TestApps\\Hello\\Orders\\Infra\\InMemoryOrderRepository",
            "Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderAction",
            "Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderHandler",
            "Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderInput",
            "Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderResponder",
            "Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderAction",
            "Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderHandler",
            "Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderResponder",
            "Ocean\\TestApps\\Hello\\Tags\\ShowTagPage",
        ]
    );
    let summaries: Vec<String> = [
        "Greeter",
        "Hello",
        "Orders\\Infra\\InMemoryOrderRepository",
        "Orders\\PlaceOrder\\PlaceOrderAction",
        "Orders\\PlaceOrder\\PlaceOrderHandler",
        "Orders\\ShowOrder\\ShowOrderAction",
        "Tags\\ShowTagPage",
    ]
    .iter()
    .map(|name| summary(class(&analysis, &format!("Ocean\\TestApps\\Hello\\{name}"))))
    .collect();
    let expected = [
        "Ocean\\TestApps\\Hello\\Greeter final readonly request-scoped\n  \
         new(request: Ocean\\Http\\Request (class, include), greeting: string #[Env HELLO_GREETING])",
        "Ocean\\TestApps\\Hello\\Hello final readonly\n  \
         route GET /hello\n  \
         new(greeter: Ocean\\TestApps\\Hello\\Greeter (class, app))\n  \
         invoke()",
        "Ocean\\TestApps\\Hello\\Orders\\Infra\\InMemoryOrderRepository final readonly implements Ocean\\TestApps\\Hello\\Orders\\Domain\\OrderRepository\n  \
         binds Ocean\\TestApps\\Hello\\Orders\\Domain\\OrderRepository",
        "Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderAction final readonly\n  \
         route POST /orders\n  \
         new(handler: Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderHandler (class, app), responder: Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderResponder (class, app))\n  \
         invoke(request: Ocean\\Http\\Request (class, include))",
        "Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderHandler final readonly\n  \
         new(orders: Ocean\\TestApps\\Hello\\Orders\\Domain\\OrderRepository (interface, app), maxQuantity: int #[Env HELLO_MAX_QUANTITY])",
        "Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderAction final readonly\n  \
         route GET /orders/{id}\n  \
         route GET /o/{id}\n  \
         new(handler: Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderHandler (class, app), responder: Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderResponder (class, app))\n  \
         invoke(id: int)",
        "Ocean\\TestApps\\Hello\\Tags\\ShowTagPage final readonly\n  \
         route GET /tags/{tag}/{page}\n  \
         invoke(tag: string, page: int)",
    ];
    assert_eq!(summaries, expected);

    // Every Action returns a Response.
    let returns: Vec<String> = analysis
        .classes
        .iter()
        .filter_map(|class| class.invoke.as_ref())
        .map(|invoke| ty(&invoke.returns))
        .collect();
    assert_eq!(returns, ["Ocean\\Http\\Response (class, include)"; 4]);

    // Places are the source's, relative to the workspace.
    let hello = class(&analysis, "Ocean\\TestApps\\Hello\\Hello");
    assert_eq!(
        (hello.place.file.as_str(), hello.place.range.line),
        ("src/Hello.php", 15)
    );
    assert_eq!(hello.routes[0].place.range.line, 14);
    let Argument::Value { place, .. } = &hello.routes[0].path else {
        panic!("a literal path");
    };
    assert_eq!((place.range.line, place.range.column), (14, 16));
}

/// The forms the build must tell apart, in one file.
const EDGES: &str = r"<?php

declare(strict_types=1);

namespace App;

use Ocean\Di\Binds;
use Ocean\Di\Env;
use Ocean\Di\RequestScoped;
use Ocean\Routing\Route;
use Ocean\Routing\Route as Endpoint;

interface Port {}

interface Narrow extends Port {}

const PATH = '/x';

abstract class Base
{
    public function __construct(protected int $count = 1) {}
}

#[Route(path: '/named', method: 'GET')]
#[Endpoint('POST', PATH)]
#[Route('PUT')]
#[Binds(Narrow::class)]
#[Binds('App\Port')]
#[RequestScoped]
final class Edge extends Base implements Narrow
{
    public static function __invoke(?int $a, int|string $b, $c, Base $d, Missing $e, Narrow&Port $f, string ...$rest): void {}
}

final class Child extends Base
{
    public function __construct(parent $base, self $same) {}
}

final readonly class Envs
{
    private function __construct(
        #[Env(name: 'NAMED')] private string $named,
        #[Env(PATH)] private string $constant,
        #[Env('A' . 'B')] private string $concatenated,
        #[Env('\\LEADING')] private string $leading,
        int &$reference,
    ) {}
}
";

#[test]
fn every_form_of_an_attribute_and_a_signature_is_told_apart() {
    let workspace = std::env::temp_dir().join(format!("ocean-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(workspace.join("src")).expect("a directory");
    std::fs::write(workspace.join("src/Edges.php"), EDGES).expect("a file");
    let ocean: PathBuf = repository().join("src");
    let analysis = analyze(&workspace, vec![ocean.to_string_lossy().into_owned()]);
    let _ = std::fs::remove_dir_all(&workspace);

    let summaries: Vec<String> = analysis.classes.iter().map(summary).collect();
    assert_eq!(
        summaries,
        [
            "App\\Base abstract\n  \
             new(count: int = default)",
            "App\\Child final\n  \
             new(base: App\\Base (class, app), same: App\\Child (class, app))",
            // An alias is the attribute; a constant, a missing argument or
            // a string for a class name is not a literal value.
            "App\\Edge final implements App\\Narrow, App\\Port request-scoped\n  \
             route GET /named\n  \
             route POST <not literal>\n  \
             route PUT <missing>\n  \
             binds App\\Narrow\n  \
             binds <not literal>\n  \
             new(count: int = default) in App\\Base\n  \
             invoke(a: other ?int, b: other int|string, c: -, d: App\\Base (class, app), e: App\\Missing (unknown), f: other Narrow&Port, rest: string...) static",
            "App\\Envs final readonly\n  \
             new(named: string #[Env NAMED], constant: string #[Env <not literal>], concatenated: string #[Env <not literal>], leading: string #[Env \\LEADING], &reference: int) not public",
        ]
    );

    let returns = |name: &str| {
        class(&analysis, name)
            .invoke
            .as_ref()
            .or(class(&analysis, name).constructor.as_ref())
            .map(|method| ty(&method.returns))
    };
    assert_eq!(returns("App\\Edge").as_deref(), Some("other void"));
    assert_eq!(returns("App\\Base").as_deref(), Some("-"));

    // A missing argument is placed at its attribute; one that is not a
    // literal, at what is written.
    let edge = class(&analysis, "App\\Edge");
    assert_eq!(edge.routes[2].path.place(), &edge.routes[2].place);
    let not_literal = edge.routes[1].path.place();
    assert_eq!(
        (
            not_literal.file.as_str(),
            not_literal.range.line,
            not_literal.range.column
        ),
        ("src/Edges.php", 25, 20)
    );
}

/// Ocean's attributes where PHP accepts them and the build does not read
/// them.
const MISPLACED: &str = r"<?php

declare(strict_types=1);

namespace App;

use Ocean\Di\Binds;
use Ocean\Di\Env;
use Ocean\Di\RequestScoped;
use Ocean\Routing\Route;

#[Route('GET', '/enum')]
enum Status
{
    case On;
}

#[Binds(Port::class)]
interface Port
{
    public function take(#[Env('IN_INTERFACE')] string $value): void;
}

#[RequestScoped]
trait Shared {}

final class Uses
{
    public function __construct(#[Env('READ')] private string $read) {}

    public function other(#[Env('ON_METHOD')] string $value): string
    {
        return $value . $this->read;
    }
}

function helper(#[Env('ON_FUNCTION')] string $value): string
{
    return $value;
}

function make(): object
{
    return new #[Route('GET', '/anonymous')] class {};
}

function callbacks(): array
{
    return [
        static fn(#[Env('ON_ARROW')] string $value): string => $value,
        static function (#[Env('ON_CLOSURE')] string $value): string {
            return $value;
        },
    ];
}

trait Configured
{
    public function __construct(#[Env('FROM_TRAIT')] private string $value) {}
}

function anonymousWithTrait(): object
{
    return new class('x') {
        use Configured;
    };
}

final class Named
{
    use Configured;
}

class TraitBased
{
    use Configured;
}

function anonymousExtendingTraitBased(): object
{
    return new class('x') extends TraitBased {};
}
";

#[test]
fn an_attribute_the_build_does_not_read_is_an_error() {
    let workspace = std::env::temp_dir().join(format!("ocean-misplaced-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(workspace.join("src")).expect("a directory");
    std::fs::write(workspace.join("src/Misplaced.php"), MISPLACED).expect("a file");
    let ocean: PathBuf = repository().join("src");
    let analysis = analyze(&workspace, vec![ocean.to_string_lossy().into_owned()]);
    let _ = std::fs::remove_dir_all(&workspace);

    let misplaced: Vec<(u32, String)> = analysis
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code.as_deref() == Some("misplaced-attribute"))
        .map(|diagnostic| (diagnostic.range.line, diagnostic.message.clone()))
        .collect();
    let expected = [
        (12, "`#[Route]` on an enum is not read."),
        (18, "`#[Binds]` on an interface is not read."),
        (21, "`#[Env]` on a method parameter is not read."),
        (24, "`#[RequestScoped]` on a trait is not read."),
        (31, "`#[Env]` on a method parameter is not read."),
        (37, "`#[Env]` on a function parameter is not read."),
        (44, "`#[Route]` on an anonymous class is not read."),
        (50, "`#[Env]` on a closure parameter is not read."),
        (51, "`#[Env]` on a closure parameter is not read."),
        // At the anonymous class that uses the trait itself, not at the
        // attribute, which the named classes read; not at the one that
        // takes the constructor through a named class.
        (
            64,
            "An anonymous class takes its constructor from `App\\Configured`, whose `#[Env]` it does not get.",
        ),
    ];
    assert_eq!(
        misplaced,
        expected
            .iter()
            .map(|(line, message)| (*line, (*message).to_owned()))
            .collect::<Vec<_>>()
    );
    assert!(
        analysis
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code.as_deref() == Some("misplaced-attribute"))
            .all(|diagnostic| diagnostic.severity == ocean_analyzer::Severity::Error)
    );
    // A constructor's #[Env] is read, its trait's too for a named class;
    // only classes are classes.
    assert_eq!(
        analysis.classes.iter().map(summary).collect::<Vec<_>>(),
        [
            "App\\Named final\n  new(value: string #[Env FROM_TRAIT]) in App\\Configured",
            "App\\TraitBased\n  new(value: string #[Env FROM_TRAIT]) in App\\Configured",
            "App\\Uses final\n  new(read: string #[Env READ])",
        ]
    );
    // The error at the anonymous class points at the attribute too.
    let anonymous = analysis
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.range.line == 64)
        .expect("the anonymous class is reported");
    assert_eq!(
        anonymous
            .labels
            .iter()
            .map(|label| (label.primary, label.range.line, label.message.as_deref()))
            .collect::<Vec<_>>(),
        [
            (
                true,
                64,
                Some("sea build builds named classes only, so this gets no environment value.")
            ),
            (false, 59, Some("The trait's #[Env]."))
        ]
    );
    assert_eq!(
        anonymous.help.as_deref(),
        Some(
            "Give the anonymous class a constructor of its own, or use a named class: sea build reads the trait's #[Env] for a named class that uses it."
        )
    );
}
