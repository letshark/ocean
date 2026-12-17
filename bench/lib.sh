# Helpers for run.sh; sourced, not executed.

# Reads `wrk --latency` output on stdin and prints one line:
#   requests_per_second p50_ms p99_ms requests non_2xx socket_errors
# Latencies are converted to milliseconds whatever unit wrk printed.
parse_wrk() {
    awk '
        function ms(value) {
            if (value ~ /us$/) return substr(value, 1, length(value) - 2) / 1000
            if (value ~ /ms$/) return substr(value, 1, length(value) - 2) + 0
            if (value ~ /m$/)  return substr(value, 1, length(value) - 1) * 60000
            if (value ~ /s$/)  return substr(value, 1, length(value) - 1) * 1000
            return value + 0
        }
        /^ +50%/                       { p50 = ms($2) }
        /^ +99%/                       { p99 = ms($2) }
        / requests in /                { requests = $1 }
        /Non-2xx or 3xx responses:/    { non2xx = $NF }
        /Socket errors:/               { gsub(",", ""); errors = $4 + $6 + $8 + $10 }
        /^Requests\/sec:/              { rps = $2 }
        END {
            printf "%s %.3f %.3f %d %d %d\n", rps, p50, p99, requests, non2xx, errors
        }
    '
}

# Resolves one sweep configuration to "IMAGE<tab>COMMAND". SPEC is either
# extra arguments for the base command, run on the sweep's image, or
# @IMAGE: that image with its own command (COMMAND empty).
#   sweep_target SPEC IMAGE BASE
sweep_target() {
    local spec=$1 image=$2 base=$3
    if [[ $spec == @* ]]; then
        printf '%s\t\n' "${spec#@}"
    else
        printf '%s\t%s\n' "$image" "$base${spec:+ $spec}"
    fi
}

# Shell script run inside the server container (plain sh, no other tools):
# prints every line of the cgroup counter files that exist, prefixed with
# the file name. Covers cgroup v2 and both common v1 layouts (separate
# cpuacct, or a combined cpu,cpuacct hierarchy). Root: $1 or
# /sys/fs/cgroup, the container's own cgroup as Docker mounts it.
cgroup_dump_script='cd "${1:-/sys/fs/cgroup}" || exit 1
for file in cpu.stat memory.current memory.peak \
    cpuacct/cpuacct.usage cpu,cpuacct/cpuacct.usage \
    memory/memory.usage_in_bytes memory/memory.max_usage_in_bytes; do
    if [ -r "$file" ]; then
        while read -r line; do echo "$file $line"; done < "$file"
    fi
done'

# Reads the output of cgroup_dump_script on stdin and prints one line:
#   cpu_usec memory_bytes peak_bytes
# peak_bytes is "-" when the kernel has no peak counter. Fails when CPU or
# memory usage is missing.
parse_cgroup() {
    awk '
        $1 == "cpu.stat" && $2 == "usage_usec" && cpu == "" { cpu = $3 }
        $1 ~ /cpuacct\.usage$/ && cpu == "" { cpu = $2 / 1000 }
        ($1 == "memory.current" || $1 ~ /memory\.usage_in_bytes$/) && memory == "" { memory = $2 }
        ($1 == "memory.peak" || $1 ~ /memory\.max_usage_in_bytes$/) && peak == "" { peak = $2 }
        END {
            if (cpu == "" || memory == "") {
                print "no cgroup CPU or memory counters found" > "/dev/stderr"
                exit 1
            }
            # %.0f: counters exceed the 32-bit range some awks use for %d.
            if (peak == "") printf "%.0f %.0f -\n", cpu, memory
            else printf "%.0f %.0f %.0f\n", cpu, memory, peak
        }
    '
}

# Prints the wall clock minus the time since boot, in milliseconds. Steady
# while the wall clock runs normally; a change between two calls means the
# wall clock was stepped, which corrupts wrk's timings (it measures with the
# wall clock). WSL2 does this when its clock drifts from the host's.
clock_offset_ms() {
    awk -v real="$(date +%s%N)" '{ printf "%d\n", real / 1e6 - $1 * 1000 }' /proc/uptime
}

# Reads run.sh CSV rows without their header on stdin and judges the
# benchmark gate on PATH for configuration NAME against OTHER:
# - NAME's CPU per request, the median of its runs (the lower middle for
#   an even count), is at most BUDGET microseconds;
# - NAME's slowest run serves more requests per second than OTHER's
#   fastest;
# - none of NAME's runs had a failure (non-2xx or socket error).
# Prints one line per criterion, "pass" or "FAIL" first, and returns 1 when
# any fails, or when NAME or OTHER has no run on PATH.
#   gate_verdict NAME OTHER PATH BUDGET
gate_verdict() {
    awk -F, -v name="$1" -v other="$2" -v path="$3" -v budget="$4" '
        $2 != path { next }
        $1 == name {
            n++
            cpu[n] = $9 + 0
            if (n == 1 || $3 + 0 < slowest) slowest = $3 + 0
            failures += $7 + $8
        }
        $1 == other {
            m++
            if (m == 1 || $3 + 0 > fastest) fastest = $3 + 0
        }
        END {
            if (n == 0 || m == 0) {
                printf "FAIL %s: no run of %s on %s\n", path, (n == 0 ? name : other), path
                exit 1
            }
            # Insertion sort; n is small.
            for (i = 2; i <= n; i++) {
                for (j = i; j > 1 && cpu[j - 1] > cpu[j]; j--) {
                    t = cpu[j]; cpu[j] = cpu[j - 1]; cpu[j - 1] = t
                }
            }
            median = cpu[int((n + 1) / 2)]
            runs = ""
            for (i = 1; i <= n; i++) runs = runs (i > 1 ? " " : "") sprintf("%.1f", cpu[i])
            failed = 0
            ok = median <= budget
            failed += !ok
            printf "%s %s %s: CPU per request %.1f us (median of %s), budget %s us\n",
                (ok ? "pass" : "FAIL"), name, path, median, runs, budget
            ok = slowest > fastest
            failed += !ok
            printf "%s %s %s: slowest run %.0f requests/s, %s fastest %.0f (%.1fx)\n",
                (ok ? "pass" : "FAIL"), name, path, slowest, other, fastest,
                (fastest > 0 ? slowest / fastest : 0)
            ok = failures == 0
            failed += !ok
            printf "%s %s %s: %d failures over %d runs\n",
                (ok ? "pass" : "FAIL"), name, path, failures, n
            exit (failed > 0)
        }
    '
}

# Reads run.sh CSV rows without their header on stdin (several runs of the
# same configurations) and prints one Markdown table row per name and path,
# in order of first appearance:
#   | name | path | runs | rps of the median run | min rps | max rps |
#   | spread % | p99 ms | CPU us/request | failures |
# The median run is the middle one by requests per second (the lower middle
# for an even count); p99 and CPU come from that run, so every number in a
# row was measured together. Spread is (max - min) / median; failures are
# summed over all runs.
summarize_runs() {
    awk -F, '
        {
            key = $1 SUBSEP $2
            if (!(key in count)) order[++groups] = key
            n = ++count[key]
            rps[key, n] = $3 + 0
            p99[key, n] = $5
            cpu[key, n] = $9
            failures[key] += $7 + $8
        }
        END {
            for (g = 1; g <= groups; g++) {
                key = order[g]
                n = count[key]
                # Run numbers sorted by rps; insertion sort, n is small.
                for (i = 1; i <= n; i++) by_rps[i] = i
                for (i = 2; i <= n; i++) {
                    for (j = i; j > 1 && rps[key, by_rps[j - 1]] > rps[key, by_rps[j]]; j--) {
                        t = by_rps[j]; by_rps[j] = by_rps[j - 1]; by_rps[j - 1] = t
                    }
                }
                median = by_rps[int((n + 1) / 2)]
                low = rps[key, by_rps[1]]
                high = rps[key, by_rps[n]]
                split(key, part, SUBSEP)
                printf "| %s | `%s` | %d | %.0f | %.0f | %.0f | %.1f | %.3f | %.1f | %d |\n",
                    part[1], part[2], n, rps[key, median], low, high,
                    (high - low) / rps[key, median] * 100,
                    p99[key, median], cpu[key, median], failures[key]
            }
        }
    '
}
