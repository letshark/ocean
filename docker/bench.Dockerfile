# syntax=docker/dockerfile:1@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
#
# The benchmark image: the runtime, built for release, serving the
# benchmark application (bench/app), built by sea build as an application
# would be, on the official PHP image with opcache and the tracing JIT, as
# every stack the gate compares.
#
#   docker build -f docker/bench.Dockerfile -t ocean-bench .
#   docker run --rm -p 8080:8080 --env=WORKERS=1 ocean-bench
#
# WORKERS sets the PHP workers, as for every compared stack; without it
# the runtime starts one per CPU it may use, and as many threads.

ARG PHP_IMAGE=php:8.5.12-cli-trixie@sha256:50956f094e90a716d43bea28087d447555ad80510e386ab8c9c10d8c70d781a9
ARG RUST_IMAGE=rust:1.99.1-slim-trixie@sha256:f6c4a35d21dbb3c89d7a8d056c193e94fc09037f2b58dd858b09c39a47dd02d7
ARG COMPOSER_IMAGE=composer:2.11.1@sha256:8de2184c6de224f4689e8f80ed5f5edaf0030b6b8b7839a22a2bcb6722ac87d0

FROM ${RUST_IMAGE} AS rust
FROM ${COMPOSER_IMAGE} AS composer

FROM ${PHP_IMAGE} AS build
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH \
    COMPOSER_ALLOW_SUPERUSER=1 \
    COMPOSER_ROOT_VERSION=1.x-dev
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# clang for bindgen: the `ocean` extension is built against this PHP's
# headers (ADR-0021).
RUN sed -i 's|http://deb.debian.org|https://deb.debian.org|' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends clang libclang-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=composer /usr/bin/composer /usr/local/bin/composer
WORKDIR /srv
COPY rust-toolchain.toml ./
# The pinned Rust image's rustup installs the toolchain; it does not
# update itself first.
RUN rustup set auto-self-update disable && rustup toolchain install
COPY . .
# Ocean's class map, as an application's `composer install` writes it.
RUN composer dump-autoload --no-dev --classmap-authoritative
# Release binaries and the extension, as shipped (fat LTO); the extension
# goes to /ext, laid out as the bench stage has it. Touching the sources
# first: see docker/ci.Dockerfile for why a shared target cache needs it.
ARG PHP_IMAGE
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/srv/target,id=ocean-bench-target-${PHP_IMAGE} \
    find crates stubs Cargo.toml Cargo.lock -type f -exec touch {} + \
    && cargo build --locked --release -p ocean-cli -p ocean-runtime -p ocean-ext \
    && cp target/release/sea target/release/ocean-runtime /usr/local/bin/ \
    && install -D -m 644 target/release/libocean.so "/ext$(php-config --extension-dir)/ocean.so" \
    && mkdir -p "/ext$PHP_INI_DIR/conf.d" \
    && echo 'extension=ocean' >"/ext$PHP_INI_DIR/conf.d/docker-php-ext-ocean.ini"
# Gate 1 included: the application builds only if it passes the check.
RUN cd bench/app && sea build --include /srv/src

FROM ${PHP_IMAGE} AS bench
# Long-running CLI workers: opcache and the tracing JIT, with the same
# settings as every compared stack.
RUN printf '%s\n' \
        'opcache.enable=1' \
        'opcache.enable_cli=1' \
        'opcache.jit=tracing' \
        'opcache.jit_buffer_size=64M' \
        > "$PHP_INI_DIR/conf.d/zz-ocean-bench.ini"
COPY --from=build /usr/local/bin/ocean-runtime /usr/local/bin/ocean-runtime
COPY --from=build /ext/ /
# The layout the artifact was built in: its worker loads
# ../vendor/autoload.php, which loads /srv/vendor/autoload.php.
COPY --from=build /srv/vendor /srv/vendor
COPY --from=build /srv/src /srv/src
COPY --from=build /srv/bench/app /srv/bench/app
EXPOSE 8080
CMD ["sh", "-c", "exec ocean-runtime --artifact=/srv/bench/app/build --listen=0.0.0.0:8080 ${WORKERS:+--workers=$WORKERS}"]
