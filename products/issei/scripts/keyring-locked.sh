#!/usr/bin/env bash
# Linux: issei and a locked (or missing) login keyring. GNOME Keyring's
# unlock dialog (gcr-prompter) grabs the whole keyboard and pointer; an
# issei call nobody watched (Pluck's, a script's) that asked a locked
# keyring left the desktop unusable (2026-11-25). Run it in a throwaway
# container (rootless podman, no host mounts but a scratch dir): it starts
# its own Xvfb, D-Bus session bus and gnome-keyring, and never reaches the
# user's. (issei has no daemon; kludge's script checks its server.)
#
#   scripts/keyring-locked.sh [ISSEI_BINARY]     (default target/debug/issei)
#   KEYRING_DISPLAY=:95 scripts/keyring-locked.sh
#
# Needs Xvfb, dbus-run-session, gnome-keyring-daemon (with gcr's
# prompter), busctl, secret-tool, script (util-linux), xdotool, timeout.
# Checks, PASS / FAIL each:
#   - no default keyring: `list` refuses at once with the line naming
#     `issei store unlock`; no dialog;
#   - unlocked: `store unlock` (headless) makes the store and its key,
#     `list` and `list --json` open it - as before;
#   - locked: `list` (headless, without and with `--json`, and at a
#     terminal) and `store check --json` refuse within 3 s with the locked line; no dialog ever
#     comes up;
#   - `issei store unlock` at a terminal is the one call that asks: the
#     dialog comes up, the password typed into it unlocks the keyring, and
#     the store opens again;
#   - no Secret Service (no session bus; a bus with no
#     org.freedesktop.secrets): the existing `no Secret Service` line, exit 1.
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
issei=${1:-$root/target/debug/issei}
[[ -x $issei ]] || {
    echo "FAIL no issei binary at $issei"
    exit 1
}
issei=$(cd "$(dirname "$issei")" && pwd)/$(basename "$issei")
NO_SS_LINE="issei: no Secret Service (start gnome-keyring); the store stays closed"

if [[ -z ${KEYRING_TEST_INNER:-} ]]; then
    [[ $(uname -s) == Linux ]] || { echo "FAIL Linux only"; exit 1; }
    display=${KEYRING_DISPLAY:-:95}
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
        dbus-run-session -- "$0" "$issei"
    status=$?

    # --- no Secret Service, outside the private bus (existing behaviour)
    failures=0
    pass() { echo "PASS $*"; }
    fail() { echo "FAIL $*"; failures=$((failures + 1)); }
    k_bare() {
        env -i PATH="$PATH" HOME="$work/home" XDG_RUNTIME_DIR="$work/krun" \
            ISSEI_HOME="$work/none" ISSEI_KLUDGE_COMMAND=issei-no-kludge DHISHUMB_RECOVERY_PUB= "$@"
    }
    mkdir -p "$work/none" "$work/empty-run"
    chmod 700 "$work/empty-run"
    err=$(env -i PATH="$PATH" HOME="$work/home" XDG_RUNTIME_DIR="$work/empty-run" \
        ISSEI_HOME="$work/none" ISSEI_KLUDGE_COMMAND=issei-no-kludge DHISHUMB_RECOVERY_PUB= \
        timeout 30 "$issei" list </dev/null 2>&1 >/dev/null)
    rc=$?
    if ((rc == 1)) && [[ $err == "$NO_SS_LINE"* ]]; then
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
        timeout 30 "$issei" list </dev/null 2>&1 >/dev/null)
    rc=$?
    if ((rc == 1)) && [[ $err == "$NO_SS_LINE"* ]]; then
        pass "a bus with no Secret Service: the no-Secret-Service line, exit 1"
    else
        fail "a bus with no Secret Service: rc $rc, '$err'"
    fi
    if [[ ! -e $work/none/issei.db && -z $(find "$work/none" -name '*key*' -print -quit) ]]; then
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

# issei as a user runs it, on a scratch store (ISSEI_HOME: a hashed
# account, never db-key), with no test key: the real Secret Service.
k() {
    env ISSEI_HOME="$work/data" ISSEI_KLUDGE_COMMAND=issei-no-kludge \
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
cleanup() {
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
echo "     (no keyring yet: the default alias answers: $(locked))"
refuses "no default keyring: list (headless)" "has no default keyring" \
    k timeout 30 "$issei" list
refuses "no default keyring: list --json (headless)" "has no default keyring" \
    k timeout 30 "$issei" list --json
stop_gkd
rm -rf "$work/data" "$XDG_DATA_HOME/keyrings"

# --- 2. unlocked: everything as before --------------------------------------
printf 'keyring-test' | gnome-keyring-daemon --foreground --unlock --components=secrets \
    >"$work/gkd1.log" 2>&1 &
retry 10 is_unlocked
if [[ $(locked) == "b false" ]]; then pass "the login keyring is unlocked"; else fail "keyring: $(locked)"; fi
before=$(wc -l <"$seen")
out=$(k timeout 30 "$issei" store unlock </dev/null 2>&1)
rc=$?
if ((rc == 0)) && [[ $out == *"unlocked: this build of issei reads the store key (account db-key-"* ]]; then
    pass "unlocked: store unlock (headless) makes the store and its key"
else
    fail "unlocked: store unlock: rc $rc, $out"
fi
account=$(sed -n 's/.*(account \(db-key-[0-9a-f]*\)).*/\1/p' <<<"$out" | head -1)
item=$(secret-tool lookup service dev.dhishumb.issei username "$account" 2>/dev/null)
if [[ $item =~ ^[0-9a-f]{64}$ ]]; then
    pass "the key is in the Secret Service as 64 hex ($account)"
else
    fail "no 64-hex item for '$account'"
fi
out=$(k timeout 30 "$issei" list </dev/null 2>&1)
rc=$?
if ((rc == 0)); then pass "unlocked: list opens the store"; else fail "unlocked: list: rc $rc, $out"; fi
out=$(k timeout 30 "$issei" list --json </dev/null 2>&1)
rc=$?
if ((rc == 0)) && [[ $out == "[]"* ]]; then pass "unlocked: list --json opens the store"; else fail "unlocked: list --json: rc $rc, $out"; fi
if no_dialog_since "$before"; then pass "unlocked: no dialog"; else fail "unlocked: a dialog came up"; fi

# --- 3. locked ---------------------------------------------------------------
# The daemon stops; the next request starts it again through D-Bus
# activation, with the login keyring locked (no password given).
stop_gkd
retry 10 is_locked
if [[ $(locked) == "b true" ]]; then pass "the login keyring is locked"; else fail "keyring: $(locked)"; exit 1; fi
refuses "locked: list (headless, no --json)" "the Secret Service is locked" \
    k timeout 30 "$issei" list
refuses "locked: list --json (headless)" "the Secret Service is locked" \
    k timeout 30 "$issei" list --json
refuses "locked: list at a terminal" "the Secret Service is locked" \
    k_tty timeout 30 "$issei" list
refuses "locked: store check --json (headless, the installer's dry run)" "the Secret Service is locked" \
    k timeout 30 "$issei" store check --json
if [[ $(locked) == "b true" ]]; then pass "locked: still locked (nothing unlocked it)"; else fail "keyring: $(locked)"; fi

# --- 4. the explicit unlock at a terminal asks, and the password unlocks ----
k script -qec "timeout 60 $issei store unlock" /dev/null >"$work/unlock.log" 2>&1 &
unlock_pid=$!
if retry 15 has_dialog; then
    pass "store unlock at a terminal raises the unlock dialog"
    win=
    retry 10 bash -c 'xdotool search --sync --onlyvisible --name . >/dev/null 2>&1'
    for w in $(xdotool search --onlyvisible --name . 2>/dev/null); do win=$w; done
    if [[ -n $win ]]; then
        xdotool windowfocus --sync "$win" 2>/dev/null
        sleep 0.5
        xdotool type --delay 30 'keyring-test'
        xdotool key Return
    fi
    if wait "$unlock_pid" && grep -q "unlocked: this build of issei reads the store key" "$work/unlock.log"; then
        pass "the password typed into the dialog unlocked the keyring: store unlock exit 0"
    else
        fail "store unlock after typing the password: $(tr '\n' ' ' <"$work/unlock.log" | cut -c1-300)"
    fi
else
    fail "store unlock at a terminal raised no dialog: $(cat "$work/unlock.log")"
    kill "$unlock_pid" 2>/dev/null
fi
kill_prompters
if [[ $(locked) == "b false" ]]; then pass "the keyring is unlocked again"; else fail "keyring: $(locked)"; fi
before=$(wc -l <"$seen")
out=$(k timeout 30 "$issei" list </dev/null 2>&1)
rc=$?
if ((rc == 0)) && no_dialog_since "$before"; then
    pass "unlocked again: list opens the store with no dialog"
else
    fail "unlocked again: list rc $rc, $out"
fi

if ((failures == 0)); then echo "inner: all pass"; else echo "inner: $failures failed"; fi
exit $((failures > 0))
