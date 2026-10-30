#!/bin/bash
# Memory and threads of an Ermine process and every descendant (renderers, GPU,
# network/utility, ermine-extras).
#
#   tools/memstat.sh PID          a table per process and the totals
#   tools/memstat.sh -t PID       one line: "<processes> <rss KiB> <footprint KiB> <threads>"
#
# RSS counts shared pages (the CEF framework) once per process, so the sum overstates
# what the tree costs. The second figure is fairer: macOS `footprint`'s phys_footprint
# (dirty + compressed memory the process owns, what Activity Monitor's "Memory" shows),
# Linux's PSS (shared pages split between the processes that map them).
set -euo pipefail

terse=0
if [ "${1:-}" = "-t" ]; then
    terse=1
    shift
fi
root=${1:?usage: memstat.sh [-t] PID}
kill -0 "$root" 2>/dev/null || { echo "memstat: no process $root" >&2; exit 1; }

# The tree: root, then children breadth first.
table=$(ps -A -o pid=,ppid=)
pids=("$root")
i=0
while [ $i -lt ${#pids[@]} ]; do
    p=${pids[$i]}
    for c in $(awk -v p="$p" '$2 == p { print $1 }' <<<"$table"); do
        pids+=("$c")
    done
    i=$((i + 1))
done

# What a process is, from its Chromium switches.
kind() {
    local args
    args=$(ps -o args= -p "$1" 2>/dev/null || true)
    case "$args" in
        *--type=renderer*) echo renderer ;;
        *--type=gpu-process*) echo gpu ;;
        *--utility-sub-type=network.mojom.NetworkService*) echo network ;;
        *--utility-sub-type=storage.mojom.StorageService*) echo storage ;;
        *--utility-sub-type=audio.mojom.AudioService*) echo audio ;;
        *--type=utility*) echo utility ;;
        *--type=zygote*)
            # Linux: renderers and the GPU process are forked from a zygote and keep its
            # command line. A zygote's leaf children are those processes: under the
            # sandboxed zygote renderers, under the --no-zygote-sandbox one the GPU.
            if awk -v p="$1" '$2 == p { found = 1 } END { exit !found }' <<<"$table"; then
                echo zygote
            else
                local top=$1 parent
                while parent=$(awk -v p="$top" '$1 == p { print $2 }' <<<"$table") &&
                    [ -n "$parent" ] && [ "$parent" != "$root" ]; do
                    top=$parent
                done
                case "$(ps -o args= -p "$top" 2>/dev/null)" in
                    *--no-zygote-sandbox*) echo gpu ;;
                    *) echo renderer ;;
                esac
            fi
            ;;
        *--type=*) echo "$(sed -E 's/.*--type=([^ ]+).*/\1/' <<<"$args")" ;;
        *) if [ "$1" = "$root" ]; then echo main; else basename "${args%% *}"; fi ;;
    esac
}

# Threads of a process.
threads() {
    if [ "$(uname)" = Darwin ]; then
        ps -M -p "$1" 2>/dev/null | awk 'NR > 1 { n++ } END { print n + 0 }'
    else
        awk '/^Threads:/ { print $2; found = 1 } END { if (!found) print 0 }' \
            "/proc/$1/status" 2>/dev/null || echo 0
    fi
}

# Footprint (macOS) or PSS (Linux) in KiB.
second() {
    if [ "$(uname)" = Darwin ]; then
        footprint --noCategories -f bytes -p "$1" 2>/dev/null |
            awk '/phys_footprint:/ { printf "%d\n", $2 / 1024; found = 1 } END { if (!found) print 0 }'
    else
        awk '/^Pss:/ { print $2; found = 1 } END { if (!found) print 0 }' \
            "/proc/$1/smaps_rollup" 2>/dev/null || echo 0
    fi
}

label=footprint
[ "$(uname)" = Darwin ] || label=pss
total_rss=0
total_second=0
total_threads=0
n=0
rows=()
for p in "${pids[@]}"; do
    rss=$(ps -o rss= -p "$p" 2>/dev/null | tr -d ' ' || true)
    [ -n "$rss" ] || continue # exited meanwhile
    s=$(second "$p")
    t=$(threads "$p")
    total_rss=$((total_rss + rss))
    total_second=$((total_second + s))
    total_threads=$((total_threads + t))
    n=$((n + 1))
    rows+=("$(printf '%7s  %-13s %7d %9d %10d' "$p" "$(kind "$p")" "$t" "$((rss / 1024))" "$((s / 1024))")")
done

if [ $terse = 1 ]; then
    echo "$n $total_rss $total_second $total_threads"
    exit 0
fi
printf '%7s  %-13s %7s %9s %10s\n' pid kind threads "rss MiB" "$label MiB"
printf '%s\n' "${rows[@]}"
printf '%7s  %-13s %7d %9d %10d\n' total "$n procs" "$total_threads" "$((total_rss / 1024))" "$((total_second / 1024))"
