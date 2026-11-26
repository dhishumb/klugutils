#!/usr/bin/env bash
# Linux: kludge and a locked (or missing) login keyring. GNOME Keyring's
# unlock dialog (gcr-prompter) grabs the whole keyboard and pointer; a
# kludge that asked a locked keyring from the server or a headless call
# left the desktop unusable (2026-11-25). Run it in a throwaway container
# (rootless podman, no host mounts but a scratch dir): it starts its own
# Xvfb, D-Bus session bus and gnome-keyring, and never reaches the user's.
#
#   scripts/keyring-locked.sh [KLUDGE_BINARY]     (default target/debug/kludge)
#   KEYRING_DISPLAY=:96 scripts/keyring-locked.sh
#
# Needs Xvfb, dbus-run-session, gnome-keyring-daemon (with gcr's
# prompter), busctl, secret-tool, script (util-linux), xdotool, timeout.
# Checks, PASS / FAIL each:
#   - no default keyring: `db unlock --no-migrate` and `db list` refuse at
#     once with the line naming `kludge db unlock`; no dialog;
#   - unlocked: the key is minted and read back, the store opens, a server
#     starts and answers - as before;
#   - locked: `db list` (headless and at a terminal) and `db unlock
#     --no-migrate` (headless) refuse within 3 s with the keyring line; no
#     dialog ever comes up; the server stays up and answers;
#   - `kludge db unlock` at a terminal is the one call that asks: the
#     dialog comes up, the password typed into it unlocks the keyring, and
#     the store opens again;
#   - no Secret Service (no session bus; a bus with no
#     org.freedesktop.secrets): the existing `no Secret Service` line, exit 1.
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
kludge=${1:-$root/target/debug/kludge}
[[ -x $kludge ]] || {
    echo "FAIL no kludge binary at $kludge"
    exit 1
}
kludge=$(cd "$(dirname "$kludge")" && pwd)/$(basename "$kludge")
NO_SS_LINE="kludge: no Secret Service (start gnome-keyring); the store stays closed"

if [[ -z ${KEYRING_TEST_INNER:-} ]]; then
    [[ $(uname -s) == Linux ]] || { echo "FAIL Linux only"; exit 1; }
    display=${KEYRING_DISPLAY:-:96}
    for tool in Xvfb dbus-run-session gnome-keyring-daemon busctl secret-tool script xdotool timeout; do
        command -v "$tool" >/dev/null || { echo "FAIL $tool is not installed"; exit 1; }
    done
    if [[ -e /tmp/.X11-unix/X${display#:} || -e /tmp/.X${display#:}-lock ]]; then
        echo "FAIL display $display is in use (set KEYRING_DISPLAY)"
        exit 1
    fi
    work=$(mktemp -d)
    mkdir -p "$work/home" "$work/run" "$work/krun" "$work/data"
    chmod 700 "$work/run" "$work/krun"
    Xvfb "$display" -screen 0 1280x800x24 -nolisten tcp >"$work/xvfb.log" 2>&1 &
    xvfb_pid=$!
    for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X${display#:} ]] && break; sleep 0.1; done
    env -i PATH="$PATH" USER="${USER:-tester}" HOME="$work/home" XDG_RUNTIME_DIR="$work/run" \
        XDG_DATA_HOME="$work/home/.local/share" XDG_CONFIG_HOME="$work/home/.config" \
        XDG_CACHE_HOME="$work/home/.cache" DISPLAY="$display" KEYRING_TEST_INNER="$work" \
        dbus-run-session -- "$0" "$kludge"
    status=$?

    # --- no Secret Service, outside the private bus (existing behaviour)
    failures=0
    pass() { echo "PASS $*"; }
    fail() { echo "FAIL $*"; failures=$((failures + 1)); }
    k_bare() {
        env -i PATH="$PATH" HOME="$work/home" XDG_RUNTIME_DIR="$work/krun" \
            KLUDGE_DB_PATH="$work/none/kludge.db" DHISHUMB_RECOVERY_PUB= "$@"
    }
    mkdir -p "$work/none" "$work/empty-run"
    chmod 700 "$work/empty-run"
    err=$(env -i PATH="$PATH" HOME="$work/home" XDG_RUNTIME_DIR="$work/empty-run" \
        KLUDGE_DB_PATH="$work/none/kludge.db" DHISHUMB_RECOVERY_PUB= \
        timeout 30 "$kludge" db list </dev/null 2>&1 >/dev/null)
    rc=$?
    if ((rc == 1)) && [[ $err == "$NO_SS_LINE" ]]; then
        pass "no session bus: the no-Secret-Service line, exit 1"
    else
        fail "no session bus: rc $rc, '$err'"
    fi
    cat >"$work/bare-bus.conf" <<CONF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=$work/empty-run</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
CONF
    err=$(k_bare dbus-run-session --config-file="$work/bare-bus.conf" -- \
        timeout 30 "$kludge" db list </dev/null 2>&1 >/dev/null)
    rc=$?
    if ((rc == 1)) && [[ $err == "$NO_SS_LINE" ]]; then
        pass "a bus with no Secret Service: the no-Secret-Service line, exit 1"
    else
        fail "a bus with no Secret Service: rc $rc, '$err'"
    fi
    if [[ -z $(ls -A "$work/none") ]]; then
        pass "no store and no key file were made without a Secret Service"
    else
        fail "something was made without a Secret Service: $(ls -A "$work/none")"
    fi

    kill "$xvfb_pid" 2>/dev/null
    wait "$xvfb_pid" 2>/dev/null
    rm -rf "$work"
    if ((status == 0 && failures == 0)); then
        echo "ALL PASS"
        exit 0
    fi
    echo "FAILED (inner exit $status, $failures outer failures)"
    exit 1
fi

# --- inside the private bus -------------------------------------------------
work=$KEYRING_TEST_INNER
failures=0
pass() { echo "PASS $*"; }
fail() {
    echo "FAIL $*"
    failures=$((failures + 1))
}
retry() {
    local deadline=$((SECONDS + $1))
    shift
    until "$@"; do
        ((SECONDS >= deadline)) && return 1
        sleep 0.2
    done
}
dbus-update-activation-environment HOME XDG_RUNTIME_DIR XDG_DATA_HOME XDG_CONFIG_HOME \
    XDG_CACHE_HOME DISPLAY

# kludge as a user runs it, on a scratch store (a hashed account, never
# db-key) and with no test key: the real Secret Service provider.
k() {
    env KLUDGE_DB_PATH="$work/data/kludge.db" XDG_RUNTIME_DIR="$work/krun" \
        DHISHUMB_RECOVERY_PUB= "$@"
}
# At a terminal: under script(1)'s pty, its exit code passed through.
k_tty() {
    k script -qec "$*" /dev/null
}

# Only the prompters of this bus: an activated service gets the
# activation environment, whose XDG_RUNTIME_DIR is this run's scratch dir.
ours() {
    local pid
    for pid in $(pgrep -x gcr-prompter); do
        tr '\0' '\n' <"/proc/$pid/environ" 2>/dev/null |
            grep -qxF "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo "$pid"
    done
}
# A sampler that notes every prompter of this bus while the checks run.
seen=$work/prompters.seen
: >"$seen"
(while :; do
    p=$(ours)
    [[ -n $p ]] && echo "$p" >>"$seen"
    sleep 0.1
done) &
sampler=$!
no_dialog_since() { # $1 = a line count of $seen taken before
    (($(wc -l <"$seen") == $1))
}
kill_prompters() { local p; for p in $(ours); do kill "$p" 2>/dev/null; done; }
locked() {
    busctl --user get-property org.freedesktop.secrets /org/freedesktop/secrets/aliases/default \
        org.freedesktop.Secret.Collection Locked 2>&1
}
# Conditions retry re-evaluates (a "$(...)" argument would be read once).
has_dialog() { [[ -n $(ours) ]]; }
is_locked() { [[ $(locked) == "b true" ]]; }
is_unlocked() { [[ $(locked) == "b false" ]]; }
gkd_pid() {
    busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus \
        GetConnectionUnixProcessID s org.freedesktop.secrets 2>/dev/null | awk '{print $2}'
}
stop_gkd() {
    local p
    p=$(gkd_pid)
    [[ -n $p ]] && kill "$p" 2>/dev/null
    retry 10 bash -c '! busctl --user status org.freedesktop.secrets >/dev/null 2>&1'
}
server_pid=
cleanup() {
    [[ -n $server_pid ]] && k timeout 20 "$kludge" server stop >/dev/null 2>&1
    kill_prompters
    kill "$sampler" 2>/dev/null
    stop_gkd
}
trap cleanup EXIT

# A refusal: exit 1 within 3 s, the line says `want`, no dialog came up.
refuses() { # what want cmd...
    local what=$1 want=$2
    shift 2
    local before start out rc took
    before=$(wc -l <"$seen")
    start=$(date +%s%N)
    out=$("$@" 2>&1 </dev/null)
    rc=$?
    took=$((($(date +%s%N) - start) / 1000000))
    sleep 1 # a dialog the call raised has time to show
    if ((rc == 1)) && ((took < 3000)) && [[ $out == *"$want"* ]] && no_dialog_since "$before"; then
        pass "$what: refused in $took ms, no dialog"
    else
        local dialogs=$(($(wc -l <"$seen") - before))
        fail "$what: rc $rc in $took ms, $dialogs prompter sample(s); said: $(tr '\n' ' ' <<<"$out" | cut -c1-300)"
    fi
    kill_prompters
}

# --- 1. a Secret Service with no default keyring ----------------------------
gnome-keyring-daemon --foreground --components=secrets >"$work/gkd0.log" 2>&1 &
retry 10 busctl --user status org.freedesktop.secrets >/dev/null 2>&1
state=$(locked)
echo "     (no keyring yet: the default alias answers: $state)"
refuses "no default keyring: db unlock --no-migrate (headless)" "there is no default keyring" \
    k timeout 30 "$kludge" db unlock --no-migrate
refuses "no default keyring: db list (headless)" "there is no default keyring" \
    k timeout 30 "$kludge" db list
stop_gkd
rm -rf "$work/data"/* "$XDG_DATA_HOME/keyrings"

# --- 2. unlocked: everything as before --------------------------------------
printf 'keyring-test' | gnome-keyring-daemon --foreground --unlock --components=secrets \
    >"$work/gkd1.log" 2>&1 &
retry 10 is_unlocked
if [[ $(locked) == "b false" ]]; then pass "the login keyring is unlocked"; else fail "keyring: $(locked)"; fi
before=$(wc -l <"$seen")
out=$(k timeout 30 "$kludge" db unlock --no-migrate </dev/null 2>&1)
rc=$?
if ((rc == 0)) && [[ $out == *"unlocked: the key is ready for the new store"* ]]; then
    pass "unlocked: db unlock --no-migrate mints the key"
else
    fail "unlocked: db unlock --no-migrate: rc $rc, $out"
fi
out=$(k timeout 30 "$kludge" db list </dev/null 2>&1)
rc=$?
if ((rc == 0)) && [[ $out == *"key: Secret Service dev.dhishumb.kludge/db-key-"* ]]; then
    pass "unlocked: db list opens the encrypted store"
else
    fail "unlocked: db list: rc $rc, $(tail -3 <<<"$out")"
fi
account=$(sed -n 's/.*key: Secret Service dev.dhishumb.kludge\/\(db-key-[0-9a-f]*\)).*/\1/p' <<<"$out" | head -1)
item=$(secret-tool lookup service dev.dhishumb.kludge username "$account" 2>/dev/null)
if [[ $item =~ ^[0-9a-f]{64}$ ]]; then
    pass "the key is in the Secret Service as 64 hex ($account)"
else
    fail "no 64-hex item for '$account'"
fi
if k timeout 60 "$kludge" server start </dev/null >"$work/server-start.log" 2>&1 &&
    retry 20 k timeout 10 "$kludge" server status >/dev/null 2>&1; then
    server_pid=$(k timeout 10 "$kludge" server status --json 2>/dev/null |
        sed -n 's/.*"pid": *\([0-9]*\).*/\1/p' | head -1)
    pass "unlocked: a server started and answers (pid ${server_pid:-?})"
else
    fail "unlocked: the server did not start: $(tail -3 "$work/server-start.log")"
fi
if no_dialog_since "$before"; then pass "unlocked: no dialog"; else fail "unlocked: a dialog came up"; fi

# --- 3. locked ---------------------------------------------------------------
# The daemon stops; the next request starts it again through D-Bus
# activation, with the login keyring locked (no password given).
stop_gkd
retry 10 is_locked
if [[ $(locked) == "b true" ]]; then pass "the login keyring is locked"; else fail "keyring: $(locked)"; exit 1; fi
refuses "locked: db list (headless)" "the login keyring is locked" \
    k timeout 30 "$kludge" db list
refuses "locked: db unlock --no-migrate (headless)" "the login keyring is locked" \
    k timeout 30 "$kludge" db unlock --no-migrate
refuses "locked: db list at a terminal" "the login keyring is locked" \
    k_tty timeout 30 "$kludge" db list
if [[ -n $server_pid ]] && kill -0 "$server_pid" 2>/dev/null &&
    k timeout 10 "$kludge" server status >/dev/null 2>&1; then
    pass "locked: the server is still up and answers"
else
    fail "locked: the server is gone or does not answer"
fi
if [[ $(locked) == "b true" ]]; then pass "locked: still locked (nothing unlocked it)"; else fail "keyring: $(locked)"; fi

# --- 4. the explicit unlock at a terminal asks, and the password unlocks ----
before=$(wc -l <"$seen")
k script -qec "timeout 60 $kludge db unlock" /dev/null >"$work/unlock.log" 2>&1 &
unlock_pid=$!
if retry 15 has_dialog; then
    pass "db unlock at a terminal raises the unlock dialog"
    win=
    retry 10 bash -c 'xdotool search --sync --onlyvisible --name . >/dev/null 2>&1'
    for w in $(xdotool search --onlyvisible --name . 2>/dev/null); do win=$w; done
    if [[ -n $win ]]; then
        xdotool windowfocus --sync "$win" 2>/dev/null
        sleep 0.5
        xdotool type --delay 30 'keyring-test'
        xdotool key Return
    fi
    if wait "$unlock_pid" && grep -q "unlocked: this build reads the store key" "$work/unlock.log"; then
        pass "the password typed into the dialog unlocked the keyring: db unlock exit 0"
    else
        fail "db unlock after typing the password: $(tr '\n' ' ' <"$work/unlock.log" | cut -c1-300)"
    fi
else
    fail "db unlock at a terminal raised no dialog: $(cat "$work/unlock.log")"
    kill "$unlock_pid" 2>/dev/null
fi
kill_prompters
if [[ $(locked) == "b false" ]]; then pass "the keyring is unlocked again"; else fail "keyring: $(locked)"; fi
before=$(wc -l <"$seen")
out=$(k timeout 30 "$kludge" db list </dev/null 2>&1)
rc=$?
if ((rc == 0)) && no_dialog_since "$before"; then
    pass "unlocked again: db list opens the store with no dialog"
else
    fail "unlocked again: db list rc $rc, $(tail -2 <<<"$out")"
fi

# --- the server stops cleanly ------------------------------------------------
if k timeout 20 "$kludge" server stop >/dev/null 2>&1 &&
    retry 10 bash -c "! kill -0 ${server_pid:-0} 2>/dev/null"; then
    pass "the server stopped"
    server_pid=
else
    fail "the server did not stop"
fi

if ((failures == 0)); then echo "inner: all pass"; else echo "inner: $failures failed"; fi
exit $((failures > 0))
