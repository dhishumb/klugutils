#!/bin/sh
# Run the fuzz targets one after another: fuzz/run.sh [SECONDS] [TARGET...]
# SECONDS defaults to 600 (the 10 minutes a security pass asks for), the targets to all
# of them. Needs cargo-fuzz and a nightly toolchain (see docs/dev/TESTING.md, "Fuzzing").
# A crash, a hang over 1 s or more than 2 GB of memory stops the target and leaves the
# input in fuzz/artifacts/<target>/; the corpus grows in fuzz/corpus/<target>/, of which
# only the seed-* files are committed.
set -eu
cd "$(dirname "$0")"
secs=${1:-600}
[ $# -gt 0 ] && shift
targets=${*:-$(cargo +nightly fuzz list)}
export CARGO_INCREMENTAL=0
for t in $targets; do
    echo "== $t ($secs s)"
    cargo +nightly fuzz run -a "$t" -- \
        -max_total_time="$secs" -timeout=1 -rss_limit_mb=2048 -print_final_stats=1
done
