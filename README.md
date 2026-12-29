# Ocean

Ocean is a PHP framework driven by a Rust runtime. Applications are written
in PHP 8.5; Rust handles HTTP, TLS, async I/O and worker supervision, and
the build checks the code as strictly as the Rust compiler does.

Status: v0.1, the runtime foundation. PHP has no database layer, async
drivers or views yet, so it is not ready for applications in production.
`CHANGELOG.md` lists what each release holds.

## Layout

| Path | Content |
| --- | --- |
| `src/` | The PHP framework, namespace `Ocean\` (Composer package `letshark/ocean`) |
| `crates/ocean-runtime/` | The runtime binary: HTTP, routing, PHP worker supervision |
| `crates/ocean-cli/` | `sea`, the command-line tool |
| `crates/ocean-analyzer/` | Static analysis used by `sea check` and `sea build` |
| `crates/ocean-artifact/` | The build artifact shared by `sea` and the runtime |
| `crates/ocean-ext/` | The `ocean` PHP extension, Rust inside each worker; every worker needs it at Ocean's version |
| `stubs/ocean.php` | The extension's declarations, for the analyzer (shipped in the package, not autoloaded) |
| `docker/` | The CI image, the test servers, and the production images and their checks |
| `bench/` | The benchmark harness |

## Requirements

- PHP 8.5.12 or newer, NTS
- Rust 1.99.1 (pinned in `rust-toolchain.toml`)
- Docker, for the CI build. The build needs network access: it fetches
  the base images (Docker Hub), clippy and rustfmt (static.rust-lang.org),
  the crates (crates.io) and the PHPUnit PHAR (phar.phpunit.de). It
  downloads nothing from GitHub.

## Build and test

Everything is built and tested in Docker against the official
`php:8.5.12-cli-trixie` image:

```sh
docker build -f docker/ci.Dockerfile .
```

The build runs `cargo fmt --check`, `cargo clippy` (every warning is an
error), the Rust tests, the `ocean` extension's `.phpt` tests (with PHP's
`run-tests.php`), `composer validate --strict`, `php -l` on the PHP
sources, PHPUnit (warnings, notices, deprecations and risky tests
fail) and the benchmark harness's own tests. Any failure fails the
build.

The extension's tests also run under valgrind, which reports leaks and
invalid memory access at the boundary between Rust and PHP. That is slow,
so it is a separate target:

```sh
docker build -f docker/ci.Dockerfile --target memcheck .
```

The extension is built against PHP's headers, with clang for its
bindings. Its tests include probes that pin how ext-php-rs, pinned to
an exact version, converts values, objects, errors and panics
(`crates/ocean-ext/phpt/probe`); an upgrade of ext-php-rs passes them
first. The scheduler's tests (`crates/ocean-ext/phpt/scheduler`) cover
its tickets, its wait, cancellation, signals and fork; those of signals
and fork need `pcntl`, which the CI image has and the production images
do not. The PHP scheduler's PHPUnit tests (`tests/php/Async`) run on
the extension and skip without it.

PHPUnit runs as the official PHAR, pinned by checksum in
`docker/ci.Dockerfile`. It is not a Composer dependency, and workers never
load it. On a host that cannot reach phar.phpunit.de, put
`phpunit-13.4.7.phar` in a directory and pass it in; its checksum is still
verified:

```sh
docker build --build-context phpunit=DIR -f docker/ci.Dockerfile .
```

Tests that need PostgreSQL or Redis read the server's URL from
`OCEAN_TEST_PG` or `OCEAN_TEST_REDIS`, and are skipped, with the reason,
when it is unset, as in the build above. `docker/test-services.sh` starts
both servers, pinned by digest and with their data in memory, on a
network of their own with no route out. It runs the extension's `.phpt`
tests and PHPUnit in the CI image against them (or the command given),
then removes everything:

```sh
docker build -f docker/ci.Dockerfile -t ocean-ci .
bash docker/test-services.sh ocean-ci
```

## Static analysis: `sea check`

Until releases ship binaries, build `sea` and the runtime from this
repository (Rust 1.99.1, as pinned; the runtime needs Linux or macOS):

```sh
cargo build --release -p ocean-cli     # target/release/sea
cargo build --release -p ocean-runtime # target/release/ocean-runtime
```

`sea check`, run from an application's root, checks `src/` (or the
paths given) with Mago's analyzer and linter and Ocean's own lints, and
reads `vendor/` and `--include` paths for declarations only. `vendor/`
stays declarations only inside a checked path, so `sea check .` checks
the application around it. Otherwise a path is either checked or
included: an `--include` that is, holds or is inside a checked path is
refused, compared as the paths are on disk (absolute, `..`, symlinks).
A checked path that holds no PHP file, or a named file that is not
`.php`, is refused too. Mago follows symlinks in a checked directory,
so one that points into `vendor/` from `src/` is checked as `src/`.

The `ocean` extension's declarations, `stubs/ocean.php`, are built into
`sea` and read in every check and build, with or without `vendor/`, as
PHP's own are. The package ships the same file for other tools;
Composer does not autoload it. A `.phpt` test holds it equal to what the
extension registers. Its functions and classes, in `Ocean\Ext\`, are
internal: applications use the framework's classes, which call them.

```sh
sea check [--format text|json|github] [--profile dev] [--threads N] [--include PATH]... [PATH]...
```

It exits 0 when nothing is reported as an error, 1 when something is,
and 2 when the check cannot run. `--format json` writes one versioned
object (`"format": 1`, documented in `crates/ocean-cli/src/report.rs`);
`--format github` writes annotations for GitHub Actions.

Ocean's lints:

| Lint | Reports |
| --- | --- |
| `unused-result` | A discarded `Ocean\Result`: its error is ignored |
| `blocking-call` | A call that blocks the worker: sleep, database, network, DNS, processes, file locks, mail |
| `static-state` | A `static` variable, or a write to a static property, in code that runs per request |

A report at error level is an error: Mago's analysis (syntax, types,
undefined names, wrong arguments, ...), and Ocean's `invalid-allow`,
`comment-pragma` and `misplaced-attribute` (`#[Route]`, `#[Binds]` or
`#[RequestScoped]` on anything but a class, `#[Env]` on anything but a
constructor parameter) always are. Reports at warning, help or note
level, Ocean's lints among them, follow `ocean.toml`, and by default
they are errors too:

```toml
[build]
warnings = "deny"            # deny | warn | allow

[build.lints]                # a code's level comes first
unused-parameter = "warn"

[profile.dev]                # `sea check --profile dev`
warnings = "warn"
```

A code's level in `[build.lints]` comes first, then the selected
profile's `warnings`, then `[build]`'s. Codes are Ocean's lints and
Mago's codes; an unknown one is an error that names the closest known
code, and a Mago linter rule that does not run in Ocean (`file-name`,
for one) cannot be given a level. Neither can a code that is always an
error: the parser's (`syntax`, `parse`, `semantics`), Ocean's
(`invalid-allow`, ..., and the problems `sea build` reports), and
`no-missing-format-argument`, a linter rule for a call such as
`sprintf` given fewer values than placeholders, which throws.

Mago's linter reports some of its rules at error level: the size rules
(`too-many-methods`, `excessive-parameter-list`, ...) and rules such as
`no-eval` and `no-literal-password`. Such a rule, but
`no-missing-format-argument`, takes its code's level
in `[build.lints]`, whatever Mago's level; without one it stays an
error, and `warnings` does not lower it. A constructor with more than
five parameters, common in a class the container builds, is reported
as `excessive-parameter-list`:

```toml
[build.lints]
excessive-parameter-list = "warn"
```

`blocking-call` is `deny` by default, and Ocean's async drivers come
after v0.1. Until an application can move its database or HTTP calls to
them, it can lower the lint where it must:

```toml
[build.lints]
blocking-call = "warn"
```

Or allow one place, with the reason, where the call is right:

```php
use Ocean\Lint\Allow;

#[Allow('blocking-call', reason: 'runs once at worker boot, before any request')]
function warmUp(): void { /* ... */ }
```

An allowance covers the function, method or closure it is on, or a
class's methods; a closure needs its own. Its lint is written as a
string literal. There is no baseline, and Mago's comment pragmas
(`@mago-ignore`, `@mago-expect`) are not read: each is reported as a
`comment-pragma` error, and what it names is reported as usual.

## Building an application: `sea build`

`sea build`, run from an application's root, checks it, compiles its
routes and services, and writes the artifact the runtime serves:

```sh
sea build [--out DIR] [--profile dev] [--include PATH]...
ocean-runtime --artifact=build
```

The layout is a convention, with no setting for it: the classes in
`src/`, Composer's autoloader at `vendor/autoload.php`, the artifact in
`build/` (or `--out`). `vendor/` and `--include` paths are read for
declarations only, as for `sea check`.

The `letshark/ocean` that Composer installed must be exactly `sea`'s
version. The runtime runs only an artifact built by its own version, and
the artifact is generated against the PHP classes in `vendor/`.
`sea build` reads `vendor/composer/installed.json` first and refuses
another release or a branch (exit 2, nothing written), naming both
versions. Upgrading Ocean therefore changes `composer.lock` and `sea`
together: in Docker, the images' tag. `composer update
letshark/ocean:X.Y.Z` installs one version without changing
`composer.json`. With no `installed.json`, or no `letshark/ocean` in it,
there is nothing to check.

The workers need the `ocean` extension at that version too. The
generated `worker.php` checks `phpversion('ocean')` before anything else
and, when the extension is missing or of another version, stops with
one line naming both (`ocean-worker: cannot start: ...`), which the
runtime logs as an error. The runtime then does not start serving.
Ocean's images load the extension; elsewhere, such as on macOS outside
Docker, it is built from `crates/ocean-ext` and loaded with
`extension=` until v0.2 ships it prebuilt.

Nothing is written unless all of these pass:

1. `src/` is checked as `sea check` checks it, with the same levels
   (`--profile`). Warnings are printed and the build goes on.
2. The compiler reads the `#[Route]`, `#[Binds]`, `#[RequestScoped]` and
   `#[Env]` attributes and the constructors. What it cannot compile
   exactly is an error placed in the source, such as an unbound
   interface, a dependency cycle or two routes for the same requests.
3. The generated PHP (`Container.php`, `Routes.php`, `worker.php`, in
   the namespace `OceanBuild`) is checked too. Every report is an error,
   except Mago's size rules (`too-many-methods`,
   `excessive-parameter-list`, ...): the generated classes grow with the
   application.

The manifest, `manifest.json`, is written last, and the new artifact
then takes the old one's place. A directory that exists is replaced
only when it is empty or an artifact, one whose `manifest.json` is
Ocean's (a web app's `manifest.json` is not); any other output (a file,
a symlink, a directory of other files) is refused before the build
changes anything. Where the old artifact
cannot be moved, as in a Docker image layer that already holds it, its
files are replaced in place, the manifest last; a build stopped
midway leaves a `.sea-replacing` marker there, and the next build
replaces that output too. One build at a time
writes an output: a second one started meanwhile stops at once (exit 2).
What a build killed midway left beside the output (`.build.sea-build-*`)
is removed by the next one, but for the old artifact it had moved aside
(`.build.sea-old-*`) while `build/` is missing: that one is moved back
first, so a build stopped afterwards leaves the artifact the application
had.

A runtime already serving an artifact that a build replaces keeps
its workers. A worker it starts afterwards (after a crash, say) loads
the new code: when the build id is the same, because only method bodies
changed, it serves it; when it is not, the runtime refuses that worker
and answers 503 until it is restarted on the new artifact.

SIGHUP reloads the workers (`kill -HUP <pid>`): the runtime starts one
worker beside them, on the code as it is now, and once it is ready
stops each old one when it is idle, never during a request, and
replaces it with a fresh one. Code that does not boot stops nothing:
the old workers keep serving the code they loaded, and the failure is
logged. A worker waiting to retry a failed boot retries at once. A
reload serves a build with the same id without a restart; SIGTERM and
SIGINT stop the runtime.

The build id is the first 16 hex
characters of the blake3 hash of the route table and the generated
PHP: two builds share an id only when they wrote the same, and the
runtime refuses a worker that loaded another build. `sea build` exits 0
when it wrote the artifact, 1 when the application did not pass, and 2
when the build cannot run. `tests/apps/hello` is an application and
the artifact `sea build` writes for it.

## Development: `sea dev`

`sea dev`, run from an application's root, builds it, runs the runtime
on the artifact, and builds again whenever a file the build reads
changes:

```sh
sea dev [--poll] [--out DIR] [--include PATH]... [--runtime PATH] [-- RUNTIME ARGS...]
sea dev -- --listen=127.0.0.1:8080 --workers=2
```

Each build is `sea build --profile dev`, with its report. What happens
next depends on the build id:

| The build | The runtime |
| --- | --- |
| wrote the build it serves (only method bodies changed) | reloads its workers (SIGHUP) |
| wrote another build (routes, constructors, `#[Env]`) | is restarted on it; the port closes while the workers boot |
| failed | keeps serving the last build that passed |

When no runtime runs (the first build failed, or the runtime
stopped), the next build that passes starts one.

It watches `src/`, the `--include` paths, `ocean.toml` and
`vendor/composer/`, which Composer rewrites on every install, update
and dump. One that does not exist yet is watched once it is created,
and one removed or replaced is watched again. Within them, every
change counts except one to a file that is not PHP; removing such a
file counts too, because a path that is gone may have been a
directory. So editors that write and remove files of their own beside
the one being edited build more often: vim builds when it opens a file
and when it quits, as it removes its swap files then. Each such build
only reloads the workers. Changes are built together once 100 ms pass
without another. Where the file system does
not report changes, `--poll` looks for them every 500 ms, reading
every watched file: under WSL 2 for a project in `/mnt/c`, and in
Docker Desktop for a directory mounted from Windows or macOS. It also
sees a directory change when a file is created or removed in it, so
with `--poll` creating a file that is not PHP builds too.

The runtime is `--runtime`, or `ocean-runtime` next to `sea`, or the
one on the `PATH`. It gets `--artifact` (the output), text logs unless
the arguments after `--` name a format, and those arguments. Ctrl-C,
SIGTERM or SIGHUP stops `sea dev`, which stops the runtime with
SIGTERM and waits for it to drain. `sea dev` runs on Linux and macOS,
like the runtime; on Windows, run it in WSL 2 or Docker. It exits 0
when stopped, and 2 when it cannot run.

## Health checks

The runtime answers two routes itself, without PHP: `/healthz` with 200
while it runs, and `/readyz` with 200 once a PHP worker is ready to
serve, 503 before. An application cannot route either.

`ocean-runtime health` sends one request to a running runtime and exits
0 on a 200, 1 on anything else, each step within 2 s. It is a container's
health check where there is no shell or HTTP client:

```sh
ocean-runtime health [--address=127.0.0.1:8080] [--path=/readyz]
```

It prints nothing when the check passes, and one line on stderr when it
fails (`answered 503`, `cannot connect: ...`), which Docker keeps with
the container's health. It speaks plain HTTP only, so a runtime that
serves HTTPS (`--tls-cert`) cannot be checked with it. A bad flag exits
2.

## Production images

Each release publishes three images to `ghcr.io/letshark/ocean`, for
amd64 and arm64. Pulling them needs no login.

| Tag | Image | Moves |
| --- | --- | --- |
| `0.1.1` | `runtime` | Never |
| `0.1.1-slim` | `slim` | Never |
| `0.1.1-build` | `build` | Never |
| `0.1`, `0.1-slim`, `0.1-build` | The same, at the newest `0.1.z` | To each patch release |

There is no `latest`. Build and run an application on the full version's
tags (`0.1.1`), the same version as the `letshark/ocean` in its
`composer.lock`: `sea build` refuses another version, and the runtime
refuses an artifact built by another one. The moving tags are for trying
Ocean out. A full version's tag is never pushed twice, so pinning one by
digest as well only guards against the registry.

Every published index carries a build provenance attestation from the
release workflow. To check that an image was built from this repository:

```sh
gh attestation verify oci://ghcr.io/letshark/ocean:0.1.1 --repo letshark/ocean
```

`docker/production.Dockerfile` builds the same three images from a
checkout:

```sh
docker build -f docker/production.Dockerfile --target runtime -t ocean:runtime .
docker build -f docker/production.Dockerfile --target slim -t ocean:slim .
docker build -f docker/production.Dockerfile --target build -t ocean:build .
```

| Image | Base | Holds |
| --- | --- | --- |
| `runtime` | distroless (`gcr.io/distroless/cc-debian13`) | The runtime, PHP 8.5.12 with its extensions, the `ocean` extension and the libraries they need, opcache and the tracing JIT; no shell, no package manager |
| `slim` | `debian:trixie-slim` | The same files, with a shell and apt, where one is required in production |
| `build` | `php:8.5.12-cli-trixie` | PHP with the `ocean` extension, Composer, `sea` and the runtime, to build an application in and to develop one |

PHP's binary, its extensions and the shared libraries they load are
copied from the official PHP image, so the runtime images run exactly
its PHP and load exactly its modules. The `ocean` extension is built
against that PHP's headers and loaded in all three images, at the
images' version. `docker/production.ini` holds the
PHP settings: opcache with the tracing JIT and without checking files
for changes, errors to stderr and never into a response, and a 256 MB
memory limit.

An application is built on `build` and copied onto `runtime` (or
`slim`), into `/app`:

```dockerfile
FROM ghcr.io/letshark/ocean:0.1.1-build AS build
COPY composer.json composer.lock ./
RUN composer install --no-dev --classmap-authoritative --no-interaction
COPY src ./src
RUN composer dump-autoload --no-dev --classmap-authoritative && sea build

FROM ghcr.io/letshark/ocean:0.1.1
COPY --from=build /app/vendor /app/vendor
COPY --from=build /app/src /app/src
COPY --from=build /app/build /app/build
```

The runtime images:
- run as uid and gid 65532;
- need no capability;
- work with a read-only root file system;
- start one PHP worker per CPU the container may use.

The runtime listens on port 8080. Arguments after the image name
replace `--artifact=/app/build`, so repeat it with them. `docker stop`
drains open connections, then stops the workers. The image's health
check is `ocean-runtime health` on `/readyz`; a runtime given another
`--listen` port needs a `HEALTHCHECK` with `--address`.

```sh
docker run --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges -p 8080:8080 my-app
docker run ... my-app --artifact=/app/build --workers=4 --max-worker-rss=256
```

`docker/check-image.sh` checks an image built this way, every container
hardened as above. `docker/app.Dockerfile` builds such an image of
`docker/app`, which installs Ocean from this checkout instead of
Packagist:

```sh
docker build -f docker/app.Dockerfile -t ocean-app .
docker build -f docker/app.Dockerfile --build-arg OCEAN_RUNTIME=ocean:slim -t ocean-app:slim .
bash docker/check-image.sh ocean-app
bash docker/check-image.sh ocean-app:slim --variant=slim
```

The checks cover:
1. **PHP:** its version and modules are the official image's, the JIT
   is on, and it starts without a warning.
2. **Routes:** each route is answered, and the log holds no PHP warning.
3. **Users and workers:** the user is numeric and not root, no process
   runs as root, and there is one worker per CPU.
4. **Health:** the health check passes, and Docker reports the
   container healthy.
5. **Graceful stop:** requests in flight complete, and the container
   exits with 0.
6. **Start:** the median start is under 1 s and the p95 under 2 s, from
   `docker run` to the first answer from PHP.
7. **Contents:** the size on disk (distroless at most 100 MB), the
   package count, and, in distroless only, no shell or package manager.

The script exits 0 when every check passes and 1 when one fails.

Every base image is pinned by digest, and no stage names an
architecture: amd64 and arm64 each build natively from the same file.

The three images carry the OCI labels `org.opencontainers.image.source`
(this repository), `version`, `revision` and `licenses` (MIT). Version
and revision come from the build arguments `VERSION` and `REVISION`,
which releases set and a local build leaves empty. An application's
image inherits the labels until its own `LABEL`s replace them.

### Developing in the build image

`build` runs `sea dev` on an application mounted from the host, without
Rust or PHP installed there. Run it as your own user, so what Composer
and `sea` write stays yours:

```sh
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/app" ghcr.io/letshark/ocean:0.1.1-build composer install
docker run --rm -it --user "$(id -u):$(id -g)" -v "$PWD:/app" -p 8080:8080 \
  ghcr.io/letshark/ocean:0.1.1-build sea dev -- --listen=0.0.0.0:8080
```

The runtime must listen on `0.0.0.0` to be reached through the
published port. Under Docker Desktop, a directory mounted from Windows
or macOS does not report changes: add `--poll` after `sea dev`.
`docker/check-dev.sh` checks this loop on `docker/app`: an edit
reloads the workers, a new route restarts the runtime, a build that
fails leaves the last one serving, and `docker stop` exits with 0.

## Benchmarks

`bench/` measures a server image under load with wrk, both in
containers pinned to their own CPUs. It reports requests per second,
p50 and p99 latency, errors, and the CPU time and memory per request of
the whole server container: the runtime and its PHP workers together,
read from its cgroup (v1 or v2). The defaults are those of the
benchmark gate: the server on CPU 0, wrk on CPU 1 with one thread and
100 kept-alive connections, 10 s of warm-up then 30 s measured per
path.

```sh
docker build -f docker/wrk.Dockerfile -t ocean-wrk .
bench/run.sh --name=ocean --image=ocean-bench --paths="/hello /json"
bench/sweep.sh --rounds=3 ocean=@ocean-bench other=@OTHER-IMAGE
```

`run.sh` measures one image once. `sweep.sh` compares configurations
of one image (`NAME=ARGS`, appended to the base command) or other
images (`NAME=@IMAGE`), round after round, so a slow drift of the host
spreads over all of them. It reports each one's median run, its spread
and its failures. Reports and CSV files go to `bench-results/`.

Results compare only between runs on the same host, which must be idle
and stay awake. wrk times with the wall clock, so a run during which
the clock was stepped by more than 50 ms is refused (exit 2). Under
WSL 2, which steps its clock to follow the host's, stop
`systemd-timesyncd` first: `sudo systemctl stop systemd-timesyncd`.

### The benchmark gate

v0.1's gate 2: a hello-world Action through the whole stack (compiled
routes and container, the responder) beats Laravel Octane on Swoole on
the same host, within a CPU budget per request on one core.

```sh
docker build -f docker/bench.Dockerfile -t ocean-bench .
bench/gate.sh --octane=ocean-compare-octane
```

`ocean-bench` runs the release runtime on the benchmark application,
`bench/app`, which `sea build` builds in the image. Its PHP runs with
opcache and the tracing JIT, as every compared stack's does. The
Octane image is built outside this repository: Laravel 13 with Octane
on Swoole 6.2.5, with the same PHP image and opcache settings, until
the cross-stack benchmarks move to `ocean-benchmarks`.

`gate.sh` first checks that both images answer `/hello` and `/json`
with the bodies in `bench/expected/`. It then measures both in one
sweep of 3 rounds, each server on one core with one PHP worker. It
passes on `/hello` when Ocean meets all three conditions:
- the median of its runs' CPU per request is at most 50 us
  (`--budget`);
- its slowest run serves more requests per second than Octane's
  fastest;
- none of its runs fails a request.

`/json` is measured and reported, but not judged. `gate.md` holds the
verdict and the sweep's summary. The exit code is 0 when the gate
passes and 1 when it fails. The verdict holds for the host it ran on.

## Platforms

| Component | Linux | macOS | Windows |
| --- | --- | --- | --- |
| `ocean-runtime` | yes | yes | under WSL 2 or Docker |
| `ocean` extension | yes | yes | no: only workers load it |
| `sea` and the other crates | yes | yes | yes |
| PHP package | yes | yes | yes |

The runtime uses Unix socket pairs, fork and signals, so it does not build
natively on Windows.

Pull requests to a version branch run `.github/workflows/ci.yml`: Linux
through `docker/ci.Dockerfile`, macOS and Windows natively (Windows without
`ocean-runtime` and the extension), and the production images with their
checks on amd64 and arm64 runners.

## Branches

One branch per major version, as in Laravel, and releases are tagged
`vX.Y.Z` on it. Pre-1.0 releases (`0.y.z`) are tagged on `0.x`, the
default branch until 1.0.0. `1.x` is cut from `0.x` for 1.0.0.

A release tag runs `.github/workflows/release.yml`. It builds the images
natively on both architectures, checks them as CI does, pushes the
checked images, tags them and attests them; `docker/release.sh` holds
its steps. The tag must match the version in `Cargo.toml` and have a
section in `CHANGELOG.md`. Run by hand, the workflow builds and checks
without publishing.

## License

MIT, see `LICENSE`.
