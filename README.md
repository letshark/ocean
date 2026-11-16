# Ocean

Ocean is a PHP framework driven by a Rust runtime. Applications are written
in PHP 8.5; Rust handles HTTP, TLS, async I/O and worker supervision, and
the build checks the code as strictly as the Rust compiler does.

Status: pre-release. Nothing here is usable yet.

## Layout

| Path | Content |
| --- | --- |
| `src/` | The PHP framework, namespace `Ocean\` (Composer package `letshark/ocean`) |
| `crates/ocean-runtime/` | The runtime binary: HTTP, routing, PHP worker supervision |
| `crates/ocean-cli/` | `sea`, the command-line tool |
| `crates/ocean-analyzer/` | Static analysis used by `sea check` and `sea build` |
| `crates/ocean-artifact/` | The build artifact shared by `sea` and the runtime |
| `docker/` | CI and development images |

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
error), the Rust tests, `composer validate --strict`, `php -l` on the PHP
sources and PHPUnit (warnings, notices, deprecations and risky tests
fail). Any failure fails the build.

PHPUnit runs as the official PHAR, pinned by checksum in
`docker/ci.Dockerfile`. It is not a Composer dependency, and workers never
load it. On a host that cannot reach phar.phpunit.de, put
`phpunit-13.4.7.phar` in a directory and pass it in; its checksum is still
verified:

```sh
docker build --build-context phpunit=DIR -f docker/ci.Dockerfile .
```

## Platforms

| Component | Linux | macOS | Windows |
| --- | --- | --- | --- |
| `ocean-runtime` | yes | yes | under WSL 2 or Docker |
| `sea` and the other crates | yes | yes | yes |
| PHP package | yes | yes | yes |

The runtime uses Unix socket pairs, fork and signals, so it does not build
natively on Windows.

Pull requests to a version branch run `.github/workflows/ci.yml`: Linux
through `docker/ci.Dockerfile`, macOS and Windows natively (Windows without
`ocean-runtime`).

## Branches

One branch per major version (`1.x`, ...), as in Laravel. Releases are
tagged `vX.Y.Z` on it; pre-1.0 releases are tagged on `1.x`.

## License

MIT, see `LICENSE`.
