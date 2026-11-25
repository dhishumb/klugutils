#!/usr/bin/env bash
# Scratch test: does this build's installer take over a running plyd of an
# old release (2.1.0, what megabox runs) without ending a shell?
# Linux only (klugutils docs/plans/linux-wave-1.md, Design 5).
#
#   OLD_BIN=<dir with the old ply, plyd, ply-ai>  (release builds of the
#   old tag; scripts/test-adopt-old.sh doesn't build them)
#
# Four scratch HOMEs, each with its own XDG_RUNTIME_DIR, a window of the
# old release on a private Xvfb display (never :0), and the old plyd
# holding a zsh:
#
#   A. --upgrade with this tree's release build, its state key in a
#      scratch Secret Service (its own D-Bus session and gnome-keyring):
#      the old plyd switches in place, same pid, the shell lives, the old
#      plaintext state is migrated, and the installer replaces the old
#      window (too old to follow the daemon by itself) with a new one on
#      the same display, attached to the same session.
#   B. --migrate with the debug build, failing on purpose after the
#      install (KLUG_MIGRATE_FAIL_AFTER=install): swapped to the new build
#      and back to the old one in place, the folder back, the shell alive.
#   C. --migrate with the debug build for real: moved, swapped, checked,
#      and the old window replaced as in A.
#   D. a plyd too old to switch (its version file says 1.9.0): --upgrade
#      installs nothing, stops nothing, and exits 75 saying so.
#
# Every daemon, window, Xvfb and gnome-keyring here is started by this
# script and stopped by exact pid; `ps` is checked at the end. Never a
# bare `ply`, never the user's socket.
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
[[ -n "${OLD_BIN:-}" ]] || fail "set OLD_BIN to the old release's binaries"
for b in ply plyd ply-ai; do
    [[ -x "$OLD_BIN/$b" ]] || fail "no $OLD_BIN/$b"
    [[ -x "target/release/$b" ]] || fail "no target/release/$b (cargo build --release)"
    [[ -x "target/debug/$b" ]] || fail "no target/debug/$b (cargo build)"
done
OLD_VERSION="$("$OLD_BIN/plyd" --version | head -1 | awk '{print $2}')"
NEW_VERSION="$(target/release/plyd --version | head -1 | awk '{print $2}')"
for t in Xvfb dbus-run-session gnome-keyring-daemon secret-tool zsh; do
    command -v "$t" >/dev/null || fail "needs $t"
done

# Inside its own D-Bus session, for the scratch Secret Service.
if [[ -z "${PLY_ADOPT_IN_DBUS:-}" ]]; then
    exec env PLY_ADOPT_IN_DBUS=1 dbus-run-session -- "$0" "$@"
fi

T="$(mktemp -d /tmp/plya.XXXXXX)"
T="$(cd -P "$T" && pwd)"
STARTED=()   # every pid this script started (windows, Xvfb, keyring)
LOGS=()      # what to show on a failure

# Every plyd whose binary is under $T: only this script starts those.
scratch_plyds() {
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
    for p in $(scratch_plyds); do kill -TERM "$p" 2>/dev/null; done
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
        for l in "${LOGS[@]}"; do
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
ppid_of() { ps -o ppid= -p "$1" 2>/dev/null | tr -d ' '; }
exe_of() { readlink "/proc/$1/exe" 2>/dev/null || true; }

# A private X display: the first free one from :70.
DISPLAY_N=70
while [[ -e "/tmp/.X$DISPLAY_N-lock" || -e "/tmp/.X11-unix/X$DISPLAY_N" ]]; do
    DISPLAY_N=$((DISPLAY_N + 1))
done
Xvfb ":$DISPLAY_N" -screen 0 1280x800x24 -nolisten tcp >"$T/xvfb.log" 2>&1 &
STARTED+=("$!")
wait_until 10 "Xvfb :$DISPLAY_N" test -e "/tmp/.X11-unix/X$DISPLAY_N"
export DISPLAY=":$DISPLAY_N"
pass "Xvfb on :$DISPLAY_N"

# The scratch Secret Service: gnome-keyring on this D-Bus session, its
# login keyring made and unlocked with a test password, in a scratch HOME.
KR_HOME="$T/kr"
mkdir -p "$KR_HOME/.local/share" "$T/krrun"
chmod 700 "$T/krrun"
printf 'scratch-only' | HOME="$KR_HOME" XDG_DATA_HOME="$KR_HOME/.local/share" XDG_RUNTIME_DIR="$T/krrun" \
    gnome-keyring-daemon --foreground --unlock --components=secrets >"$T/keyring.log" 2>&1 &
STARTED+=("$!")
wait_until 10 "the scratch Secret Service" bash -c \
    "printf x | secret-tool store --label=probe ply-adopt probe >/dev/null 2>&1"
secret-tool clear ply-adopt probe
pass "a scratch Secret Service on $DBUS_SESSION_BUS_ADDRESS"

# One scratch world: HOME, runtime dir, ply's bin dir, the old release
# installed the way its installer left megabox (binaries and
# .plyd.version; no hashes, megabox has no shasum), its plyd running, and
# its window attached to session `live` with one zsh.
setup() {   # setup <name> [state-dir-too]
    W="$T/$1"
    export HOME="$W/h" XDG_RUNTIME_DIR="$W/r"
    export KLUG_HOME="$HOME/.klugutils" KLUG_SCRATCH=1 SHELL=/bin/zsh
    export PATH="$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin"
    unset PLY_STATE_DIR XDG_DATA_HOME XDG_CONFIG_HOME XDG_STATE_HOME PLY_CONFIG PLY_CONFIG_DIR \
        PLY_TEST_KEYSTORE PLY_TEST_RECOVERY_PUB DHISHUMB_RECOVERY_PUB PLY_SESSION ZDOTDIR \
        PREFIX BIN_DIR SIGN_IDENTITY PLY_CODESIGN_CERT KLUG_MIGRATE_FAIL_AFTER PLY_NO_RELAUNCH
    mkdir -p "$HOME/.local/bin" "$XDG_RUNTIME_DIR"
    chmod 700 "$HOME" "$XDG_RUNTIME_DIR"
    : >"$HOME/.zshrc"
    BIN="$HOME/.local/bin"
    SOCK="$XDG_RUNTIME_DIR/ply/sock"
    # Where plyd would put it anyway; set, the key's account is a scratch
    # one whatever HOME is.
    [[ -z "${2:-}" ]] || export PLY_STATE_DIR="$HOME/.ply"
    cp "$OLD_BIN/ply" "$OLD_BIN/plyd" "$OLD_BIN/ply-ai" "$BIN/"
    printf '%s\n' "$OLD_VERSION" >"$BIN/.plyd.version"
    nohup "$BIN/plyd" >"$W/plyd.log" 2>&1 &
    PLYD_PID=$!
    LOGS+=("$W/plyd.log")
    wait_until 10 "the old plyd's socket" test -S "$SOCK"
    nohup "$BIN/ply" -f attach live >"$W/window.log" 2>&1 &
    WINDOW_PID=$!
    STARTED+=("$WINDOW_PID")
    LOGS+=("$W/window.log")
    wait_until 20 "the old window's shell" bash -c "pgrep -P $PLYD_PID >/dev/null"
    SHELL_PID="$(pgrep -P "$PLYD_PID" | head -1)"
    N_SHELLS="$(pgrep -P "$PLYD_PID" | wc -l | tr -d ' ')"
    "$BIN/ply" send live "printf 'PLY%s\\n' ONE > $W/o1"
    wait_until 15 "the shell to answer the old ply" has_line "$W/o1" PLYONE
    [[ -f "$HOME/.ply/state.redb" ]] || fail "$1: the old plyd keeps no ~/.ply/state.redb"
    pass "$1: plyd $OLD_VERSION (pid $PLYD_PID) serves zsh $SHELL_PID to an old window (pid $WINDOW_PID)"
}

# The shell from before still runs commands, typed by the installed ply.
shell_answers() {   # shell_answers <label> <marker>
    [[ "$(ppid_of "$SHELL_PID")" == "$PLYD_PID" ]] || fail "$1: zsh $SHELL_PID is gone"
    rm -f "$W/o-$2"
    "$BIN/ply" send live "printf 'PLY%s\\n' $2 > $W/o-$2" >/dev/null
    wait_until 15 "the shell to answer after $1" has_line "$W/o-$2" "PLY$2"
}

# After the switch: the installer started the old window's replacement
# on the same display, attached to the same session, and the old one
# quit. plyd and the shell untouched.
window_replaced() {   # window_replaced <label> <install log>
    local line new st
    line="$(sed 's/\x1b\[[0-9;]*m//g' "$2" | grep "window $WINDOW_PID → pid " || true)"
    [[ -n "$line" ]] || { cat "$2"; fail "$1: the installer didn't relaunch window $WINDOW_PID"; }
    new="$(sed -E 's/.*→ pid ([0-9]+) .*/\1/' <<<"$line")"
    STARTED+=("$new")
    ! kill -0 "$WINDOW_PID" 2>/dev/null || fail "$1: the old window $WINDOW_PID is still running"
    sleep 2
    kill -0 "$new" 2>/dev/null || fail "$1: the new window $new exited"
    [[ "$(exe_of "$new")" == "$BIN/ply" ]] || fail "$1: window $new runs $(exe_of "$new")"
    [[ "$("/proc/$new/exe" --version)" == "ply $NEW_VERSION" ]] || fail "$1: window $new isn't ply $NEW_VERSION"
    tr '\0' '\n' <"/proc/$new/environ" | grep -qx "DISPLAY=$DISPLAY" || fail "$1: window $new isn't on $DISPLAY"
    [[ "$(tr '\0' ' ' <"/proc/$new/cmdline")" == "$BIN/ply -f attach live " ]] \
        || fail "$1: window $new runs $(tr '\0' ' ' <"/proc/$new/cmdline")"
    st="$("$BIN/ply" ls --json)"
    [[ "$st" == *'"name":"live"'* && "$st" == *'"windows_open":1'* ]] || fail "$1: no window on live: $st"
    kill -0 "$PLYD_PID" || fail "$1: the new window ended plyd"
    [[ "$(ppid_of "$SHELL_PID")" == "$PLYD_PID" ]] || fail "$1: zsh $SHELL_PID is gone"
    pass "$1: window $WINDOW_PID ($OLD_VERSION) replaced by $new (ply $NEW_VERSION) on $DISPLAY, attached to live; plyd $PLYD_PID and zsh $SHELL_PID untouched"
    WINDOW_PID="$new"
}

stop_world() {
    "$BIN/ply" daemon stop --force >/dev/null 2>&1 || kill -TERM "$PLYD_PID" 2>/dev/null || true
    kill -TERM "$WINDOW_PID" 2>/dev/null || true
    wait_until 10 "plyd $PLYD_PID to stop" bash -c "! kill -0 $PLYD_PID 2>/dev/null"
}

step "A. --upgrade: $OLD_VERSION → $NEW_VERSION (release, scratch Secret Service), in place"
setup a state-dir
if ! PLY_BIN="$REPO_ROOT/target/release" ./scripts/install.sh --upgrade >"$W/install.log" 2>&1; then
    cat "$W/install.log"
    fail "A: --upgrade failed"
fi
LOGS+=("$W/install.log")
grep -q "daemon is now plyd $NEW_VERSION, same pid; every shell kept running" "$W/install.log" \
    || { cat "$W/install.log"; fail "A: the daemon didn't switch in place"; }
kill -0 "$PLYD_PID" || fail "A: plyd $PLYD_PID is gone"
[[ "$(exe_of "$PLYD_PID")" == "$BIN/plyd" ]] || fail "A: plyd $PLYD_PID runs $(exe_of "$PLYD_PID"), not the new $BIN/plyd"
[[ "$(pgrep -P "$PLYD_PID" | wc -l | tr -d ' ')" == "$N_SHELLS" ]] || fail "A: shells before $N_SHELLS, after $(pgrep -P "$PLYD_PID" | wc -l)"
shell_answers A TWO
pass "A: same pid $PLYD_PID, now $BIN/plyd $NEW_VERSION; zsh $SHELL_PID answers the new ply"
st="$("$BIN/ply" store status --json)"
[[ "$st" == *'"state":"open"'* && "$st" == *'"keystore":"secret-service"'* ]] || fail "A: the state isn't open from the Secret Service: $st"
[[ ! -e "$PLY_STATE_DIR/state.redb" && -s "$PLY_STATE_DIR/state.db" ]] || fail "A: the old state wasn't migrated"
[[ ! -e "$PLY_STATE_DIR/state.redb.pre-swap" ]] || fail "A: the plaintext copy kept for a switch back is still there"
[[ ! -e "$PLY_STATE_DIR/db-key" ]] || fail "A: a key file was written beside a working Secret Service"
account="$(grep -o '"account":"[^"]*"' <<<"$st" | cut -d'"' -f4)"
[[ "$account" == db-key-* ]] || fail "A: a scratch store got account $account"
secret-tool lookup service dev.dhishumb.ply username "$account" | grep -Eq '^[0-9a-f]{64}$' \
    || fail "A: no key under $account in the scratch Secret Service"
pass "A: state.redb migrated into state.db, its key in the scratch Secret Service ($account)"
[[ "$("$BIN/ply" ls --json)" == *'"name":"live"'* ]] || fail "A: session live isn't listed"
window_replaced A "$W/install.log"
shell_answers A2 AFTER
stop_world
unset PLY_STATE_DIR

step "B. --migrate failing after the install: swapped there and back in place"
setup b
HASHES="$(cd "$BIN" && sha256sum ply plyd ply-ai)"
if KLUG_MIGRATE_FAIL_AFTER=install PLY_BIN="$REPO_ROOT/target/debug" ./scripts/install.sh --migrate >"$W/m1.log" 2>&1; then
    cat "$W/m1.log"
    fail "B: --migrate with KLUG_MIGRATE_FAIL_AFTER=install exited 0"
fi
LOGS+=("$W/m1.log")
grep -q 'KLUG_MIGRATE_FAIL_AFTER=install' "$W/m1.log" || { cat "$W/m1.log"; fail "B: it failed for another reason"; }
grep -q 'same pid; every shell kept' "$W/m1.log" || { cat "$W/m1.log"; fail "B: plyd wasn't swapped to the new build"; }
grep -q "is back on plyd $OLD_VERSION" "$W/m1.log" || { cat "$W/m1.log"; fail "B: plyd wasn't swapped back"; }
[[ -d "$HOME/.ply" && ! -L "$HOME/.ply" && ! -e "$KLUG_HOME" ]] || fail "B: the folder isn't back"
[[ -s "$HOME/.ply/state.redb" && ! -e "$HOME/.ply/state.db" && -e "$HOME/.ply/state.db.rolled-back" ]] \
    || fail "B: the plaintext state isn't back for $OLD_VERSION: $(ls "$HOME/.ply")"
[[ "$(cd "$BIN" && sha256sum ply plyd ply-ai)" == "$HASHES" ]] || fail "B: the old binaries aren't back"
kill -0 "$PLYD_PID" || fail "B: plyd $PLYD_PID is gone"
[[ "$(exe_of "$PLYD_PID")" == "$BIN/plyd" ]] || fail "B: plyd runs $(exe_of "$PLYD_PID")"
[[ "$("$BIN/plyd" --version | head -1)" == "plyd $OLD_VERSION" ]] || fail "B: the installed plyd isn't $OLD_VERSION"
shell_answers B BACK
[[ "$(pgrep -P "$PLYD_PID" | wc -l | tr -d ' ')" == "$N_SHELLS" ]] || fail "B: shells before $N_SHELLS, after"
pass "B: exit 1; plyd $PLYD_PID went to $NEW_VERSION and back to $OLD_VERSION in place, zsh $SHELL_PID answers the old ply"

step "C. --migrate: moved, swapped in place, checked"
if ! PLY_BIN="$REPO_ROOT/target/debug" ./scripts/install.sh --migrate >"$W/m2.log" 2>&1; then
    cat "$W/m2.log"
    fail "C: --migrate failed"
fi
LOGS+=("$W/m2.log")
NEW="$KLUG_HOME/data/ply"
[[ -L "$HOME/.ply" && "$(readlink "$HOME/.ply")" == "$NEW" && -d "$NEW" ]] || fail "C: ~/.ply isn't a link to $NEW"
grep -q "kept all $N_SHELLS of its shells" "$W/m2.log" || { cat "$W/m2.log"; fail "C: the installer didn't check the shells"; }
[[ ! -e "$NEW/state.redb" && ! -e "$NEW/state.redb.pre-swap" && -s "$NEW/state.db" ]] || fail "C: state files: $(ls "$NEW")"
kill -0 "$PLYD_PID" || fail "C: plyd $PLYD_PID is gone"
shell_answers C MIGRATED
st="$("$BIN/ply" store status --json)"
[[ "$st" == *'"state":"open"'* && "$st" == *"\"db\":\"$NEW/state.db\""* ]] || fail "C: the state isn't open from $NEW: $st"
pass "C: ~/.ply → $NEW, plyd $PLYD_PID $NEW_VERSION in place, zsh $SHELL_PID answers, state open from $NEW"
window_replaced C "$W/m2.log"
echo "    what --migrate printed:"
sed 's/\x1b\[[0-9;]*m//g; s/^/      /' "$W/m2.log"
stop_world

step "D. a plyd too old to switch in place: --upgrade waits, exit 75"
setup d
printf '1.9.0\n' >"$BIN/.plyd.version"
HASHES="$(cd "$BIN" && sha256sum ply plyd ply-ai)"
rc=0
PLY_BIN="$REPO_ROOT/target/release" ./scripts/install.sh --upgrade >"$W/install.log" 2>&1 || rc=$?
LOGS+=("$W/install.log")
[[ "$rc" == 75 ]] || { cat "$W/install.log"; fail "D: exit $rc, not 75"; }
grep -q "plyd $PLYD_PID holds 1 shell; they end when it restarts" "$W/install.log" || { cat "$W/install.log"; fail "D: no count of the shells"; }
[[ "$(cd "$BIN" && sha256sum ply plyd ply-ai)" == "$HASHES" ]] || fail "D: something was installed"
kill -0 "$PLYD_PID" || fail "D: plyd $PLYD_PID is gone"
shell_answers D WAITED
pass "D: exit 75, nothing installed, plyd $PLYD_PID and zsh $SHELL_PID untouched"
sed 's/^/    /' "$W/install.log" | grep -v '^    $' | tail -8
stop_world

step "E. no scratch plyd left"
wait_until 10 "every scratch plyd to stop" bash -c "[[ -z \"\$(for p in \$(pgrep -x plyd); do readlink /proc/\$p/exe; done | grep '^$T/')\" ]]"
pass "no scratch plyd left (ps)"
echo
pass "the $OLD_VERSION → $NEW_VERSION takeover: all checks passed"
