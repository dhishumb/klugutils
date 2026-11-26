#!/usr/bin/env bash
# Linux: plyd against a Secret Service whose login keyring is locked,
# missing, or not there at all. Run it only in a throwaway container (podman,
# no host mounts but a scratch folder): it starts its own Xvfb, D-Bus sessions,
# GNOME Keyring and plyd (its own XDG_RUNTIME_DIR and PLY_STATE_DIR), and never
# touches a real one.
#
#   cargo build --release -p ply-daemon && scripts/test-keyring-locked.sh target/release/plyd
#
# A release plyd: a debug build keeps its keys in a test directory, never in
# the Secret Service. Needs Xvfb, dbus-run-session, gnome-keyring-daemon (with
# gcr's prompter), busctl, secret-tool and pgrep. PASS/FAIL per check:
#   - unlocked: plyd keeps its new state key in the Secret Service and
#     creates the state, as before; SIGTERM ends it within the deadline;
#   - locked: no unlock dialog (no gcr-prompter process, ever); plyd starts,
#     stays up and serves without persistence, one line naming `ply store
#     unlock`; with a 0600 key file beside the state it uses that file
#     instead (and says so); SIGTERM ends it; then, as a control, a plain
#     `secret-tool lookup` does bring the prompter up;
#   - no default keyring: no dialog (making one is one); the key goes to the
#     0600 file, as before, and plyd stays up;
#   - no Secret Service: as before, the key goes to a 0600 file (the start
#     read fails at once and the write still runs).
set -u

bin=${1:-}
[[ -n $bin && -x $bin ]] || {
    echo "FAIL usage: $0 PLYD_BINARY"
    exit 1
}
bin=$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")

if [[ -z ${KEYRING_TEST_INNER:-} ]]; then
    if [[ ! -e /run/.containerenv && ! -e /.dockerenv && -z ${KEYRING_TEST_ANYWHERE:-} ]]; then
        echo "FAIL run this inside a throwaway container (KEYRING_TEST_ANYWHERE=1 overrides)"
        exit 1
    fi
    for tool in Xvfb dbus-run-session dbus-daemon gnome-keyring-daemon busctl secret-tool pgrep; do
        command -v "$tool" >/dev/null || {
            echo "FAIL $tool is not installed"
            exit 1
        }
    done
    display=${KEYRING_DISPLAY:-:98}
    if [[ -e /tmp/.X11-unix/X${display#:} ]]; then
        echo "FAIL display $display is in use (set KEYRING_DISPLAY)"
        exit 1
    fi
    work=$(mktemp -d /tmp/pk.XXXX)
    Xvfb "$display" -screen 0 1280x800x24 -nolisten tcp >"$work/xvfb.log" 2>&1 &
    xvfb_pid=$!
    for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X${display#:} ]] && break; sleep 0.1; done
    cat >"$work/no-services.conf" <<'XML'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
XML
    status=0
    for scenario in keyring no-keyring no-service; do
        s=$work/${scenario:0:4}
        mkdir -p "$s/home" "$s/run"
        chmod 700 "$s/run"
        conf=()
        [[ $scenario == no-service ]] && conf=(--config-file="$work/no-services.conf")
        echo "--- $scenario"
        env -i PATH="$PATH" USER="${USER:-tester}" HOME="$s/home" XDG_RUNTIME_DIR="$s/run" \
            XDG_DATA_HOME="$s/home/.local/share" XDG_CONFIG_HOME="$s/home/.config" \
            XDG_CACHE_HOME="$s/home/.cache" DISPLAY="$display" KEYRING_TEST_INNER="$s" \
            KEYRING_TEST_SCENARIO="$scenario" \
            dbus-run-session "${conf[@]}" -- "$0" "$bin" || status=1
    done
    kill "$xvfb_pid" 2>/dev/null
    rm -rf "$work"
    ((status == 0)) && echo "ALL PASS" || echo "FAILED"
    exit $status
fi

work=$KEYRING_TEST_INNER
scenario=$KEYRING_TEST_SCENARIO
failures=0
plyd=
gkd=
watch=
log=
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
cleanup() {
    [[ -n $plyd ]] && kill -9 "$plyd" 2>/dev/null
    [[ -n $watch ]] && kill "$watch" 2>/dev/null
    [[ -n $gkd ]] && kill "$gkd" 2>/dev/null
    pkill -x gcr-prompter 2>/dev/null
    if ((failures > 0)) && [[ -n $log && -f $log ]]; then
        echo "--- last 20 lines of $log"
        tail -n 20 "$log"
    fi
}
trap cleanup EXIT

dbus-update-activation-environment HOME XDG_RUNTIME_DIR XDG_DATA_HOME XDG_CONFIG_HOME \
    XDG_CACHE_HOME DISPLAY 2>/dev/null

: >"$work/prompters"
(while :; do
    pgrep -x gcr-prompter >/dev/null && echo seen >>"$work/prompters"
    sleep 0.1
done) &
watch=$!
prompters() { wc -l <"$work/prompters"; }
no_prompter() {
    if (($(prompters) == 0)); then
        pass "no unlock dialog ($1)"
    else
        fail "the unlock dialog came up ($1)"
    fi
}
locked() {
    busctl --user get-property org.freedesktop.secrets \
        /org/freedesktop/secrets/aliases/default org.freedesktop.Secret.Collection Locked 2>&1
}

export RUST_LOG=info
unset PLY_TEST_KEYSTORE
# plyd STATE_DIR: start it on its own state folder; $log is its stderr.
start_plyd() {
    export PLY_STATE_DIR=$work/$1
    mkdir -p "$PLY_STATE_DIR"
    log=$work/$1.log
    "$bin" >"$log" 2>&1 &
    plyd=$!
    local t0=$SECONDS
    if retry 20 grep -q 'state: ' "$log"; then
        pass "plyd decided its state in $((SECONDS - t0)) s: $(grep -o 'state: .*' "$log" | head -1 | cut -c1-140)"
    else
        fail "plyd said nothing about its state in 20 s"
    fi
}
still_up() {
    sleep "$1"
    if kill -0 "$plyd" 2>/dev/null && grep -q 'plyd listening' "$log"; then
        pass "plyd is up and listening after $1 s"
    else
        fail "plyd is not up: $(tail -n 3 "$log")"
    fi
}
stop_plyd() {
    local t0=$SECONDS
    kill -TERM "$plyd"
    if retry 8 bash -c "! kill -0 $plyd 2>/dev/null"; then
        pass "SIGTERM ended plyd in $((SECONDS - t0)) s"
    else
        fail "plyd still runs 8 s after SIGTERM"
        kill -9 "$plyd"
    fi
    wait "$plyd" 2>/dev/null
    plyd=
}
logs() { grep -q -- "$1" "$log"; }
# secret-tool prints the attributes on stderr.
items() { secret-tool search --all service dev.dhishumb.ply 2>&1 | grep -c '^attribute.username'; }

case $scenario in
keyring)
    printf 'keyring-test' | gnome-keyring-daemon --foreground --unlock --components=secrets \
        >"$work/gkd.log" 2>&1 &
    gkd=$!
    retry 10 bash -c '[[ $(busctl --user get-property org.freedesktop.secrets /org/freedesktop/secrets/aliases/default org.freedesktop.Secret.Collection Locked 2>&1) == "b false" ]]' &&
        pass "the login keyring is unlocked" || fail "no unlocked keyring: $(locked)"

    # --- unlocked: as before
    start_plyd s1
    logs 'state: created' && pass "the state was created" || fail "no state created"
    (($(items) == 1)) && pass "the state key is in the Secret Service" || fail "$(items) Secret Service items"
    [[ ! -e $work/s1/db-key ]] && pass "no key file" || fail "a key file was written"
    no_prompter "unlocked"
    stop_plyd
    logs 'shutting down, saving every session' && pass "the clean-shutdown save ran" ||
        fail "no clean-shutdown save"

    # --- locked: the keyring's daemon stops; D-Bus starts it again without
    # the password on the next request
    kill "$gkd"
    wait "$gkd" 2>/dev/null
    gkd=
    [[ $(locked) == "b true" ]] && pass "the login keyring is locked" || fail "not locked: $(locked)"
    start_plyd s1
    still_up 8
    no_prompter "locked, plyd start"
    logs 'state: locked: the login keyring is locked' && logs 'ply store unlock' &&
        pass "one line: the keyring is locked, run ply store unlock" ||
        fail "no 'state: locked: the login keyring is locked … ply store unlock' line"
    stop_plyd
    # A fresh state with a 0600 key file beside it (a box that had no Secret
    # Service once): the file is used, the keyring not asked.
    mkdir -p "$work/s2"
    (umask 077 && head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' >"$work/s2/db-key")
    start_plyd s2
    logs 'using the 0600 key file' && logs 'state: created' &&
        pass "the 0600 key file opened the state" || fail "the key file was not used"
    no_prompter "locked, key file"
    stop_plyd

    # --- control: something that does ask brings the prompter up
    timeout 5 secret-tool lookup service dev.dhishumb.ply >/dev/null 2>&1
    if (($(prompters) > 0)); then
        pass "control: secret-tool on the locked keyring brought gcr-prompter up"
    else
        fail "control: no prompter even for secret-tool (the checks above prove nothing)"
    fi
    pkill -x gcr-prompter 2>/dev/null
    ;;
no-keyring)
    gnome-keyring-daemon --foreground --components=secrets >"$work/gkd.log" 2>&1 &
    gkd=$!
    retry 10 bash -c 'busctl --user status org.freedesktop.secrets >/dev/null 2>&1'
    o=$(locked)
    [[ $o != b* ]] && pass "no default keyring ($o)" || fail "a default keyring exists: $o"
    start_plyd s1
    still_up 5
    no_prompter "no default keyring"
    logs 'no default keyring' && pass "the line says there is no default keyring" ||
        fail "no 'no default keyring' line"
    logs 'state: created' && pass "the state was created" || fail "no state created"
    if [[ -f $work/s1/db-key ]] && [[ $(stat -c %a "$work/s1/db-key") == 600 ]]; then
        pass "the key went to a 0600 file, as before"
    else
        fail "no 0600 key file"
    fi
    stop_plyd
    ;;
no-service)
    o=$(locked)
    [[ $o != b* ]] && pass "no Secret Service ($o)" || fail "a Secret Service answers: $o"
    start_plyd s1
    logs 'state: created' && pass "the state was created" || fail "no state created"
    if [[ -f $work/s1/db-key ]] && [[ $(stat -c %a "$work/s1/db-key") == 600 ]]; then
        pass "the key went to a 0600 file, as before"
    else
        fail "no 0600 key file"
    fi
    no_prompter "no service"
    stop_plyd
    ;;
esac

exit $((failures > 0))
