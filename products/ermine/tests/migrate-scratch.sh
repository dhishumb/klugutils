#!/usr/bin/env bash
# `install.sh --migrate` in scratch HOMEs (3.5.0; klugutils docs/plans/klug-migrate.md):
# Ermine's folder moves from ~/.ermine to ~/.klugutils/data/ermine, and comes back when
# the migrate fails.
#
#   cargo xtask bundle              # a DEBUG bundle: only debug builds take ERMINE_TEST_KEY
#   tests/migrate-scratch.sh        # macOS or Linux (Linux: DISPLAY for the running part)
#
#   MIGRATE_BUNDLE=dir              the bundle to install (default: bundle/)
#   MIGRATE_NO_BROWSER=1            skip the two cases that start a scratch Ermine
#   MIGRATE_KEEP=1                  keep the scratch folder (its path is printed)
#
# Nothing of the user's is touched: every case has its own HOME under a temp folder with
# KLUG_SCRATCH=1 (ad-hoc signing, the app in $HOME/Applications, no Launch Services), the
# store key is ERMINE_TEST_KEY (no Keychain item is made), and a scratch Ermine runs with
# ERMINE_TEST_BACKGROUND=1 (never activated; Chromium's mock cookie key).
#
# Cases: a clean migrate and a second run (nothing to do); a failure injected after the
# rename and after the install (KLUG_MIGRATE_FAIL_AFTER): the old folder and the old
# bundle are back; the refusals (ERMINE_DIR set, both folders there); with an Ermine
# running: it comes back on the new folder with its tabs, and on the old one after an
# injected failure.
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
bundle=${MIGRATE_BUNDLE:-$root/bundle}
os=$(uname -s)
if [[ $os == Darwin ]]; then
    app_rel=Ermine.app
    exe_rel=Ermine.app/Contents/MacOS/ermine
    marker_rel=Ermine.app/Contents/Resources/migrate-marker
else
    app_rel=ermine
    exe_rel=ermine/ermine
    marker_rel=ermine/migrate-marker
fi
if [[ ! -x $bundle/$exe_rel ]]; then
    echo "SKIP no bundle at $bundle (run: cargo xtask bundle)"
    exit 1
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/ermine-migrate.XXXXXX")
work=$(cd "$work" && pwd -P)
failures=0
pass() { echo "PASS $*"; }
fail() {
    echo "FAIL $*"
    failures=$((failures + 1))
}
check() { # check "what" command...
    local what="$1"
    shift
    if "$@"; then pass "$what"; else fail "$what"; fi
}

export KLUG_SCRATCH=1 ERMINE_TEST_BACKGROUND=1
export ERMINE_TEST_KEY=1f2e3d4c5b6a79881f2e3d4c5b6a79881f2e3d4c5b6a79881f2e3d4c5b6a7988
unset ERMINE_DIR ERMINE_RPC_SOCKET ERMINE_FORCE ERMINE_NO_RESTART ERMINE_APP_DIR \
    ERMINE_CODESIGN_CERT ERMINE_CODESIGN_KEYCHAIN ERMINE_SKIP_CODESIGN SIGN_IDENTITY \
    KLUG_MIGRATE_FAIL_AFTER DHISHUMB_RECOVERY_PUB ERMINE_TEST_KEYCHAIN ERMINE_TEST_SWAP_ENV \
    ERMINE_BUNDLE SKIP_BUILD
# The RPC sockets go where they always go ($TMPDIR/ermine-<uid>/<hash of the folder>.sock):
# a runtime dir under the scratch folder would make their paths longer than macOS allows,
# and each scratch folder has its own hash.
unset XDG_RUNTIME_DIR

# The scratch Ermines this test may have left running: asked to quit, then (only what
# runs from the scratch folder) stopped.
our_pids() { pgrep -f "^$work/" 2>/dev/null || true; }
cleanup() {
    local p left
    for p in $(our_pids); do kill -TERM "$p" 2>/dev/null; done
    for _ in $(seq 30); do
        left=$(our_pids)
        [[ -z $left ]] && break
        sleep 0.1
    done
    for p in $(our_pids); do kill -KILL "$p" 2>/dev/null; done
    if [[ ${MIGRATE_KEEP:-0} == 1 ]]; then
        echo "kept $work"
    else
        rm -rf "$work"
    fi
}
trap cleanup EXIT

# The bundle a migrate installs: the same build with a marker file, so the tests can tell
# it from the one installed before (a clone where the filesystem has them).
mkdir -p "$work/new"
if [[ $os == Darwin ]]; then
    cp -Rc "$bundle/$app_rel" "$work/new/$app_rel" 2>/dev/null || cp -R "$bundle/$app_rel" "$work/new/$app_rel"
    mkdir -p "$(dirname "$work/new/$marker_rel")"
else
    cp -a --reflink=auto "$bundle/$app_rel" "$work/new/$app_rel"
    [[ -f $bundle/libcef.so ]] && cp -a --reflink=auto "$bundle/." "$work/new/ermine/"
fi
echo new >"$work/new/$marker_rel"

# A scratch HOME laid out as today's: ~/.ermine with a config and a session file, and the
# current build installed (its `store unlock` makes the store and takes the session in).
new_home() {
    export HOME=$work/$1/home
    export KLUG_HOME=$HOME/.klugutils PREFIX=$HOME/.local APP_DIR=$HOME/Applications
    export XDG_DATA_HOME=$HOME/.local/share
    OLD=$HOME/.ermine
    NEW=$KLUG_HOME/data/ermine
    LOG=$work/$1
    mkdir -p "$OLD/sessions" "$APP_DIR" "$PREFIX"
    chmod 700 "$OLD"
    printf '# migrate-scratch marker\n[tabs]\nshow = "always"\n' >"$OLD/config.toml"
    printf 'current = 0\n\n[[tabs]]\nurl = "https://example.com/kept"\ntitle = "kept"\n' >"$OLD/sessions/keep.toml"
    if ! ERMINE_BUNDLE=$bundle "$root/scripts/install.sh" --upgrade >"$LOG/install0.log" 2>&1; then
        tail -15 "$LOG/install0.log"
        fail "$1: installing the current build into the scratch HOME"
        return 1
    fi
    if [[ $os == Darwin ]]; then
        INSTALLED=$APP_DIR/Ermine.app
        MARKER=$INSTALLED/Contents/Resources/migrate-marker
        PREV=$APP_DIR/.Ermine.app.prev
    else
        INSTALLED=$PREFIX/lib/ermine
        MARKER=$INSTALLED/migrate-marker
        PREV=$PREFIX/lib/.ermine.prev
    fi
    [[ -s $OLD/store.db && ! -e $NEW ]] || {
        fail "$1: the scratch HOME starts with a store in ~/.ermine and no data/ermine"
        return 1
    }
}
field() { printf '%s' "$1" | sed -nE 's/.*"'"$2"'":("([^"]*)"|([0-9a-z]+)).*/\2\3/p' | head -n 1; }
status() { "$PREFIX/bin/ermine" store status --json 2>/dev/null; }
migrate() { # migrate LOGNAME [NAME=VALUE...]: the exit status of install.sh --migrate
    local log="$LOG/$1.log"
    shift
    env "$@" ERMINE_BUNDLE="$work/new" "$root/scripts/install.sh" --migrate >"$log" 2>&1
}
# The store as case $1 expects it in folder $2: there, opened by the key, one session.
store_in() {
    local st
    st=$(status)
    check "$1: the store is $2/store.db" test "$(field "$st" store)" = "$2/store.db"
    check "$1: its key opens it" test "$(field "$st" key)" = ok
    check "$1: it holds the session" test "$(field "$st" sessions)" = 1
    check "$1: config.toml is in $2" grep -q 'migrate-scratch marker' "$2/config.toml"
}

# --- 1. a clean migrate, then again -------------------------------------------------------
if new_home clean; then
    check "clean: --migrate exits 0" migrate migrate
    check "clean: says migrated" grep -q "migrated: Ermine's folder is $NEW" "$LOG/migrate.log"
    check "clean: ~/.ermine is gone" test ! -e "$OLD"
    store_in clean "$NEW"
    check "clean: the new bundle is installed" test -f "$MARKER"
    check "clean: no previous bundle is left" test ! -e "$PREV"
    check "clean: data/ermine is private (0700)" test "$(ls -ld "$NEW" | cut -c1-10)" = "drwx------"
    if [[ $os == Darwin ]]; then
        check "clean: signed ad hoc, no identity" grep -q "signed ad hoc" "$LOG/migrate.log"
    else
        # Linux signs nothing (3.6.0: this case had only been run on macOS).
        check "clean: nothing signed (Linux)" bash -c "! grep -qi 'sign' '$LOG/migrate.log'"
    fi
    if grep -q "db-key[^-]" "$LOG/migrate.log" && ! grep -q "account db-key-" "$LOG/migrate.log"; then
        fail "clean: the scratch run named the real account"
    else
        pass "clean: the scratch account is a hashed one"
    fi
    check "again: --migrate exits 0" migrate again
    check "again: nothing to move" grep -q "already in $NEW: nothing to move" "$LOG/again.log"
    store_in again "$NEW"
    check "again: no ~/.ermine came back" test ! -e "$OLD"
fi

# --- 2. a failure after the rename, and after the install ---------------------------------
for at in rename install; do
    new_home "fail-$at" || continue
    if migrate migrate KLUG_MIGRATE_FAIL_AFTER=$at; then
        fail "fail-$at: --migrate exits non-zero"
    else
        pass "fail-$at: --migrate exits non-zero"
    fi
    check "fail-$at: says why" grep -q "nothing was migrated: KLUG_MIGRATE_FAIL_AFTER=$at" "$LOG/migrate.log"
    check "fail-$at: data/ermine is gone" test ! -e "$NEW"
    store_in "fail-$at" "$OLD"
    check "fail-$at: the bundle is the old one" test ! -e "$MARKER"
    check "fail-$at: no previous or staged bundle is left" test ! -e "$PREV"
    # And the same HOME migrates once nothing fails.
    check "fail-$at: a second --migrate exits 0" migrate retry
    store_in "fail-$at retry" "$NEW"
    check "fail-$at retry: ~/.ermine is gone" test ! -e "$OLD"
done

# --- 3. the refusals ----------------------------------------------------------------------
if new_home refuse; then
    if migrate dirset ERMINE_DIR="$OLD"; then
        fail "refuse: ERMINE_DIR set is refused"
    else
        check "refuse: ERMINE_DIR set is refused" grep -q "ERMINE_DIR is set" "$LOG/dirset.log"
    fi
    check "refuse: nothing moved" test -s "$OLD/store.db" -a ! -e "$NEW"
    mkdir -p "$NEW"
    echo x >"$NEW/something"
    if migrate both; then
        fail "refuse: both folders there is refused"
    else
        check "refuse: both folders there is refused" grep -q "both $OLD and $NEW exist" "$LOG/both.log"
    fi
    check "refuse: both are as they were" test -s "$OLD/store.db" -a -f "$NEW/something"
    check "refuse: the bundle is the old one" test ! -e "$MARKER"
fi

# --- 4. with an Ermine running ------------------------------------------------------------
cli() { "$PREFIX/bin/ermine-cli" "$@"; }
answers() {
    local _
    for _ in $(seq "${1:-40}"); do
        cli --json call version >/dev/null 2>&1 && return 0
        sleep 0.5
    done
    return 1
}
tabs() { cli --json call window.list 2>/dev/null | grep -o '"tabs":[0-9]*' | head -n 1 | cut -d: -f2; }
lock_pid() {
    local l t
    for l in "$1/cache/cef/default/SingletonLock" "$1/cache/cef/SingletonLock"; do
        if t=$(readlink "$l" 2>/dev/null); then
            echo "${t##*-}"
            return
        fi
    done
}
start_scratch() {
    (
        set -m
        env -u __CFBundleIdentifier ERMINE_NEW_INSTANCE=1 ERMINE_FOREGROUND=1 \
            "$PREFIX/bin/ermine" 'data:text/html,<title>one</title>one' \
            </dev/null >>"$LOG/ermine.log" 2>&1 &
    ) 2>/dev/null
    answers 60 || return 1
    cli ':open -t data:text/html,<title>two</title>two' >/dev/null 2>&1
    local _
    for _ in $(seq 20); do
        [[ $(tabs) == 2 ]] && return 0
        sleep 0.5
    done
    return 1
}
quit_scratch() { # quit the scratch Ermine holding folder $1 and wait for it
    local pid _
    pid=$(lock_pid "$1")
    cli call quit >/dev/null 2>&1
    [[ $pid =~ ^[0-9]+$ ]] || return 0
    for _ in $(seq 150); do
        kill -0 "$pid" 2>/dev/null || return 0
        sleep 0.1
    done
    return 1
}
browser=1
[[ ${MIGRATE_NO_BROWSER:-0} == 1 ]] && browser=0
[[ $os != Darwin && -z ${DISPLAY:-} ]] && browser=0
if [[ $browser == 0 ]]; then
    echo "SKIP the cases with an Ermine running (MIGRATE_NO_BROWSER=1, or no DISPLAY)"
else
    if new_home running; then
        if start_scratch; then
            before=$(lock_pid "$OLD")
            check "running: --migrate exits 0" migrate migrate
            check "running: it was restarted" grep -q "restarted Ermine" "$LOG/migrate.log"
            check "running: the new Ermine answers" answers 20
            check "running: on data/ermine, a new process" test -n "$(lock_pid "$NEW")" -a "$(lock_pid "$NEW")" != "$before"
            check "running: with its 2 tabs" test "$(tabs)" = 2
            check "running: its store is open" sh -c "'$PREFIX/bin/ermine-cli' --json call version | grep -q '\"state\":\"open\"'"
            check "running: ~/.ermine is gone" test ! -e "$OLD"
            check "running: the new bundle is installed" test -f "$MARKER"
            check "running: it quits" quit_scratch "$NEW"
            store_in running "$NEW"
        else
            tail -5 "$LOG/ermine.log"
            fail "running: a scratch Ermine starts and opens 2 tabs"
            quit_scratch "$OLD"
        fi
    fi
    if new_home running-fail; then
        if start_scratch; then
            if migrate migrate KLUG_MIGRATE_FAIL_AFTER=install; then
                fail "running-fail: --migrate exits non-zero"
            else
                pass "running-fail: --migrate exits non-zero"
            fi
            check "running-fail: the old Ermine is back" grep -q "runs on $OLD again" "$LOG/migrate.log"
            check "running-fail: it answers" answers 20
            check "running-fail: on ~/.ermine" test -n "$(lock_pid "$OLD")"
            check "running-fail: with its 2 tabs" test "$(tabs)" = 2
            check "running-fail: data/ermine is gone" test ! -e "$NEW"
            check "running-fail: the bundle is the old one" test ! -e "$MARKER"
            check "running-fail: it quits" quit_scratch "$OLD"
            store_in running-fail "$OLD"
        else
            tail -5 "$LOG/ermine.log"
            fail "running-fail: a scratch Ermine starts and opens 2 tabs"
            quit_scratch "$OLD"
        fi
    fi
fi

# --- nothing left behind ------------------------------------------------------------------
sleep 1
if [[ -z $(our_pids) ]]; then
    pass "no scratch process is left"
else
    fail "scratch processes are left: $(our_pids | tr '\n' ' ')"
fi

if [[ $failures == 0 ]]; then
    echo "all checks passed"
else
    echo "$failures check(s) failed (logs under $work; MIGRATE_KEEP=1 keeps them)"
    exit 1
fi
