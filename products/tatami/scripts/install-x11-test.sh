#!/usr/bin/env bash
# Linux: scripts/install.sh against a running window manager, in a scratch
# HOME on a headless X server of its own (never the session's display):
#
#   1. a first install: binaries and config, and no tatamid started;
#   2. the X session (here: this script, as ~/.xinitrc would) starts the
#      installed tatamid, with two terminals on two workspaces;
#   3. --migrate while it runs: it has ended (klugutils tag last-migrate),
#      so exit 1 with the pointer line, nothing installed, the window
#      manager untouched;
#   4. --upgrade with a changed build, from an environment without the
#      session's XDG_RUNTIME_DIR: swapped in place (same pid, the new
#      file, both windows where they were);
#   5. --upgrade again: nothing to swap;
#   6. --upgrade with a build that cannot take over: the swap fails, the
#      old image goes on, exit 75 with the way to switch; and the rerun
#      with a good build swaps (a 75 is "waiting", not a dead end).
#
# Needs: Xvfb, st. KLUG_SCRATCH=1 throughout. Usage: scripts/install-x11-test.sh
# (KEEP=1 keeps the scratch dir).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
[[ "$(uname -s)" == "Linux" ]] || { echo "install-x11-test: Linux only"; exit 2; }

pass=0
ok()   { printf '  ok   %s\n' "$*"; pass=$((pass + 1)); }
die()  { printf '  FAIL %s\n' "$*" >&2; [[ -s "${SCR:-/nonexistent}/out.log" ]] && sed 's/^/    | /' "$SCR/out.log" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

me="$(id -u)"
# The user's own window manager, if any: a tatamid from the real
# ~/.local/bin (other builds' debug daemons come and go on a shared box).
REAL_BIN="$HOME/.local/bin/tatamid"
users_tatamid() {
    local p
    for p in $(pgrep -u "$me" -x tatamid 2>/dev/null || true); do
        [[ "$(readlink "/proc/$p/exe" 2>/dev/null)" == "$REAL_BIN"* ]] && printf '%s ' "$p"
    done
    return 0
}
real_tatamid="$(users_tatamid)"

step "build (debug)"
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo build -q -p tatamid -p tatami
NEW_BIN="$ROOT/target/debug"

SCR="$(mktemp -d "${TMPDIR:-/tmp}/tatami-x11-install.XXXXXX")"
SCR="$(cd "$SCR" && pwd -P)"
XV="" WM="" PIDS=""
cleanup() {
    set +e
    [[ -n "$WM" ]] && kill -0 "$WM" 2>/dev/null && cli quit >/dev/null 2>&1
    sleep 0.3
    # shellcheck disable=SC2086
    kill $PIDS $WM $XV 2>/dev/null
    if [[ "${KEEP:-0}" == "1" ]]; then echo "kept $SCR"; else rm -rf "$SCR"; fi
}
trap cleanup EXIT

export HOME="$SCR/home" KLUG_HOME="$SCR/home/.klugutils" KLUG_SCRATCH=1
export BIN_DIR="$SCR/bin" TATAMI_BIN="$NEW_BIN"
unset XDG_CONFIG_HOME XDG_STATE_HOME XDG_DATA_HOME TATAMI_CONFIG TATAMI_STATE_DIR TATAMI_SOCK
# Everything here, the installer included, talks to the scratch session's
# socket; never the real one under /run/user.
SESSION_RUNTIME="$SCR/run"
export XDG_RUNTIME_DIR="$SESSION_RUNTIME"
mkdir -p "$HOME" "$BIN_DIR" "$SESSION_RUNTIME"
chmod 700 "$SESSION_RUNTIME"

N=97; while [[ -e "/tmp/.X11-unix/X$N" || -e "/tmp/.X$N-lock" ]]; do N=$((N + 1)); done
Xvfb ":$N" -screen 0 1600x900x24 -nolisten tcp >"$SCR/xvfb.log" 2>&1 & XV=$!
sleep 0.7

install_sh() { # install_sh [env…] -- args: output in out.log, status in RC
    local -a envs=()
    while [[ "$1" != "--" ]]; do envs+=("$1"); shift; done
    shift
    set +e
    env ${envs[@]+"${envs[@]}"} "$ROOT/scripts/install.sh" "$@" >"$SCR/out.log" 2>&1
    RC=$?
    set -e
}
sha() { sha256sum "$1" | awk '{print $1}'; }
cli() { XDG_RUNTIME_DIR="$SESSION_RUNTIME" "$BIN_DIR/tatami" "$@"; }
ws_of() { cli list-windows --all | awk -v t="$1" '$3==t{print $4}'; }

step "1. first install"
install_sh --
[[ "$RC" == "0" ]] && ok "exits 0" || die "first install exited $RC"
[[ -x "$BIN_DIR/tatamid" && -x "$BIN_DIR/tatami" ]] && ok "installed tatamid and tatami" || die "binaries missing"
[[ -f "$KLUG_HOME/data/tatami/config/config.toml" ]] && ok "seeded the config" || die "no config"
grep -q "X session starts tatamid" "$SCR/out.log" && ok "says the X session starts it" || die "no next steps"
[[ -z "$(pgrep -u "$me" -x tatamid | while read -r p; do [[ "$(readlink /proc/"$p"/exe)" == "$BIN_DIR/tatamid"* ]] && echo "$p"; done)" ]] \
    && ok "started no tatamid" || die "the installer started a tatamid"

step "2. the session starts it"
(cd "$HOME" && DISPLAY=":$N" XDG_RUNTIME_DIR="$SESSION_RUNTIME" RUST_LOG=info exec "$BIN_DIR/tatamid") >>"$SCR/wm.log" 2>&1 &
WM=$!
for _ in $(seq 1 50); do cli ping >/dev/null 2>&1 && break; sleep 0.1; done
cli ping >/dev/null 2>&1 && ok "tatamid answers (pid $WM)" || die "tatamid did not start: $(cat "$SCR/wm.log")"
for t in one two; do DISPLAY=":$N" st -t "$t" -e sleep 600 2>/dev/null & PIDS="$PIDS $!"; sleep 0.5; done
cli move-node-to-workspace 2 >/dev/null   # the newest window has the focus
sleep 0.3
[[ "$(ws_of one) $(ws_of two)" == "ws=1 ws=2" ]] && ok "two windows on two workspaces" || die "layout: $(cli list-windows --all)"
bins_before="$(sha "$BIN_DIR/tatamid") $(sha "$BIN_DIR/tatami")"

step "3. --migrate while it runs"
install_sh -- --migrate
[[ "$RC" == "1" ]] && ok "exits 1" || die "--migrate exited $RC"
grep -qxF "tatami: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main." "$SCR/out.log" && ok "says it has ended, with the pointer" || die "no pointer line"
[[ "$(sha "$BIN_DIR/tatamid") $(sha "$BIN_DIR/tatami")" == "$bins_before" ]] && ok "the binaries stayed" || die "binaries changed"
kill -0 "$WM" && ok "the window manager runs on (pid $WM)" || die "the window manager is gone"

step "4. --upgrade with a changed build, from another environment"
mkdir -p "$SCR/new"
cp "$NEW_BIN/tatamid" "$NEW_BIN/tatami" "$SCR/new/"
printf 'build two' >> "$SCR/new/tatamid"   # trailing bytes: same program, another hash
install_sh -u XDG_RUNTIME_DIR TATAMI_BIN="$SCR/new" -- --upgrade
[[ "$RC" == "0" ]] && ok "exits 0" || die "--upgrade exited $RC"
grep -q "swapped the window manager in place" "$SCR/out.log" && ok "says it swapped in place" || die "no swap"
kill -0 "$WM" && ok "same pid ($WM)" || die "the window manager is gone"
exe="$(readlink "/proc/$WM/exe")"
[[ "$exe" == "$BIN_DIR/tatamid" ]] && ok "it runs the installed file now" || die "exe is $exe"
[[ "$(ws_of one) $(ws_of two)" == "ws=1 ws=2" ]] && ok "both windows where they were" || die "layout after: $(cli list-windows --all)"

step "5. --upgrade again"
install_sh TATAMI_BIN="$SCR/new" -- --upgrade
[[ "$RC" == "0" ]] && ok "exits 0" || die "exited $RC"
grep -q "already runs the installed build" "$SCR/out.log" && ok "nothing to swap" || die "swapped again"

step "6. a build that cannot take over"
mkdir -p "$SCR/bad"
cp "$NEW_BIN/tatami" "$SCR/bad/"
printf '#!/bin/sh\necho "not a tatamid"\n' > "$SCR/bad/tatamid"
chmod 755 "$SCR/bad/tatamid"
install_sh TATAMI_BIN="$SCR/bad" -- --upgrade
[[ "$RC" == "75" ]] && ok "exits 75 (waiting)" || die "exited $RC"
grep -q "hot swap failed" "$SCR/out.log" && ok "says the swap failed" || die "no failure named"
grep -q "alt+s u" "$SCR/out.log" && ok "says how to switch" || die "no way to switch"
kill -0 "$WM" && cli ping >/dev/null && ok "the old image goes on and answers" || die "the window manager is gone"
[[ "$(ws_of one) $(ws_of two)" == "ws=1 ws=2" ]] && ok "both windows where they were" || die "layout: $(cli list-windows --all)"
install_sh TATAMI_BIN="$NEW_BIN" -- --upgrade
[[ "$RC" == "0" ]] && grep -q "swapped the window manager in place" "$SCR/out.log" \
    && ok "the rerun with a good build swaps (exit 0)" || die "rerun exited $RC"
[[ "$(readlink "/proc/$WM/exe")" == "$BIN_DIR/tatamid" ]] && ok "same pid, the installed file" || die "exe after rerun"

step "the user's tatamid"
now="$(users_tatamid)"
[[ "$now" == "$real_tatamid" ]] && ok "same pid(s) as before: ${now:-none}" || die "tatamid pids changed: '$real_tatamid' → '$now'"

printf '\n%d checks passed\n' "$pass"
