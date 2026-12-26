#!/usr/bin/env bash
# Checks an application image built on a production image (ADR-0016):
# docker/app.Dockerfile's, or an application's that serves the same
# routes. Every container runs hardened: read-only root file system with
# a tmpfs /tmp, all capabilities dropped, no-new-privileges, pinned to a
# CPU set.
#
#   bash docker/check-image.sh IMAGE [--variant=distroless|slim] [--starts=N] [--cpus=LIST] [--reference=IMAGE]
#
# --variant is the base the image was built on [distroless]; it sets the
# size and package limits and whether a shell may be there. --cpus is the
# container's CPU set [0-1]; the runtime starts one worker per CPU in it.
# --reference is an image with the PHP the production images were made
# from [ocean:build]: the image's PHP must load exactly its modules.
#
# 0. PHP: the reference's version and modules, the `ocean` extension at
#    the runtime's version (ADR-0021), the JIT on, no warning at start (a
#    production image that lost a file fails here).
# 1. Routes: /hello, /json and /sleep answered by PHP, /healthz and
#    /readyz by the runtime; nothing in the log that looks like a PHP
#    warning or error.
# 2. Users and workers: the image's user is numeric and not root, no
#    process in the container is root, and one PHP worker runs per CPU.
# 3. Health: `ocean-runtime health` passes, fails on a 404, and Docker
#    reports the container healthy.
# 4. Graceful stop: requests in flight when docker stop sends SIGTERM all
#    complete, and the container exits with 0 well within the timeout.
# 5. Start: median and p95 over N starts, from `docker run` to the first
#    200 from PHP.
# 6. Size on disk, installed packages, and a shell and package manager
#    only in slim.
#
# Needs docker, curl and GNU tar. Exits 0 when every check passes, 1 when
# one fails, 2 on a bad argument.
set -uo pipefail

usage="usage: bash docker/check-image.sh IMAGE [--variant=distroless|slim] [--starts=N] [--cpus=LIST] [--reference=IMAGE]"
image=${1:-}
[[ -n $image && $image != --* ]] || { echo "$usage" >&2; exit 2; }
variant=distroless
starts=20
cpus=0-1
reference=ocean:build
for arg in "${@:2}"; do
    case $arg in
        --variant=distroless | --variant=slim) variant=${arg#*=} ;;
        --starts=*) starts=${arg#*=} ;;
        --cpus=*) cpus=${arg#*=} ;;
        --reference=*) reference=${arg#*=} ;;
        *) echo "unknown argument $arg" >&2; echo "$usage" >&2; exit 2 ;;
    esac
done
[[ $starts =~ ^[1-9][0-9]*$ ]] || { echo "--starts must be at least 1" >&2; exit 2; }
[[ $cpus =~ ^[0-9]+(-[0-9]+)?(,[0-9]+(-[0-9]+)?)*$ ]] || { echo "bad --cpus $cpus" >&2; exit 2; }

# Limits on disk, with room for an application's code (ADR-0016: under
# 100 MB for the production image). slim keeps Debian's packages.
case $variant in
    distroless) max_mb=100 max_packages=20 shell=no ;;
    slim) max_mb=160 max_packages=100 shell=yes ;;
esac

# The number of CPUs in a list such as 0-3 or 0,2,4-5.
cpu_count=0
IFS=, read -ra ranges <<<"$cpus"
for range in "${ranges[@]}"; do
    if [[ $range == *-* ]]; then
        cpu_count=$((cpu_count + ${range#*-} - ${range%-*} + 1))
    else
        cpu_count=$((cpu_count + 1))
    fi
done

failures=0
pass() { echo "ok    $*"; }
fail() { echo "FAIL  $*"; failures=$((failures + 1)); }
check() { local label=$1; shift; if "$@"; then pass "$label"; else fail "$label"; fi; }

scratch=$(mktemp -d)
# Every container of this run carries its label, so the EXIT trap removes
# them all however the script ends: a failed start, an early exit, or a
# signal (INT and TERM exit through it too).
run_label=ocean.check-image=$$-$RANDOM
cleanup() {
    # A second Ctrl-C would stop the cleanup itself.
    trap '' INT TERM
    docker ps -aq --filter "label=$run_label" | xargs -r docker rm -f >/dev/null 2>&1
    rm -rf "$scratch"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
hardened=(--read-only --tmpfs /tmp:rw,noexec,nosuid,size=64m --cap-drop ALL
    --security-opt no-new-privileges --label "$run_label")

start() { docker run -d "${hardened[@]}" --cpuset-cpus="$cpus" -p 127.0.0.1::8080 "$@" "$image"; }
# Empty for a container that has stopped.
port() { docker port "$1" 8080/tcp 2>/dev/null | head -1 | sed 's/.*://'; }
now_ms() { echo $(($(date +%s%N) / 1000000)); }
status_of() { curl -s -o /dev/null -w '%{http_code}' --max-time 5 "$1"; }

# Polls URL until it answers 200; prints the milliseconds since $2.
wait_ready() {
    local url=$1 since=$2 deadline=$(($(now_ms) + 10000))
    until [ "$(curl -s -o /dev/null -w '%{http_code}' --max-time 1 "$url")" = 200 ]; do
        [ "$(now_ms)" -lt "$deadline" ] || return 1
        sleep 0.01
    done
    echo $(($(now_ms) - since))
}

echo "image $image ($variant, CPUs $cpus)"

# 0: PHP as the workers get it, with the same hardening.
php_run() { docker run --rm "${hardened[@]}" --entrypoint /usr/local/bin/php "$@" 2>&1; }
want_version=$(docker run --rm --entrypoint php "$reference" -r 'echo PHP_VERSION;' 2>&1)
check "PHP is $want_version, as in $reference" test "$(php_run "$image" -r 'echo PHP_VERSION;')" = "$want_version"
docker run --rm --entrypoint php "$reference" -m >"$scratch/modules.want" 2>&1
php_run "$image" -m >"$scratch/modules.got"
check "PHP loads exactly the modules of $reference ($(grep -c . "$scratch/modules.want") lines)" \
    diff "$scratch/modules.want" "$scratch/modules.got"
runtime_version=$(docker run --rm "${hardened[@]}" "$image" --version 2>&1)
runtime_version=${runtime_version#ocean-runtime }
extension_version=$(php_run "$image" -r 'echo phpversion("ocean");')
check "the ocean extension is loaded at the runtime's version ($runtime_version, got $extension_version)" \
    test -n "$runtime_version" -a "$extension_version" = "$runtime_version"
check "the JIT is on" test "$(php_run "$image" -r 'echo var_export(opcache_get_status(false)["jit"]["on"] ?? false, true);')" = true
check "PHP starts without warnings" test "$(php_run "$image" -r 'echo 1;')" = 1

# 1-3: one container for routes, users, workers and health.
begin=$(now_ms)
container=$(start) || { fail "the container starts"; exit 1; }
base="http://127.0.0.1:$(port "$container")"
if ! wait_ready "$base/hello" "$begin" >/dev/null; then
    fail "serves /hello within 10 s"
    docker logs "$container" 2>&1 | tail -20
    exit 1
fi
check "/hello answers Hello, World!" test "$(curl -s "$base/hello")" = "Hello, World!"
json=$(curl -s -D "$scratch/json.head" "$base/json")
check "/json answers from PHP $want_version with the JIT on" \
    test "$json" = "{\"message\":\"Hello, World!\",\"php\":\"$want_version\",\"jit\":true}"
check "/json is application/json" grep -qi '^content-type: application/json' "$scratch/json.head"
check "/sleep/10 answers slept" test "$(curl -s "$base/sleep/10")" = slept
check "/healthz answers 200" test "$(status_of "$base/healthz")" = 200
check "/readyz answers 200" test "$(status_of "$base/readyz")" = 200
user=$(docker inspect -f '{{.Config.User}}' "$image")
check "the image's user is numeric and not root ($user)" \
    bash -c '[[ $0 =~ ^[0-9]+(:[0-9]+)?$ ]] && [ "${0%%:*}" != 0 ]' "$user"
# docker top needs the pid column; a failing call must fail the check, not
# pass it.
processes=$(docker top "$container" -o pid,uid,args) || processes=""
check "the container's processes are listed" test -n "$processes"
check "no process in the container runs as root" \
    bash -c '[ -n "$0" ] && ! awk "NR > 1 { print \$2 }" <<<"$0" | grep -qx 0' "$processes"
workers=$(awk 'NR > 1 && $3 ~ /(^|\/)php$/ && /worker\.php/' <<<"$processes" | wc -l)
check "one PHP worker per CPU ($cpu_count, found $workers)" test "$workers" -eq "$cpu_count"
check "ocean-runtime health passes" docker exec "$container" /usr/local/bin/ocean-runtime health
docker exec "$container" /usr/local/bin/ocean-runtime health --path=/missing >"$scratch/health" 2>&1
code=$?
check "ocean-runtime health fails on a 404 (exit $code: $(cat "$scratch/health"))" \
    bash -c '[ "$0" = 1 ] && grep -q "answered 404" "$1"' "$code" "$scratch/health"
health=starting
for _ in $(seq 30); do
    health=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$container")
    [ "$health" = starting ] || break
    sleep 1
done
check "Docker reports the container healthy ($health)" test "$health" = healthy
check "no PHP warning or error in the log" \
    bash -c '! docker logs "$0" 2>&1 | grep -qiE "(warning|fatal|error|deprecated):"' "$container"
docker rm -f "$container" >/dev/null

# 4: graceful stop with one request in flight per worker.
container=$(start)
base="http://127.0.0.1:$(port "$container")"
wait_ready "$base/hello" "$(now_ms)" >/dev/null
for i in $(seq "$cpu_count"); do
    curl -s --max-time 15 "$base/sleep/2000" >"$scratch/inflight-$i" &
done
sleep 0.5
stop_begin=$(now_ms)
docker stop -t 10 "$container" >/dev/null
stop_ms=$(($(now_ms) - stop_begin))
wait
answered=0
for i in $(seq "$cpu_count"); do
    [ "$(cat "$scratch/inflight-$i")" = slept ] && answered=$((answered + 1))
done
check "requests in flight complete during the stop ($answered of $cpu_count)" test "$answered" -eq "$cpu_count"
code=$(docker inspect -f '{{.State.ExitCode}}' "$container")
check "the container exits with 0 (got $code)" test "$code" -eq 0
check "the stop takes less than the 10 s timeout (${stop_ms} ms)" test "$stop_ms" -lt 9000
docker rm -f "$container" >/dev/null

# 5: start time.
times=()
for _ in $(seq "$starts"); do
    begin=$(now_ms)
    container=$(start)
    elapsed=$(wait_ready "http://127.0.0.1:$(port "$container")/hello" "$begin") || elapsed=99999
    times+=("$elapsed")
    docker rm -f "$container" >/dev/null
done
sorted=$(printf '%s\n' "${times[@]}" | sort -n)
median=$(sed -n "$(( (starts + 1) / 2 ))p" <<<"$sorted")
p95=$(sed -n "$(( (starts * 95 + 99) / 100 ))p" <<<"$sorted")
check "starts in under 1 s: median ${median} ms, p95 ${p95} ms, max $(tail -1 <<<"$sorted") ms over $starts starts" \
    test "$median" -lt 1000 -a "$p95" -lt 2000

# 6: what the image holds, from its exported file system.
probe=$(docker create --label "$run_label" "$image")
docker export "$probe" >"$scratch/rootfs.tar"
bytes=$(wc -c <"$scratch/rootfs.tar")
tar -tf "$scratch/rootfs.tar" >"$scratch/files"
if grep -qx 'var/lib/dpkg/status' "$scratch/files"; then
    packages=$(tar -xOf "$scratch/rootfs.tar" var/lib/dpkg/status | grep -c '^Package:')
else
    packages=$(grep -cE '^var/lib/dpkg/status\.d/[^/.]+$' "$scratch/files")
fi
check "$((bytes / 1000000)) MB on disk, at most $max_mb" test "$bytes" -le $((max_mb * 1000000))
check "$packages packages, at most $max_packages" test "$packages" -le "$max_packages"
tools=$(grep -cE '^(usr/)?bin/(sh|bash|dash|apt|apt-get|dpkg)$' "$scratch/files")
if [ "$shell" = yes ]; then
    check "a shell and package manager are there ($tools)" test "$tools" -gt 0
else
    check "no shell or package manager ($tools found)" test "$tools" -eq 0
fi

echo "$failures failures"
exit $((failures > 0))
