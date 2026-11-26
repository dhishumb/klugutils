#!/usr/bin/env bash
# Linux: Pluck's daemon and CLI against a Secret Service whose login keyring is
# locked, missing, or not there at all. Run it only in a throwaway container
# (podman, no host mounts but a scratch folder): it starts its own Xvfb, D-Bus
# sessions and GNOME Keyring, and never touches a real one.
#
#   scripts/test-keyring-locked.sh PLUCK_BINARY
#   KEYRING_DISPLAY=:96 scripts/test-keyring-locked.sh target/debug/pluck
#
# Needs Xvfb, dbus-run-session, gnome-keyring-daemon (with gcr's prompter),
# busctl, secret-tool and pgrep. Each scenario runs in its own D-Bus session
# and scratch PLUCK_HOME (never the default store; no PLUCK_TEST_KEY, so the
# Secret Service is the real path). PASS/FAIL per check:
#   - unlocked: the daemon keeps its new store key in the Secret Service and
#     opens the store;
#   - locked (the same keyring after its daemon restarted without the
#     password): no unlock dialog (no gcr-prompter process, ever), the daemon
#     stays up with its store closed and one line naming `pluck store
#     unlock`, `pluck doctor` answers at once; then, as a control, a plain
#     `secret-tool lookup` does bring the prompter up (so "no prompter" above
#     means something);
#   - no default keyring: no dialog (it would be the "new keyring" one), the
#     daemon stays up, closed;
#   - no Secret Service at all: as before, closed with "no Secret Service";
#   - the generated systemd unit restarts on failure only, with a start limit.
set -u

bin=${1:-}
[[ -n $bin && -x $bin ]] || {
    echo "FAIL usage: $0 PLUCK_BINARY"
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
    display=${KEYRING_DISPLAY:-:96}
    if [[ -e /tmp/.X11-unix/X${display#:} ]]; then
        echo "FAIL display $display is in use (set KEYRING_DISPLAY)"
        exit 1
    fi
    work=$(mktemp -d)
    Xvfb "$display" -screen 0 1280x800x24 -nolisten tcp >"$work/xvfb.log" 2>&1 &
    xvfb_pid=$!
    for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X${display#:} ]] && break; sleep 0.1; done
    # A session bus with nothing to activate: no Secret Service at all.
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
    for scenario in keyring no-keyring no-service unit; do
        s=$work/$scenario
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
daemon=
gkd=
watch=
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
log=$work/pk/pluck.log
cleanup() {
    [[ -n $daemon ]] && kill -9 "$daemon" 2>/dev/null
    [[ -n $watch ]] && kill "$watch" 2>/dev/null
    [[ -n $gkd ]] && kill "$gkd" 2>/dev/null
    pkill -x gcr-prompter 2>/dev/null
    if ((failures > 0)) && [[ -f $log ]]; then
        echo "--- last 30 lines of pluck.log"
        tail -n 30 "$log"
    fi
}
trap cleanup EXIT

# Activated services (the keyring, its prompter) need the display and home.
dbus-update-activation-environment HOME XDG_RUNTIME_DIR XDG_DATA_HOME XDG_CONFIG_HOME \
    XDG_CACHE_HOME DISPLAY 2>/dev/null

# Every gcr-prompter that ever starts in this session is recorded.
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

export PLUCK_HOME=$work/pk PLUCK_ISOLATED=1 DHISHUMB_RECOVERY_PUB=$work/recovery.pub \
    PLY_STATE_DIR=$work/ply RUST_BACKTRACE=0
unset PLUCK_TEST_KEY KLUG_SCRATCH
mkdir -p "$PLUCK_HOME"

start_daemon() {
    "$bin" daemon >>"$work/daemon.out" 2>&1 &
    daemon=$!
    local t0=$SECONDS
    if retry 30 bash -c "'$bin' status >/dev/null 2>&1"; then
        pass "the daemon answers ($((SECONDS - t0)) s)"
    else
        fail "the daemon never answered"
    fi
}
stop_daemon() {
    kill -TERM "$daemon" 2>/dev/null
    retry 10 bash -c "! kill -0 $daemon 2>/dev/null" || kill -9 "$daemon" 2>/dev/null
    wait "$daemon" 2>/dev/null
    daemon=
}
still_up() {
    sleep "$1"
    if kill -0 "$daemon" 2>/dev/null; then
        pass "the daemon is still up after $1 s"
    else
        fail "the daemon exited: $(tail -n 3 "$work/daemon.out")"
    fi
    local starts
    starts=$(grep -c 'starting (build' "$log")
    ((starts == $2)) && pass "$2 start(s), no restarts" || fail "$starts starts, expected $2"
}
doctor_says() {
    local t0=$SECONDS out
    out=$(timeout 20 "$bin" doctor 2>&1)
    if ((SECONDS - t0 <= 8)) && grep -q -- "$1" <<<"$out"; then
        pass "pluck doctor says '$1' ($((SECONDS - t0)) s)"
    else
        fail "pluck doctor ($((SECONDS - t0)) s) does not say '$1':
$out"
    fi
}

case $scenario in
keyring)
    printf 'keyring-test' | gnome-keyring-daemon --foreground --unlock --components=secrets \
        >"$work/gkd.log" 2>&1 &
    gkd=$!
    retry 10 bash -c '[[ $(busctl --user get-property org.freedesktop.secrets /org/freedesktop/secrets/aliases/default org.freedesktop.Secret.Collection Locked 2>&1) == "b false" ]]' &&
        pass "the login keyring is unlocked" || fail "no unlocked keyring: $(locked)"
    # An item for the control below: reading it from a locked keyring asks.
    printf control | secret-tool store --label=control service pluck-test username control

    # --- unlocked: a new store key in the Secret Service, the store open
    start_daemon
    doctor_says "daemon store key: Keychain"
    no_prompter "unlocked"
    stop_daemon

    # --- locked: the keyring's daemon stops; the next request starts it
    # again through D-Bus, without the password
    kill "$gkd"
    wait "$gkd" 2>/dev/null
    gkd=
    [[ $(locked) == "b true" ]] && pass "the login keyring is locked" || fail "not locked: $(locked)"
    start_daemon
    still_up 8 2
    no_prompter "locked, daemon start"
    doctor_says "daemon store key: Closed"
    doctor_says "pluck store unlock"
    grep -q 'login keyring is locked' "$log" &&
        pass "the log says the keyring is locked" ||
        fail "no 'login keyring is locked' in the log"
    no_prompter "locked, pluck doctor"
    stop_daemon

    # --- control: something that does ask brings the prompter up
    timeout 5 secret-tool lookup service pluck-test username control >/dev/null 2>&1
    if (($(prompters) > 0)); then
        pass "control: secret-tool on the locked keyring brought gcr-prompter up"
    else
        fail "control: no prompter even for secret-tool (the check above proves nothing)"
    fi
    pkill -x gcr-prompter 2>/dev/null
    ;;
no-keyring)
    # A keyring daemon with no login keyring: no default collection.
    gnome-keyring-daemon --foreground --components=secrets >"$work/gkd.log" 2>&1 &
    gkd=$!
    retry 10 bash -c 'busctl --user status org.freedesktop.secrets >/dev/null 2>&1'
    out=$(locked)
    [[ $out != b* ]] && pass "no default keyring ($out)" || fail "a default keyring exists: $out"
    start_daemon
    still_up 5 1
    no_prompter "no default keyring"
    doctor_says "daemon store key: Closed"
    grep -q 'no default keyring' "$log" &&
        pass "the log says there is no default keyring" ||
        fail "no 'no default keyring' in the log"
    stop_daemon
    ;;
no-service)
    out=$(locked)
    [[ $out != b* ]] && pass "no Secret Service ($out)" || fail "a Secret Service answers: $out"
    start_daemon
    still_up 3 1
    doctor_says "daemon store key: Closed"
    grep -q 'no Secret Service' "$log" &&
        pass "the log says there is no Secret Service, as before" ||
        fail "no 'no Secret Service' in the log"
    no_prompter "no service"
    stop_daemon
    ;;
unit)
    # The systemd unit Pluck writes (KLUG_SCRATCH: written, no systemctl run).
    KLUG_SCRATCH=1 "$bin" daemon install >"$work/install.out" 2>&1
    unit=$(ls "$XDG_CONFIG_HOME"/systemd/user/pluck-scratch-*.service 2>/dev/null | head -1)
    if [[ -f $unit ]]; then
        pass "wrote $(basename "$unit")"
        for line in Restart=on-failure RestartSec=5 RestartSteps=5 RestartMaxDelaySec=120 \
            StartLimitIntervalSec=600 StartLimitBurst=5; do
            grep -qx "$line" "$unit" && pass "unit: $line" || fail "unit: no $line"
        done
        for line in Restart=always StartLimitIntervalSec=0; do
            grep -qx "$line" "$unit" && fail "unit: still $line" || pass "unit: no $line"
        done
        unit_part=$(sed -n '/^\[Unit\]/,/^\[Service\]/p' "$unit")
        grep -qx 'StartLimitBurst=5' <<<"$unit_part" && pass "the start limit is in [Unit]" ||
            fail "the start limit is not in [Unit]"
        if command -v systemd-analyze >/dev/null; then
            v=$(systemd-analyze --user verify "$unit" 2>&1 | grep -i 'unknown key\|failed to parse' || true)
            [[ -z $v ]] && pass "systemd-analyze knows every key" || fail "systemd-analyze: $v"
        fi
    else
        fail "no unit written: $(cat "$work/install.out")"
    fi
    ;;
esac

exit $((failures > 0))
