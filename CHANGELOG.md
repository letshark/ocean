# Changelog

Every release of Ocean, newest first. Versions follow
[Semantic Versioning](https://semver.org/): until 1.0.0, any release may
change what an earlier one did.

## [0.1.1] - 2026-12-25

The first public release: the repository, the Composer package
`letshark/ocean` on Packagist and the images on GHCR. The runtime and
the PHP framework are as in 0.1.0.

### `sea`

- `sea build` refuses to build when the `letshark/ocean` that Composer
  installed is not exactly `sea`'s own version, and names both versions
  and how to fix it (exit 2, nothing written). The runtime already
  refuses an artifact built by another version; this stops the mismatch
  at build time. `sea dev` runs the same check on every build.

### Docker images

- Published to `ghcr.io/letshark/ocean`, for amd64 and arm64, with no
  login needed:
  - `0.1.1`, `0.1.1-slim` and `0.1.1-build`, which never move;
  - `0.1`, `0.1-slim` and `0.1-build`, which move to each patch release.

  There is no `latest`.
- Each published index carries a build provenance attestation, checked
  with `gh attestation verify oci://ghcr.io/letshark/ocean:0.1.1 --repo
  letshark/ocean`.
- The images carry the OCI labels `source`, `version`, `revision` and
  `licenses`.
- `.github/workflows/release.yml` publishes them from a release tag,
  after the same checks as CI.

### Project

- `SECURITY.md`: which versions get security fixes, and how to report a
  vulnerability privately.

## [0.1.0] - 2026-12-24

The runtime foundation: a Rust runtime serving PHP workers, attribute
routing, a compiled container, and `sea` to check, build and develop an
application. No database layer, async drivers for PHP or views yet.

### Runtime (`ocean-runtime`)

- HTTP/1.1 and HTTP/2 on hyper and tokio. HTTPS through rustls, with
  HTTP/2 negotiated by ALPN and the X25519MLKEM768 key exchange
  preferred (`--tls-cert`, `--tls-key`).
- A pool of PHP worker processes, one per CPU by default (`--workers`).
  A worker that crashes or fails to boot is replaced, with a back-off.
  While no worker can serve, requests get 503 with `Retry-After`. A
  worker over `--max-worker-rss` is replaced between requests. A worker
  whose request runs past `--request-timeout` (30 s) is killed and
  replaced.
- Routes are matched in Rust against the artifact's route table. Path
  parameters reach the Action as the `string` and `int` arguments its
  signature declares.
- `/healthz` and `/readyz` are answered by the runtime itself.
- SIGTERM and SIGINT stop the runtime gracefully: it stops accepting,
  lets open connections finish (`--drain-timeout`, 5 s), then stops the
  workers.
- SIGHUP reloads the workers without dropping a request. Code that does
  not boot leaves the old workers serving.
- Structured logs, as JSON or text (`--log-format`).
- `ocean-runtime health`: a health check for containers without a
  shell or an HTTP client.
- The runtime refuses to start without a valid artifact of its own
  format.

### `sea`

- `sea check`: Mago 1.59.0's analyzer and linter, and Ocean's lints
  `unused-result`, `blocking-call` and `static-state`. Levels are set in
  `ocean.toml` (`[build]`, `[build.lints]`, `[profile.dev]`), and
  `#[Allow]` allows a lint in one place, with a reason. Reports as text,
  JSON or GitHub Actions annotations.
- `sea build`: checks the application, compiles its routes (`#[Route]`)
  and its container (`#[Binds]`, `#[RequestScoped]`, `#[Env]`) to PHP,
  checks that PHP too, and writes the artifact the runtime serves.
  Nothing is written unless every check passes. The previous artifact
  is replaced safely, even when a build is killed midway, and one build
  at a time writes an output.
- `sea dev`: builds, runs the runtime, and builds again on every change.
  When only method bodies changed, the workers reload. When routes or
  constructors changed, the runtime restarts. When a build fails, the
  last build that passed keeps serving. `--poll` covers file systems
  that do not report changes.

### PHP framework (`letshark/ocean`)

- `Ocean\Result`: errors as values.
- `Ocean\Http\Request` and `Ocean\Http\Response`.
- `Ocean\Routing\Route`.
- `Ocean\Di\Binds`, `Ocean\Di\RequestScoped` and `Ocean\Di\Env`.
- `Ocean\Lint\Allow`.
- The worker loop the runtime starts.
- Requires PHP 8.5.12 or newer, NTS.

### Docker images

- `docker/production.Dockerfile` builds three images, natively on amd64
  and arm64, from bases pinned by digest:
  - `runtime`: distroless, about 82 MB with an application;
  - `slim`: Debian slim, with a shell;
  - `build`: Composer, `sea` and the runtime, to build an application
    and to run `sea dev` on a mounted one.
- Both runtime images run as uid 65532, need no capability, work with a
  read-only root file system, and carry a health check.
  `docker/check-image.sh` and `docker/check-dev.sh` check them.
- The images are not published yet. Build them from this repository.

### Benchmarks

- `bench/`: the benchmark harness and v0.1's gate. On the reference
  host, a hello-world Action through the whole stack used about 30 us
  of CPU per request on one core, against a budget of 50 us. It served
  about 22 times the requests per second of Laravel Octane on Swoole.

### Platforms

- Linux and macOS.
- On Windows, `sea` and the PHP package run natively. The runtime and
  `sea dev` run under WSL 2 or Docker.

[0.1.1]: https://github.com/letshark/ocean/releases/tag/v0.1.1
[0.1.0]: https://github.com/letshark/ocean/releases/tag/v0.1.0
