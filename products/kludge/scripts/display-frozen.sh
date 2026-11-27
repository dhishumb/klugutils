#!/usr/bin/env bash
# Linux: the kludge server on an X display that takes the connection and
# never answers (an X server stopped or hung, a forwarded display whose far
# end is gone). Before 8.10.2 the server held its clipboard (arboard's X11
# connect, which waits for ever) after binding its socket and before its
# accept loop: `kludge server start`, and every `kludge` after it, hung on
# a socket nobody answered. Run it in a throwaway container (it starts its
# own Xvfb, stops it with SIGSTOP, and uses a scratch store under the debug
# build's test key: no keyring, no real store):
#
#   cargo build -p kludge-core && scripts/display-frozen.sh [KLUDGE_BINARY]
#
# Needs Xvfb and timeout; a debug build (KLUDGE_TEST_DB_KEY is debug-only).
# Checks, PASS / FAIL each, for DISPLAY frozen, then unset: `server start`
# returns within 15 s, `server status` answers, SIGTERM ends the server
# within 8 s.
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
kludge=${1:-$root/target/debug/kludge}
[[ -x $kludge ]] || { echo "FAIL no kludge binary at $kludge"; exit 1; }
[[ $(uname -s) == Linux ]] || { echo "FAIL Linux only"; exit 1; }
if [[ ! -e /run/.containerenv && ! -e /.dockerenv && -z ${DISPLAY_TEST_ANYWHERE:-} ]]; then
    echo "FAIL run this inside a throwaway container (DISPLAY_TEST_ANYWHERE=1 overrides)"
    exit 1
fi
for tool in Xvfb timeout; do
    command -v "$tool" >/dev/null || { echo "FAIL $tool is not installed"; exit 1; }
done
n=${FROZEN_DISPLAY:-93}
while [[ -e /tmp/.X11-unix/X$n || -e /tmp/.X$n-lock ]]; do n=$((n + 1)); done
work=$(mktemp -d)
mkdir -p "$work/run" "$work/home"
chmod 700 "$work/run"
Xvfb ":$n" -screen 0 640x480x24 -nolisten tcp >"$work/xvfb.log" 2>&1 &
xvfb=$!
for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X$n ]] && break; sleep 0.1; done
kill -STOP "$xvfb"

failures=0
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; failures=$((failures + 1)); }
k() {
    env -i PATH="$PATH" HOME="$work/home" XDG_RUNTIME_DIR="$work/run" \
        KLUDGE_DB_PATH="$work/data/kludge.db" DHISHUMB_RECOVERY_PUB= \
        KLUDGE_TEST_DB_KEY=6b6c756467652074657374206b6579202d206e6f742061207365637265742121 \
        "$@"
}
now_ms() { local t=${EPOCHREALTIME/./}; echo $((t / 1000)); }
# The daemon of this run: a kludge process with this run's store in its
# environment (not from `server status`, which a stuck server never answers).
server_pid() {
    local f pid
    for f in /proc/[0-9]*/environ; do
        pid=${f#/proc/}
        pid=${pid%/environ}
        [[ $(cat "/proc/$pid/comm" 2>/dev/null) == kludge ]] || continue
        { tr '\0' '\n' <"$f"; } 2>/dev/null | grep -qxF "KLUDGE_DB_PATH=$work/data/kludge.db" && echo "$pid"
    done | head -1
}
cleanup() {
    local p
    p=$(server_pid)
    [[ -n $p ]] && kill -KILL "$p" 2>/dev/null
    kill -CONT "$xvfb" 2>/dev/null
    kill "$xvfb" 2>/dev/null
    rm -rf "$work"
}
trap cleanup EXIT

for case in "frozen:DISPLAY=:$n" "unset:"; do
    name=${case%%:*} d=${case#*:}
    envd=()
    [[ -n $d ]] && envd=("$d")
    t0=$(now_ms)
    out=$(k "${envd[@]}" timeout -k 2 30 "$kludge" server start </dev/null 2>&1)
    rc=$?
    took=$(($(now_ms) - t0))
    if ((rc == 0 && took < 15000)); then
        pass "$name display: server start returned in $took ms"
    else
        fail "$name display: server start rc $rc in $took ms (124: it hung): $(tail -n 2 <<<"$out" | tr '\n' ' ')"
    fi
    if out=$(k timeout 10 "$kludge" server status 2>&1); then
        pass "$name display: server status answers"
    else
        fail "$name display: server status: $(tail -n 2 <<<"$out" | tr '\n' ' ')"
    fi
    pid=$(server_pid)
    if [[ -n $pid ]]; then
        t0=$(now_ms)
        kill -TERM "$pid"
        while kill -0 "$pid" 2>/dev/null && (($(now_ms) - t0 < 8000)); do sleep 0.05; done
        if kill -0 "$pid" 2>/dev/null; then
            fail "$name display: the server still runs 8 s after SIGTERM"
            kill -KILL "$pid"
        else
            pass "$name display: SIGTERM ended the server in $(($(now_ms) - t0)) ms"
        fi
    else
        fail "$name display: no server pid to stop"
    fi
done
if ((failures == 0)); then echo "ALL PASS"; else echo "$failures FAILED"; fi
exit $((failures > 0))
