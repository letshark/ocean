#!/usr/bin/env bash
# The benchmark gate (v0.1 gate 2): the hello-world Action through the
# whole stack, the benchmark image, against Laravel Octane on Swoole on
# the same host. Both images are first checked to answer the same bodies
# (check.sh), then measured in one sweep, interleaved, on one core each
# (sweep.sh with run.sh's defaults, one PHP worker each). Ocean passes on
# /hello when:
# - its CPU per request, the median of its runs, is within the budget;
# - its slowest run serves more requests per second than Octane's fastest;
# - none of its runs had a failure.
# /json is measured and reported, not judged.
#
#   bench/gate.sh [--octane=IMAGE] [--budget=US] [--rounds=N] [--out=DIR]
#
# Options [defaults]:
#   --image=IMAGE    Ocean's benchmark image [ocean-bench]
#   --octane=IMAGE   Laravel Octane on Swoole [ocean-compare-octane]
#   --budget=US      CPU microseconds per request on /hello [50]
#   --rounds=N       runs of each image [3]
#   --out=DIR        where the gate's directory is created [bench-results]
#   any other --option is passed to run.sh as is (--duration, ...)
#
# Output: DIR/STAMP-gate/ with the check's output, the sweep and gate.md.
# Exit code 0 when the gate passes, 1 when it fails, and run.sh's own code
# when a run fails or is invalid.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/lib.sh"

image=ocean-bench
octane=ocean-compare-octane
budget=50
rounds=3
out=bench-results
passed=()

for arg in "$@"; do
    case "$arg" in
        --image=*) image=${arg#*=} ;;
        --octane=*) octane=${arg#*=} ;;
        --budget=*) budget=${arg#*=} ;;
        --rounds=*) rounds=${arg#*=} ;;
        --out=*) out=${arg#*=} ;;
        --paths=* | --env=* | --name=* | --command=*)
            echo "$arg: set by the gate" >&2; exit 64 ;;
        --*) passed+=("$arg") ;;
        *) echo "unknown argument: $arg" >&2; exit 64 ;;
    esac
done
if [[ ! $budget =~ ^[0-9]+(\.[0-9]+)?$ ]]; then
    echo "--budget must be a number of microseconds" >&2
    exit 64
fi

dir="$out/$(date +%Y%m%d-%H%M%S)-gate"
mkdir -p "$dir"

echo "== the same answers" >&2
bash "$here/check.sh" "$image" "$octane" | tee "$dir/check.txt" >&2

echo "== $rounds rounds of $image and $octane" >&2
bash "$here/sweep.sh" --rounds="$rounds" --out="$dir" --env=WORKERS=1 \
    --paths="/hello /json" "${passed[@]}" \
    ocean="@$image" octane="@$octane" >/dev/null
sweep=$(find "$dir" -mindepth 1 -maxdepth 1 -type d -name '*-sweep')

status=0
verdict=$(tail -q -n +2 "$sweep"/*.csv | gate_verdict ocean octane /hello "$budget") || status=$?
{
    echo "# Benchmark gate $(basename "$dir")"
    echo
    echo "- Ocean: \`$image\` ($(docker image inspect --format '{{.Id}}' "$image" | cut -c8-19))"
    echo "- Octane: \`$octane\` ($(docker image inspect --format '{{.Id}}' "$octane" | cut -c8-19))"
    echo "- Budget: $budget us of CPU per request on \`/hello\`"
    echo "- Verdict: $(if (( status == 0 )); then echo pass; else echo FAIL; fi)"
    echo
    echo '```'
    echo "$verdict"
    echo '```'
    echo
    tail -n +3 "$sweep/summary.md"
} > "$dir/gate.md"

cat "$dir/gate.md"
echo >&2
echo "gate: $dir/gate.md" >&2
exit "$status"
