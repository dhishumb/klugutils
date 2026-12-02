#!/usr/bin/env bash
# Scratch test: a window follows its daemon onto a new build by itself.
#
# Two builds of this tree, of two releases: A (target/debug) and B (the
# same source as <version>-follow, built in target/follow-b). In a scratch
# HOME, XDG_RUNTIME_DIR and state folder:
#
#   1. A is installed (the installer, KLUG_SCRATCH=1), its plyd runs a
#      zsh, and an A window is attached to session `live` — on a private
#      Xvfb display on Linux (never :0), a PLY_NO_FOCUS window on macOS
#      (it never takes the keyboard);
#   2. B is installed with --upgrade: plyd switches in place (same pid)
#      and the window re-executes itself on B — same pid, same session,
#      same place on the screen (Linux) — once; the zsh lives;
#   3. plyd is switched back to A by hand with a broken `ply` installed:
#      the window can't follow, stays up on B and says so, once; the zsh
#      lives.
#
# Every process here is started by this script and stopped by exact pid;
# `ps` is checked at the end. Never a bare `ply`, never the user's socket.
# SKIP_BUILD=1 reuses target/debug and target/follow-b.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
step() { printf '\n\033[1m%s\033[0m\n' "$*"; }
fail() {
    printf '\033[31m✗ %s\033[0m\n' "$*" >&2
    exit 1
}
OS="$(uname -s)"
if [[ "$OS" == "Linux" ]]; then
    for t in Xvfb xdotool zsh; do
        command -v "$t" >/dev/null || fail "needs $t"
    done
fi

DBG="$REPO_ROOT/target/debug"
B_SRC="$REPO_ROOT/target/follow-b/src"
B_DBG="$REPO_ROOT/target/follow-b/target/debug"
if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
    cargo build --workspace
    # B: this tree under another release number.
    mkdir -p "$B_SRC"
    tar -C "$REPO_ROOT" --exclude ./target -cf - . | tar -C "$B_SRC" -xf -
    perl -0pi -e 's/^version = "([^"-]+)"/version = "$1-follow"/m' "$B_SRC/Cargo.toml"
    # The monorepo's shared crates, by the path they have from here.
    SHARED="$(cd "$REPO_ROOT/../../shared" && pwd)"
    perl -pi -e "s#\"\.\./\.\./shared/#\"$SHARED/#" "$B_SRC/Cargo.toml"
    (cd "$B_SRC" && CARGO_TARGET_DIR="$REPO_ROOT/target/follow-b/target" cargo build --workspace)
fi
for b in ply plyd ply-ai; do
    [[ -x "$DBG/$b" && -x "$B_DBG/$b" ]] || fail "no $DBG/$b or $B_DBG/$b"
done
A_VERSION="$("$DBG/ply" --version | awk '{print $2}')"
B_VERSION="$("$B_DBG/ply" --version | awk '{print $2}')"
[[ "$B_VERSION" == "$A_VERSION-follow" ]] || fail "B is $B_VERSION, not $A_VERSION-follow"

# Short: macOS socket paths stay under 104 bytes. Canonical (/private/tmp).
T="$(mktemp -d /tmp/plyf.XXXXXX)"
T="$(cd -P "$T" && pwd)"
export HOME="$T/h" XDG_RUNTIME_DIR="$T/r" PLY_STATE_DIR="$T/h/.ply"
export KLUG_HOME="$HOME/.klugutils" KLUG_SCRATCH=1 SHELL=/bin/zsh PLY_SKIP_MACAPP=1
export PATH="$HOME/.local/bin:$PATH"
unset XDG_DATA_HOME XDG_CONFIG_HOME XDG_STATE_HOME PLY_CONFIG PLY_CONFIG_DIR PLY_TEST_KEYSTORE \
    PLY_SESSION ZDOTDIR PREFIX BIN_DIR APP_DIR SIGN_IDENTITY PLY_CODESIGN_CERT PLY_NO_RELAUNCH \
    KLUG_MIGRATE_FAIL_AFTER PLY_FOLLOWED PLY_FOLLOW_GEOMETRY PLY_FOLLOW_FOCUS PLY_FOLLOW_FULLSCREEN
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$HOME" "$XDG_RUNTIME_DIR"
: >"$HOME/.zshrc"
BIN="$HOME/.local/bin"
SOCK="$XDG_RUNTIME_DIR/ply/sock"
STARTED=()   # every pid this script started (windows, Xvfb)
PLYD_PID=""

# Every plyd whose binary is under $T: only this script starts those.
scratch_plyds() {
    if [[ "$OS" == "Darwin" ]]; then
        ps -axo pid=,comm= | awk -v t="$T/" 'index($2, t) == 1 && $2 ~ /\/plyd$/ {print $1}'
        return
    fi
    local p exe
    for p in $(pgrep -x plyd || true); do
        exe="$(readlink "/proc/$p/exe" 2>/dev/null || true)"
        [[ "$exe" == "$T/"* ]] && echo "$p"
    done
    return 0
}

cleanup() {
    local rc=$? p left
    set +e
    [[ -n "$PLYD_PID" ]] && kill -TERM "$PLYD_PID" 2>/dev/null
    for p in "${STARTED[@]}"; do kill -TERM "$p" 2>/dev/null; done
    for _ in $(seq 1 50); do
        [[ -z "$(scratch_plyds)" ]] && break
        sleep 0.1
    done
    left="$(scratch_plyds)"
    if [[ -n "$left" ]]; then
        printf '\033[31m✗ scratch plyd still running: %s\033[0m\n' "$left" >&2
        kill -KILL $left 2>/dev/null
        rc=1
    fi
    if [[ "$rc" != 0 ]]; then
        for l in "$T"/*.log; do
            [[ -f "$l" ]] && { echo "--- $l"; tail -40 "$l"; }
        done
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
count() { plain "$1" | grep -c -- "$2" || true; }
ppid_of() { ps -o ppid= -p "$1" 2>/dev/null | tr -d ' '; }
exe_of() { readlink "/proc/$1/exe" 2>/dev/null || true; }
windows_on_live() {
    "$1" ls --json 2>/dev/null | grep -q '"name":"live"' \
        && [[ "$("$1" ls --json | grep -o '"windows_open":[0-9]*' | cut -d: -f2)" == "$2" ]]
}

# The shell from before still runs commands, typed with ply $1.
shell_answers() {   # shell_answers <ply> <label> <marker>
    [[ "$(ppid_of "$SHELL_PID")" == "$PLYD_PID" ]] || fail "$2: zsh $SHELL_PID is gone"
    "$1" send live "printf 'PLY%s\\n' $3 > $T/o-$3" >/dev/null
    wait_until 15 "the shell to answer after $2" has_line "$T/o-$3" "PLY$3"
}

if [[ "$OS" == "Linux" ]]; then
    N=70
    while [[ -e "/tmp/.X$N-lock" || -e "/tmp/.X11-unix/X$N" ]]; do N=$((N + 1)); done
    Xvfb ":$N" -screen 0 1280x800x24 -nolisten tcp >"$T/xvfb.log" 2>&1 &
    STARTED+=("$!")
    wait_until 10 "Xvfb :$N" test -e "/tmp/.X11-unix/X$N"
    export DISPLAY=":$N"
    pass "Xvfb on :$N"
else
    export PLY_NO_FOCUS=1
fi

step "1. ply $A_VERSION installed, its plyd running a zsh, a window attached"
PLY_BIN="$DBG" ./scripts/install.sh --upgrade >"$T/install-a.log" 2>&1 || {
    cat "$T/install-a.log"
    fail "installing A failed"
}
nohup "$BIN/plyd" >"$T/plyd.log" 2>&1 &
PLYD_PID=$!
wait_until 10 "plyd's socket" test -S "$SOCK"
nohup "$BIN/ply" -f attach live >"$T/window.log" 2>&1 &
WIN=$!
STARTED+=("$WIN")
wait_until 30 "the window to render" bash -c "sed 's/\x1b\[[0-9;]*m//g' '$T/window.log' | grep -q 'renderer backend='"
wait_until 20 "the window's shell" bash -c "pgrep -P $PLYD_PID >/dev/null"
SHELL_PID="$(pgrep -P "$PLYD_PID" | head -1)"
shell_answers "$BIN/ply" 1 ONE
if [[ "$OS" == "Linux" ]]; then
    wait_until 10 "the window on the X server" bash -c "xdotool search --pid $WIN >/dev/null"
    WID="$(xdotool search --pid "$WIN" | head -1)"
    xdotool windowsize "$WID" 700 420 windowmove "$WID" 37 41
    sleep 0.5
    GEOM_BEFORE="$(xdotool getwindowgeometry "$WID" | grep -E 'Position|Geometry' | sed 's/ (screen.*//' | tr -s ' ')"
fi
pass "plyd $A_VERSION (pid $PLYD_PID), zsh $SHELL_PID, window $WIN${GEOM_BEFORE:+ ($(tr '\n' ' ' <<<"$GEOM_BEFORE"))}"

step "2. ply $B_VERSION installed: plyd switches, the window follows by itself"
PLY_BIN="$B_DBG" ./scripts/install.sh --upgrade >"$T/install-b.log" 2>&1 || {
    cat "$T/install-b.log"
    fail "installing B failed"
}
grep -q "daemon is now plyd $B_VERSION, same pid" "$T/install-b.log" || { cat "$T/install-b.log"; fail "2: plyd didn't switch in place"; }
kill -0 "$PLYD_PID" || fail "2: plyd $PLYD_PID is gone"
wait_until 20 "the window to start again as $B_VERSION" bash -c \
    "sed 's/\x1b\[[0-9;]*m//g' '$T/window.log' | grep -q 'window version=\"$B_VERSION\" followed=true'"
kill -0 "$WIN" || fail "2: window $WIN is gone (it should re-execute in place)"
if [[ "$OS" == "Linux" ]]; then
    [[ "$(exe_of "$WIN")" == "$BIN/ply" ]] || fail "2: window $WIN runs $(exe_of "$WIN"), not $BIN/ply"
    [[ "$("/proc/$WIN/exe" --version)" == "ply $B_VERSION" ]] || fail "2: window $WIN isn't ply $B_VERSION"
    grep -q "window $WIN followed the daemon onto the new build by itself (same pid)" "$T/install-b.log" \
        || { cat "$T/install-b.log"; fail "2: the installer didn't see the window follow"; }
    grep -q "Relaunching" "$T/install-b.log" && fail "2: the installer relaunched a window that follows by itself"
fi
wait_until 20 "the window to attach to live again" windows_on_live "$BIN/ply" 1
shell_answers "$BIN/ply" 2 TWO
if [[ "$OS" == "Linux" ]]; then
    wait_until 10 "the new window on the X server" bash -c "xdotool search --pid $WIN >/dev/null"
    WID="$(xdotool search --pid "$WIN" | head -1)"
    wait_until 10 "the new window to be mapped" bash -c "xdotool search --onlyvisible --pid $WIN >/dev/null"
    GEOM_AFTER="$(xdotool getwindowgeometry "$WID" | grep -E 'Position|Geometry' | sed 's/ (screen.*//' | tr -s ' ')"
    [[ "$GEOM_AFTER" == "$GEOM_BEFORE" ]] || fail "2: the window moved: before $GEOM_BEFORE, after $GEOM_AFTER"
fi
sleep 3
kill -0 "$WIN" || fail "2: window $WIN exited after following"
[[ "$(count "$T/window.log" 'following plyd onto its new build')" == 1 ]] \
    || fail "2: the window followed $(count "$T/window.log" 'following plyd onto its new build') times"
pass "same pid $WIN, now ply $B_VERSION, attached to live${GEOM_AFTER:+ at the same place}; zsh $SHELL_PID answers; plyd $PLYD_PID kept; followed once"

step "3. plyd back on $A_VERSION with a broken ply installed: the window stays and says so"
install -m 755 "$DBG/plyd" "$BIN/plyd"
printf '#!/bin/sh\nexit 1\n' >"$T/broken-ply"
install -m 755 "$T/broken-ply" "$BIN/ply"
rm -f "$XDG_RUNTIME_DIR/ply/swap-status"
kill -USR1 "$PLYD_PID"
wait_until 15 "plyd to switch back" grep -q "^ok $A_VERSION" "$XDG_RUNTIME_DIR/ply/swap-status"
wait_until 20 "the window to say it can't follow" bash -c \
    "sed 's/\x1b\[[0-9;]*m//g' '$T/window.log' | grep -q 'window stays on its build'"
plain "$T/window.log" | grep 'window stays on its build' | grep -q "failed on --version" \
    || fail "3: the window's reason: $(plain "$T/window.log" | grep 'window stays on its build')"
sleep 3
kill -0 "$WIN" || fail "3: window $WIN exited"
[[ "$(count "$T/window.log" 'following plyd onto its new build')" == 1 ]] || fail "3: the window tried to follow again"
[[ "$(count "$T/window.log" 'window stays on its build')" == 1 ]] || fail "3: the window kept retrying"
if [[ "$OS" == "Linux" ]]; then
    [[ "$("/proc/$WIN/exe" --version)" == "ply $B_VERSION" ]] || fail "3: window $WIN isn't ply $B_VERSION any more"
fi
windows_on_live "$DBG/ply" 1 || fail "3: the window isn't attached to live"
shell_answers "$DBG/ply" 3 THREE
pass "window $WIN stays on ply $B_VERSION, attached, and says why; zsh $SHELL_PID answers plyd $A_VERSION (pid $PLYD_PID)"

step "4. stop"
"$DBG/ply" daemon stop --force >/dev/null 2>&1 || kill -TERM "$PLYD_PID"
wait_until 10 "plyd $PLYD_PID to stop" bash -c "! kill -0 $PLYD_PID 2>/dev/null"
PLYD_PID=""
kill -TERM "$WIN" 2>/dev/null || true
wait_until 10 "window $WIN to quit" bash -c "! kill -0 $WIN 2>/dev/null"
[[ -z "$(scratch_plyds)" ]] || fail "scratch plyd left: $(scratch_plyds)"
pass "no scratch plyd or window left (ps)"
echo
pass "a window follows its daemon: all checks passed"
