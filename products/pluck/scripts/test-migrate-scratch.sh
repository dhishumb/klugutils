#!/usr/bin/env bash
# The scratch-HOME test of `scripts/install.sh --migrate` (3.34.0,
# docs/plans/klug-migrate.md, wave 2). macOS, a GUI session (the daemon
# opens a hidden window and `pluck show` the panel).
#
#   ./scripts/test-migrate-scratch.sh
#   KEEP_LOGS=<dir> ./scripts/test-migrate-scratch.sh   # keep each installer run's output
#
# Everything runs in a scratch HOME under /tmp/pkm.XXXXXX (short: the
# socket's path, data/pluck/pluck.sock under it, must stay under 104
# bytes), with KLUG_SCRATCH=1 (ad-hoc signing, no certificate, no
# launchctl, nothing in /Applications; the app refuses launchctl itself),
# PLUCK_ISOLATED=1 (no clipboard, no hotkeys), a debug build on
# PLUCK_TEST_KEY (never the Keychain), and PLUCK_HOME *not* set, so the
# default-folder path is the one exercised. PATH is the system's only, so
# the scratch daemon finds none of your Ply, Kludge, Issei or Tatami, and
# TMPDIR is the scratch folder's (nothing shared with your own Pluck's
# temp files).
#
#   1. builds the debug binary (or takes PLUCK_BIN);
#   2. installs it the way Pluck installs today (no data/pluck: ~/.pluck),
#      starts it, and copies three history items into it (one pinned);
#   3. --migrate with KLUG_MIGRATE_FAIL_AFTER=rename: exit 1, and
#      ~/.pluck, the plist, the installed app and the running daemon are
#      as before, the history read from ~/.pluck;
#   4. the same with KLUG_MIGRATE_FAIL_AFTER=install (the app was already
#      swapped): Pluck.app.prev is put back as well;
#   5. --migrate: exit 0, ~/.pluck gone, the history read from
#      ~/.klugutils/data/pluck by the new build's daemon, the plist naming
#      data/pluck/launchd.log, the old app kept as Pluck.app.prev;
#   6. --migrate again: nothing moves, the history is still there.
#
# On the way out (passed or failed) it stops the scratch daemon, stops any
# process still running from the scratch folder (only those: they are
# this test's), checks no Keychain item exists for either scratch folder's
# account (db-key-<hash>; it deletes one if a bug made it), and removes
# the scratch folder and dist/.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

TEST_KEY="abababababababababababababababababababababababababababababababab"
KEY_SERVICE="dev.dhishumb.pluck"

say()  { printf '\033[36m▸\033[0m %s\n' "$*"; }
pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
die()  { printf '\033[31m✗\033[0m %s\n' "$*" >&2; exit 1; }

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "test-migrate-scratch: macOS only" >&2
    exit 1
fi

# 1. The debug build (PLUCK_TEST_KEY is honoured by debug builds only).
if [[ -n "${PLUCK_BIN:-}" ]]; then
    BIN="$PLUCK_BIN"
else
    say "building the debug binary…"
    CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo build --locked
    BIN="$REPO_ROOT/target/debug/pluck"
fi
[[ -x "$BIN" ]] || die "no binary at $BIN"

# 2. The scratch HOME. Physical paths (/private/tmp), so what the app
#    prints compares as text.
S="$(mktemp -d /tmp/pkm.XXXXXX)"
S="$(cd "$S" && pwd -P)"
H="$S/h"
mkdir -p "$H" "$S/run" "$S/ply" "$S/tmp"
OLD="$H/.pluck"
NEW="$H/.klugutils/data/pluck"
APPS="$S/Applications"
APP="$APPS/Pluck.app"
CLI="$H/.local/bin/pluck"
PLIST="$H/Library/LaunchAgents/com.dhishumb.pluck.plist"
LOG="$S/install.log"

# The scratch environment, for everything below.
for v in PLUCK_HOME KLUG_HOME KLUG_MIGRATE_FAIL_AFTER DHISHUMB_RECOVERY_PUB ISSEI_HOME \
         KLUDGE_DB_PATH ERMINE_DIR ERMINE_RPC_SOCKET PLUCK_APP_DIR SIGN_IDENTITY \
         PLUCK_CODESIGN_CERT PLUCK_NO_RELAUNCH SKIP_BUILD PLUCK_SKIP_MACAPP; do
    unset "$v"
done
export HOME="$H" KLUG_SCRATCH=1 PLUCK_ISOLATED=1 PLUCK_TEST_KEY="$TEST_KEY" \
       APP_DIR="$APPS" PREFIX="$H/.local" PLUCK_BIN="$BIN" \
       XDG_RUNTIME_DIR="$S/run" PLY_STATE_DIR="$S/ply" TMPDIR="$S/tmp/" \
       PATH="/usr/bin:/bin:/usr/sbin:/sbin"

account_of() {
    printf 'db-key-%s' "$(printf '%s' "$1" | shasum -a 256 | cut -c1-12)"
}

cleanup() {
    local rc=$?
    set +e
    if [[ -x "$CLI" ]]; then "$CLI" daemon stop >/dev/null 2>&1; fi
    # Only processes started from the scratch folder: this test's.
    local pids
    pids="$(pgrep -f "$S/" 2>/dev/null)"
    if [[ -n "$pids" ]]; then
        say "stopping what still runs from $S: $(echo "$pids" | tr '\n' ' ')"
        # shellcheck disable=SC2086
        kill $pids 2>/dev/null
        sleep 1
    fi
    if [[ -n "$(pgrep -f "$S/" 2>/dev/null)" ]]; then
        printf '\033[31m✗\033[0m processes still run from %s\n' "$S" >&2
        rc=1
    fi
    # No Keychain item for either scratch folder (the test key stands in).
    local a
    for a in "$(account_of "$OLD")" "$(account_of "$NEW")"; do
        if security find-generic-password -s "$KEY_SERVICE" -a "$a" >/dev/null 2>&1; then
            printf '\033[31m✗\033[0m a Keychain item %s/%s exists; deleting it\n' "$KEY_SERVICE" "$a" >&2
            security delete-generic-password -s "$KEY_SERVICE" -a "$a" >/dev/null 2>&1
            rc=1
        fi
    done
    if [[ "$rc" != "0" && -f "$LOG" ]]; then
        echo "--- the last installer output ---" >&2
        tail -40 "$LOG" >&2
        for d in "$OLD" "$NEW"; do
            [[ -f "$d/pluck.log" ]] && { echo "--- $d/pluck.log ---" >&2; tail -20 "$d/pluck.log" >&2; }
        done
    fi
    rm -rf "$S"
    rm -rf "$REPO_ROOT/dist/Pluck.app"
    rmdir "$REPO_ROOT/dist" 2>/dev/null
    if [[ "$rc" == "0" ]]; then
        pass "cleaned up: no scratch process, no Keychain item, $S removed"
    fi
    exit "$rc"
}
trap cleanup EXIT

RUN=0
install_sh() {
    local rc=0
    RUN=$((RUN + 1))
    "$REPO_ROOT/scripts/install.sh" "$@" >"$LOG" 2>&1 || rc=$?
    if [[ -n "${KEEP_LOGS:-}" ]]; then
        mkdir -p "$KEEP_LOGS"
        cp "$LOG" "$KEEP_LOGS/install-$RUN${KLUG_MIGRATE_FAIL_AFTER:+-fail-$KLUG_MIGRATE_FAIL_AFTER}${1:+-${1#--}}.log"
    fi
    return "$rc"
}

# The first line of `pluck status`.
running() { [[ "$("$CLI" status 2>/dev/null | head -1)" == "running" ]]; }
doctor_at() { "$CLI" doctor --json 2>/dev/null | /usr/bin/plutil -extract "$1" raw -o - - 2>/dev/null; }
stderr_path() { /usr/bin/plutil -extract StandardErrorPath raw -o - "$PLIST" 2>/dev/null; }
inode() { stat -f %i "$1"; }

# The history the daemon shows: all three items, one pinned.
check_history() {
    local where="$1" out
    out="$("$CLI" ls 2>&1)" || die "$where: pluck ls failed: $out"
    for t in migrate-item-one migrate-item-two migrate-item-three; do
        grep -q "$t" <<<"$out" || die "$where: $t is missing from pluck ls: $out"
    done
    [[ "$(doctor_at daemon.pinned)" == "1" ]] || die "$where: the daemon has $(doctor_at daemon.pinned) pinned, not 1"
}

# The state after a failed --migrate: everything as before.
check_restored() {
    local what="$1"
    [[ -d "$OLD" ]] || die "$what: $OLD is gone"
    [[ ! -e "$NEW" ]] || die "$what: $NEW exists"
    [[ -f "$OLD/items.json" ]] || die "$what: $OLD/items.json is gone"
    [[ "$(stderr_path)" == "$OLD/launchd.log" ]] || die "$what: the plist names $(stderr_path)"
    [[ "$(inode "$APP")" == "$APP_INODE" ]] || die "$what: $APP is not the app installed before"
    [[ ! -e "$APP.prev" ]] || die "$what: $APP.prev was left behind"
    running || die "$what: the daemon is not running again"
    [[ "$(doctor_at data_dir)" == "$OLD" ]] || die "$what: the CLI uses $(doctor_at data_dir)"
    check_history "$what"
    pass "$what: exit 1, and ~/.pluck, the plist, the app and the daemon are as before; history read from ~/.pluck"
}

say "scratch HOME $H (KLUG_SCRATCH=1, no PLUCK_HOME, test key)"

# 2. Pluck as installed today: no data/pluck, so ~/.pluck.
install_sh || die "the first install failed"
[[ -d "$APP" && -L "$CLI" ]] || die "the first install left no $APP or $CLI"
[[ "$(readlink "$CLI")" == "$APP/Contents/MacOS/pluck" ]] || die "$CLI links to $(readlink "$CLI")"
sig="$(codesign -dv "$APP" 2>&1 || true)"
grep -q "Signature=adhoc" <<<"$sig" || die "$APP is not ad-hoc signed: $sig"
[[ -f "$PLIST" ]] || die "no plist at $PLIST"
[[ "$(stderr_path)" == "$OLD/launchd.log" ]] || die "the plist names $(stderr_path)"
running || die "the daemon is not running after the first install"
[[ "$(doctor_at data_dir)" == "$OLD" ]] || die "the first install uses $(doctor_at data_dir), not $OLD"
[[ "$(doctor_at store.account)" == "$(account_of "$OLD")" ]] \
    || die "the account is $(doctor_at store.account), not $(account_of "$OLD")"
[[ "$(doctor_at store.source)" == "test" ]] || die "the key is from $(doctor_at store.source), not the test key"
printf 'migrate-item-one' | "$CLI" copy
printf 'migrate-item-two' | "$CLI" copy
printf 'migrate-item-three' | "$CLI" copy
"$CLI" pin 2 >/dev/null
check_history "before"
[[ -f "$OLD/items.json" ]] || die "no $OLD/items.json"
APP_INODE="$(inode "$APP")"
pass "installed as today: $APP (ad-hoc), the plist names ~/.pluck/launchd.log, 3 items (1 pinned) in ~/.pluck"

# 3. A failure right after the rename.
if KLUG_MIGRATE_FAIL_AFTER=rename install_sh --migrate; then die "--migrate with a failure after the rename exited 0"; fi
grep -q "KLUG_MIGRATE_FAIL_AFTER=rename" "$LOG" || die "the rename failure was not the injected one"
check_restored "failure after the rename"

# 4. A failure after the install (the new app is in, the old one is .prev).
if KLUG_MIGRATE_FAIL_AFTER=install install_sh --migrate; then die "--migrate with a failure after the install exited 0"; fi
grep -q "KLUG_MIGRATE_FAIL_AFTER=install" "$LOG" || die "the install failure was not the injected one"
grep -q "put the previous build back" "$LOG" || die "the previous build was not put back"
check_restored "failure after the install"

# 5. The migrate.
install_sh --migrate || die "--migrate failed"
[[ ! -e "$OLD" ]] || die "$OLD is still there"
[[ -f "$NEW/items.json" ]] || die "no $NEW/items.json"
[[ "$(stderr_path)" == "$NEW/launchd.log" ]] || die "the plist names $(stderr_path)"
[[ "$(doctor_at data_dir)" == "$NEW" ]] || die "the CLI uses $(doctor_at data_dir)"
[[ "$(doctor_at daemon.version)" == "$("$CLI" --version | awk '{print $2}')" ]] || die "the daemon runs $(doctor_at daemon.version)"
[[ "$(doctor_at daemon.store_open)" == "true" ]] || die "the daemon's store is not open"
[[ "$(doctor_at store.account)" == "$(account_of "$NEW")" ]] || die "the account is $(doctor_at store.account)"
[[ "$(inode "$APP.prev")" == "$APP_INODE" ]] || die "$APP.prev is not the app installed before"
[[ "$(inode "$APP")" != "$APP_INODE" ]] || die "$APP was not replaced"
running || die "the daemon is not running"
check_history "after --migrate"
"$CLI" show >/dev/null || die "pluck show over the socket failed"
if ! grep -q "starting" "$NEW/pluck.log" 2>/dev/null; then die "the daemon did not log to $NEW/pluck.log"; fi
grep -q "pluck show\` over the socket: the panel opened" "$LOG" || die "the installer did not check pluck show"
pass "--migrate: exit 0, ~/.pluck gone, the history read from data/pluck by the new daemon, the plist names data/pluck/launchd.log, the old app is Pluck.app.prev, pluck show works"

# 6. Again: nothing moves.
install_sh --migrate || die "a second --migrate failed"
grep -q "already in $NEW" "$LOG" || die "the second --migrate did not see the folder moved"
[[ ! -e "$OLD" ]] || die "$OLD came back"
[[ "$(doctor_at data_dir)" == "$NEW" ]] || die "the CLI uses $(doctor_at data_dir)"
running || die "the daemon is not running after the second --migrate"
check_history "after a second --migrate"
pass "--migrate again: nothing moved, an upgrade on data/pluck, the history still there"

pass "the scratch --migrate test passed"
