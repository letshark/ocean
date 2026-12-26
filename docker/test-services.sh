#!/usr/bin/env bash
# Runs a command in the CI image against PostgreSQL and Redis. Both
# servers start pinned by digest, keep their data in memory, and share a
# network of their own with the command's container, a network with no
# route out. The command gets their URLs in OCEAN_TEST_PG and
# OCEAN_TEST_REDIS; then the containers and the network are removed,
# however the script ends.
#
#   docker build -f docker/ci.Dockerfile -t ocean-ci .
#   bash docker/test-services.sh ocean-ci [COMMAND...]
#
# Without a command, the tests that may need the servers run: the `ocean`
# extension's .phpt tests and PHPUnit. The CI build runs them too, without
# the variables, and they skip what needs a server.
#
# Needs docker. Exits with the command's status, 1 when a server does not
# start, 2 on a bad argument.
set -uo pipefail

usage="usage: bash docker/test-services.sh IMAGE [COMMAND...]"
image=${1:-}
[[ -n $image && $image != -* ]] || { echo "$usage" >&2; exit 2; }
shift
command=("$@")
if [ ${#command[@]} -eq 0 ]; then
    command=(sh -c 'NO_INTERACTION=1 php /usr/src/php/run-tests.php -q --show-diff crates/ocean-ext/phpt && phpunit')
fi

# Pinned by tag and by the digest of the multi-architecture index
# (ADR-0016). Bump a digest in its own commit; this script is the check.
postgres_image=postgres:18.7-trixie@sha256:5bf055c7e002b432aea71501b03b09c53097f68e4456a87529efb48637fae579
redis_image=redis:8.12.2-trixie@sha256:1a83f8503a70bf0197c8a1dbf96a12ade5954714e9170955cc6e9159431b7a71

# Throwaway credentials: the servers live for one run, on a network that
# only this run's containers join.
postgres_url=postgres://ocean:ocean@postgres:5432/ocean
redis_url=redis://redis:6379

run=ocean-test-services-$$-$RANDOM
label=ocean.test-services=$run
cleanup() {
    # A second Ctrl-C would stop the cleanup itself.
    trap '' INT TERM
    docker ps -aq --filter "label=$label" | xargs -r docker rm -f >/dev/null 2>&1
    docker network rm "$run" >/dev/null 2>&1
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

say() { echo "test-services: $*" >&2; }

docker network create --internal --label "$label" "$run" >/dev/null \
    || { say "cannot create the network $run"; exit 1; }

# max_connections: room for the drivers' tests, which open a hundred
# connections at once. No persistence for Redis: --save '' and no AOF.
docker run -d --name "$run-postgres" --network "$run" --network-alias postgres --label "$label" \
    --tmpfs /var/lib/postgresql \
    -e POSTGRES_USER=ocean -e POSTGRES_PASSWORD=ocean -e POSTGRES_DB=ocean \
    "$postgres_image" postgres -c max_connections=300 >/dev/null \
    || { say "cannot start PostgreSQL ($postgres_image)"; exit 1; }
docker run -d --name "$run-redis" --network "$run" --network-alias redis --label "$label" \
    "$redis_image" redis-server --save '' --appendonly no >/dev/null \
    || { say "cannot start Redis ($redis_image)"; exit 1; }

# Polls until the check passes, 30 s at most; then shows the server's log.
wait_ready() {
    local name=$1 container=$2
    shift 2
    for _ in $(seq 60); do
        "$@" >/dev/null 2>&1 && return 0
        sleep 0.5
    done
    say "$name is not ready after 30 s; its log:"
    docker logs --tail 20 "$container" >&2 2>&1
    return 1
}
# Over TCP: the image's entrypoint first runs a server for its setup that
# listens on the Unix socket only, then restarts it.
wait_ready PostgreSQL "$run-postgres" \
    docker exec "$run-postgres" pg_isready -h 127.0.0.1 -U ocean -d ocean || exit 1
wait_ready Redis "$run-redis" \
    bash -c '[ "$(docker exec "$0" redis-cli ping)" = PONG ]' "$run-redis" || exit 1
say "PostgreSQL and Redis are ready on $run"

# In the background, waited for: bash runs a trap only once the foreground
# command ends, and `wait` returns on a signal at once, so INT and TERM
# remove the command's container with the servers instead of waiting for
# it. The script's status is the command's.
docker run --rm --network "$run" --label "$label" \
    -e OCEAN_TEST_PG="$postgres_url" -e OCEAN_TEST_REDIS="$redis_url" \
    "$image" "${command[@]}" &
wait $!
