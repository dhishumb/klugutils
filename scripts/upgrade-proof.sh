#!/usr/bin/env bash
# The real-Keychain scratch proof of the upgrade prompt (7.1). Run it by
# hand, in a terminal, with the owner's OK: it creates a Keychain item,
# asks you to answer one macOS prompt, and deletes the item on the way out.
#
#   ./scripts/upgrade-proof.sh <scratch dir>
#
# The finding (Ply 3.0.x): a self-signed binary has no team ID, so the
# Keychain puts its item's partition list on the binary's cdhash. Every
# rebuild is a new app to it, even under the same kludge-codesign
# identity: a read with the UI off is errSecAuthFailed, a read with the UI
# on is one prompt ("Always Allow" asks for the login password). kludge's
# server never waits on that prompt; `kludge db unlock` is where it is
# answered (install.sh runs it).
#
# Steps, all under <scratch> except the Keychain item:
#   1. build A = a signed copy of target/release/kludge; it migrates a fake
#      6.15-shaped plaintext store (the item is created, trusting A);
#   2. build B = a second copy signed with `--options runtime`, which
#      changes its code directory and so its cdhash (shown for both);
#   3. B headless (stdin </dev/null, stderr to a file) must fail with the
#      pinned line "this build cannot read the store key without a
#      prompt";
#   4. `B db unlock` in this terminal: macOS asks - you answer;
#   5. B headless again now succeeds;
#   6. on exit (a trap, every path): deletes only the item this script
#      created (an account `db-key-<hash>`). The account `db-key` (the
#      real store's) is never read, written or deleted.
#
# Real HOME (a scratch HOME has no login keychain), KLUDGE_DB_PATH and
# XDG_RUNTIME_DIR under <scratch>. Keychain access by the script itself is
# metadata only (`find-generic-password` without -w / -g) plus the delete
# of its own item. ASCII output.

set -uo pipefail

if [[ $# -ne 1 ]]; then
    echo "usage: $0 <scratch dir>" >&2
    exit 2
fi
if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "upgrade-proof: macOS only" >&2
    exit 2
fi
# Step 4's prompt is a macOS dialog (SecurityAgent), not a tty prompt, and
# `db unlock` always allows it - so no terminal is required, only someone
# at the screen to answer it.
echo "upgrade-proof: step 4 opens a macOS dialog: enter the login password and choose Always Allow"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SERVICE="dev.dhishumb.kludge"
BIN_SRC="$REPO_ROOT/target/release/kludge"
PINNED="this build cannot read the store key without a prompt"

info() { printf '> %s\n' "$*"; }
ok()   { printf '+ %s\n' "$*"; }
fail() { printf '! %s\n' "$*" >&2; FAILED=1; }
FAILED=0

mkdir -p "$1"
S="$(cd "$1" && pwd -P)"
case "$S" in
    "$HOME/.kludge"|"$HOME/.kludge/"*)
        echo "upgrade-proof: the scratch dir must not be in ~/.kludge" >&2
        exit 2 ;;
esac
if [[ -e "$S/data" || -e "$S/a" || -e "$S/b" ]]; then
    echo "upgrade-proof: $S already holds data/, a/ or b/ - use an empty dir" >&2
    exit 2
fi
RUN="$S/run"
mkdir -p "$S/data" "$S/a" "$S/b" "$RUN"
chmod 700 "$RUN"
if (( ${#RUN} + 19 > 103 )); then
    echo "upgrade-proof: $RUN is too long for a socket path; use a shorter scratch dir" >&2
    exit 2
fi

# crates/kludge-storage/src/key.rs `keychain_account`.
ACCOUNT="db-key-$(printf '%s' "$(cd "$S/data" && pwd -P)" | shasum -a 256 | cut -c1-12)"
if [[ "$ACCOUNT" != db-key-* || "$ACCOUNT" == "db-key" ]]; then
    echo "upgrade-proof: refusing account '$ACCOUNT'" >&2
    exit 2
fi
item_exists() {
    security find-generic-password -s "$SERVICE" -a "$1" >/dev/null 2>&1
}
if item_exists "$ACCOUNT"; then
    echo "upgrade-proof: an item for $ACCOUNT exists already - not touching it; use a fresh scratch dir" >&2
    exit 2
fi

cleanup() {
    echo
    info "cleanup: the dev.dhishumb.kludge item this script created"
    if item_exists "$ACCOUNT"; then
        if security delete-generic-password -s "$SERVICE" -a "$ACCOUNT" >/dev/null 2>&1; then
            ok "created and removed: $SERVICE / $ACCOUNT"
        else
            printf '! could not remove %s / %s - remove it in Keychain Access\n' "$SERVICE" "$ACCOUNT" >&2
        fi
    else
        info "not created: $SERVICE / $ACCOUNT"
    fi
    if item_exists "$ACCOUNT"; then
        printf '! still present: %s / %s\n' "$SERVICE" "$ACCOUNT" >&2
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

cdhash_of() { codesign -dvvv "$1" 2>&1 | sed -n 's/^CDHash=//p' | head -1; }

if [[ ! -x "$BIN_SRC" ]]; then
    fail "no $BIN_SRC - cargo build --release -p kludge-core first"
    exit 1
fi
# shellcheck source=scripts/codesign-lib.sh
source "$REPO_ROOT/scripts/codesign-lib.sh"

export XDG_RUNTIME_DIR="$RUN"
export KLUDGE_DB_PATH="$S/data/kludge.db"
unset KLUDGE_TEST_DB_KEY

# 1. Build A migrates a plaintext store: the item is created, trusting A.
info "1. build A: a signed copy; it migrates a fake plaintext store (account $ACCOUNT)"
( cd "$REPO_ROOT" && KLUDGE_FIXTURE_DB="$S/data/kludge.db" \
    cargo test -q -p kludge-storage write_plaintext_fixture -- --ignored --nocapture 2>&1 \
    | grep -E 'wrote|panicked' ) || { fail "fixture"; exit 1; }
cp "$BIN_SRC" "$S/a/kludge"
KLUDGE_CODESIGN_CERT=kludge-codesign sign_for_keychain "$S/a/kludge" || { fail "signing A"; exit 1; }
info "   you should see no prompt here: A creates the item it then reads"
"$S/a/kludge" db list | tail -2; echo "exit $?"
item_exists "$ACCOUNT" && ok "item present: $SERVICE / $ACCOUNT" || { fail "no item for $ACCOUNT"; exit 1; }

# 2. Build B: same identity, another cdhash.
info "2. build B: the same binary signed again with --options runtime (a new code directory)"
cp "$BIN_SRC" "$S/b/kludge"
if ! codesign --force --options runtime --sign kludge-codesign "$S/b/kludge" 2>/dev/null; then
    fail "signing B"
    exit 1
fi
A_HASH="$(cdhash_of "$S/a/kludge")"
B_HASH="$(cdhash_of "$S/b/kludge")"
info "   cdhash A: $A_HASH"
info "   cdhash B: $B_HASH"
[[ -n "$A_HASH" && "$A_HASH" != "$B_HASH" ]] && ok "the cdhashes differ" || fail "the cdhashes do not differ"

# 3. B headless: refused with the pinned line, nothing minted.
info "3. B headless (stdin </dev/null, stderr to a file): you should see no prompt; it must refuse"
"$S/b/kludge" db rows env/profiles -n 1 </dev/null >"$S/b/out" 2>"$S/b/err"
rc=$?
echo "exit $rc"; cat "$S/b/err"
if [[ $rc -eq 1 ]] && grep -qF "$PINNED" "$S/b/err"; then
    ok "refused with the pinned line"
else
    fail "headless B: exit $rc, expected 1 and the pinned line"
fi

# 4. B db unlock in this terminal: the prompt.
info "4. B db unlock, in this terminal."
info "   macOS now asks whether kludge may use its confidential information in"
info "   the keychain: enter your login password and choose Always Allow."
"$S/b/kludge" db unlock
rc=$?
echo "exit $rc"
[[ $rc -eq 0 ]] && ok "unlocked" || fail "db unlock: exit $rc"

# 5. B headless again: reads the key with no prompt.
info "5. B headless again: you should see no prompt; it must answer"
"$S/b/kludge" db rows env/profiles -n 1 </dev/null >"$S/b/out" 2>"$S/b/err"
rc=$?
echo "exit $rc"
if [[ $rc -eq 0 ]]; then ok "headless B reads the store"; else fail "headless B: exit $rc"; cat "$S/b/err"; fi

if [[ $FAILED -eq 0 ]]; then ok "upgrade proof: all steps passed"; else fail "upgrade proof: a step failed"; fi
exit "$FAILED"
