#!/usr/bin/env bash
# Scratch-HOME test of scripts/install.sh and the old folders
# ~/.config/tatami, ~/.local/state/tatami and
# ~/.tatami (each on its own). Moving them to ~/.klugutils/data/tatami ended with klugutils
# tag last-migrate:
#
#   1. --migrate refuses with the pointer line and changes nothing, on an
#      old layout and on a migrated one, whatever the order of the flags;
#   2. every other mode refuses the same way while an old folder is a real
#      folder and data/tatami is missing;
#   3. an old folder symlinked to an existing data/tatami, a migrated layout,
#      and old folders with TATAMI_CONFIG or TATAMI_STATE_DIR set
#      pass the check (KLUG_GUARD_ONLY=1 stops right after it).
#
# Nothing is built, installed or started: every run exits at the refusal
# or at KLUG_GUARD_ONLY=1, in a scratch HOME with KLUG_SCRATCH=1. PATH has
# no cargo and TATAMI_BIN names nothing,
# so a check that failed to stop could not build or install either.
#
# Usage: scripts/migrate-test.sh   (macOS or Linux)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL="$REPO_ROOT/scripts/install.sh"
WHO="${INSTALL##*/}"
NAME=tatami
POINTER="$NAME: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main."

pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
fail() {
    printf '\033[31m✗ %s\033[0m\n' "$*" >&2
    exit 1
}

T="$(mktemp -d "${TMPDIR:-/tmp}/tmg.XXXXXX")"
T="$(cd -P "$T" && pwd)"
trap 'rm -rf "$T"' EXIT
unset TATAMI_CONFIG TATAMI_STATE_DIR TATAMI_SOCK TATAMI_BIN XDG_CONFIG_HOME XDG_STATE_HOME TATAMI_NO_SERVICE TATAMI_NO_RELAUNCH KLUG_SCRATCH_LAUNCHD \
    PREFIX BIN_DIR SKIP_BUILD KLUG_GUARD_ONLY KLUG
H="$T/h"
NEW="$H/.klugutils/data/tatami"

fresh() {
    rm -rf "$H" "$T/r"
    mkdir -p "$H" "$T/r"
}

# The installer in the scratch HOME; stdout in $T/out, stderr in $T/err.
run() {
    HOME="$H" KLUG_HOME="$H/.klugutils" XDG_RUNTIME_DIR="$T/r" KLUG_SCRATCH=1 \
        PATH=/usr/bin:/bin:/usr/sbin:/sbin TATAMI_BIN="$T/no-such-bin" TATAMI_NO_RELAUNCH=1 \
        bash "$INSTALL" "$@" >"$T/out" 2>"$T/err"
}

# Everything under the scratch HOME: names, file sums, link targets.
snap() {
    (
        cd "$H"
        find . | LC_ALL=C sort
        find . -type f -exec cksum {} + | LC_ALL=C sort
        find . -type l | LC_ALL=C sort | while read -r l; do printf '%s -> %s\n' "$l" "$(readlink "$l")"; done
    )
}

show() { cat "$T/out" "$T/err"; }

refuses() {   # refuses <label> <args…>
    local label="$1" before
    shift
    before="$(snap)"
    if run "$@"; then show; fail "$WHO $label: exit 0"; fi
    [[ "$(grep -cxF "$POINTER" "$T/err")" == 1 ]] || { show; fail "$WHO $label: not the pointer line, once"; }
    [[ "$(snap)" == "$before" ]] || fail "$WHO $label: something under HOME changed"
    pass "$WHO $label: refused with the pointer, nothing changed"
}

passes() {   # passes <label> <args…>
    local label="$1" before
    shift
    before="$(snap)"
    KLUG_GUARD_ONLY=1 run "$@" || { show; fail "$WHO $label: refused"; }
    grep -qx "$NAME: layout ok" "$T/out" || { show; fail "$WHO $label: no layout ok line"; }
    [[ "$(snap)" == "$before" ]] || fail "$WHO $label: something under HOME changed"
    pass "$WHO $label: passes the check"
}

for OLD in "$H/.config/tatami" "$H/.local/state/tatami" "$H/.tatami"; do
    at="~${OLD#"$H"}"
    fresh
    mkdir -p "$OLD"
    printf 'old\n' >"$OLD/config.toml"
    refuses "--migrate, $at real" --migrate
    refuses "default, $at real"
    refuses "--upgrade, $at real" --upgrade
    refuses "--full, $at real" --full
    TATAMI_CONFIG="$T/elsewhere/config.toml" passes "--upgrade, $at real, TATAMI_CONFIG set" --upgrade
    TATAMI_STATE_DIR="$T/elsewhere/state" passes "--upgrade, $at real, TATAMI_STATE_DIR set" --upgrade

    fresh
    mkdir -p "$NEW" "$(dirname "$OLD")"
    ln -s "$NEW" "$OLD"
    passes "default, $at a symlink to data/$NAME"
    passes "--upgrade, $at a symlink to data/$NAME" --upgrade
    refuses "--migrate, $at a symlink to data/$NAME" --migrate
done

fresh
mkdir -p "$H/.config/tatami" "$H/.local/state/tatami" "$H/.tatami"
refuses "--upgrade, all three old folders real" --upgrade

fresh
mkdir -p "$NEW/config" "$NEW/state" "$NEW/run"
passes "default, migrated layout"
passes "--upgrade, migrated layout" --upgrade
refuses "--migrate, migrated layout" --migrate
refuses "--upgrade --migrate, migrated layout" --upgrade --migrate

fresh
passes "--upgrade, nothing there yet" --upgrade

echo
pass "$NAME: the old-folder checks hold"
