#!/usr/bin/env bash
# Scratch-HOME test of scripts/install.sh and the old folder,
# ~/.ermine. Moving it to ~/.klugutils/data/ermine ended with klugutils
# tag last-migrate:
#
#   1. --migrate refuses with the pointer line and changes nothing, on an
#      old layout and on a migrated one, whatever the order of the flags;
#   2. every other mode refuses the same way while an old folder is a real
#      folder and data/ermine is missing;
#   3. an old folder symlinked to an existing data/ermine, a migrated layout,
#      and an old folder with ERMINE_DIR set pass the check (KLUG_GUARD_ONLY=1 stops right after it).
#
# Nothing is built, installed or started: every run exits at the refusal
# or at KLUG_GUARD_ONLY=1, in a scratch HOME with KLUG_SCRATCH=1. PATH has
# no cargo and ERMINE_BUNDLE names nothing,
# so a check that failed to stop could not build or install either.
#
# Usage: tests/migrate-scratch.sh   (macOS or Linux)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL="$REPO_ROOT/scripts/install.sh"
WHO="${INSTALL##*/}"
NAME=ermine
POINTER="$NAME: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main."

pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
fail() {
    printf '\033[31m✗ %s\033[0m\n' "$*" >&2
    exit 1
}

T="$(mktemp -d "${TMPDIR:-/tmp}/erg.XXXXXX")"
T="$(cd -P "$T" && pwd)"
trap 'rm -rf "$T"' EXIT
unset ERMINE_DIR ERMINE_APP_DIR APP_DIR ERMINE_BUNDLE ERMINE_FORCE ERMINE_NO_RESTART \
    PREFIX BIN_DIR SKIP_BUILD KLUG_GUARD_ONLY KLUG
H="$T/h"
NEW="$H/.klugutils/data/ermine"

fresh() {
    rm -rf "$H" "$T/r"
    mkdir -p "$H" "$T/r"
}

# The installer in the scratch HOME; stdout in $T/out, stderr in $T/err.
run() {
    HOME="$H" KLUG_HOME="$H/.klugutils" XDG_RUNTIME_DIR="$T/r" KLUG_SCRATCH=1 \
        PATH=/usr/bin:/bin:/usr/sbin:/sbin ERMINE_BUNDLE="$T/no-such-bundle" \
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

OLD="$H/.ermine"

old_layout() {
    fresh
    mkdir -p "$OLD"
    printf 'old\n' >"$OLD/config.toml"
}

old_layout
refuses "--migrate on the old layout" --migrate
refuses "--migrate --upgrade on the old layout" --migrate --upgrade
refuses "default on the old layout"
refuses "--upgrade on the old layout" --upgrade
refuses "--full on the old layout" --full
ERMINE_DIR="$T/elsewhere" passes "--upgrade with ERMINE_DIR set" --upgrade

fresh
mkdir -p "$NEW" "$(dirname "$OLD")"
printf 'new\n' >"$NEW/config.toml"
ln -s "$NEW" "$OLD"
passes "default, the old folder a symlink to data/$NAME"
passes "--upgrade, the old folder a symlink to data/$NAME" --upgrade
refuses "--migrate, the old folder a symlink to data/$NAME" --migrate

fresh
mkdir -p "$NEW"
passes "default, migrated layout"
passes "--upgrade, migrated layout" --upgrade
refuses "--migrate, migrated layout" --migrate
refuses "--upgrade --migrate, migrated layout" --upgrade --migrate

fresh
passes "--upgrade, nothing there yet" --upgrade

echo
pass "$NAME: the old-folder checks hold"
