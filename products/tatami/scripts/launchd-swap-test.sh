#!/usr/bin/env bash
# macOS: `install.sh --upgrade` against a running tatamid ends with one
# that launchd started, never one this script (a terminal) started. macOS
# charges a process's Accessibility to whoever started it, so a tatamid
# started from a terminal, or by a daemon a terminal started, lacks
# tatamid's own grant (the orphan of 2026-11: pid 12095, `tatamid --adopt
# …`, ppid 1, "not running" to launchctl).
#
# Nothing real is touched: a scratch HOME, KLUG_SCRATCH=1 and
# KLUG_SCRATCH_LAUNCHD=1, with fakes of launchctl, pgrep and pkill first
# on PATH and stand-ins for tatami and tatamid, all sharing one fake
# session (which pids run, which pid launchd runs, the running version)
# and logging every call. The fake `tatami hot-swap` plays a 1.6.1
# daemon (it asks launchd); the daemon's own side is tested in Rust
# (tatamid's launchd.rs and handoff.rs). Cases:
#
#   1. an orphan from before 1.6.1 (the Mac's): moved under launchd by a
#      quit and a kickstart, even with an unchanged binary;
#   2. a 1.6.1 orphan: hot-swapped, the swap goes through launchd;
#   3. launchd's own 1.6.0 daemon, binary changed: restarted through
#      launchd, never asked to hot-swap (it would spawn the new one);
#   4. launchd's own 1.6.1 daemon: hot-swapped through launchd;
#   5. no agent loaded: the running daemon is left as it is, and nothing
#      is started.
#
# In every case the installer never runs tatamid (only `--version`).
#
# Usage: scripts/launchd-swap-test.sh   (KEEP=1 keeps the scratch dir)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "launchd-swap-test: macOS only (Linux swaps in place with exec); skipped"
    exit 0
fi

pass=0
ok()   { printf '  ok   %s\n' "$*"; pass=$((pass + 1)); }
die()  { printf '  FAIL %s\n' "$*" >&2; [[ -f "${W:-}/calls.log" ]] && sed 's/^/       /' "$W/calls.log" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

real_tatamid="$(pgrep -x tatamid 2>/dev/null | sort | tr '\n' ' ' || true)"
SCR="$(mktemp -d "${TMPDIR:-/tmp}/tatami-launchd-test.XXXXXX")"
SCR="$(cd "$SCR" && pwd -P)"
cleanup() {
    if [[ "${KEEP:-0}" == "1" ]]; then echo "kept $SCR"; else rm -rf "$SCR"; fi
}
trap cleanup EXIT
REAL_PGREP="$(command -v pgrep)"
UID_NOW="$(id -u)"
TARGET="gui/$UID_NOW/com.vgupta.tatami"

# --- the fakes ---------------------------------------------------------
FAKES="$SCR/fakes"
SRC="$SCR/src"
mkdir -p "$FAKES" "$SRC"
cat > "$FAKES/launchctl" <<'EOF'
#!/bin/sh
W="$FAKE_WORLD"
echo "launchctl $*" >> "$W/calls.log"
case "$1" in
    print)
        [ -e "$W/loaded" ] || exit 113
        if [ -s "$W/launchd_pid" ]; then
            printf '%s = {\n\tstate = running\n\tpid = %s\n}\n' "$2" "$(cat "$W/launchd_pid")"
        else
            printf '%s = {\n\tstate = not running\n}\n' "$2"
        fi ;;
    kickstart)
        [ -e "$W/loaded" ] || exit 113
        # -k stops launchd's own; an orphan exits on the new one's ok.
        echo 4242 > "$W/launchd_pid"; echo 4242 > "$W/pids"; echo 1.6.1 > "$W/version" ;;
    bootstrap) touch "$W/loaded" ;;
    bootout) rm -f "$W/loaded" "$W/launchd_pid" ;;
esac
EOF
cat > "$FAKES/pgrep" <<'EOF'
#!/bin/sh
W="$FAKE_WORLD"
for a in "$@"; do last="$a"; done
[ "$last" = tatamid ] || exit 1
[ -s "$W/pids" ] || exit 1
tr ' ' '\n' < "$W/pids" | sed '/^$/d'
EOF
cat > "$FAKES/pkill" <<'EOF'
#!/bin/sh
echo "pkill $*" >> "$FAKE_WORLD/calls.log"
: > "$FAKE_WORLD/pids"
EOF
cat > "$SRC/tatami" <<'EOF'
#!/bin/sh
W="$FAKE_WORLD"
echo "tatami $*" >> "$W/calls.log"
case "$1" in
    --version) echo "tatami 1.6.1 (protocol 1)" ;;
    paths) printf 'config  %s\nkeymaps %s\nstate   %s\nlog     %s\nsocket  %s\n' \
        "$W/cfg/config.toml" "$W/cfg/keymaps" "$W/state" "$W/state/log/tatamid.log" "$W/run/sock" ;;
    socket-path) echo "$W/run/sock" ;;
    ping) [ -s "$W/pids" ] || exit 1
          echo "pong: tatamid $(cat "$W/version"), Accessibility granted, 3 windows on 2 workspaces" ;;
    hot-swap)
        # A 1.6.1 daemon: launchd starts the new one, which says ok.
        launchctl kickstart -k "gui/$(id -u)/com.vgupta.tatami" || exit 1
        echo "ok 1.6.1" > "$W/run/swap-status"; echo ok ;;
    quit) : > "$W/pids"; echo ok ;;
    service) [ "$2" = start ] && launchctl kickstart "gui/$(id -u)/com.vgupta.tatami" ;;
esac
EOF
cat > "$SRC/tatamid" <<'EOF'
#!/bin/sh
if [ "$1" = --version ]; then printf 'tatamid 1.6.1\nhandoff 1\n'; exit 0; fi
echo "EXEC tatamid $*" >> "$FAKE_WORLD/calls.log"
EOF
chmod 755 "$FAKES"/* "$SRC"/*

# One fake session, named $1: $2 = loaded|unloaded, $3 = launchd's pid (or ""),
# $4 = running pids, $5 = running version, $6 = changed|unchanged.
session() {
    W="$SCR/$1-$RANDOM"
    export FAKE_WORLD="$W"
    export HOME="$W/home" BIN_DIR="$W/bin" TATAMI_BIN="$SRC"
    export KLUG_SCRATCH=1 KLUG_SCRATCH_LAUNCHD=1 KLUG_HOME="$W/home/.klugutils"
    export PATH="$FAKES:$PATH"
    unset TATAMI_NO_SERVICE TATAMI_NO_RELAUNCH XDG_RUNTIME_DIR TATAMI_SOCK SIGN_IDENTITY TATAMI_CODESIGN_CERT
    mkdir -p "$W/run" "$W/state/log" "$W/cfg" "$HOME/Library/LaunchAgents" "$BIN_DIR"
    : > "$W/calls.log"
    if [[ "$2" == "loaded" ]]; then
        touch "$W/loaded"
        printf '<plist/>\n' > "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist"
    fi
    printf '%s' "$3" > "$W/launchd_pid"
    printf '%s' "$4" > "$W/pids"
    printf '%s\n' "$5" > "$W/version"
    if [[ "$6" == "unchanged" ]]; then
        shasum -a 256 "$SRC/tatamid" | awk '{print $1}' > "$BIN_DIR/.tatamid.sha256"
        shasum -a 256 "$SRC/tatami" | awk '{print $1}' > "$BIN_DIR/.tatami.sha256"
    fi
}
run_upgrade() {
    "$ROOT/scripts/install.sh" --upgrade > "$W/out.log" 2>&1 || { cat "$W/out.log"; die "--upgrade failed"; }
}
called()     { grep -qxF "$1" "$W/calls.log"; }
not_called() { ! grep -qF "$1" "$W/calls.log"; }
said()       { grep -qF "$1" "$W/out.log"; }
never_ran_tatamid() {
    not_called "EXEC tatamid" && ok "never ran tatamid itself" || die "the installer ran tatamid: $(grep EXEC "$W/calls.log")"
}

step "1. an orphan from before 1.6.1 (pid 12095, launchd: not running), binary unchanged"
session one loaded "" 12095 1.5.0 unchanged
run_upgrade
said "runs outside launchd" && ok "names the orphan" || die "no word on the orphan: $(cat "$W/out.log")"
said "restarting it through launchd instead" && ok "restarts it through launchd" || die "$(cat "$W/out.log")"
not_called "tatami hot-swap" && ok "never asks the old daemon to swap (it would spawn the new one)" || die "asked 1.5.0 to hot-swap"
called "tatami quit" && ok "quits it (layout saved, windows un-parked)" || die "no quit"
called "launchctl kickstart $TARGET" && ok "launchd starts the new one" || die "no kickstart"
[[ "$(cat "$W/launchd_pid")" == "4242" && "$(cat "$W/pids")" == "4242" ]] && ok "only launchd's tatamid runs" || die "pids: $(cat "$W/pids")"
never_ran_tatamid

step "2. a 1.6.1 orphan, binary unchanged"
session two loaded "" 12095 1.6.1 unchanged
run_upgrade
said "runs outside launchd" && ok "names the orphan" || die "no word on the orphan"
called "tatami hot-swap" && ok "asks it to hot-swap" || die "no hot-swap"
called "launchctl kickstart -k $TARGET" && ok "the swap goes through launchctl kickstart -k" || die "no kickstart -k"
not_called "tatami quit" && ok "no cold restart" || die "quit as well"
said "pid 12095 → 4242, started by launchd" && ok "says launchd's pid took over" || die "$(grep hot-swapped "$W/out.log")"
never_ran_tatamid

step "3. launchd's own 1.6.0, binary changed"
session three loaded 500 500 1.6.0 changed
run_upgrade
not_called "tatami hot-swap" && ok "1.6.0 is not asked to swap" || die "asked 1.6.0 to hot-swap"
called "tatami quit" && called "launchctl kickstart $TARGET" && ok "quit, then launchd starts the new build" || die "no launchd restart"
! said "runs outside launchd" && ok "not called an orphan" || die "launchd's daemon called an orphan"
never_ran_tatamid

step "4. launchd's own 1.6.1, binary changed"
session four loaded 500 500 1.6.1 changed
run_upgrade
called "tatami hot-swap" && called "launchctl kickstart -k $TARGET" && ok "hot-swapped through launchd" || die "no launchd swap"
said "pid 500 → 4242, started by launchd" && ok "says so" || die "$(cat "$W/out.log")"
never_ran_tatamid

step "5. 1.6.1 running with no agent loaded (started by hand), binary changed"
session five unloaded "" 777 1.6.1 changed
run_upgrade
not_called "tatami hot-swap" && not_called "tatami quit" && not_called "pkill" && ok "the running daemon is left alone" || die "touched it"
said "keeps the old build" && ok "says how to move it under launchd" || die "$(cat "$W/out.log")"
not_called "launchctl kickstart" && ok "starts nothing" || die "started something"
never_ran_tatamid

step "the user's tatamid"
now="$("$REAL_PGREP" -x tatamid 2>/dev/null | sort | tr '\n' ' ' || true)"
[[ "$now" == "$real_tatamid" ]] && ok "same pid(s) as before: ${now:-none}" || die "tatamid pids changed: '$real_tatamid' → '$now'"

printf '\n%d checks passed\n' "$pass"
