# syntax=docker/dockerfile:1
#
# CI build: fails if formatting, lints, tests, compilation, PHP syntax or
# composer.json fail.
#
#   docker build -f docker/ci.Dockerfile .

ARG PHP_IMAGE=php:8.5.12-cli-trixie
ARG RUST_IMAGE=rust:1.99.1-slim-trixie
ARG COMPOSER_IMAGE=composer:2.11.1

FROM ${RUST_IMAGE} AS rust
FROM ${COMPOSER_IMAGE} AS composer

# PHP is in the image because the runtime's integration tests spawn real
# PHP workers.
FROM ${PHP_IMAGE} AS ci
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH \
    RUSTFLAGS="-D warnings" \
    COMPOSER_ALLOW_SUPERUSER=1 \
    COMPOSER_CACHE_DIR=/var/cache/composer
# pipefail, so an error early in a pipe fails the step instead of being
# hidden behind the last command's exit status.
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# unzip: Composer extracts package archives with it (the image has no zip
# extension and no git).
RUN apt-get update \
    && apt-get install -y --no-install-recommends unzip \
    && rm -rf /var/lib/apt/lists/*
COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=composer /usr/bin/composer /usr/local/bin/composer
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
RUN composer validate --strict
# Every PHP file under the directories that exist.
RUN dirs=(); for d in src tests; do [[ -d $d ]] && dirs+=("$d"); done; \
    if (( ${#dirs[@]} )); then \
        find "${dirs[@]}" -name '*.php' -print0 \
        | xargs -0 -r -n 1 php -l -d display_errors=stderr >/dev/null; \
    fi
# A library commits no composer.lock, so CI resolves the newest allowed
# versions, as an application installing the package would.
RUN --mount=type=cache,target=/var/cache/composer \
    composer install --no-interaction --no-progress --prefer-dist
RUN vendor/bin/phpunit
