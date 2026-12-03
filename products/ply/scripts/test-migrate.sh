#!/usr/bin/env bash
# Scratch-HOME test of `install.sh --migrate` (klugutils
# docs/plans/klug-migrate.md, wave 2). Everything runs under a temp HOME,
# XDG_RUNTIME_DIR and KLUG_HOME with KLUG_SCRATCH=1, on a debug build
# (its state keys are files in the state folder, never the Keychain):
#
#   1. a scratch plyd on the old layout (~/.ply), a zsh in it, saved state;
#   2. --migrate failing on purpose after the rename, then after the
#      install: everything is back (folder, binaries, daemon, shell);
#   3. --migrate for real: the shell from before survives the hot-swap and
#      still works through ~/.ply (now a symlink), new shells get the new
#      folder, the state opens from data/ply, and a cold start finds it;
#   4. --migrate again: an upgrade, nothing moved;
#   5. the scratch plyd is stopped with `ply daemon stop --force` on the
#      scratch socket, and `ps` shows no scratch plyd left.
#
# macOS and Linux; the Plyterm.app and signing checks are macOS's.
#
# Never a bare `ply`, never the user's socket: every ply command here
# runs with the scratch XDG_RUNTIME_DIR. SKIP_BUILD=1 reuses target/debug.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
step() { printf '\n\033[1m%s\033[0m\n' "$*"; }
fail() {
    printf '\033[31m✗ %s\033[0m\n' "$*" >&2
    exit 1
}

if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
    CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo build --workspace
fi
DBG="$REPO_ROOT/target/debug"
for b in ply plyd ply-ai; do
    [[ -x "$DBG/$b" ]] || fail "no $DBG/$b"
done
# One build: a ply of another version or protocol would make the scratch
# plyd step aside, and a pre-1.1 one would reach for pkill.
[[ "$("$DBG/ply" --version | awk '{print $2}')" == "$("$DBG/plyd" --version | head -1 | awk '{print $2}')" ]] \
    || fail "ply and plyd in $DBG are different builds"

# Short: the socket path has to stay under 104 bytes. Canonical, so the
# paths plyd reports compare equal to ours (/tmp is /private/tmp).
T="$(mktemp -d /tmp/plym.XXXXXX)"
T="$(cd -P "$T" && pwd)"
export HOME="$T/h"
export XDG_RUNTIME_DIR="$T/r"
export KLUG_HOME="$HOME/.klugutils"
export KLUG_SCRATCH=1
export SHELL=/bin/zsh
export PATH="$HOME/.local/bin:$PATH"
unset PLY_STATE_DIR XDG_DATA_HOME XDG_CONFIG_HOME XDG_STATE_HOME PLY_CONFIG PLY_CONFIG_DIR \
    PLY_TEST_KEYSTORE PLY_TEST_RECOVERY_PUB DHISHUMB_RECOVERY_PUB PLY_SESSION ZDOTDIR \
    PREFIX BIN_DIR APP_DIR SIGN_IDENTITY PLY_CODESIGN_CERT KLUG_MIGRATE_FAIL_AFTER
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$HOME" "$XDG_RUNTIME_DIR"
: > "$HOME/.zshrc"   # no zsh-newuser-install prompt in a pane
BIN="$HOME/.local/bin"
OLD="$HOME/.ply"
NEW="$KLUG_HOME/data/ply"
SOCK="$XDG_RUNTIME_DIR/ply/sock"
APPS_BEFORE="$(stat -f %m /Applications/Plyterm.app 2>/dev/null || echo none)"

# The scratch daemon's pid, and every scratch plyd still alive (any plyd
# whose binary is under $T: only this script starts those). Linux's `ps`
# names only the command, so its binary is read from /proc.
PLYD_PID=""
scratch_plyds() {
    if [[ "$(uname -s)" == "Darwin" ]]; then
        ps -axo pid=,comm= | awk -v t="$T/" 'index($2, t) == 1 && $2 ~ /\/plyd$/ {print $1}'
        return
    fi
    local p exe
    for p in $(pgrep -x plyd || true); do
        exe="$(readlink "/proc/$p/exe" 2>/dev/null || true)"
        [[ "$exe" == "$T/"*/plyd* ]] && echo "$p"
    done
    return 0
}
inode_of() {
    if [[ "$(uname -s)" == "Darwin" ]]; then stat -f %i "$1"; else stat -c %i "$1"; fi
}
no_scratch_plyds() { [[ -z "$(scratch_plyds)" ]]; }

cleanup() {
    local rc=$? left
    set +e
    if [[ -S "$SOCK" ]]; then
        "$BIN/ply" daemon stop --force >/dev/null 2>&1
    fi
    for _ in $(seq 1 50); do
        [[ -z "$(scratch_plyds)" ]] && break
        sleep 0.1
    done
    left="$(scratch_plyds)"
    if [[ -n "$left" ]]; then
        # Started by this script, in its scratch runtime dir, and it
        # didn't stop when asked: only these pids, never any other.
        printf '\033[31m✗ scratch plyd still running after `ply daemon stop`: %s\033[0m\n' "$left" >&2
        kill -TERM $left 2>/dev/null
        rc=1
    fi
    rm -rf "$T" "$REPO_ROOT/dist"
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

# The installer, as klug runs it: the debug build, scratch-safe.
install_sh() {
    PLY_BIN="$DBG" ./scripts/install.sh "$@"
}

# Type a line into session $1's focused pane.
send() { "$BIN/ply" send "$1" "$2" >/dev/null; }

store_json() { "$BIN/ply" store status --json; }

# Live panes of session $1, by the daemon.
live_panes() {
    "$BIN/ply" daemon shells --json | grep -o "\"session\":\"$1\"" | wc -l | tr -d ' '
}
one_live_pane() { [[ "$(live_panes "$1")" == 1 ]]; }

# A session whose one pane is a plain login shell ($SHELL, zsh), with
# ply's integration: `ply run` panes are commands and get none. A new
# session made for a split starts with that shell; the split's command
# ends, and the shell has the focus again.
new_shell_session() {
    "$BIN/ply" run "$1" --new --no-window --split right -- /bin/sleep 1 >/dev/null
    sleep 1.5
    wait_until 10 "session $1's split to close" one_live_pane "$1"
}
json_str() { grep -o "\"$1\":\"[^\"]*\"" | head -1 | cut -d'"' -f4; }
json_num() { grep -o "\"$1\":[0-9]*" | head -1 | cut -d: -f2; }
canon() { (cd -P "$1" && pwd); }

step "1. the old layout: a scratch plyd, a shell in it, saved state"
PLY_SKIP_MACAPP=1 install_sh --upgrade >"$T/install0.log" 2>&1 || {
    cat "$T/install0.log"
    fail "the first scratch install failed"
}
[[ -x "$BIN/plyd" && -f "$BIN/.plyd.version" ]] || fail "nothing installed in $BIN"
[[ ! -e "$OLD" && ! -e "$KLUG_HOME" ]] || fail "an --upgrade made ply's folder"
pass "installed the debug build in $BIN"
nohup "$BIN/plyd" >"$T/plyd.log" 2>&1 &
PLYD_PID=$!
wait_until 10 "the scratch plyd's socket" test -S "$SOCK"
[[ -d "$OLD" && ! -L "$OLD" ]] || fail "plyd didn't make $OLD"
new_shell_session mig
# The ~/.ply path a running shell holds: its integration script (the
# ZDOTDIR shim hands ZDOTDIR back to the user's own folder).
send mig "print -r -- \$PLY_SHELL_INTEGRATION > $T/zd1; printf 'PLY%s\\n' ONE > $T/o1"
wait_until 15 "the first shell to answer" has_line "$T/o1" PLYONE
[[ "$(cat "$T/zd1")" == "$OLD/shell/ply.zsh" ]] || fail "the shell's integration is $(cat "$T/zd1"), not in $OLD"
SHELL_PID="$(pgrep -P "$PLYD_PID" | head -1)"
[[ -n "$SHELL_PID" ]] || fail "no shell under plyd $PLYD_PID"
N_SHELLS="$(pgrep -P "$PLYD_PID" | wc -l | tr -d ' ')"
st="$(store_json)"
[[ "$(json_str state <<<"$st")" == open ]] || fail "the scratch state isn't open: $st"
[[ "$(dirname "$(json_str db <<<"$st")")" == "$OLD" ]] || fail "the state isn't in $OLD: $st"
wait_until 10 "the layout to be saved" test -s "$OLD/state.db"
OLD_ACCOUNT="$(json_str account <<<"$st")"
[[ "$OLD_ACCOUNT" == db-key-* ]] || fail "a scratch store got account $OLD_ACCOUNT"
pass "plyd $PLYD_PID serves zsh $SHELL_PID from $OLD (account $OLD_ACCOUNT, test keystore)"

# What a rollback has to give back: the installed binaries, by hash.
bin_hashes() {
    if command -v shasum >/dev/null; then
        (cd "$BIN" && shasum -a 256 ply plyd ply-ai)
    else
        (cd "$BIN" && sha256sum ply plyd ply-ai)
    fi
}
HASHES="$(bin_hashes)"

assert_back_as_before() {   # assert_back_as_before <label>
    [[ -d "$OLD" && ! -L "$OLD" ]] || fail "$1: $OLD isn't a folder again"
    [[ ! -e "$NEW" && ! -L "$NEW" ]] || fail "$1: $NEW is still there"
    [[ ! -e "$KLUG_HOME" ]] || fail "$1: $KLUG_HOME, made by the migrate, is still there"
    [[ "$(bin_hashes)" == "$HASHES" ]] || fail "$1: the installed binaries changed"
    kill -0 "$PLYD_PID" 2>/dev/null || fail "$1: plyd $PLYD_PID is gone"
    [[ "$(ps -o ppid= -p "$SHELL_PID" | tr -d ' ')" == "$PLYD_PID" ]] || fail "$1: shell $SHELL_PID is gone"
    local st
    st="$(store_json)"
    [[ "$(json_str state <<<"$st")" == open ]] || fail "$1: the state isn't open: $st"
    [[ "$(dirname "$(json_str db <<<"$st")")" == "$OLD" ]] || fail "$1: the state isn't open from $OLD: $st"
    rm -f "$T/ob"
    send mig "printf 'PLY%s\\n' BACK > $T/ob"
    wait_until 15 "the shell to answer after $1" has_line "$T/ob" PLYBACK
}

step "1b. a plyd that can't switch in place: --migrate waits (exit 75) with klug's line"
# Its version file says 1.9.0: older than switching in place.
cp -p "$BIN/.plyd.version" "$T/plyd.version"
printf '1.9.0\n' >"$BIN/.plyd.version"
rc=0
KLUG=1 PLY_SKIP_MACAPP=1 install_sh --migrate >"$T/m0.log" 2>&1 || rc=$?
cp -p "$T/plyd.version" "$BIN/.plyd.version"
[[ "$rc" == 75 ]] || { cat "$T/m0.log"; fail "1b: exit $rc, not 75"; }
grep -qx "klug-signal: ply-restart-needed pid=$PLYD_PID shells=$N_SHELLS why=plyd 1.9.0 predates switching in place (2.0.0)" "$T/m0.log" \
    || { cat "$T/m0.log"; fail "1b: no klug-signal line for plyd $PLYD_PID with $N_SHELLS shell(s)"; }
assert_back_as_before "a --migrate that waited"
pass "exit 75 and klug's line (plyd $PLYD_PID, $N_SHELLS shell(s)); $OLD, the binaries, plyd and zsh $SHELL_PID as they were"

step "1c. --upgrade for klug's restart (KLUG_PLY_RESTART=1): the new plyd reads the key, nothing running is touched"
rc=0
KLUG=1 KLUG_PLY_RESTART=1 PLY_SKIP_MACAPP=1 install_sh --upgrade >"$T/u1.log" 2>&1 || rc=$?
[[ "$rc" == 0 ]] || { cat "$T/u1.log"; fail "1c: exit $rc"; }
grep -qx 'klug-signal: ply-key-ok' "$T/u1.log" || { cat "$T/u1.log"; fail "1c: no ply-key-ok line"; }
! grep -q 'switching the running daemon' "$T/u1.log" || { cat "$T/u1.log"; fail "1c: it switched the daemon"; }
kill -0 "$PLYD_PID" 2>/dev/null || fail "1c: plyd $PLYD_PID is gone"
[[ "$(ps -o ppid= -p "$SHELL_PID" | tr -d ' ')" == "$PLYD_PID" ]] || fail "1c: shell $SHELL_PID is gone"
[[ "$(json_str state <<<"$(store_json)")" == open ]] || fail "1c: the state isn't open"
HASHES="$(bin_hashes)"
pass "exit 0 and ply-key-ok; plyd $PLYD_PID and zsh $SHELL_PID untouched"

step "2a. --migrate failing after the rename puts everything back"
if KLUG_MIGRATE_FAIL_AFTER=rename PLY_SKIP_MACAPP=1 install_sh --migrate >"$T/m1.log" 2>&1; then
    cat "$T/m1.log"
    fail "--migrate with KLUG_MIGRATE_FAIL_AFTER=rename exited 0"
fi
grep -q 'KLUG_MIGRATE_FAIL_AFTER=rename' "$T/m1.log" || { cat "$T/m1.log"; fail "it failed for another reason"; }
assert_back_as_before "a failure after the rename"
pass "exit 1; $OLD, the binaries, plyd $PLYD_PID and zsh $SHELL_PID are as they were"

step "2b. --migrate failing after the install and the swap puts everything back"
if KLUG_MIGRATE_FAIL_AFTER=install PLY_SKIP_MACAPP=1 install_sh --migrate >"$T/m2.log" 2>&1; then
    cat "$T/m2.log"
    fail "--migrate with KLUG_MIGRATE_FAIL_AFTER=install exited 0"
fi
grep -q 'KLUG_MIGRATE_FAIL_AFTER=install' "$T/m2.log" || { cat "$T/m2.log"; fail "it failed for another reason"; }
grep -q 'same pid; every shell kept' "$T/m2.log" || { cat "$T/m2.log"; fail "plyd wasn't swapped before the failure"; }
grep -q 'is back on plyd' "$T/m2.log" || { cat "$T/m2.log"; fail "plyd wasn't swapped back"; }
assert_back_as_before "a failure after the install"
pass "exit 1; swapped and swapped back in place: $OLD, the binaries, plyd $PLYD_PID and zsh $SHELL_PID are as they were"

step "3. --migrate"
if ! install_sh --migrate >"$T/m3.log" 2>&1; then
    cat "$T/m3.log"
    fail "--migrate failed"
fi
[[ -L "$OLD" && "$(readlink "$OLD")" == "$NEW" ]] || fail "$OLD isn't a symlink to $NEW"
[[ -d "$NEW" && ! -L "$NEW" && -s "$NEW/state.db" ]] || fail "$NEW isn't the state's folder"
MIGRATED_AT="$(cat "$NEW/migrated-at")"
pass "$OLD → $NEW, migrated at $MIGRATED_AT"
kill -0 "$PLYD_PID" 2>/dev/null || fail "plyd $PLYD_PID is gone"
[[ "$(ps -o ppid= -p "$SHELL_PID" | tr -d ' ')" == "$PLYD_PID" ]] || fail "zsh $SHELL_PID didn't survive"
grep -q "kept all $N_SHELLS of its shells" "$T/m3.log" || { cat "$T/m3.log"; fail "the installer didn't check the $N_SHELLS shells"; }
pass "plyd $PLYD_PID swapped in place and zsh $SHELL_PID survived"
# The shell from before still works, through its ~/.ply paths.
send mig "printf 'PLY%s\\n' TWO > $T/o2; source \$PLY_SHELL_INTEGRATION && print -r -- \$PLY_SHELL_INTEGRATION > $T/zd2"
wait_until 15 "the old shell to answer after the migrate" has_line "$T/o2" PLYTWO
wait_until 5 "the old shell's ~/.ply paths" test -s "$T/zd2"
[[ "$(cat "$T/zd2")" == "$OLD/shell/ply.zsh" ]] || fail "the old shell's integration is $(cat "$T/zd2")"
pass "zsh $SHELL_PID still runs commands and reads its integration through $OLD"
# A shell started now gets the new folder.
sleep 1   # a start time after the migrate's second
new_shell_session mig2
send mig2 "print -r -- \$PLY_SHELL_INTEGRATION > $T/zd3"
wait_until 15 "a new shell" test -s "$T/zd3"
[[ "$(cat "$T/zd3")" == "$NEW/shell/ply.zsh" ]] || fail "a new shell's integration is $(cat "$T/zd3"), not in $NEW"
pass "a new shell's integration is in $NEW"
st="$(store_json)"
[[ "$(json_str state <<<"$st")" == open ]] || fail "the state isn't open: $st"
[[ "$(dirname "$(json_str db <<<"$st")")" == "$NEW" ]] || fail "the state isn't open from $NEW: $st"
pass "the state is open from $NEW ($(json_str account <<<"$st"))"
# The query klug's cleanup uses: the old shell counts, the new one doesn't.
before="$("$BIN/ply" daemon shells --before "$((MIGRATED_AT + 1))" --json)"
all="$("$BIN/ply" daemon shells --json)"
[[ "$(json_num count <<<"$before")" == "$N_SHELLS" ]] || fail "shells before the migrate: $before"
[[ "$(json_num count <<<"$all")" -gt "$N_SHELLS" ]] || fail "all shells: $all"
pass "ply daemon shells --before $((MIGRATED_AT + 1)): $N_SHELLS (of $(json_num count <<<"$all") live)"
APPS_AFTER="$(stat -f %m /Applications/Plyterm.app 2>/dev/null || echo none)"
[[ "$APPS_AFTER" == "$APPS_BEFORE" ]] || fail "/Applications/Plyterm.app changed"
if [[ "$(uname -s)" == "Darwin" && -d "$REPO_ROOT/assets" && -f "$REPO_ROOT/assets/plyterm.icns" ]]; then
    [[ -d "$HOME/Applications/Plyterm.app" ]] || fail "no Plyterm.app in the scratch ~/Applications"
    [[ "$(codesign -dv "$HOME/Applications/Plyterm.app" 2>&1)" == *Signature=adhoc* ]] \
        || fail "the scratch Plyterm.app isn't signed ad hoc"
    pass "Plyterm.app went to the scratch ~/Applications, signed ad hoc; /Applications untouched"
fi
if [[ "$(uname -s)" == "Darwin" ]]; then
    [[ "$(codesign -dv "$BIN/plyd" 2>&1)" == *Signature=adhoc* ]] || fail "plyd isn't signed ad hoc"
else
    [[ -f "$HOME/.local/share/applications/plyterm.desktop" ]] || fail "no plyterm.desktop in the scratch ~/.local/share"
    grep -qx "Exec=$BIN/ply -f" "$HOME/.local/share/applications/plyterm.desktop" \
        || fail "plyterm.desktop doesn't run $BIN/ply"
    pass "plyterm.desktop went to the scratch ~/.local/share/applications, Exec=$BIN/ply -f"
fi

step "3b. a cold start reads the state from $NEW"
"$BIN/ply" daemon stop --force
wait_until 10 "plyd $PLYD_PID to stop" bash -c "! kill -0 $PLYD_PID 2>/dev/null"
nohup "$BIN/plyd" >"$T/plyd2.log" 2>&1 &
PLYD_PID=$!
wait_until 10 "the restarted plyd's socket" test -S "$SOCK"
st="$(store_json)"
[[ "$(json_str state <<<"$st")" == open ]] || fail "after a cold start the state isn't open: $st"
[[ "$(dirname "$(json_str db <<<"$st")")" == "$NEW" ]] || fail "after a cold start the state isn't in $NEW: $st"
[[ "$("$BIN/ply" ls --json)" == *'"name":"mig"'* ]] || fail "session mig didn't come back from $NEW"
[[ -L "$OLD" ]] || fail "a cold start made $OLD a folder again"
pass "plyd $PLYD_PID opened $NEW/state.db with its key and brought session mig back"

step "4. --migrate again is an upgrade"
inode="$(inode_of "$NEW")"
if ! PLY_SKIP_MACAPP=1 install_sh --migrate >"$T/m4.log" 2>&1; then
    cat "$T/m4.log"
    fail "a second --migrate failed"
fi
grep -q 'already' "$T/m4.log" || { cat "$T/m4.log"; fail "the second --migrate didn't see the move was done"; }
[[ -L "$OLD" && "$(inode_of "$NEW")" == "$inode" ]] || fail "the second --migrate moved something"
pass "nothing moved; it upgraded"

step "5. stop the scratch plyd"
"$BIN/ply" daemon stop --force
wait_until 10 "every scratch plyd to stop" no_scratch_plyds
pass "no scratch plyd left (ps)"
echo
pass "--migrate: all checks passed"
