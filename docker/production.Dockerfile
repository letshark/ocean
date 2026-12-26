# syntax=docker/dockerfile:1@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
#
# The production images (ADR-0016). An application is built on `build`
# and runs on `runtime`, or on `slim` where a shell is required:
#
#   docker build -f docker/production.Dockerfile --target runtime -t ocean:runtime .
#   docker build -f docker/production.Dockerfile --target slim -t ocean:slim .
#   docker build -f docker/production.Dockerfile --target build -t ocean:build .
#
# - runtime: distroless (glibc, CA certificates, tzdata; no shell, no
#   package manager), with the runtime, PHP's binary, its extensions and
#   their shared libraries, the `ocean` extension every worker loads
#   (ADR-0021), and docker/production.ini. No application.
# - slim: Debian slim with the same files, and a shell and apt.
# - build: the official PHP image with Composer, sea, the runtime and the
#   `ocean` extension, to build an application in and to run `sea dev` on
#   one mounted (below).
#   It runs nothing in production.
#
# Both runtime images run as uid and gid 65532, need no capability, and
# work with a read-only root file system. An application's image copies
# its `src/`, `vendor/` and `build/` to /app, owned by root:
#
#   FROM ocean:build AS build
#   COPY composer.json composer.lock ./
#   RUN composer install --no-dev --classmap-authoritative --no-interaction
#   COPY src ./src
#   RUN composer dump-autoload --no-dev --classmap-authoritative && sea build
#
#   FROM ocean:runtime
#   COPY --from=build /app/vendor /app/vendor
#   COPY --from=build /app/src /app/src
#   COPY --from=build /app/build /app/build
#
# docker/app.Dockerfile builds one so, and docker/check-image.sh checks
# it. The runtime starts one PHP worker per CPU the container may use;
# arguments after the image name replace `--artifact=/app/build`, so they
# repeat it:
#
#   docker run --read-only --tmpfs /tmp --cap-drop ALL -p 8080:8080 IMAGE
#   docker run ... IMAGE --artifact=/app/build --workers=4
#
# Every base is pinned by tag and by the digest of its multi-architecture
# index; no stage names an architecture, so amd64 and arm64 each build
# natively from this file (ADR-0016). Bump a digest in its own commit; the
# build and docker/check-image.sh are the check.
#
# The three images carry the OCI labels: `source`, which links the GHCR
# package to the repository, `version`, `revision` and `licenses`. The
# release workflow passes the version (0.1.1, without the tag's v) and
# the commit; a local build leaves both empty:
#
#   docker build ... --build-arg VERSION=0.1.1 --build-arg REVISION="$(git rev-parse HEAD)" .
#
# An application's image inherits them; its own LABELs replace them.

ARG VERSION=""
ARG REVISION=""
ARG PHP_IMAGE=php:8.5.12-cli-trixie@sha256:50956f094e90a716d43bea28087d447555ad80510e386ab8c9c10d8c70d781a9
ARG RUST_IMAGE=rust:1.99.1-slim-trixie@sha256:f6c4a35d21dbb3c89d7a8d056c193e94fc09037f2b58dd858b09c39a47dd02d7
ARG COMPOSER_IMAGE=composer:2.11.1@sha256:8de2184c6de224f4689e8f80ed5f5edaf0030b6b8b7839a22a2bcb6722ac87d0
ARG DISTROLESS_IMAGE=gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
ARG SLIM_IMAGE=debian:trixie-slim@sha256:353279db7fe205451ab3aaf24621c31ce51c344b72fc8a1e9e8003dc03833747

FROM ${RUST_IMAGE} AS rust
FROM ${COMPOSER_IMAGE} AS composer
FROM ${DISTROLESS_IMAGE} AS distroless
FROM ${SLIM_IMAGE} AS debian-slim

# The release binaries, as shipped (fat LTO), without their symbols. The
# runtime needs no PHP to build; sea embeds the declarations of src/Lint
# and the extension's stubs (stubs/ocean.php).
FROM ${RUST_IMAGE} AS binaries
WORKDIR /src
COPY rust-toolchain.toml ./
# The pinned Rust image's rustup installs the toolchain; it does not
# update itself first.
RUN rustup set auto-self-update disable && rustup toolchain install
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY src ./src
COPY stubs ./stubs
# Touching the sources first: see docker/ci.Dockerfile for why a shared
# target cache needs it.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,id=ocean-production-target \
    find crates stubs Cargo.toml Cargo.lock -type f -exec touch {} + \
    && CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --locked --release -p ocean-cli -p ocean-runtime \
    && mkdir /out \
    && cp target/release/sea target/release/ocean-runtime /out/

# The `ocean` extension every worker loads (ADR-0021), built as shipped
# against this PHP's headers, which ext-php-rs reads through `php` and
# php-config, with clang for bindgen. A stage of its own: the Rust stage
# has no PHP, and none of this stage reaches an image but /out, which
# holds the extension in PHP's extension directory and the .ini that
# loads it, laid out as the images have them. The target cache is keyed
# by the PHP image, as in docker/ci.Dockerfile.
FROM ${PHP_IMAGE} AS extension
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
RUN sed -i 's|http://deb.debian.org|https://deb.debian.org|' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends clang libclang-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo
WORKDIR /src
COPY rust-toolchain.toml ./
RUN rustup set auto-self-update disable && rustup toolchain install
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY src ./src
ARG PHP_IMAGE
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,id=ocean-production-extension-${PHP_IMAGE} \
    find crates Cargo.toml Cargo.lock -type f -exec touch {} + \
    && CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --locked --release -p ocean-ext \
    && install -D -m 644 target/release/libocean.so "/out$(php-config --extension-dir)/ocean.so" \
    && mkdir -p "/out$PHP_INI_DIR/conf.d" \
    && echo 'extension=ocean' >"/out$PHP_INI_DIR/conf.d/docker-php-ext-ocean.ini"

# Only what runs, gathered in /rootfs: the runtime, PHP's binary, its
# extensions and configuration, and the shared libraries ldd finds for
# them, but glibc's and libgcc's, which the bases bring. Not copied:
# php-cgi, phpdbg, phpize, headers, PHP's source, PEAR, and the sample
# php.ini files. Each library goes to the directory ldd reports
# (/lib/x86_64-linux-gnu, /lib/aarch64-linux-gnu), under /usr: Debian
# merges /lib into /usr/lib and the bases keep /lib as a symlink.
FROM ${PHP_IMAGE} AS files
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
COPY --from=binaries /out/ocean-runtime /usr/local/bin/ocean-runtime
COPY --from=extension /out/ /
COPY docker/production.ini /usr/local/etc/php/conf.d/zz-ocean.ini
# The libraries copied were built against this image's glibc: a base's
# must not be older. A digest bump that breaks this fails here.
COPY --from=distroless /var/lib/dpkg/status.d/libc6 /tmp/glibc/distroless
COPY --from=debian-slim /var/lib/dpkg/status /tmp/glibc/slim
RUN set -eu; \
    ours=$(dpkg-query -W -f '${Version}' libc6); \
    for base in distroless slim; do \
        theirs=$(awk '/^Package: libc6$/ { found = 1 } found && /^Version: / { print $2; exit }' "/tmp/glibc/$base"); \
        dpkg --compare-versions "$theirs" ge "$ours" \
            || { echo "the $base base has glibc $theirs, older than PHP's $ours" >&2; exit 1; }; \
    done; \
    root=/rootfs; \
    extensions=$(php-config --extension-dir); \
    mkdir -p "$root/usr/local/bin" "$root/usr/local/etc" "$root$extensions" "$root/app"; \
    cp /usr/local/bin/php /usr/local/bin/ocean-runtime "$root/usr/local/bin/"; \
    cp "$extensions"/*.so "$root$extensions/"; \
    cp -r /usr/local/etc/php "$root/usr/local/etc/"; \
    rm "$root/usr/local/etc/php/php.ini-development" "$root/usr/local/etc/php/php.ini-production"; \
    for binary in /usr/local/bin/php /usr/local/bin/ocean-runtime "$extensions"/*.so; do \
        ldd "$binary" | awk '$2 == "=>" && $3 ~ /^\// { print $3 }'; \
    done | sort -u | while read -r library; do \
        case $(basename "$library") in \
            libc.so.6|libm.so.6|libresolv.so.2|libgcc_s.so.1) continue ;; \
        esac; \
        directory=$(dirname "$library"); \
        directory="$root/usr${directory#/usr}"; \
        mkdir -p "$directory"; \
        cp -L "$library" "$directory/"; \
    done

# Building an application, and developing one: PHP as the runtime images
# have it, Composer, sea, and the runtime `sea dev` starts beside it.
# unzip, from Debian over HTTPS, lets Composer unpack packages (the PHP
# image has no zip extension). COMPOSER_HOME is in /tmp, so Composer runs
# as any user, such as the host's owner of a mounted application:
#
#   docker run --rm -it --user "$(id -u):$(id -g)" -v "$PWD:/app" -p 8080:8080 \
#     ocean:build sea dev -- --listen=0.0.0.0:8080
FROM ${PHP_IMAGE} AS build
RUN sed -i 's|http://deb.debian.org|https://deb.debian.org|' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends unzip=6.0-29+deb13u1 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=composer /usr/bin/composer /usr/local/bin/composer
COPY --from=binaries /out/sea /out/ocean-runtime /usr/local/bin/
COPY --from=extension /out/ /
ENV COMPOSER_ALLOW_SUPERUSER=1 \
    COMPOSER_HOME=/tmp/composer
WORKDIR /app
EXPOSE 8080
# Last, so another version or revision rebuilds no layer.
ARG VERSION
ARG REVISION
LABEL org.opencontainers.image.source="https://github.com/letshark/ocean" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.licenses="MIT"

# Debian slim and the same files: a shell and apt, for debugging in
# place. The user and group 65532 are created as distroless has them.
# Debian slim has no CA certificates, so PHP's are copied.
FROM ${SLIM_IMAGE} AS slim
RUN groupadd --system --gid 65532 nonroot \
    && useradd --system --uid 65532 --gid 65532 --no-create-home --home-dir /nonexistent \
        --shell /usr/sbin/nologin nonroot
COPY --from=files /rootfs/ /
COPY --from=files /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
WORKDIR /app
USER 65532:65532
EXPOSE 8080
# docker stop sends SIGTERM: the runtime stops accepting, lets open
# connections finish (5 s at most, --drain-timeout), then stops the
# workers (2 s), within Docker's default stop timeout of 10 s.
STOPSIGNAL SIGTERM
# Healthy once a PHP worker is ready (/readyz). The runtime listens on
# 8080 unless --listen says otherwise; then the check needs --address.
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/ocean-runtime", "health"]
ENTRYPOINT ["/usr/local/bin/ocean-runtime"]
CMD ["--artifact=/app/build"]
ARG VERSION
ARG REVISION
LABEL org.opencontainers.image.source="https://github.com/letshark/ocean" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.licenses="MIT"

# Distroless: the default target. Its CA certificates are its own.
FROM distroless AS runtime
COPY --from=files /rootfs/ /
WORKDIR /app
USER 65532:65532
EXPOSE 8080
STOPSIGNAL SIGTERM
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/ocean-runtime", "health"]
ENTRYPOINT ["/usr/local/bin/ocean-runtime"]
CMD ["--artifact=/app/build"]
ARG VERSION
ARG REVISION
LABEL org.opencontainers.image.source="https://github.com/letshark/ocean" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.licenses="MIT"
