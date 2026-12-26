//! `sea build` on the hello app (it writes the committed artifact, byte
//! for byte) and on small applications written to a temporary directory:
//! gate 1, what an output that exists becomes, and the layout it expects.

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_sea");

/// An Action answering GET `path`.
fn action(class: &str, path: &str) -> String {
    format!(
        "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nuse Ocean\\Http\\Response;\nuse Ocean\\Routing\\Route;\n\n#[Route('GET', '{path}')]\nfinal readonly class {class}\n{{\n    public function __invoke(): Response\n    {{\n        return Response::text('{class}');\n    }}\n}}\n"
    )
}

/// A function that sleeps: one `blocking-call`, a report below error
/// level, so `ocean.toml` decides what it is.
const BLOCKING: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction pause(): void\n{\n    sleep(1);\n}\n";

/// A call to a function that does not exist: a type error, always one.
const UNDEFINED: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction call(): void\n{\n    undefined_function();\n}\n";

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Ocean's own classes, which an application's `vendor` would hold.
fn ocean_src() -> String {
    repository().join("src").to_string_lossy().into_owned()
}

/// A fresh application directory holding `files`, with a Composer
/// autoloader.
fn application(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("ocean-sea-build-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (path, contents) in [("vendor/autoload.php", "<?php\n")].iter().chain(files) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        std::fs::write(path, contents).expect("a file");
    }
    root
}

/// `sea build ARGS --include <Ocean's src>` in `root`: exit code, stdout,
/// stderr.
fn sea(root: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(BIN)
        .arg("build")
        .args(args)
        .args(["--include", &ocean_src()])
        .current_dir(root)
        .output()
        .expect("sea runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The names in `dir`, sorted.
fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("a directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

#[test]
fn the_hello_app_builds_to_its_artifact() {
    let hello = repository().join("tests/apps/hello");
    let name = format!(".sea-build-test-{}", std::process::id());
    let out = Command::new(BIN)
        .args(["build", "--out", &name, "--include", "../../../src"])
        .current_dir(&hello)
        .output()
        .expect("sea runs");
    let written = hello.join(&name);
    let files = ["Container.php", "Routes.php", "manifest.json", "worker.php"];
    let differ: Vec<&str> = files
        .iter()
        .copied()
        .filter(|file| {
            std::fs::read(written.join(file)).ok()
                != std::fs::read(hello.join("artifact").join(file)).ok()
        })
        .collect();
    let listed = written.is_dir().then(|| entries(&written));
    let _ = std::fs::remove_dir_all(&written);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(listed.as_deref(), Some(&files.map(str::to_owned)[..]));
    assert_eq!(
        differ,
        [] as [&str; 0],
        "rebuild tests/apps/hello/artifact with sea build"
    );
    let build = ocean_artifact::Artifact::load(hello.join("artifact"))
        .expect("the artifact")
        .manifest()
        .build
        .clone();
    assert_eq!(stdout, format!("built {build} in {name}: 5 routes\n"));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    // Nothing is left beside it.
    assert!(
        entries(&hello)
            .iter()
            .all(|entry| !entry.contains("sea-build-test")),
        "{:?}",
        entries(&hello)
    );
}

#[test]
fn a_build_replaces_the_one_before() {
    let root = application("replace", &[("src/Hello.php", &action("Hello", "/hello"))]);
    let (code, out, err) = sea(&root, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    let build = root.join("build");
    assert_eq!(
        entries(&build),
        ["Container.php", "Routes.php", "manifest.json", "worker.php"]
    );
    let first = ocean_artifact::Artifact::load(&build)
        .expect("an artifact")
        .manifest()
        .clone();
    assert_eq!(out, format!("built {} in build: 1 route\n", first.build));
    assert!(
        read(&build.join("Routes.php"))
            .contains(&format!("public const string BUILD = '{}';", first.build))
    );
    assert!(
        read(&build.join("worker.php")).contains("require __DIR__ . '/../vendor/autoload.php';")
    );

    // Another route: another id, and only the new artifact is left.
    std::fs::write(root.join("src/Hello.php"), action("Hello", "/hi")).expect("a file");
    let (code, out, _) = sea(&root, &[]);
    assert_eq!(code, Some(0), "{out}");
    let second = ocean_artifact::Artifact::load(&build)
        .expect("an artifact")
        .manifest()
        .clone();
    assert_ne!(first.build, second.build);
    assert_eq!(second.routes[0].path(), "/hi");
    assert_eq!(entries(&root), ["build", "src", "vendor"]);

    // The same source: the same id.
    let (_, again, _) = sea(&root, &[]);
    assert_eq!(again, format!("built {} in build: 1 route\n", second.build));

    // Elsewhere, deeper: the autoloader is named from there.
    std::fs::create_dir_all(root.join("out/nested")).expect("a directory");
    let (code, out, _) = sea(&root, &["--out", "out/nested/artifact"]);
    assert_eq!(code, Some(0), "{out}");
    let worker = read(&root.join("out/nested/artifact/worker.php"));
    assert!(worker.contains("require __DIR__ . '/../../../vendor/autoload.php';"));
    // The extension at sea's version, checked before the container boots
    // (ADR-0021); the hello app's artifact holds the case with #[Env].
    let check = format!(
        "$extension = Extension::problem(phpversion(Extension::NAME), '{}');\n\
         if ($extension !== null) {{\n    \
         fwrite(\\STDERR, \"ocean-worker: cannot start: {{$extension}}\\n\");\n    \
         exit(1);\n}}\n",
        env!("CARGO_PKG_VERSION")
    );
    let at = worker
        .find(&check)
        .unwrap_or_else(|| panic!("{check}\nin\n{worker}"));
    assert!(
        worker.contains("\nuse Ocean\\Worker\\Extension;\n"),
        "{worker}"
    );
    assert!(
        worker
            .find("Container::boot()")
            .is_some_and(|boot| boot > at),
        "{worker}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_check_error_writes_nothing() {
    let root = application(
        "check",
        &[
            ("src/Hello.php", &action("Hello", "/hello")),
            ("src/Call.php", UNDEFINED),
        ],
    );
    let (code, out, err) = sea(&root, &[]);
    let left = entries(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("  --> src/Call.php:9:5\n"), "{out}");
    assert!(out.ends_with("\n1 error, 0 warnings\n"), "{out}");
    assert_eq!(
        err,
        "sea build: the application does not pass the check; nothing was written\n"
    );
    assert_eq!(left, ["src", "vendor"]);
}

#[test]
fn warnings_are_printed_and_the_build_goes_on() {
    let files = |toml: &'static str| {
        [
            ("src/Hello.php", action("Hello", "/hello")),
            ("src/Pause.php", BLOCKING.to_owned()),
            ("ocean.toml", toml.to_owned()),
        ]
    };
    let run = |name: &str, toml: &'static str, args: &[&str]| {
        let files = files(toml);
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (*path, text.as_str()))
            .collect();
        let root = application(name, &files);
        let ran = sea(&root, args);
        let built = root.join("build/manifest.json").is_file();
        let _ = std::fs::remove_dir_all(&root);
        (ran, built)
    };

    let ((code, out, _), built) = run("warn", "[build.lints]\nblocking-call = \"warn\"\n", &[]);
    assert_eq!((code, built), (Some(0), true), "{out}");
    assert!(out.starts_with("warning[blocking-call]: "), "{out}");
    assert!(out.contains("\n0 errors, 1 warning\nbuilt "), "{out}");

    // The profile's levels, as sea check reads them.
    let profile = "[profile.dev]\nwarnings = \"warn\"\n";
    let ((code, _, _), built) = run("profile", profile, &["--profile", "dev"]);
    assert_eq!((code, built), (Some(0), true));
    let ((code, out, err), built) = run("no-profile", profile, &[]);
    assert_eq!((code, built), (Some(1), false), "{out}");
    assert!(out.starts_with("error[blocking-call]: "), "{out}");
    assert!(err.contains("does not pass the check"), "{err}");
}

#[test]
fn what_cannot_be_compiled_is_an_error_in_the_source() {
    // No Action: a problem with no place in the source.
    let root = application(
        "no-route",
        &[(
            "src/Pause.php",
            "<?php\n\ndeclare(strict_types=1);\n\nnamespace App;\n\nfunction add(int $a, int $b): int\n{\n    return $a + $b;\n}\n",
        )],
    );
    let (code, out, err) = sea(&root, &[]);
    let left = entries(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (
            Some(1),
            "error[no-route]: The application has no route: no class of the checked paths has #[Route].\n   \
             = help: Add #[Route('GET', '/')] to a final readonly class with __invoke(): Response.\n\n\
             1 error, 0 warnings\n",
            "sea build: the application cannot be compiled; nothing was written\n"
        )
    );
    assert_eq!(left, ["src", "vendor"]);

    // Two Actions for the same requests: placed, with the other one.
    let root = application(
        "duplicate",
        &[
            ("src/One.php", &action("One", "/same")),
            ("src/Two.php", &action("Two", "/same")),
        ],
    );
    let (code, out, _) = sea(&root, &[]);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.starts_with("error[duplicate-route]: GET /same answers the same requests as GET /same of `App\\One`.\n  --> src/Two.php:10:"), "{out}");
    assert!(out.contains("\n  --> src/One.php:10:"), "{out}");
}

#[test]
fn the_generated_php_is_checked_before_it_is_written() {
    // An Ocean without its worker: enough for the application's own code,
    // not for what the build generates around it.
    let root = application(
        "generated",
        &[
            ("src/Hello.php", &action("Hello", "/hello")),
            (
                "stubs/Response.php",
                "<?php\n\ndeclare(strict_types=1);\n\nnamespace Ocean\\Http;\n\nfinal readonly class Response\n{\n    public static function text(string $body): self\n    {\n        return new self();\n    }\n}\n",
            ),
            (
                "stubs/Route.php",
                "<?php\n\ndeclare(strict_types=1);\n\nnamespace Ocean\\Routing;\n\n#[\\Attribute(\\Attribute::TARGET_CLASS | \\Attribute::IS_REPEATABLE)]\nfinal readonly class Route\n{\n    public function __construct(\n        public string $method,\n        public string $path,\n    ) {}\n}\n",
            ),
        ],
    );
    let out = Command::new(BIN)
        .args(["build", "--include", "stubs"])
        .current_dir(&root)
        .output()
        .expect("sea runs");
    let (code, out, err) = (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    );
    let left = entries(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(code, Some(1), "{out}{err}");
    assert!(out.contains("Ocean\\Worker\\Loop"), "{out}");
    // Named where they would have been written.
    assert!(out.contains("\n  --> build/worker.php:"), "{out}");
    assert!(!out.contains(".build.sea-build-"), "{out}");
    assert_eq!(
        err,
        "sea build: the generated PHP does not pass the check; nothing was written\n"
    );
    assert_eq!(left, ["src", "stubs", "vendor"]);
}

#[test]
fn only_an_artifact_or_an_empty_directory_is_replaced() {
    let root = application(
        "not-artifact",
        &[
            ("src/Hello.php", &action("Hello", "/hello")),
            ("build/notes.txt", "mine\n"),
        ],
    );
    let (code, out, err) = sea(&root, &[]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert_eq!(
        err,
        "sea build: build exists and is not an artifact (it has no manifest.json of Ocean's): sea build replaces only an artifact or an empty directory\n"
    );
    assert_eq!(read(&root.join("build/notes.txt")), "mine\n");

    // A web root with a web app's manifest.json is not an artifact either.
    for (file, contents) in [
        (
            "public/manifest.json",
            "{\"name\": \"App\", \"start_url\": \"/\"}\n",
        ),
        ("public/index.html", "<!doctype html>\n"),
    ] {
        std::fs::create_dir_all(root.join("public")).expect("a directory");
        std::fs::write(root.join(file), contents).expect("a file");
    }
    let (code, _, err) = sea(&root, &["--out", "public"]);
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.starts_with("sea build: public exists and is not an artifact"),
        "{err}"
    );
    assert_eq!(
        entries(&root.join("public")),
        ["index.html", "manifest.json"]
    );
    assert_eq!(entries(&root), ["build", "public", "src", "vendor"]);

    std::fs::remove_file(root.join("build/notes.txt")).expect("removed");
    let (code, out, _) = sea(&root, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(root.join("build/manifest.json").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn one_build_at_a_time_and_what_a_killed_one_left_is_removed() {
    let root = application("lock", &[("src/Hello.php", &action("Hello", "/hello"))]);
    // What builds killed midway leave: their scratch directory and an old
    // artifact moved aside. The pids are not this process's.
    for left in [".build.sea-build-1", ".build.sea-old-2"] {
        std::fs::create_dir_all(root.join(left).join("inner")).expect("a directory");
    }
    // Or a file by such a name.
    std::fs::write(root.join(".build.sea-build-3"), "").expect("a file");

    // Another build holds the lock.
    let held = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(root.join(".build.sea-lock"))
        .expect("the lock file");
    held.lock().expect("locked");
    let (code, out, err) = sea(&root, &[]);
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (
            Some(2),
            "",
            "sea build: another sea build is writing build\n"
        )
    );
    assert!(root.join(".build.sea-build-1").is_dir());

    // Released: the build goes on, and removes what was left, and its lock.
    held.unlock().expect("unlocked");
    drop(held);
    let (code, out, _) = sea(&root, &[]);
    assert_eq!(code, Some(0), "{out}");
    let left = entries(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(left, ["build", "src", "vendor"]);
}

#[test]
fn an_artifact_a_killed_build_moved_aside_is_moved_back() {
    // A build killed between its two renames: build/ moved aside, the new
    // artifact not in yet. The application does not pass now.
    let manifest = "{\"format\": 1, \"ocean\": \"0.1.0\", \"build\": \"old\"}";
    let root = application(
        "moved-back",
        &[
            ("src/Call.php", UNDEFINED),
            (".build.sea-old-7/manifest.json", manifest),
            (".build.sea-old-7/Container.php", "old container"),
            // Not one sea build moves aside: removed, as before.
            (".build.sea-old-8/notes.txt", "not an artifact"),
            (".build.sea-build-9/Container.php", "new container"),
        ],
    );
    let (code, _, err) = sea(&root, &[]);
    let (left, artifact) = (entries(&root), entries(&root.join("build")));
    let container = read(&root.join("build/Container.php"));
    assert_eq!(code, Some(1), "{err}");
    assert!(err.ends_with("; nothing was written\n"), "{err}");
    assert_eq!(left, ["build", "src", "vendor"]);
    assert_eq!(artifact, ["Container.php", "manifest.json"]);
    assert_eq!(container, "old container");

    // More than one: the user chooses, and nothing is moved or removed.
    std::fs::rename(root.join("build"), root.join(".build.sea-old-1")).expect("moved");
    std::fs::create_dir(root.join(".build.sea-old-2")).expect("a directory");
    let (code, out, err) = sea(&root, &[]);
    let left = entries(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (
            Some(2),
            "",
            "sea build: build is missing, and sea builds that did not finish left more than one artifact beside it (.build.sea-old-1, .build.sea-old-2): move the one to keep to build, remove the others, and build again\n"
        )
    );
    assert_eq!(
        left,
        [".build.sea-old-1", ".build.sea-old-2", "src", "vendor"]
    );
}

#[test]
fn an_output_that_is_not_a_directory_is_refused_before_anything_is_removed() {
    // An artifact a killed build moved aside, and a file where the output
    // goes (a broken symlink reads the same).
    let root = application(
        "not-a-directory",
        &[
            ("src/Call.php", UNDEFINED),
            ("build", "mine\n"),
            (
                ".build.sea-old-4/manifest.json",
                "{\"format\": 1, \"ocean\": \"0.1.0\"}",
            ),
        ],
    );
    let (code, out, err) = sea(&root, &[]);
    let left = entries(&root);
    let (mine, artifact) = (
        read(&root.join("build")),
        entries(&root.join(".build.sea-old-4")),
    );
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (
            Some(2),
            "",
            "sea build: build exists and is not a directory\n"
        )
    );
    assert_eq!(left, [".build.sea-old-4", "build", "src", "vendor"]);
    assert_eq!(
        (mine.as_str(), artifact.as_slice()),
        ("mine\n", &["manifest.json".to_owned()][..])
    );
}

#[test]
fn the_layout_and_the_arguments_are_checked() {
    let hello = [("src/Hello.php", action("Hello", "/hello"))];
    let hello: Vec<(&str, &str)> = hello
        .iter()
        .map(|(path, text)| (*path, text.as_str()))
        .collect();
    let root = application("layout", &hello);
    for (args, why) in [
        (
            &["--out", "."][..],
            "sea build: --out . does not name a directory\n",
        ),
        (
            &["--out", "src/build"],
            "sea build: --out src/build would replace the application or its src\n",
        ),
        (
            &["--out", "missing/build"],
            "sea build: no such path: missing/build\n",
        ),
        (
            &["--profile", "prod"],
            "sea build: ocean.toml: unknown profile `prod` (known: dev)\n",
        ),
    ] {
        let (code, out, err) = sea(&root, args);
        assert_eq!(
            (code, out.as_str(), err.as_str()),
            (Some(2), "", why),
            "{args:?}"
        );
    }
    let (code, _, err) = sea(&root, &["src"]);
    assert_eq!(code, Some(2));
    assert!(
        err.starts_with("sea build: unexpected argument `src`\nusage: sea build "),
        "{err}"
    );

    std::fs::remove_file(root.join("vendor/autoload.php")).expect("removed");
    let (code, _, err) = sea(&root, &[]);
    assert_eq!(
        (code, err.as_str()),
        (
            Some(2),
            "sea build: no Composer autoloader at vendor/autoload.php: run composer install\n"
        )
    );
    assert_eq!(entries(&root), ["src", "vendor"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Composer's `installed.json` listing `letshark/ocean` at `version`.
fn installed(version: &str) -> String {
    format!(
        "{{\"packages\": [{{\"name\": \"psr/log\", \"version\": \"3.0.0\"}}, \
         {{\"name\": \"letshark/ocean\", \"version\": \"{version}\"}}], \
         \"dev\": true, \"dev-package-names\": []}}"
    )
}

#[test]
fn only_sea_s_own_version_of_letshark_ocean_builds() {
    let own = env!("CARGO_PKG_VERSION");
    let manifest = "{\"format\": 1, \"ocean\": \"0.0.1\", \"build\": \"old\"}";
    let root = application(
        "version",
        &[
            ("src/Hello.php", &action("Hello", "/hello")),
            ("build/manifest.json", manifest),
            ("build/Container.php", "old container"),
        ],
    );
    let list = root.join("vendor/composer/installed.json");
    std::fs::create_dir_all(list.parent().expect("a parent")).expect("a directory");
    let refused = |text: &str| {
        std::fs::write(&list, text).expect("a file");
        let result = sea(&root, &[]);
        // Nothing written, nothing locked, the old artifact as it was.
        assert_eq!(entries(&root), ["build", "src", "vendor"]);
        assert_eq!(
            entries(&root.join("build")),
            ["Container.php", "manifest.json"]
        );
        assert_eq!(read(&root.join("build/manifest.json")), manifest);
        result
    };

    let fix = format!(
        "they must be the same version. Install letshark/ocean {own} \
         (composer update letshark/ocean:{own})"
    );
    for (version, also) in [
        (
            "v0.0.9",
            ", or build with sea 0.0.9 (in Docker, OCEAN_VERSION=0.0.9)",
        ),
        (
            "99.0.0",
            ", or build with sea 99.0.0 (in Docker, OCEAN_VERSION=99.0.0)",
        ),
        ("0.x-dev", ""),
    ] {
        let (code, out, err) = refused(&installed(version));
        assert_eq!(
            (code, out.as_str(), err),
            (
                Some(2),
                "",
                format!(
                    "sea build: letshark/ocean {version} is installed \
                     (vendor/composer/installed.json), and this is sea {own}: {fix}{also}\n"
                )
            ),
            "{version}"
        );
    }
    let (code, _, err) = refused("{\"packages\": ");
    assert_eq!(code, Some(2));
    assert!(
        err.starts_with("sea build: vendor/composer/installed.json cannot be read: "),
        "{err}"
    );

    // The same version, as a path repository or a Git tag installs it.
    for version in [own.to_owned(), format!("v{own}")] {
        std::fs::write(&list, installed(&version)).expect("a file");
        let (code, out, err) = sea(&root, &[]);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{version}: {out}");
    }
    // Not installed through Composer: nothing to check.
    std::fs::write(&list, "{\"packages\": []}").expect("a file");
    let (code, out, _) = sea(&root, &[]);
    assert_eq!(code, Some(0), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}
