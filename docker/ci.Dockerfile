# syntax=docker/dockerfile:1@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
#
# CI build: fails if formatting, lints, tests, compilation, PHP syntax or
# composer.json fail.
#
#   docker build -f docker/ci.Dockerfile .
#
# The `ocean` extension's tests under valgrind (slow, opt-in):
#
#   docker build -f docker/ci.Dockerfile --target memcheck .
#
# On a host that cannot reach phar.phpunit.de, put phpunit-13.4.7.phar in
# a directory and pass it as the `phpunit` stage; the checksum is still
# verified:
#
#   docker build --build-context phpunit=DIR -f docker/ci.Dockerfile .

# Pinned by tag and by the digest of the multi-architecture index
# (ADR-0016), so a rebuilt tag cannot change the build. Bump a digest in
# its own commit; the build is the check.
ARG PHP_IMAGE=php:8.5.12-cli-trixie@sha256:50956f094e90a716d43bea28087d447555ad80510e386ab8c9c10d8c70d781a9
ARG RUST_IMAGE=rust:1.99.1-slim-trixie@sha256:f6c4a35d21dbb3c89d7a8d056c193e94fc09037f2b58dd858b09c39a47dd02d7
ARG COMPOSER_IMAGE=composer:2.11.1@sha256:8de2184c6de224f4689e8f80ed5f5edaf0030b6b8b7839a22a2bcb6722ac87d0
ARG PHPUNIT_VERSION=13.4.7
ARG PHPUNIT_SHA256=da5986f40f1408a175421587fdbf9339713b29cf7c9abeef395ee0f78ebc1a49

FROM ${RUST_IMAGE} AS rust
FROM ${COMPOSER_IMAGE} AS composer

# PHPUnit as the official PHAR, a single file with its dependencies
# inside, so the build does not download 26 packages from GitHub, which
# some hosts block. Development only: nothing in src/ uses it, and workers
# never load it. Release signature checked on 2026-11-16: good signature
# from Sebastian Bergmann, key D840 6D0D 8294 7747 2937 7831 4AA3 9408
# 6372 C20A. This stage can be replaced with --build-context (see above).
FROM scratch AS phpunit
ARG PHPUNIT_VERSION
ARG PHPUNIT_SHA256
ADD --checksum=sha256:${PHPUNIT_SHA256} \
    https://phar.phpunit.de/phpunit-${PHPUNIT_VERSION}.phar /phpunit-${PHPUNIT_VERSION}.phar

# PHP is in the image because the runtime's integration tests spawn real
# PHP workers.
FROM ${PHP_IMAGE} AS ci
# COMPOSER_ROOT_VERSION: .git is not in the build context, so Composer
# cannot read the version from the branch.
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH \
    RUSTFLAGS="-D warnings" \
    COMPOSER_ALLOW_SUPERUSER=1 \
    COMPOSER_ROOT_VERSION=1.x-dev
# pipefail, so an error early in a pipe fails the step instead of being
# hidden behind the last command's exit status.
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# clang for bindgen, which generates the `ocean` extension's bindings from
# this image's PHP headers (ADR-0021); run-tests.php for its .phpt tests,
# from the PHP sources the image carries.
#
# pcntl for the scheduler's .phpt tests of signals and fork (ADR-0004
# point 4, ADR-0021 point 6), in this image only: the production images
# and workers do not use it. docker-php-ext-install removes the PHP
# sources it extracted, so it runs before they are extracted for good.
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang libclang-dev $PHPIZE_DEPS \
    && docker-php-ext-install pcntl \
    && rm -rf /var/lib/apt/lists/* \
    && docker-php-source extract
COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=composer /usr/bin/composer /usr/local/bin/composer
# Checked again here, because a --build-context directory bypasses the
# ADD --checksum of the `phpunit` stage.
ARG PHPUNIT_VERSION
ARG PHPUNIT_SHA256
COPY --from=phpunit --chmod=755 /phpunit-${PHPUNIT_VERSION}.phar /usr/local/bin/phpunit
RUN echo "${PHPUNIT_SHA256}  /usr/local/bin/phpunit" | sha256sum --check --strict
WORKDIR /src
COPY rust-toolchain.toml ./
# The pinned Rust image's rustup installs the toolchain; it does not
# update itself first.
RUN rustup set auto-self-update disable && rustup toolchain install
COPY . .
RUN composer validate --strict
# Every PHP file under the directories that exist.
RUN dirs=(); for d in src stubs tests; do [[ -d $d ]] && dirs+=("$d"); done; \
    if (( ${#dirs[@]} )); then \
        find "${dirs[@]}" -name '*.php' -print0 \
        | xargs -0 -r -n 1 php -l -d display_errors=stderr >/dev/null; \
    fi
# The class map for src/ and tests/php/; no package is downloaded. Before
# the Rust tests, whose PHP workers load the framework through it.
# --dev: without an earlier `composer install`, dump-autoload would leave
# out autoload-dev (tests/php/). --strict-psr fails on a class outside its
# PSR-4 path (it needs the optimized class map).
RUN composer dump-autoload --dev --optimize --strict-psr
# The target cache is keyed per PHP image: crates built against one PHP's
# headers must not be reused with another's.
#
# Cargo decides whether a workspace crate is fresh by comparing its
# sources' modification times with the cached artifacts. The cache is
# shared by every build on a host, including builds of other trees (a
# copy with a deliberate defect, another branch), so a source older than
# such an artifact would reuse code that is not in this tree. Touching
# every workspace source first makes the workspace crates always rebuild;
# third-party crates stay cached, fingerprinted by their versions.
#
# The `ocean` extension is linted a second time with its conformance
# probes, then built with them and loaded through an .ini before the
# tests: every worker needs it at Ocean's version (ADR-0021), those of the
# runtime's and sea dev's tests too, and its .phpt tests need the probes
# (crates/ocean-ext). The build is copied out of the cache mount, which
# later steps cannot see.
#
# Then the licences of every crate the shipped binaries (`sea`, the
# runtime and the extension) and the analyzer they embed are built from:
# permissive only, a few more for build-time crates (docker/licenses.php,
# ADR-0008).
ARG PHP_IMAGE
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,id=ocean-ci-target-${PHP_IMAGE} \
    find crates stubs Cargo.toml Cargo.lock -type f -exec touch {} + \
    && cargo fmt --all --check \
    && cargo clippy --locked --workspace --all-targets \
    && cargo clippy --locked -p ocean-ext --all-targets --features probes \
    && cargo build --locked -p ocean-ext --features probes \
    && install -D target/debug/libocean.so /opt/ocean-ext/ocean.so \
    && echo 'extension=/opt/ocean-ext/ocean.so' >"$PHP_INI_DIR/conf.d/ocean.ini" \
    && php -r 'exit(phpversion("ocean") === false ? 1 : 0);' \
    && cargo test --locked --workspace --no-fail-fast \
    && cargo metadata --locked --format-version 1 >/tmp/metadata.json \
    && php docker/licenses.php /tmp/metadata.json ocean-analyzer ocean-cli ocean-runtime ocean-ext
# The extension's .phpt tests, with the extension the .ini loads.
RUN NO_INTERACTION=1 php /usr/src/php/run-tests.php -q --show-diff crates/ocean-ext/phpt
RUN phpunit
# The benchmark harness's parsers, against recorded wrk output and cgroup
# trees (bench/fixtures).
RUN bash bench/test-lib.sh

# Opt-in: the extension's .phpt tests under valgrind, for leaks and invalid
# memory access at the Rust <-> Zend boundary (ADR-0021). Slow, so not the
# default. run-tests.php starts `valgrind -q` without --leak-check=full,
# which reports invalid access but no leaks; VALGRIND_OPTS adds leak
# detection (spike S1, finding 14). A child of pcntl_fork() inherits
# allocations that only the parent's runtime points to, so valgrind stays
# silent in it until it execs (spike S3, step 7).
#
#   docker build -f docker/ci.Dockerfile --target memcheck .
FROM ci AS memcheck
RUN apt-get update \
    && apt-get install -y --no-install-recommends valgrind \
    && rm -rf /var/lib/apt/lists/*
RUN NO_INTERACTION=1 \
    VALGRIND_OPTS="--leak-check=full --show-leak-kinds=definite --errors-for-leak-kinds=definite --child-silent-after-fork=yes" \
    php /usr/src/php/run-tests.php -q -m --show-diff crates/ocean-ext/phpt

# The default target, so it must stay the last stage: the CI build above,
# without valgrind.
FROM ci
