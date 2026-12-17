#!/usr/bin/env bash
# Checks that each server image answers /hello and /json with exactly the
# bodies in bench/expected/, before it is benchmarked: stacks compared must
# do the same work.
#
#   bench/check.sh IMAGE...
#
# Needs the wrk image (docker/wrk.Dockerfile), which also carries curl.

set -euo pipefail

if (( $# == 0 )); then
    echo "usage: bench/check.sh IMAGE..." >&2
    exit 64
fi
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
network=ocean-bench
server=ocean-bench-check
wrk_image=ocean-wrk

stop_server() {
    docker rm -f "$server" >/dev/null 2>&1 || true
}
trap stop_server EXIT

docker network inspect "$network" >/dev/null 2>&1 \
    || docker network create "$network" >/dev/null

failed=0
for image in "$@"; do
    stop_server
    docker run -d --name "$server" --network "$network" "$image" >/dev/null
    image_failed=0
    for path in hello:hello.txt json:json.json; do
        url="http://$server:8080/${path%%:*}"
        expected="/expected/${path#*:}"
        if docker run --rm --network "$network" -v "$here/expected:/expected:ro" \
            --entrypoint sh "$wrk_image" -c \
            "curl -fsS --retry 30 --retry-delay 1 --retry-all-errors '$url' | cmp - '$expected'"; then
            echo "ok   $image /${path%%:*}"
        else
            echo "FAIL $image /${path%%:*}"
            image_failed=1
        fi
    done
    if (( image_failed )); then
        docker logs "$server" 2>&1 | tail -20
        failed=1
    fi
done
exit "$failed"
