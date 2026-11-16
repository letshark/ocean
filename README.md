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
  the base images, clippy and rustfmt, the crates and the Composer
  packages.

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

PHPUnit is a development dependency only; workers never load it.

## Branches

One branch per major version (`1.x`, ...), as in Laravel. Releases are
tagged `vX.Y.Z` on it; pre-1.0 releases are tagged on `1.x`.

## License

MIT, see `LICENSE`.
