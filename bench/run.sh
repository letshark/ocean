#!/usr/bin/env bash
# One benchmark run: wrk against one server image on this machine,
# reporting requests per second, p50/p99 latency, errors, CPU per request
# and memory. Every stack is measured with the same script and settings.
# CPU and memory come from the server container's cgroup (v2 or v1): the
# runtime and its PHP workers together.
#
#   bench/run.sh --name=ocean --image=ocean-bench --paths="/hello /json"
#
# Options [defaults: the benchmark gate's, one core for the server]:
#   --name=NAME          label in the report [ocean]
#   --image=IMAGE        server image, listening on port 8080 [ocean-bench]
#   --command="CMD ..."  server command instead of the image's CMD [none]
#   --env=NAME=VALUE     environment variable for the server; repeatable
#                        (every stack reads WORKERS) [none]
#   --paths="P ..."      paths to measure, in order [/hello /json]
#   --server-cpus=LIST   cpuset for the server [0]
#   --wrk-cpus=LIST      cpuset for wrk [1]
#   --threads=N          wrk threads [1]
#   --connections=N      wrk connections, kept alive [100]
#   --duration=SECONDS   measured run per path [30]
#   --warmup=SECONDS     unmeasured run per path before it [10]
#   --out=DIR            report directory [bench-results]
#
# Needs the wrk image: docker build -f docker/wrk.Dockerfile -t ocean-wrk .
# The host must stay awake and should be idle; results are only comparable
# between runs on the same machine. Exit code 2 means an invalid run: the
# wall clock was stepped while wrk was measuring.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/lib.sh"

name=ocean
image=ocean-bench
command=""
env=()
paths="/hello /json"
server_cpus=0
wrk_cpus=1
threads=1
connections=100
duration=30
warmup=10
out=bench-results

for arg in "$@"; do
    case "$arg" in
        --name=*) name=${arg#*=} ;;
        --image=*) image=${arg#*=} ;;
        --command=*) command=${arg#*=} ;;
        --env=*=*) env+=("${arg#*=}") ;;
        --paths=*) paths=${arg#*=} ;;
        --server-cpus=*) server_cpus=${arg#*=} ;;
        --wrk-cpus=*) wrk_cpus=${arg#*=} ;;
        --threads=*) threads=${arg#*=} ;;
        --connections=*) connections=${arg#*=} ;;
        --duration=*) duration=${arg#*=} ;;
        --warmup=*) warmup=${arg#*=} ;;
        --out=*) out=${arg#*=} ;;
        *) echo "unknown argument: $arg" >&2; exit 64 ;;
    esac
done

network=ocean-bench
server=ocean-bench-server
# Largest wall-clock step tolerated during a measured run.
MAX_CLOCK_STEP_MS=50
wrk_image=ocean-wrk

stop_server() {
    docker rm -f "$server" >/dev/null 2>&1 || true
}
trap stop_server EXIT

run_wrk() {
    docker run --rm --network "$network" --cpuset-cpus="$wrk_cpus" "$wrk_image" "$@"
}

# Prints "cpu_usec memory_bytes peak_bytes" for the server's cgroup (v2 or
# v1, read from inside the container).
cgroup_sample() {
    docker exec "$server" sh -c "$cgroup_dump_script" | parse_cgroup
}

docker network inspect "$network" >/dev/null 2>&1 \
    || docker network create "$network" >/dev/null
stop_server
# $command is split into words on purpose: it is a command line.
# shellcheck disable=SC2086
docker run -d --name "$server" --network "$network" \
    --cpuset-cpus="$server_cpus" "${env[@]/#/--env=}" "$image" $command >/dev/null

# Ready once the port accepts connections (up to 30 s). Ocean's runtime
# listens only once every worker reported ready; the warm-up covers other
# stacks.
if ! docker run --rm --network "$network" --entrypoint bash "$wrk_image" -c \
    "for i in \$(seq 300); do (exec 3<>/dev/tcp/$server/8080) 2>/dev/null && exit 0; sleep 0.1; done; exit 1"; then
    echo "server did not start listening on port 8080" >&2
    docker logs "$server" >&2
    exit 1
fi

mkdir -p "$out"
stamp=$(date +%Y%m%d-%H%M%S)
csv="$out/$stamp-$name.csv"
report="$out/$stamp-$name.md"

echo "name,path,requests_per_second,p50_ms,p99_ms,requests,non_2xx,socket_errors,cpu_us_per_request,memory_mb" > "$csv"
{
    echo "# $name ($stamp)"
    echo
    echo "- Image: \`$image\` ($(docker image inspect --format '{{.Id}}' "$image" | cut -c8-19))"
    if (( ${#env[@]} > 0 )); then
        echo "- Environment: \`${env[*]}\`"
    fi
    if [[ -n $command ]]; then
        echo "- Command: \`$command\`"
    fi
    echo "- Server cpuset $server_cpus; wrk cpuset $wrk_cpus, $threads threads, $connections connections"
    echo "- Per path: ${warmup} s warm-up, then ${duration} s measured"
    echo "- Host: $(nproc) CPUs, $(awk -F': ' '/^model name/ { print $2; exit }' /proc/cpuinfo), kernel $(uname -r)"
    echo
    echo "| Path | Requests/s | p50 ms | p99 ms | Errors | CPU us/request | Memory MB |"
    echo "| --- | ---: | ---: | ---: | ---: | ---: | ---: |"
} > "$report"

for path in $paths; do
    url="http://$server:8080$path"
    echo "== $name $path" >&2
    run_wrk -t"$threads" -c"$connections" -d"${warmup}s" "$url" >/dev/null

    offset_before=$(clock_offset_ms)
    sample=$(cgroup_sample)
    read -r before _ _ <<<"$sample"
    output=$(run_wrk -t"$threads" -c"$connections" -d"${duration}s" --latency "$url")
    sample=$(cgroup_sample)
    read -r after memory_bytes _ <<<"$sample"
    echo "$output" >&2
    stepped=$(( $(clock_offset_ms) - offset_before ))
    if (( stepped > MAX_CLOCK_STEP_MS || stepped < -MAX_CLOCK_STEP_MS )); then
        echo "invalid run: the wall clock was stepped by $stepped ms during $path," >&2
        echo "so wrk's latencies and duration are wrong. Fix the host clock first" >&2
        echo "(on WSL2 see README.md: stop systemd-timesyncd)." >&2
        exit 2
    fi

    read -r rps p50 p99 requests non2xx errors <<<"$(parse_wrk <<<"$output")"
    memory_mb=$(( memory_bytes / 1024 / 1024 ))
    cpu_per_request=$(awk -v used=$(( after - before )) -v n="$requests" \
        'BEGIN { printf "%.1f", (n > 0 ? used / n : 0) }')
    failures=$(( non2xx + errors ))

    echo "$name,$path,$rps,$p50,$p99,$requests,$non2xx,$errors,$cpu_per_request,$memory_mb" >> "$csv"
    echo "| \`$path\` | $rps | $p50 | $p99 | $failures | $cpu_per_request | $memory_mb |" >> "$report"
done

sample=$(cgroup_sample)
read -r _ _ peak_bytes <<<"$sample"
{
    echo
    if [[ $peak_bytes == - ]]; then
        echo "Peak memory of the server: not reported by this kernel."
    else
        echo "Peak memory of the server over the whole run: $(( peak_bytes / 1024 / 1024 )) MB."
    fi
} >> "$report"

cat "$report"
echo >&2
echo "report: $report" >&2
echo "csv:    $csv" >&2
