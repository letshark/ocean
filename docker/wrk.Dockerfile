# The benchmarks' load generator: wrk from Debian, plus curl, which checks
# what each stack answers (bench/check.sh).
#
#   docker build -f docker/wrk.Dockerfile -t ocean-wrk .
#
# The base is pinned by tag and by the digest of its multi-architecture
# index (ADR-0016), and wrk by its package version, so a rebuild measures
# with the same tool; a version Debian no longer serves fails the build.

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
RUN apt-get update \
    && apt-get install -y --no-install-recommends wrk=4.1.0-4+b1 curl ca-certificates \
    && rm -rf /var/lib/apt/lists/*
ENTRYPOINT ["wrk"]
