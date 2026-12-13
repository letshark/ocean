//! The compiler on the hello app (its artifact is the expected output,
//! byte for byte), on an application of everything it must refuse, and on
//! one whose generated PHP must pass the check as it is (gate 1).

use std::path::{Path, PathBuf};

use ocean_analyzer::{Analysis, Analyzer, Project, Tool};

use super::{Options, Problem, compile};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn analyze(workspace: &Path, paths: &[&str], includes: Vec<String>) -> Analysis {
    Analyzer::new(None)
        .expect("threads")
        .analyze(
            workspace,
            &Project {
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
                includes,
            },
        )
        .expect("the analysis runs")
}

/// A fresh application directory holding `files`.
fn application(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("ocean-build-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (path, contents) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        std::fs::write(path, contents).expect("a file");
    }
    root
}

fn ocean_src() -> String {
    repository().join("src").to_string_lossy().into_owned()
}

#[test]
fn the_hello_app_compiles_to_its_artifact() {
    let hello = repository().join("tests/apps/hello");
    let analysis = analyze(&hello, &["src"], vec!["../../../src".to_owned()]);
    assert_eq!(analysis.diagnostics, []);
    let output = compile(
        &analysis.classes,
        &Options {
            build: "hello-1".to_owned(),
            autoload: "../../../../vendor/autoload.php".to_owned(),
        },
    )
    .expect("the hello app compiles");
    let routes: Vec<(&str, &str, &str)> = output
        .routes
        .iter()
        .map(|route| (route.method(), route.path(), route.action()))
        .collect();
    assert_eq!(
        routes,
        [
            ("GET", "/hello", "Ocean\\TestApps\\Hello\\Hello"),
            (
                "POST",
                "/orders",
                "Ocean\\TestApps\\Hello\\Orders\\PlaceOrder\\PlaceOrderAction"
            ),
            (
                "GET",
                "/orders/{id:int}",
                "Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderAction"
            ),
            (
                "GET",
                "/o/{id:int}",
                "Ocean\\TestApps\\Hello\\Orders\\ShowOrder\\ShowOrderAction"
            ),
            (
                "GET",
                "/tags/{tag}/{page:int}",
                "Ocean\\TestApps\\Hello\\Tags\\ShowTagPage"
            ),
        ]
    );
    let names: Vec<&str> = output.files.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["Container.php", "Routes.php", "worker.php"]);
    // On a difference, what the compiler wrote is left in the temporary
    // directory, to compare.
    let mut differ = Vec::new();
    for (name, contents) in &output.files {
        let path = hello.join("artifact").join(name);
        if std::fs::read_to_string(&path).unwrap_or_default() != *contents {
            let generated = std::env::temp_dir().join("ocean-generated").join(name);
            let _ = std::fs::create_dir_all(generated.parent().expect("a parent"));
            let _ = std::fs::write(&generated, contents);
            differ.push(format!(
                "{} (wrote {})",
                path.display(),
                generated.display()
            ));
        }
    }
    assert_eq!(differ, Vec::<String>::new(), "not what the compiler writes");
}

/// Everything the compiler refuses, one per class where it can.
const REFUSED: &[(&str, &str)] = &[
    (
        "src/Actions.php",
        r"<?php

declare(strict_types=1);

namespace App;

use Ocean\Http\Response;
use Ocean\Routing\Route;

#[Route('GET', '/abstract')]
abstract class AbstractAction
{
    public function __invoke(): Response
    {
        return Response::text('');
    }
}

#[Route('GET', '/nothing')]
final readonly class NoInvoke {}

#[Route('GET', '/static')]
final readonly class StaticInvoke
{
    public static function __invoke(): Response
    {
        return Response::text('');
    }
}

#[Route('GET', '/text')]
final readonly class ReturnsText
{
    public function __invoke(): string
    {
        return '';
    }
}

#[Route('GET', '/items/{id}')]
final readonly class MissingParameter
{
    public function __invoke(): Response
    {
        return Response::text('');
    }
}

#[Route('GET', '/extra')]
final readonly class ExtraParameter
{
    public function __invoke(int $page): Response
    {
        return Response::text((string) $page);
    }
}

#[Route('GET', '/ratio/{ratio}')]
final readonly class FloatParameter
{
    public function __invoke(float $ratio): Response
    {
        return Response::text((string) $ratio);
    }
}

#[Route('GET', '/typed/{id:int}')]
final readonly class TypedPath
{
    public function __invoke(int $id): Response
    {
        return Response::text((string) $id);
    }
}

#[Route('FETCH', '/fetch')]
final readonly class BadMethod
{
    public function __invoke(): Response
    {
        return Response::text('');
    }
}

#[Route('GET', '/same/{a}')]
final readonly class First
{
    public function __invoke(string $a): Response
    {
        return Response::text($a);
    }
}

#[Route('GET', '/same/{b}')]
final readonly class Second
{
    public function __invoke(string $b): Response
    {
        return Response::text($b);
    }
}
",
    ),
    (
        "src/Services.php",
        r"<?php

declare(strict_types=1);

namespace App;

use Ocean\Di\Binds;
use Ocean\Di\Env;
use Ocean\Http\Response;
use Ocean\Routing\Route;

interface Port {}

interface Unbound {}

interface Other {}

#[Binds(Other::class)]
final readonly class NotOther implements Port {}

#[Binds(Port::class)]
final readonly class PortOne implements Port {}

#[Binds(Port::class)]
final readonly class PortTwo implements Port {}

final class Mutable {}

final readonly class Loop
{
    public function __construct(private Back $back) {}
}

final readonly class Back
{
    public function __construct(private Loop $loop) {}
}

final readonly class Hidden
{
    private function __construct() {}
}

#[Route('GET', '/needs')]
final readonly class Needs
{
    public function __construct(
        private Unbound $unbound,
        private \DateTimeImmutable $clock,
        private string $plain,
        private array $list,
        #[Env('LIMIT')] private array $limit,
        #[Env('MODE')] private int $mode,
        private Mutable $mutable,
        private Loop $loop,
        private Hidden $hidden,
        private int $defaulted = 3,
    ) {}

    public function __invoke(): Response
    {
        return Response::text('');
    }
}

#[Route('GET', '/mode')]
final readonly class ModeAsText
{
    public function __construct(#[Env('MODE')] private string $mode) {}

    public function __invoke(): Response
    {
        return Response::text($this->mode);
    }
}
",
    ),
];

#[test]
fn what_cannot_be_compiled_is_a_problem_in_the_source() {
    let root = application("refused", REFUSED);
    let analysis = analyze(&root, &["src"], vec![ocean_src()]);
    let _ = std::fs::remove_dir_all(&root);
    let problems = compile(
        &analysis.classes,
        &Options {
            build: "b".to_owned(),
            autoload: "../vendor/autoload.php".to_owned(),
        },
    )
    .expect_err("refused");
    let found: Vec<(String, u32, &str, &str)> = problems
        .iter()
        .map(|problem: &Problem| {
            (
                problem.place.file.clone(),
                problem.place.range.line,
                problem.code,
                problem.message.as_str(),
            )
        })
        .collect();
    let expected: Vec<(String, u32, &str, &str)> = [
        ("src/Actions.php", 11, "route-action", "`App\\AbstractAction` has #[Route] but is abstract."),
        ("src/Actions.php", 19, "route-action", "`App\\NoInvoke` has #[Route] but no __invoke method."),
        ("src/Actions.php", 25, "route-action", "`App\\StaticInvoke::__invoke` must be public, not static and not abstract to answer a route."),
        ("src/Actions.php", 34, "route-action", "`App\\ReturnsText::__invoke` must declare the return type Response."),
        ("src/Actions.php", 40, "route-parameter", "The path parameter {id} is not a parameter of `App\\MissingParameter::__invoke`."),
        ("src/Actions.php", 52, "route-parameter", "`$page` of `App\\ExtraParameter::__invoke` is neither a path parameter of \"/extra\" nor the Request."),
        ("src/Actions.php", 61, "route-parameter", "The path parameter {ratio} is `float` here; a path parameter is int or string."),
        ("src/Actions.php", 67, "invalid-route", "The path \"/typed/{id:int}\" gives a parameter's type."),
        ("src/Actions.php", 76, "invalid-route", "The method \"FETCH\" is not one of GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS."),
        ("src/Actions.php", 94, "duplicate-route", "GET /same/{b} answers the same requests as GET /same/{a} of `App\\First`."),
        ("src/Services.php", 18, "invalid-binding", "`App\\NotOther` binds `App\\Other` but does not implement it."),
        ("src/Services.php", 24, "duplicate-binding", "`App\\Port` is bound twice, by `App\\PortOne` and `App\\PortTwo`."),
        ("src/Services.php", 27, "shared-state", "`App\\Mutable` is built once per worker and shared by every request, so it must be readonly."),
        ("src/Services.php", 29, "dependency-cycle", "`App\\Loop` needs itself: App\\Loop -> App\\Back -> App\\Loop."),
        ("src/Services.php", 41, "unbuildable-class", "`App\\Hidden`'s constructor is not public."),
        ("src/Services.php", 48, "unbound-interface", "No class binds `App\\Unbound`, which `App\\Needs` needs."),
        ("src/Services.php", 49, "unbuildable-parameter", "`DateTimeImmutable` is not one of the application's classes; the build constructs those only."),
        ("src/Services.php", 50, "unbuildable-parameter", "`$plain` of `App\\Needs`'s constructor is `string` without #[Env]: the build has no value for it."),
        ("src/Services.php", 51, "unbuildable-parameter", "`$list` of `App\\Needs`'s constructor is `array`, which the build cannot provide."),
        ("src/Services.php", 52, "invalid-env", "`$limit` of `App\\Needs` reads LIMIT as `array`; #[Env] reads string or int."),
        ("src/Services.php", 53, "invalid-env", "MODE is read as int in one place and as string in another."),
    ]
    .into_iter()
    .map(|(file, line, code, message)| (file.to_owned(), line, code, message))
    .collect();
    let lines = |problems: &[(String, u32, &str, &str)]| {
        problems
            .iter()
            .map(|problem| format!("{problem:?}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(lines(&found), lines(&expected), "\n{}", lines(&found));
}

/// An application without `#[Env]`, with two Actions of one short name, a
/// class named like a generated one, and a request-scoped Action that
/// needs no Request.
const PLAIN: &[(&str, &str)] = &[
    (
        "src/Orders/Show.php",
        r"<?php

declare(strict_types=1);

namespace App\Orders;

use App\Container;
use Ocean\Http\Response;
use Ocean\Routing\Route;

#[Route('GET', '/orders/{id}')]
final readonly class Show
{
    public function __construct(private Container $container) {}

    public function __invoke(int $id): Response
    {
        return Response::text($this->container->label($id));
    }
}
",
    ),
    (
        "src/Tags/Show.php",
        r"<?php

declare(strict_types=1);

namespace App\Tags;

use Ocean\Di\RequestScoped;
use Ocean\Http\Response;
use Ocean\Routing\Route;

#[RequestScoped]
#[Route('GET', '/tags/{tag}')]
final readonly class Show
{
    public function __invoke(string $tag): Response
    {
        return Response::text($tag);
    }
}
",
    ),
    (
        "src/Container.php",
        r"<?php

declare(strict_types=1);

namespace App;

final readonly class Container
{
    public function label(int $id): string
    {
        return 'order ' . $id;
    }
}
",
    ),
];

#[test]
fn what_the_compiler_writes_passes_the_check() {
    let root = application("plain", PLAIN);
    let analysis = analyze(&root, &["src"], vec![ocean_src()]);
    assert_eq!(analysis.diagnostics, []);
    let output = compile(
        &analysis.classes,
        &Options {
            build: "plain-1".to_owned(),
            autoload: "../vendor/autoload.php".to_owned(),
        },
    )
    .expect("compiles");
    for (name, contents) in &output.files {
        let path = root.join("build").join(name);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        std::fs::write(&path, contents).expect("a file");
    }
    let analyzer = Analyzer::new(None).expect("threads");
    let project = Project {
        paths: vec!["build".to_owned()],
        includes: vec!["src".to_owned(), ocean_src()],
    };
    let mut diagnostics = Vec::new();
    for tool in [Tool::Analyze, Tool::Lint] {
        diagnostics.extend(
            analyzer
                .check(&root, &project, tool)
                .expect("the check runs"),
        );
    }
    let container = output.files[0].1.clone();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(diagnostics, [], "{container}");
    // The two Actions named Show are told apart, and so is App\Container.
    assert!(
        container.contains("use App\\Orders\\Show as OrdersShow;"),
        "{container}"
    );
    assert!(
        container.contains("use App\\Container as AppContainer;"),
        "{container}"
    );
    assert!(
        container.contains("public function tagsShow(): TagsShow"),
        "{container}"
    );
}
