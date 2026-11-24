#!/usr/bin/env bash
# Scratch test of the Linux window on a private Xvfb display (never :0):
#
#   1. a selection made with the mouse is the X primary selection;
#   2. a middle click pastes the primary selection into the pane;
#   3. with no Vulkan driver, the window falls back to OpenGL and runs.
#
# The debug build (its state key is a file in the scratch state folder),
# a scratch HOME and XDG_RUNTIME_DIR; the scratch plyd, the windows, Xvfb
# and xclip are stopped by exact pid, and `ps` is checked at the end.
# Needs Xvfb, xdotool and xclip.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
step() { printf '\n\033[1m%s\033[0m\n' "$*"; }
fail() {
    printf '\033[31m✗ %s\033[0m\n' "$*" >&2
    exit 1
}

[[ "$(uname -s)" == "Linux" ]] || fail "Linux only"
for t in Xvfb xdotool xclip zsh; do
    command -v "$t" >/dev/null || fail "needs $t"
done
if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
    cargo build --workspace
fi
DBG="$REPO_ROOT/target/debug"

T="$(mktemp -d /tmp/plyx.XXXXXX)"
export HOME="$T/h" XDG_RUNTIME_DIR="$T/r" SHELL=/bin/zsh
unset PLY_STATE_DIR XDG_DATA_HOME XDG_CONFIG_HOME PLY_CONFIG PLY_CONFIG_DIR PLY_SESSION ZDOTDIR
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$HOME" "$XDG_RUNTIME_DIR"
: >"$HOME/.zshrc"
STARTED=()

scratch_plyds() {
    local p exe
    for p in $(pgrep -x plyd || true); do
        exe="$(readlink "/proc/$p/exe" 2>/dev/null || true)"
        [[ "$exe" == "$DBG/plyd" ]] && [[ "$(tr '\0' '\n' <"/proc/$p/environ" 2>/dev/null | grep -c "^XDG_RUNTIME_DIR=$T/r$")" == 1 ]] && echo "$p"
    done
    return 0
}

cleanup() {
    local rc=$? p
    set +e
    "$DBG/ply" daemon stop --force >/dev/null 2>&1
    for p in "${STARTED[@]}"; do kill -TERM "$p" 2>/dev/null; done
    for _ in $(seq 1 50); do
        [[ -z "$(scratch_plyds)" ]] && break
        sleep 0.1
    done
    if [[ -n "$(scratch_plyds)" ]]; then
        printf '\033[31m✗ scratch plyd still running: %s\033[0m\n' "$(scratch_plyds)" >&2
        kill -TERM $(scratch_plyds) 2>/dev/null
        rc=1
    fi
    if [[ "$rc" != 0 ]]; then
        for l in "$T"/*.log; do echo "--- $l"; tail -30 "$l"; done
    fi
    rm -rf "$T"
    exit "$rc"
}
trap cleanup EXIT

wait_until() {   # wait_until <seconds> <what> <command…>
    local secs="$1" what="$2" i=0
    shift 2
    until "$@"; do
        i=$((i + 1))
        (( i < secs * 10 )) || fail "timed out waiting for $what"
        sleep 0.1
    done
}
has_line() { [[ -f "$1" ]] && grep -qx "$2" "$1"; }
plain() { sed 's/\x1b\[[0-9;]*m//g' "$@"; }
rendered() { plain "$1" | grep -q 'renderer backend='; }

N=70
while [[ -e "/tmp/.X$N-lock" || -e "/tmp/.X11-unix/X$N" ]]; do N=$((N + 1)); done
Xvfb ":$N" -screen 0 1024x768x24 -nolisten tcp >"$T/xvfb.log" 2>&1 &
STARTED+=("$!")
wait_until 10 "Xvfb :$N" test -e "/tmp/.X11-unix/X$N"
export DISPLAY=":$N"
pass "Xvfb on :$N"

nohup "$DBG/plyd" >"$T/plyd.log" 2>&1 &
STARTED+=("$!")
wait_until 10 "the scratch plyd" test -S "$XDG_RUNTIME_DIR/ply/sock"
nohup "$DBG/ply" -f attach sel >"$T/window.log" 2>&1 &
WIN_PID=$!
STARTED+=("$WIN_PID")
wait_until 30 "the window to render" rendered "$T/window.log"
wait_until 10 "the window on the X server" bash -c "xdotool search --pid $WIN_PID >/dev/null"
WID="$(xdotool search --pid "$WIN_PID" | head -1)"
xdotool windowmove "$WID" 0 0
"$DBG/ply" send sel "printf 'PLY%s\\n' READY > $T/ready"
wait_until 15 "the shell" has_line "$T/ready" PLYREADY
pass "a window ($(plain "$T/window.log" | grep -o 'backend=[A-Za-z]*' | head -1)) on session sel"

step "1. a mouse selection is the primary selection"
# The first row of a cleared screen; the grid starts at the window's top
# edge (padding_y 0), 4 px in from the left, 18 px rows at scale 1.
"$DBG/ply" send sel "clear; printf '%s\\n' SELECTME"
sleep 1.5
xdotool mousemove --window "$WID" 6 9 mousedown 1 mousemove --window "$WID" 70 9 sleep 0.2 \
    mousemove --window "$WID" 74 9 mouseup 1
sel=""
for _ in $(seq 1 30); do
    sel="$(timeout 2 xclip -o -selection primary 2>/dev/null || true)"
    [[ "$sel" == SELECT* ]] && break
    sleep 0.1
done
[[ "$sel" == SELECT* ]] || fail "primary selection is ${sel:-empty}, not the dragged SELECTME"
pass "dragging over SELECTME made it the primary selection: $sel"

step "2. a middle click pastes the primary selection"
printf "printf 'PLY%%s\\\\n' MIDDLE > %s" "$T/mid" | timeout 30 xclip -quiet -selection primary -i >/dev/null 2>&1 &
STARTED+=("$!")
sleep 0.5
xdotool mousemove --window "$WID" 200 200 click 2
sleep 0.5
"$DBG/ply" send sel ""   # Enter: zsh's bracketed paste waits for it
wait_until 15 "the pasted line to run" has_line "$T/mid" PLYMIDDLE
pass "a middle click pasted the primary selection, and it ran"

step "3. no Vulkan: the window falls back to OpenGL"
VK_ICD_FILENAMES=/nonexistent.json VK_DRIVER_FILES=/nonexistent.json \
    nohup "$DBG/ply" -f attach gl >"$T/gl.log" 2>&1 &
GL_PID=$!
STARTED+=("$GL_PID")
wait_until 30 "the OpenGL window to render" rendered "$T/gl.log"
plain "$T/gl.log" | grep -q 'falling back to OpenGL' || fail "no fallback was logged"
plain "$T/gl.log" | grep -q 'renderer backend=Gl' || fail "the renderer isn't OpenGL: $(plain "$T/gl.log" | grep renderer)"
"$DBG/ply" send gl "printf 'PLY%s\\n' GL > $T/gl"
wait_until 15 "the OpenGL window's shell" has_line "$T/gl" PLYGL
sleep 2
kill -0 "$GL_PID" || fail "the OpenGL window exited"
pass "no Vulkan driver: OpenGL ($(plain "$T/gl.log" | grep -o 'gpu=[^ ]*.*' | head -1 | cut -c1-60)), the window runs"
plain "$T/gl.log" | grep -iE 'panicked' && fail "the OpenGL window logged errors"

step "4. stop"
"$DBG/ply" daemon stop --force >/dev/null
no_scratch_plyds() { [[ -z "$(scratch_plyds)" ]]; }
wait_until 10 "the scratch plyd to stop" no_scratch_plyds
pass "no scratch plyd left (ps)"
echo
pass "Linux window: all checks passed"
