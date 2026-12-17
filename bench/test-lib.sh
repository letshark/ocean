#!/usr/bin/env bash
# Tests for lib.sh: parse_wrk against recorded wrk output, summarize_runs
# against a CSV of interleaved runs, cgroup v1/v2 counters against fixture
# trees, and the format of clock_offset_ms.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/lib.sh"

failed=0
check() {
    local fixture=$1 expected=$2 actual
    actual=$(parse_wrk < "$here/fixtures/$fixture")
    if [[ $actual == "$expected" ]]; then
        echo "ok   $fixture"
    else
        echo "FAIL $fixture: got '$actual', want '$expected'"
        failed=1
    fi
}

# Milliseconds, socket errors (12 read + 4 timeout) and non-2xx responses.
check wrk-ms.txt "81810.70 1.120 3.020 2454321 3 16"
# Microseconds and seconds; no error lines means zero errors.
check wrk-us-s.txt "240000.00 0.381 1500.000 7200000 0 0"
# Recorded from a real run (wrk 4.1.0, Debian), mixing us and ms.
check wrk-real.txt "128261.61 0.633 2.500 3851549 0 0"

# Groups in order of first appearance; odd and even run counts (the lower
# middle run for an even count); failures summed over every run.
expected="| t1 | \`/hello\` | 3 | 30000 | 27000 | 31000 | 13.3 | 6.000 | 95.0 | 0 |
| t1 | \`/json\` | 3 | 22000 | 21000 | 23000 | 9.1 | 9.000 | 120.0 | 0 |
| t2 | \`/hello\` | 2 | 33000 | 33000 | 35000 | 6.1 | 5.500 | 90.0 | 0 |
| t2 | \`/json\` | 2 | 24000 | 24000 | 25000 | 4.2 | 8.500 | 115.0 | 3 |"
actual=$(summarize_runs < "$here/fixtures/runs.csv")
if [[ $actual == "$expected" ]]; then
    echo "ok   runs.csv"
else
    printf 'FAIL runs.csv: got\n%s\nwant\n%s\n' "$actual" "$expected"
    failed=1
fi

# Sweep configurations: extra arguments, none, or another image.
check_target() {
    local spec=$1 expected=$2 actual
    actual=$(sweep_target "$spec" ocean-bench "ocean-runtime --listen=0.0.0.0:8080")
    if [[ $actual == "$expected" ]]; then
        echo "ok   sweep_target '$spec'"
    else
        echo "FAIL sweep_target '$spec': got '$actual', want '$expected'"
        failed=1
    fi
}
tab=$'\t'
check_target "--threads=1 --workers=1" \
    "ocean-bench${tab}ocean-runtime --listen=0.0.0.0:8080 --threads=1 --workers=1"
check_target "" "ocean-bench${tab}ocean-runtime --listen=0.0.0.0:8080"
check_target "@ocean-compare-octane" "ocean-compare-octane${tab}"

# cgroup counters: the dump script runs under plain sh against a fixture
# root, as it would inside the container; parse_cgroup reads its output.
check_cgroup() {
    local fixture=$1 expected=$2 actual
    if actual=$(sh -c "$cgroup_dump_script" sh "$here/fixtures/$fixture" | parse_cgroup 2>/dev/null) \
        && [[ $actual == "$expected" ]]; then
        echo "ok   $fixture"
    else
        echo "FAIL $fixture: got '$actual', want '$expected'"
        failed=1
    fi
}
# v2: usage_usec as is.
check_cgroup cgroup-v2 "123456789 47185920 52428800"
# v2 on kernels before 5.19: no memory.peak.
check_cgroup cgroup-v2-nopeak "123456789 47185920 -"
# v1, separate cpuacct: nanoseconds to microseconds, beyond 32 bits.
check_cgroup cgroup-v1 "98765432123 30408704 41943040"
# v1, combined cpu,cpuacct hierarchy.
check_cgroup cgroup-v1-combined "5000 1048576 2097152"
# No CPU counter: an error, not a zero.
if sh -c "$cgroup_dump_script" sh "$here/fixtures/cgroup-v1/memory" | parse_cgroup >/dev/null 2>&1; then
    echo "FAIL missing counters: parse_cgroup succeeded"
    failed=1
else
    echo "ok   missing counters"
fi

# The clock offset is a whole number of milliseconds.
offset=$(clock_offset_ms)
if [[ $offset =~ ^-?[0-9]+$ ]]; then
    echo "ok   clock_offset_ms"
else
    echo "FAIL clock_offset_ms: got '$offset'"
    failed=1
fi

exit "$failed"
