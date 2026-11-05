#!/usr/bin/env bash
# The real-Keychain scratch proof of the recovery key (7.1, addendum B).
# Run it by hand, with the owner's OK: it creates Keychain items (and
# deletes them again on the way out).
#
#   ./scripts/recovery-proof.sh <scratch dir>
#
# What it does, all under <scratch> except the Keychain items:
#   1. makes a scratch age pair: `age-keygen` when installed, else the
#      test fixture (cargo test ... write_age_pair_fixture -- --ignored);
#      DHISHUMB_RECOVERY_PUB points at its public half, so the real
#      ~/.config/dhishumb/recovery.pub is never read;
#   2. signs a copy of target/release/kludge with kludge-codesign;
#   3. with the REAL HOME (a scratch HOME has no login keychain) and
#      KLUDGE_DB_PATH / XDG_RUNTIME_DIR under <scratch> - so the Keychain
#      accounts are db-key-<hash of the scratch data dir>, never db-key:
#      a fake 6.15-shaped plaintext store is migrated by `db list` (the
#      item created), which also seals db-key.age; `db seal --check`;
#   4. copies kludge.db and db-key.age to a second data dir (no item for
#      it), `db recover` there with the secret on stdin, compares `db list`;
#   5. a wrong secret into a third copy is refused (exit 1), nothing
#      written for it;
#   6. on exit (a trap, every path): lists and deletes every
#      dev.dhishumb.kludge item this script created - accounts starting
#      `db-key-` only. The account `db-key` (the real store's) is never
#      read, written or deleted.
#
# Keychain access is metadata only (`find-generic-password` without -w /
# -g) except the deletes of the script's own items. The age secret goes
# to kludge on stdin only, never argv, and is removed with the scratch
# files. ASCII output.

set -uo pipefail

if [[ $# -ne 1 ]]; then
    echo "usage: $0 <scratch dir>" >&2
    exit 2
fi
if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "recovery-proof: macOS only" >&2
    exit 2
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SERVICE="dev.dhishumb.kludge"
BIN_SRC="$REPO_ROOT/target/release/kludge"

info() { printf '> %s\n' "$*"; }
ok()   { printf '+ %s\n' "$*"; }
fail() { printf '! %s\n' "$*" >&2; FAILED=1; }
FAILED=0

mkdir -p "$1"
S="$(cd "$1" && pwd -P)"
case "$S" in
    "$HOME/.kludge"|"$HOME/.kludge/"*|"$HOME/.config/dhishumb"|"$HOME/.config/dhishumb/"*)
        echo "recovery-proof: the scratch dir must not be in ~/.kludge or ~/.config/dhishumb" >&2
        exit 2 ;;
esac
for d in data data2 data3 age; do
    if [[ -e "$S/$d" ]]; then
        echo "recovery-proof: $S already holds $d/ - use an empty dir" >&2
        exit 2
    fi
done
RUN="$S/run"
mkdir -p "$S/data" "$S/data2" "$S/data3" "$S/age" "$S/bin" "$RUN"
chmod 700 "$RUN" "$S/age"
if (( ${#RUN} + 19 > 103 )); then
    echo "recovery-proof: $RUN is too long for a socket path; use a shorter scratch dir" >&2
    exit 2
fi

# crates/kludge-storage/src/key.rs `keychain_account`.
account_of() {
    printf 'db-key-%s' "$(printf '%s' "$(cd "$1" && pwd -P)" | shasum -a 256 | cut -c1-12)"
}
ACCOUNTS=("$(account_of "$S/data")" "$(account_of "$S/data2")" "$(account_of "$S/data3")")

item_exists() {
    security find-generic-password -s "$SERVICE" -a "$1" >/dev/null 2>&1
}

for a in "${ACCOUNTS[@]}"; do
    if [[ "$a" != db-key-* || "$a" == "db-key" ]]; then
        echo "recovery-proof: refusing account '$a'" >&2
        exit 2
    fi
    if item_exists "$a"; then
        echo "recovery-proof: an item for $a exists already - not touching it; use a fresh scratch dir" >&2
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
        if item_exists "$a"; then
            printf '! still present: %s / %s\n' "$SERVICE" "$a" >&2
        fi
    done
    rm -f "$S/age/recovery.key" "$S/age/other.key"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# 1. The scratch age pair (and a second one, for the wrong secret).
info "1. a scratch age pair in $S/age"
make_pair() {
    local name="$1"
    if command -v age-keygen >/dev/null 2>&1; then
        ( umask 077 && age-keygen -o "$S/age/$name.key" >/dev/null 2>&1 ) || return 1
        age-keygen -y "$S/age/$name.key" > "$S/age/$name.pub" || return 1
    else
        local tmp="$S/age/fixture-$name"
        mkdir -p "$tmp"
        ( cd "$REPO_ROOT" && KLUDGE_AGE_FIXTURE_DIR="$tmp" \
            cargo test -q -p kludge-storage write_age_pair_fixture -- --ignored --nocapture 2>&1 \
            | grep -E 'wrote|panicked' ) || return 1
        mv "$tmp/recovery.key" "$S/age/$name.key" && mv "$tmp/recovery.pub" "$S/age/$name.pub"
        rmdir "$tmp"
    fi
    chmod 600 "$S/age/$name.key" "$S/age/$name.pub"
}
make_pair recovery || { fail "could not make the age pair"; exit 1; }
make_pair other || { fail "could not make the second age pair"; exit 1; }
ok "recipient: $(cat "$S/age/recovery.pub")"
export DHISHUMB_RECOVERY_PUB="$S/age/recovery.pub"

info "   a fake 6.15-shaped plaintext store at $S/data/kludge.db"
( cd "$REPO_ROOT" && KLUDGE_FIXTURE_DB="$S/data/kludge.db" \
    cargo test -q -p kludge-storage write_plaintext_fixture -- --ignored --nocapture 2>&1 \
    | grep -E 'wrote|panicked' ) || { fail "fixture"; exit 1; }

# 2. Sign the release binary (a copy, so the tree's binary is not changed).
info "2. sign a copy of the release binary with kludge-codesign"
if [[ ! -x "$BIN_SRC" ]]; then
    fail "no $BIN_SRC - cargo build --release -p kludge-core first"
    exit 1
fi
cp "$BIN_SRC" "$S/bin/kludge"
BIN="$S/bin/kludge"
# shellcheck source=scripts/codesign-lib.sh
source "$REPO_ROOT/scripts/codesign-lib.sh"
if ! KLUDGE_CODESIGN_CERT=kludge-codesign sign_for_keychain "$BIN"; then
    fail "signing failed (is the kludge-codesign identity in the login keychain?)"
    exit 1
fi

export XDG_RUNTIME_DIR="$RUN"
unset KLUDGE_TEST_DB_KEY
run_on() { local db="$1"; shift; KLUDGE_DB_PATH="$db" "$BIN" "$@"; }

# 3. Migrate (creates the item), seal.
info "3. first open: migrates and seals (account ${ACCOUNTS[0]})"
run_on "$S/data/kludge.db" db list; echo "exit $?"
item_exists "${ACCOUNTS[0]}" && ok "item present: $SERVICE / ${ACCOUNTS[0]}" || fail "no item for ${ACCOUNTS[0]}"
run_on "$S/data/kludge.db" db seal --check --json; echo "exit $?"
if [[ -f "$S/data/db-key.age" && -f "$S/data/db-key.age.recipient" ]]; then
    ok "sealed: $(/bin/ls -l "$S/data/db-key.age" | cut -c1-10) db-key.age, sidecar $(cat "$S/data/db-key.age.recipient")"
else
    fail "no db-key.age after the first open"
fi
head -c 22 "$S/data/db-key.age"; echo

# 4. A second data dir: the store and the blob only, no item; recover.
info "4. copy kludge.db + db-key.age to $S/data2 and recover there (account ${ACCOUNTS[1]})"
cp "$S/data/kludge.db" "$S/data/db-key.age" "$S/data2/"
info "   before recover (must refuse: no item for this data dir):"
run_on "$S/data2/kludge.db" db list >/dev/null; echo "exit $?"
run_on "$S/data2/kludge.db" db recover --json < "$S/age/recovery.key"
rc=$?
echo "exit $rc"
[[ $rc -eq 0 ]] && ok "recovered" || fail "db recover: exit $rc"
item_exists "${ACCOUNTS[1]}" && ok "item present: $SERVICE / ${ACCOUNTS[1]}" || fail "no item for ${ACCOUNTS[1]}"
run_on "$S/data/kludge.db" db list | grep -v 'on disk\|^store:\|^recovery:' > "$S/src.list"
run_on "$S/data2/kludge.db" db list | grep -v 'on disk\|^store:\|^recovery:' > "$S/dst.list"
if diff "$S/src.list" "$S/dst.list"; then
    ok "rows identical ($(wc -l < "$S/src.list" | tr -d ' ') lines of db list)"
else
    fail "rows differ"
fi
info "   again (nothing to do):"
run_on "$S/data2/kludge.db" db recover < "$S/age/recovery.key"; echo "exit $?"

# 5. A wrong secret.
info "5. a wrong secret into $S/data3 (must be refused, exit 1)"
cp "$S/data/kludge.db" "$S/data/db-key.age" "$S/data3/"
before="$(shasum -a 256 "$S/data3/kludge.db" | cut -c1-64)"
run_on "$S/data3/kludge.db" db recover < "$S/age/other.key"
rc=$?
if [[ $rc -eq 1 ]]; then ok "refused (exit 1)"; else fail "wrong secret: exit $rc"; fi
item_exists "${ACCOUNTS[2]}" && fail "an item was written for ${ACCOUNTS[2]}" || ok "no item written for ${ACCOUNTS[2]}"
[[ "$(shasum -a 256 "$S/data3/kludge.db" | cut -c1-64)" == "$before" ]] && ok "the store is untouched" || fail "the store changed"
secret="$(grep -m1 AGE-SECRET-KEY "$S/age/recovery.key")"
if grep -rlF "$secret" "$S/data" "$S/data2" "$S/data3" >/dev/null 2>&1; then
    fail "the age secret is in a file kludge wrote"
else
    ok "the age secret is in no file kludge wrote"
fi
unset secret

if [[ $FAILED -eq 0 ]]; then ok "recovery proof: all steps passed"; else fail "recovery proof: a step failed"; fi
exit "$FAILED"
