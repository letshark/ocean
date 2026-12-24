//! The compiler on the hello app (its artifact is the expected output,
//! byte for byte), on an application of everything it must refuse, and on
//! three whose generated PHP must pass the check as it is (gate 1), the
//! size rules aside.

use std::path::{Path, PathBuf};

use ocean_analyzer::levels::{known_codes, switched_off};
use ocean_analyzer::{Analysis, Analyzer, Diagnostic, Lint, Project, Range, Severity, Tool};

use super::command::build_id;
use super::{CODES, Options, Problem, SIZE_RULES, compile, is_size_report};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn every_code_the_compiler_writes_is_listed_and_no_check_s() {
    let sources = [
        include_str!("mod.rs"),
        include_str!("graph.rs"),
        include_str!("routes.rs"),
    ];
    let mut written: Vec<&str> = sources
        .iter()
        .flat_map(|source| source.split("Problem::new(").skip(1))
        .map(|call| {
            call.trim_start()
                .strip_prefix('"')
                .and_then(|rest| rest.split('"').next())
                .expect("a code written as a string literal")
        })
        .collect();
    written.sort_unstable();
    written.dedup();
    assert_eq!(written, CODES);
    // A level set for a check's code never reaches one of the compiler's.
    let known = known_codes();
    for code in CODES {
        assert!(!known.contains(&code), "{code} is a check's too");
    }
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
    let compiled = |build: &str| {
        compile(
            &analysis.classes,
            &Options {
                build: build.to_owned(),
                autoload: "../vendor/autoload.php".to_owned(),
            },
        )
        .expect("the hello app compiles")
    };
    // The artifact's id is the hash of what the compiler writes.
    let artifact = ocean_artifact::Artifact::load(hello.join("artifact")).expect("the artifact");
    let build = &artifact.manifest().build;
    assert_eq!(*build, build_id(&compiled("")));
    let output = compiled(build);
    assert_eq!(artifact.manifest().routes, output.routes);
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

abstract class Store {}

#[Route('GET', '/store')]
final readonly class NeedsStore
{
    public function __construct(
        private Store $store,
        #[Env('PORT')] private int $port = 8080,
    ) {}

    public function __invoke(): Response
    {
        return Response::text('');
    }
}

#[Route('GET', '/requests')]
final readonly class TwoRequests
{
    public function __invoke(\Ocean\Http\Request $first, \Ocean\Http\Request $second): Response
    {
        return Response::text('');
    }
}
",
    ),
    (
        "src/Cycle.php",
        r"<?php

declare(strict_types=1);

namespace App\Cycle;

use Ocean\Di\Binds;
use Ocean\Http\Response;
use Ocean\Routing\Route;

interface Pong {}

final readonly class Ping
{
    public function __construct(private Pong $pong) {}
}

#[Binds(Pong::class)]
final readonly class PongImpl implements Pong
{
    public function __construct(private Ping $ping) {}
}

#[Route('GET', '/ping')]
final readonly class PingAction
{
    public function __construct(private Ping $ping) {}

    public function __invoke(): Response
    {
        return Response::text('ping');
    }
}
",
    ),
    (
        "src/Generated.php",
        r"<?php

declare(strict_types=1);

namespace OceanBuild;

final readonly class Container {}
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
        ("src/Cycle.php", 13, "dependency-cycle", "`App\\Cycle\\Ping` needs itself: App\\Cycle\\Ping -> App\\Cycle\\PongImpl (as App\\Cycle\\Pong) -> App\\Cycle\\Ping."),
        ("src/Generated.php", 7, "reserved-namespace", "`OceanBuild\\Container` is in the namespace OceanBuild, where sea build writes its own classes."),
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
        ("src/Services.php", 83, "unbuildable-class", "`App\\NeedsStore` needs `App\\Store`, which is abstract and cannot be built."),
        ("src/Services.php", 84, "invalid-env", "`$port` of `App\\NeedsStore` has a default, which #[Env] never uses: the build always reads PORT."),
        ("src/Services.php", 96, "route-parameter", "`App\\TwoRequests::__invoke` takes the Request twice, as `$first` and `$second`."),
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

/// An application of names the generated code must not take as its own:
/// classes named like the ones it uses (`Environment`, `EnvFailure`, an
/// Action `Request`) or like its methods without case (`BOOT`), two short
/// names that differ only in case, an alias already taken, and variables
/// that must be quoted. Its request-scoped Action is built with the
/// Request and called with it.
const NAMES: &[(&str, &str)] = &[
    (
        "src/Support/Environment.php",
        r#"<?php

declare(strict_types=1);

namespace App\Support;

use Ocean\Di\Env;

final readonly class Environment
{
    public function __construct(
        #[Env("IT'S")] public string $its,
        #[Env('TRAILING\\')] public string $trailing,
        #[Env('\\LEADING')] public string $leading,
    ) {}
}
"#,
    ),
    (
        "src/Support/EnvFailure.php",
        r"<?php

declare(strict_types=1);

namespace App\Support;

use Ocean\Di\Env;

final readonly class EnvFailure
{
    public function __construct(#[Env('MODE')] public int $mode) {}
}
",
    ),
    (
        "src/Request.php",
        r"<?php

declare(strict_types=1);

namespace App;

use App\Support\EnvFailure;
use App\Support\Environment;
use Ocean\Http\Response;
use Ocean\Routing\Route;

#[Route('POST', '/request')]
final readonly class Request
{
    public function __construct(
        private Environment $environment,
        private EnvFailure $failure,
    ) {}

    public function __invoke(\Ocean\Http\Request $request): Response
    {
        return Response::text($this->environment->its . $this->environment->trailing . $this->environment->leading . (string) $this->failure->mode . $request->body);
    }
}
",
    ),
    (
        "src/BOOT.php",
        r"<?php

declare(strict_types=1);

namespace App;

use Ocean\Http\Response;
use Ocean\Routing\Route;

#[Route('GET', '/boot')]
final readonly class BOOT
{
    public function __construct(private \Ocean\Http\Request $request) {}

    public function __invoke(\Ocean\Http\Request $again): Response
    {
        return Response::text($this->request->path . $again->path);
    }
}
",
    ),
    (
        "src/A/Foo.php",
        r"<?php

declare(strict_types=1);

namespace App\A;

use App\Container;
use App\Other\AppContainer;
use Ocean\Http\Response;
use Ocean\Routing\Route;

#[Route('GET', '/a')]
final readonly class Foo
{
    public function __construct(
        private Container $container,
        private AppContainer $other,
    ) {}

    public function __invoke(): Response
    {
        return Response::text($this->container->label() . $this->other->label());
    }
}
",
    ),
    (
        "src/B/foo.php",
        r"<?php

declare(strict_types=1);

namespace App\B;

use Ocean\Http\Response;
use Ocean\Routing\Route;

#[Route('GET', '/b')]
final readonly class foo
{
    public function __invoke(): Response
    {
        return Response::text('b');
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
    public function label(): string
    {
        return 'container';
    }
}
",
    ),
    (
        "src/Other/AppContainer.php",
        r"<?php

declare(strict_types=1);

namespace App\Other;

final readonly class AppContainer
{
    public function label(): string
    {
        return 'other';
    }
}
",
    ),
];

/// Compiles the application of `files`, then checks what it wrote as
/// `sea check` would (analysis and lint): each file's name and contents,
/// and the codes of the size reports the check passed over, sorted.
fn generated_and_checked(
    name: &str,
    files: &[(&str, &str)],
) -> (Vec<(&'static str, String)>, Vec<String>) {
    let root = application(name, files);
    let analysis = analyze(&root, &["src"], vec![ocean_src()]);
    assert_eq!(analysis.diagnostics, [], "{name}");
    let output = compile(
        &analysis.classes,
        &Options {
            build: format!("{name}-1"),
            autoload: "../vendor/autoload.php".to_owned(),
        },
    )
    .expect("compiles");
    for (file, contents) in &output.files {
        let path = root.join("build").join(file);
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
    let _ = std::fs::remove_dir_all(&root);
    let (sizes, others): (Vec<_>, Vec<_>) = diagnostics.into_iter().partition(is_size_report);
    let written: String = output
        .files
        .iter()
        .map(|(_, contents)| contents.as_str())
        .collect();
    assert_eq!(others, [], "{name}:\n{written}");
    let mut sizes: Vec<String> = sizes
        .into_iter()
        .filter_map(|diagnostic| diagnostic.code)
        .collect();
    sizes.sort_unstable();
    sizes.dedup();
    (output.files, sizes)
}

#[test]
fn the_size_rules_are_lint_rules_that_run() {
    let mut sorted = SIZE_RULES;
    sorted.sort_unstable();
    assert_eq!(sorted, SIZE_RULES);
    let known = known_codes();
    for code in SIZE_RULES {
        assert!(known.contains(&code), "{code} is not reported");
        assert!(!switched_off().contains(&code), "{code} is off");
        assert!(
            !Lint::ALL.iter().any(|lint| lint.code() == code),
            "{code} is Ocean's"
        );
    }
}

#[test]
fn only_a_size_rule_of_the_linter_is_passed_over() {
    let report = |tool, code: Option<&str>| Diagnostic {
        tool,
        severity: Severity::Error,
        code: code.map(str::to_owned),
        message: String::new(),
        file: "build/Container.php".to_owned(),
        range: Range::default(),
        labels: Vec::new(),
        help: None,
        notes: Vec::new(),
    };
    assert!(is_size_report(&report(
        Tool::Lint,
        Some("too-many-methods")
    )));
    assert!(is_size_report(&report(Tool::Lint, Some("halstead"))));
    assert!(!is_size_report(&report(Tool::Lint, Some("no-else-clause"))));
    assert!(!is_size_report(&report(Tool::Lint, None)));
    assert!(!is_size_report(&report(
        Tool::Analyze,
        Some("too-many-methods")
    )));
}

/// An application of `count` worker-scoped Actions and as many
/// request-scoped ones: a Container with a constructor parameter for each
/// of the first and a method for each of the second.
fn large(count: usize) -> Vec<(String, String)> {
    let action = |namespace: &str, index: usize, scoped: bool| {
        let (import, attribute) = if scoped {
            ("use Ocean\\Di\\RequestScoped;\n", "#[RequestScoped]\n")
        } else {
            ("", "")
        };
        let path = namespace.to_ascii_lowercase();
        (
            format!("src/{namespace}/Action{index}.php"),
            format!(
                "<?php\n\ndeclare(strict_types=1);\n\nnamespace App\\{namespace};\n\n{import}use Ocean\\Http\\Response;\nuse Ocean\\Routing\\Route;\n\n{attribute}#[Route('GET', '/{path}/{index}')]\nfinal readonly class Action{index}\n{{\n    public function __invoke(): Response\n    {{\n        return Response::text('{path} {index}');\n    }}\n}}\n"
            ),
        )
    };
    (0..count)
        .flat_map(|index| {
            [
                action("Worker", index, false),
                action("Scoped", index, true),
            ]
        })
        .collect()
}

#[test]
fn what_the_compiler_writes_passes_the_check() {
    let (files, sizes) = generated_and_checked("plain", PLAIN);
    assert_eq!(sizes, [] as [String; 0]);
    let container = &files[0].1;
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

    let (files, _) = generated_and_checked("names", NAMES);
    let (container, routes) = (&files[0].1, &files[1].1);
    for expected in [
        "use App\\Container as AppAppContainer;",
        "use App\\Other\\AppContainer;",
        "use App\\B\\foo as Bfoo;",
        "use Ocean\\Di\\Environment as DiEnvironment;",
        "@return self|non-empty-list<DiEnvFailure>",
        "public static function boot(DiEnvironment $env): self|array",
        "return DiEnvironment::failures(",
        r"$env->string('IT\'S');",
        r"$env->string('TRAILING\\');",
        r"$env->string('\\LEADING');",
        "public function bOOTService(HttpRequest $request): BOOT",
    ] {
        assert!(container.contains(expected), "{expected}\n{container}");
    }
    for expected in [
        "use App\\B\\foo as Bfoo;",
        "($c->requestService)(request: HttpRequest::fromFrame($frame))",
        // One Request for the Action's building and its call.
        "(static fn (HttpRequest $request): Response => $c->bOOTService($request)(again: $request))(HttpRequest::fromFrame($frame))",
    ] {
        assert!(routes.contains(expected), "{expected}\n{routes}");
    }
}

#[test]
fn a_large_application_passes_the_check_but_for_its_size() {
    let files = large(12);
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, contents)| (path.as_str(), contents.as_str()))
        .collect();
    let (_, sizes) = generated_and_checked("large", &files);
    // Twelve constructor parameters and fourteen methods in Container:
    // what Mago refuses in a class a person writes, and only that.
    assert_eq!(sizes, ["excessive-parameter-list", "too-many-methods"]);
}
