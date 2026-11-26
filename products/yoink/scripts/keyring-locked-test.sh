#!/usr/bin/env bash
# Linux: yoink against a Secret Service whose login keyring is locked,
# missing, or not there at all. Run it only in a throwaway container (podman,
# no host mounts but a scratch folder): it starts its own Xvfb, D-Bus sessions
# and GNOME Keyring, and never touches a real one.
#
#   scripts/keyring-locked-test.sh YOINK_BINARY
#
# Needs Xvfb, dbus-run-session, gnome-keyring-daemon (with gcr's prompter),
# busctl, secret-tool, pgrep and script (util-linux, for a terminal). Each
# scenario runs in its own D-Bus session with a scratch YOINK_DIR (a hashed
# account, never db-key; no YOINK_TEST_* keystore, so the Secret Service is
# the real path). PASS/FAIL per check:
#   - unlocked: `yoink init` keeps the key in the Secret Service and a
#     program's `ls --json` (Pluck's call) reads it, as before;
#   - locked: no unlock dialog (no gcr-prompter process) for `store status
#     --json`, `ls --json` (a plain line naming `yoink store unlock`, at
#     once), `ls --json --password-stdin` and `ls` at a terminal (both take
#     the transfer password, the terminal one saying so in one line); then
#     `yoink store unlock` at a terminal, the one command that asks on
#     purpose, does bring the prompter up (the control);
#   - no default keyring: `init` keeps no key anywhere and says the transfer
#     password unlocks the vault, without the "new keyring" dialog;
#   - no Secret Service: as before (the transfer password, "start
#     gnome-keyring").
set -u

bin=${1:-}
[[ -n $bin && -x $bin ]] || {
    echo "FAIL usage: $0 YOINK_BINARY"
    exit 1
}
bin=$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")

if [[ -z ${KEYRING_TEST_INNER:-} ]]; then
    if [[ ! -e /run/.containerenv && ! -e /.dockerenv && -z ${KEYRING_TEST_ANYWHERE:-} ]]; then
        echo "FAIL run this inside a throwaway container (KEYRING_TEST_ANYWHERE=1 overrides)"
        exit 1
    fi
    for tool in Xvfb dbus-run-session dbus-daemon gnome-keyring-daemon busctl secret-tool pgrep script; do
        command -v "$tool" >/dev/null || {
            echo "FAIL $tool is not installed"
            exit 1
        }
    done
    display=${KEYRING_DISPLAY:-:97}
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
    for scenario in keyring no-keyring no-service; do
        s=$work/$scenario
        mkdir -p "$s/home" "$s/run"
        chmod 700 "$s/run"
        conf=()
        [[ $scenario == no-service ]] && conf=(--config-file="$work/no-services.conf")
        echo "--- $scenario"
        env -i PATH="$PATH" USER="${USER:-tester}" HOME="$s/home" XDG_RUNTIME_DIR="$s/run" \
            XDG_DATA_HOME="$s/home/.local/share" XDG_CONFIG_HOME="$s/home/.config" \
            XDG_CACHE_HOME="$s/home/.cache" DISPLAY="$display" KEYRING_TEST_INNER="$s" \
            KEYRING_TEST_SCENARIO="$scenario" TERM=dumb \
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
gkd=
watch=
PW=keyring-test-transfer-pw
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
    [[ -n $watch ]] && kill "$watch" 2>/dev/null
    [[ -n $gkd ]] && kill "$gkd" 2>/dev/null
    pkill -x gcr-prompter 2>/dev/null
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

export YOINK_DIR=$work/y DHISHUMB_RECOVERY_PUB=$work/recovery.pub PLY_STATE_DIR=$work/ply \
    TMPDIR=$work/tmp
unset YOINK_TEST_KEY YOINK_TEST_KEYSTORE
mkdir -p "$YOINK_DIR" "$TMPDIR"

# yoink ARGS... with stdin from $IN (empty: /dev/null); sets $out, $code, $took.
IN=
y() {
    local t0=$SECONDS
    if [[ -n $IN ]]; then
        out=$(printf '%s\n' "$IN" | timeout 30 "$bin" "$@" 2>&1)
    else
        out=$(timeout 30 "$bin" "$@" </dev/null 2>&1)
    fi
    code=$?
    took=$((SECONDS - t0))
}
# yoink ARGS... at a terminal (a pty from script), typing $IN once asked.
y_tty() {
    local t0=$SECONDS cmd
    cmd=$(printf '%q ' "$bin" "$@")
    out=$( (sleep 1.5; printf '%s\n' "$IN"; sleep 6) |
        timeout 20 script -qfec "$cmd" /dev/null 2>&1)
    code=$?
    took=$((SECONDS - t0))
}
# check NAME 'CONDITION' (evaluated here, with $out, $code and $took).
check() {
    if eval "$2"; then pass "$1 ($took s)"; else fail "$1 (exit $code, $took s): $out"; fi
}
says() { grep -qi -- "$1" <<<"$out"; }

case $scenario in
keyring)
    printf 'keyring-test' | gnome-keyring-daemon --foreground --unlock --components=secrets \
        >"$work/gkd.log" 2>&1 &
    gkd=$!
    retry 10 bash -c '[[ $(busctl --user get-property org.freedesktop.secrets /org/freedesktop/secrets/aliases/default org.freedesktop.Secret.Collection Locked 2>&1) == "b false" ]]' &&
        pass "the login keyring is unlocked" || fail "no unlocked keyring: $(locked)"

    # --- unlocked: as before
    IN=$PW y init
    check "init keeps the key in the Secret Service" \
        '[[ $code == 0 ]] && ! says "transfer password unlocks"'
    IN= y ls --json
    check "a program's ls --json reads the key" '[[ $code == 0 ]]'
    no_prompter "unlocked"

    # --- locked
    kill "$gkd"
    wait "$gkd" 2>/dev/null
    gkd=
    [[ $(locked) == "b true" ]] && pass "the login keyring is locked" || fail "not locked: $(locked)"
    IN= y store status --json
    check "store status --json: locked, at once" \
        '[[ $took -le 5 ]] && says "\"key\":\"locked\"" && says "login keyring is locked"'
    IN= y ls --json
    check "ls --json: a plain line naming yoink store unlock, at once" \
        '[[ $code != 0 && $took -le 5 ]] && says "yoink store unlock"'
    IN=$PW y ls --json --password-stdin
    check "ls --json --password-stdin: the transfer password stands in" '[[ $code == 0 ]]'
    no_prompter "locked, programs"
    IN=$PW y_tty ls
    check "ls at a terminal: the transfer password, said in one line" \
        'says "asking for the transfer password instead" && says "login keyring is locked"'
    no_prompter "locked, terminal"

    # --- control: `yoink store unlock` at a terminal asks on purpose
    IN=$PW y_tty store unlock
    if (($(prompters) > 0)); then
        pass "control: yoink store unlock at a terminal brought the unlock dialog up"
    else
        fail "control: no dialog even for yoink store unlock: $out"
    fi
    pkill -x gcr-prompter 2>/dev/null
    ;;
no-keyring)
    gnome-keyring-daemon --foreground --components=secrets >"$work/gkd.log" 2>&1 &
    gkd=$!
    retry 10 bash -c 'busctl --user status org.freedesktop.secrets >/dev/null 2>&1'
    o=$(locked)
    [[ $o != b* ]] && pass "no default keyring ($o)" || fail "a default keyring exists: $o"
    IN=$PW y init
    check "init: no keystore, the transfer password unlocks the vault" \
        '[[ $code == 0 ]] && says "transfer password unlocks" && says "no default keyring"'
    IN= y ls --json
    check "ls --json: a plain line, at once" '[[ $code != 0 && $took -le 5 ]]'
    IN=$PW y ls --json --password-stdin
    check "ls --json --password-stdin opens it" '[[ $code == 0 ]]'
    no_prompter "no default keyring"
    ;;
no-service)
    o=$(locked)
    [[ $o != b* ]] && pass "no Secret Service ($o)" || fail "a Secret Service answers: $o"
    IN=$PW y init
    check "init: the transfer password, 'start gnome-keyring', as before" \
        '[[ $code == 0 ]] && says "start gnome-keyring" && says "transfer password"'
    IN=$PW y ls --json --password-stdin
    check "ls --json --password-stdin opens it" '[[ $code == 0 ]]'
    no_prompter "no service"
    ;;
esac

exit $((failures > 0))
