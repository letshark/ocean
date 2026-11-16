# syntax=docker/dockerfile:1
#
# CI build: fails if formatting, lints, tests, compilation, PHP syntax or
# composer.json fail.
#
#   docker build -f docker/ci.Dockerfile .

ARG PHP_IMAGE=php:8.5.12-cli-trixie
ARG RUST_IMAGE=rust:1.99.1-slim-trixie

FROM ${RUST_IMAGE} AS rust

# PHP is in the image because the runtime's integration tests spawn real
# PHP workers.
FROM ${PHP_IMAGE} AS ci
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH \
    RUSTFLAGS="-D warnings"
COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo
WORKDIR /src
COPY rust-toolchain.toml ./
RUN rustup toolchain install
COPY . .
# The target cache is keyed per PHP image: crates built against one PHP's
# headers must not be reused with another's.
ARG PHP_IMAGE
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,id=ocean-ci-target-${PHP_IMAGE} \
    cargo fmt --all --check \
    && cargo clippy --locked --workspace --all-targets \
    && cargo test --locked --workspace
# pipefail, so an error from find fails the step instead of being hidden
# behind xargs' exit status.
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# composer.json must be valid JSON. Composer itself, and
# `composer validate --strict`, come with the first Composer dependency.
RUN php -r 'json_decode(file_get_contents("composer.json"), flags: JSON_THROW_ON_ERROR);'
# Every PHP file under the directories that exist; none exists yet.
RUN dirs=(); for d in src tests; do [[ -d $d ]] && dirs+=("$d"); done; \
    if (( ${#dirs[@]} )); then \
        find "${dirs[@]}" -name '*.php' -print0 \
        | xargs -0 -r -n 1 php -l -d display_errors=stderr >/dev/null; \
    fi
