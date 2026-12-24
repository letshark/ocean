#!/usr/bin/env bash
# Compares server configurations, or stacks. Runs run.sh once per
# configuration, round after round (A B C, A B C, ...), so slow drift of the
# host (temperature, turbo, background load) spreads over every
# configuration instead of favouring one. Then reports, per configuration
# and path, the median run and the spread between runs.
#
#   bench/sweep.sh --rounds=3 --server-cpus=0-1 --paths="/hello /json" \
#       t2=--threads=2 t1=--threads=1
#   bench/sweep.sh --rounds=3 --env=WORKERS=1 \
#       ocean=@ocean-bench octane=@ocean-compare-octane
#
# Arguments:
#   NAME=ARGS           a configuration; ARGS are appended to the base
#                       command (quote it when ARGS has several words)
#   NAME=@IMAGE         another image, run with its own command
# Options [defaults]:
#   --rounds=N          runs per configuration [3]
#   --image=IMAGE       server image [ocean-bench]
#   --base="CMD ..."    base server command
#                       [ocean-runtime --artifact=/srv/bench/app/build --listen=0.0.0.0:8080]
#   --out=DIR           where the sweep directory is created [bench-results]
#   any other --option is passed to run.sh as is (--paths, --duration, ...)
#
# Output: DIR/STAMP-sweep/ with each run's report and CSV, run.log (the wrk
# output of every run) and summary.md.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/lib.sh"

rounds=3
image=ocean-bench
base="ocean-runtime --artifact=/srv/bench/app/build --listen=0.0.0.0:8080"
out=bench-results
passed=()
names=()
extra=()

for arg in "$@"; do
    case "$arg" in
        --rounds=*) rounds=${arg#*=} ;;
        --image=*) image=${arg#*=} ;;
        --base=*) base=${arg#*=} ;;
        --out=*) out=${arg#*=} ;;
        --name=* | --command=*) echo "$arg: set per configuration (NAME=ARGS)" >&2; exit 64 ;;
        --*) passed+=("$arg") ;;
        *=*) names+=("${arg%%=*}"); extra+=("${arg#*=}") ;;
        *) echo "unknown argument: $arg" >&2; exit 64 ;;
    esac
done
if (( ${#names[@]} == 0 )); then
    echo "no configuration given (NAME=ARGS)" >&2
    exit 64
fi
if [[ ! $rounds =~ ^[1-9][0-9]*$ ]]; then
    echo "--rounds must be a positive integer" >&2
    exit 64
fi

dir="$out/$(date +%Y%m%d-%H%M%S)-sweep"
mkdir -p "$dir"
log="$dir/run.log"

# Describes configuration $1 for the progress lines and the summary.
describe() {
    local target_image target_command
    IFS=$'\t' read -r target_image target_command <<<"$(sweep_target "${extra[$1]}" "$image" "$base")"
    echo "\`$target_image\`: \`${target_command:-its own command}\`"
}

for (( round = 1; round <= rounds; round++ )); do
    for i in "${!names[@]}"; do
        echo "$(date +%H:%M:%S) round $round/$rounds: ${names[i]} ($(describe "$i"))" >&2
        IFS=$'\t' read -r target_image target_command <<<"$(sweep_target "${extra[i]}" "$image" "$base")"
        bash "$here/run.sh" --name="${names[i]}" --image="$target_image" \
            --command="$target_command" --out="$dir" "${passed[@]}" >/dev/null 2>>"$log" || {
            status=$?
            tail -n 3 "$log" >&2
            echo "run failed (exit $status); see $log" >&2
            exit "$status"
        }
    done
done

summary="$dir/summary.md"
{
    echo "# Sweep $(basename "$dir")"
    echo
    echo "- $rounds rounds, configurations interleaved; run.sh options: ${passed[*]:-defaults}"
    for i in "${!names[@]}"; do
        echo "- \`${names[i]}\`: $(describe "$i")"
    done
    echo "- Host and per-run settings: see the run reports next to this file"
    echo
    echo "| Config | Path | Runs | Requests/s (median run) | Min | Max | Spread % | p99 ms | CPU us/request | Failures |"
    echo "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    # Run files sort by start time, so groups keep the configuration order.
    tail -q -n +2 "$dir"/*.csv | summarize_runs
} > "$summary"

cat "$summary"
echo >&2
echo "summary: $summary" >&2
