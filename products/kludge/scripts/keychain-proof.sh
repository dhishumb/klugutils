#!/usr/bin/env bash
# The real-Keychain scratch proof of the encrypted store (7.0). Run it by
# hand, with the owner's OK: it creates Keychain items (and deletes them
# again on the way out).
#
#   ./scripts/keychain-proof.sh <scratch dir>
#
# What it does, all under <scratch> except the Keychain items:
#   1. writes a fake 6.15-shaped PLAINTEXT store at <scratch>/data/kludge.db
#      (cargo test ... write_plaintext_fixture -- --ignored);
#   2. signs target/release/kludge with the kludge-codesign identity
#      (scripts/codesign-lib.sh; build it first: cargo build --release);
#   3. runs CLI openers only - no daemon, so nothing writes
#      ~/.kludge/server.log or server.json - with the REAL HOME (a scratch
#      HOME has no login keychain: only the "unavailable" path would show)
#      and KLUDGE_DB_PATH / XDG_RUNTIME_DIR under <scratch>, so the Keychain
#      account is db-key-<hash of the scratch data dir>, never db-key:
#      the migration line, the header bytes, `db rows` / `notes ls`
#      answering, `ls -la` of the data dir;
#   4. `db export` (piped passphrase) and `db import` into a second data
#      dir (its own account), compares `db list`; a wrong-passphrase import
#      must be refused;
#   5. on exit (a trap, every path): lists and deletes every
#      dev.dhishumb.kludge item this script created - accounts starting
#      `db-key-` only. The account `db-key` (the real store's) is never
#      read, written or deleted.
#
# Keychain access is metadata only (`find-generic-password` without -w /
# -g) except the deletes of the script's own items. ASCII output.

set -uo pipefail

if [[ $# -ne 1 ]]; then
    echo "usage: $0 <scratch dir>" >&2
    exit 2
fi
if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "keychain-proof: macOS only" >&2
    exit 2
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SERVICE="dev.dhishumb.kludge"
PASS="keychain proof passphrase 0001"
BIN_SRC="$REPO_ROOT/target/release/kludge"

info() { printf '> %s\n' "$*"; }
ok()   { printf '+ %s\n' "$*"; }
fail() { printf '! %s\n' "$*" >&2; FAILED=1; }
FAILED=0

mkdir -p "$1"
S="$(cd "$1" && pwd -P)"
case "$S" in
    "$HOME/.kludge"|"$HOME/.kludge/"*)
        echo "keychain-proof: the scratch dir must not be in ~/.kludge" >&2
        exit 2 ;;
esac
if [[ -e "$S/data" || -e "$S/data2" || -e "$S/data3" || -e "$S/export" ]]; then
    echo "keychain-proof: $S already holds data/, data2/, data3/ or export/ - use an empty dir" >&2
    exit 2
fi
RUN="$S/run"
mkdir -p "$S/data" "$S/data2" "$S/data3" "$S/export" "$S/bin" "$RUN"
chmod 700 "$RUN"
if (( ${#RUN} + 19 > 103 )); then
    echo "keychain-proof: $RUN is too long for a socket path; use a shorter scratch dir" >&2
    exit 2
fi

# The account of a data dir: db-key-<first 12 hex of sha256(canonical
# path)> - crates/kludge-storage/src/key.rs `keychain_account`.
account_of() {
    printf 'db-key-%s' "$(printf '%s' "$(cd "$1" && pwd -P)" | shasum -a 256 | cut -c1-12)"
}
ACCOUNTS=("$(account_of "$S/data")" "$(account_of "$S/data2")" "$(account_of "$S/data3")")

item_exists() {
    security find-generic-password -s "$SERVICE" -a "$1" >/dev/null 2>&1
}

for a in "${ACCOUNTS[@]}"; do
    if [[ "$a" != db-key-* || "$a" == "db-key" ]]; then
        echo "keychain-proof: refusing account '$a'" >&2
        exit 2
    fi
    if item_exists "$a"; then
        echo "keychain-proof: an item for $a exists already - not touching it; use a fresh scratch dir" >&2
        exit 2
    fi
done

cleanup() {
    echo
    info "cleanup: dev.dhishumb.kludge items this script created"
    local a
    for a in "${ACCOUNTS[@]}"; do
        [[ "$a" == db-key-* && "$a" != "db-key" ]] || continue
        if item_exists "$a"; then
            if security delete-generic-password -s "$SERVICE" -a "$a" >/dev/null 2>&1; then
                ok "created and removed: $SERVICE / $a"
            else
                printf '! could not remove %s / %s - remove it in Keychain Access\n' "$SERVICE" "$a" >&2
            fi
        else
            info "not created: $SERVICE / $a"
        fi
        # Both keychains (data-protection first, then login) are searched by
        # find-generic-password's default list; check nothing is left.
        if item_exists "$a"; then
            printf '! still present: %s / %s\n' "$SERVICE" "$a" >&2
        fi
    done
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# 1. The plaintext fixture.
info "1. a fake 6.15-shaped plaintext store at $S/data/kludge.db"
( cd "$REPO_ROOT" && KLUDGE_FIXTURE_DB="$S/data/kludge.db" \
    cargo test -q -p kludge-storage write_plaintext_fixture -- --ignored --nocapture 2>&1 \
    | grep -E 'wrote|panicked' ) || { fail "fixture"; exit 1; }
head -c 16 "$S/data/kludge.db" | xxd

# 2. Sign the release binary (a copy under <scratch>/bin, so the tree's
# binary is not changed).
info "2. sign the release binary with kludge-codesign"
if [[ ! -x "$BIN_SRC" ]]; then
    fail "no $BIN_SRC - cargo build --release -p kludge-core first"
    exit 1
fi
cp "$BIN_SRC" "$S/bin/kludge"
BIN="$S/bin/kludge"
# shellcheck source=scripts/codesign-lib.sh
source "$REPO_ROOT/scripts/codesign-lib.sh"
# Named explicitly: never creates an identity, uses the existing one.
if ! KLUDGE_CODESIGN_CERT=kludge-codesign sign_for_keychain "$BIN"; then
    fail "signing failed (is the kludge-codesign identity in the login keychain?)"
    exit 1
fi
codesign -dv "$BIN" 2>&1 | grep -E '^(Identifier|Authority|Signature)' || true
info "linked libraries (no libcrypto expected):"
otool -L "$BIN" | sed 1d

# 3. CLI openers on the scratch store, the real HOME, the real Keychain.
export XDG_RUNTIME_DIR="$RUN"
unset KLUDGE_TEST_DB_KEY
run_on() { local db="$1"; shift; KLUDGE_DB_PATH="$db" "$BIN" "$@"; }

info "3. first open: migrates (account ${ACCOUNTS[0]})"
run_on "$S/data/kludge.db" db list; echo "exit $?"
info "header after:"
head -c 16 "$S/data/kludge.db" | xxd
info "db rows env/profiles -n 3:"
run_on "$S/data/kludge.db" db rows env/profiles -n 3; echo "exit $?"
info "notes ls -n 3:"
run_on "$S/data/kludge.db" notes ls -n 3; echo "exit $?"
info "ls -la $S/data:"
/bin/ls -la "$S/data"
item_exists "${ACCOUNTS[0]}" && ok "item present: $SERVICE / ${ACCOUNTS[0]}" || fail "no item for ${ACCOUNTS[0]}"

# 4. Export, import into a second data dir, a wrong passphrase.
info "4. db export -> $S/export/move.kludge"
printf '%s\n' "$PASS" | run_on "$S/data/kludge.db" db export "$S/export/move.kludge" --json
echo "exit $?"
head -c 16 "$S/export/move.kludge" | xxd
/bin/ls -la "$S/export"
info "db import into $S/data2 (account ${ACCOUNTS[1]})"
printf '%s\n' "$PASS" | run_on "$S/data2/kludge.db" db import "$S/export/move.kludge" --json
echo "exit $?"
run_on "$S/data/kludge.db" db list | grep -v 'on disk\|^store:' > "$S/src.list"
run_on "$S/data2/kludge.db" db list | grep -v 'on disk\|^store:' > "$S/dst.list"
if diff "$S/src.list" "$S/dst.list"; then
    ok "row counts identical ($(wc -l < "$S/src.list" | tr -d ' ') lines of db list)"
else
    fail "row counts differ"
fi
run_on "$S/data2/kludge.db" db list | grep '^store:'
info "a wrong passphrase into $S/data3 (must be refused, exit 1):"
printf 'not the passphrase at all\n' | run_on "$S/data3/kludge.db" db import "$S/export/move.kludge"
rc=$?
if [[ $rc -eq 1 ]]; then ok "refused (exit 1)"; else fail "wrong passphrase: exit $rc"; fi
if grep -rl "$PASS" "$S/data" "$S/data2" "$S/data3" "$S/export" >/dev/null 2>&1; then
    fail "the passphrase is in a file"
else
    ok "the passphrase is in no file written"
fi

if [[ $FAILED -eq 0 ]]; then ok "keychain proof: all steps passed"; else fail "keychain proof: a step failed"; fi
exit "$FAILED"
