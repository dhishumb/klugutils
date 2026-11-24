#!/usr/bin/env bash
# cleanup-test.sh: `klug cleanup`'s Keychain deletes (docs/plans/klug-cleanup.md),
# proved on a scratch keychain with no dialog and nothing of the user's
# touched.
#
#   tools/klug/scripts/cleanup-test.sh
#
# What it does, in a fresh scratch folder (HOME, KLUG_HOME and the repo are
# all in it):
#   1. a keychain at <scratch>/Library/Keychains/t.keychain-db, never added
#      to the search list or made default, with three throwaway identities
#      (the klugutils-style one the scratch klug.toml names, and two old
#      ones it lists in old_identities) plus one it doesn't name, and
#      generic passwords: real-pattern ones (`db-key`, a Secret `17`),
#      scratch-pattern ones (`<base>-<12 hex>`) of the products' services,
#      and a scratch-pattern one of a service no product owns;
#   2. `klug cleanup --dry-run --keychain <it>` lists the two old identities
#      and the three scratch items, and changes nothing;
#   3. `klug cleanup --keychain <it>`, Enter: nothing changes; `y`: the old
#      identities and the scratch items are gone, and the klugutils-style
#      identity, the identity klug.toml doesn't name, the real-pattern
#      items and the other service's item are all still there;
#   4. `--refuse-once` (each delete is refused the first time, as macOS does
#      when it wants a dialog): klug asks the keychain's password, checks it
#      with a write (a wrong one is asked again), and deletes them on the
#      retry; an empty line leaves them, named, and exits 1;
#   5. the login keychain is refused as --keychain, and the password appears
#      in no output. klug's Keychain calls all run with dialogs off.
# At the end (always, by trap) the scratch keychain is deleted by path and
# the user's search list and default keychain are checked unchanged.
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "cleanup-test: macOS only; nothing to test on $(uname -s)"
    exit 0
fi

KLUG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/klug-cleanup-test.XXXXXX")"
SCRATCH="$(cd "$SCRATCH" && pwd -P)"
KC="$SCRATCH/Library/Keychains/t.keychain-db"
PW='pw "one" \two'"'"'s three'
SVC="dev.klug.cleanuptest"
SVC2="dev.klug.cleanuptest2"
OTHER="dev.klug.cleanupother"
LIST_BEFORE="$(security list-keychains -d user)"
DEFAULT_BEFORE="$(security default-keychain -d user)"
OUTPUTS="$SCRATCH/outputs"
PASS=0
FAIL=0

ok()   { PASS=$((PASS + 1)); printf '  ok   %s\n' "$*"; }
bad()  { FAIL=$((FAIL + 1)); printf '  FAIL %s\n' "$*"; }
step() { printf '%s\n' "$*"; }
check() { local what="$1"; shift; if "$@"; then ok "$what"; else bad "$what"; fi; }

cleanup() {
    local code=$?
    if [[ -f "$KC" ]]; then
        security delete-keychain "$KC" 2>/dev/null || rm -f "$KC"
    fi
    [[ -f "$KC" ]] && echo "  FAIL the scratch keychain is still at $KC" && code=1
    if [[ "$(security list-keychains -d user)" != "$LIST_BEFORE" ]]; then
        echo "  FAIL the keychain search list changed"
        code=1
    fi
    if [[ "$(security default-keychain -d user)" != "$DEFAULT_BEFORE" ]]; then
        echo "  FAIL the default keychain changed"
        code=1
    fi
    rm -rf "$SCRATCH"
    exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "$SCRATCH/Library/Keychains" "$SCRATCH/id" "$OUTPUTS" "$SCRATCH/repo" \
    "$SCRATCH/home" "$SCRATCH/klughome"
chmod 700 "$SCRATCH/id"

step "klug: building tools/klug (debug)"
env -u CARGO_TARGET_DIR cargo build --quiet --manifest-path "$KLUG_DIR/Cargo.toml"
KLUG="$KLUG_DIR/target/debug/klug"

# ------------------------------------------------------------------ 1. keychain
step "1. a scratch keychain, four identities, six items"
security create-keychain -p "$PW" "$KC"
security set-keychain-settings "$KC"         # no auto-lock during the test
check "the search list is unchanged by creating it" \
    test "$(security list-keychains -d user)" == "$LIST_BEFORE"

tag="$$"
NEW="klug-cleanup-test-new-$tag"
OLD1="klug-cleanup-test-old1-$tag"
OLD2="klug-cleanup-test-old2-$tag"
STRAY="klug-cleanup-test-stray-$tag"

# identity <name>: a throwaway self-signed code-signing identity in $KC,
# its key's partition list set as klug's key step leaves it.
identity() {
    local name="$1" d="$SCRATCH/id/$1"
    mkdir -p "$d"
    cat > "$d/cnf" <<EOF
[req]
distinguished_name = dn
prompt = no
x509_extensions = v3
[dn]
CN = $name
[v3]
basicConstraints = CA:FALSE
keyUsage = digitalSignature
extendedKeyUsage = codeSigning
EOF
    /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 2 -keyout "$d/k.pem" \
        -out "$d/c.pem" -config "$d/cnf" >/dev/null 2>&1
    /usr/bin/openssl pkcs12 -export -inkey "$d/k.pem" -in "$d/c.pem" -out "$d/b.p12" \
        -password pass:scratch -name "$name" >/dev/null 2>&1
    security import "$d/b.p12" -k "$KC" -P scratch -T /usr/bin/codesign >/dev/null
    security set-key-partition-list -S apple-tool:,apple:,codesign: -l "$name" \
        -t private -k "$PW" "$KC" >/dev/null
    rm -f "$d/k.pem" "$d/b.p12"
}
identities() { security find-identity -p codesigning "$KC" | grep -o '"klug-cleanup-test-[^"]*"' | tr -d '"' | sort | tr '\n' ' '; }
item() { security add-generic-password -s "$1" -a "$2" -w scratch-secret "$KC"; }
items() { security dump-keychain "$KC" 2>/dev/null | awk -F'"' '/"svce"<blob>=/ {s=$4} /"acct"<blob>=/ {a=$4} /^keychain:/ {if (s != "") print s, a; s=""; a=""} END {if (s != "") print s, a}' | grep cleanup | sort | tr '\n' ';'; }
scratch_items() {
    item "$SVC" "db-key-0123456789ab"
    item "$SVC" "cookies-aaaaaaaaaaaa"
    item "$SVC2" "17-bbbbbbbbbbbb"
}
for n in "$NEW" "$OLD1" "$OLD2" "$STRAY"; do identity "$n"; done
item "$SVC" "db-key"
item "$SVC2" "17"
item "$OTHER" "db-key-0123456789ab"
scratch_items
ALL_IDS="$(identities)"
ALL_ITEMS="$(items)"
check "four identities" test "$(wc -w <<<"$ALL_IDS" | tr -d ' ')" == 4
check "six items" test "$(tr ';' '\n' <<<"$ALL_ITEMS" | grep -c .)" == 6

cat > "$SCRATCH/repo/klug.toml" <<EOF
[klug]
identity = "$NEW"
old_identities = ["$OLD1", "$OLD2", "klug-cleanup-test-absent-$tag"]
app_dirs = ["~/Applications"]

[tenant.demo]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/.local/bin/klug-cleanup-test-demo"]
version = ["true"]
install = ["true"]
keychain = [["$SVC", "db-key"]]
keychain_services = ["$SVC2"]
EOF
mkdir -p "$SCRATCH/repo/products"

# klug_cleanup <out> [args...] (answers on stdin): prints klug's exit code.
klug_cleanup() {
    local out="$1" code=0
    shift
    HOME="$SCRATCH/home" KLUG_REPO="$SCRATCH/repo" KLUG_HOME="$SCRATCH/klughome" \
        timeout 120 "$KLUG" cleanup --keychain "$KC" "$@" > "$OUTPUTS/$out" 2>&1 || code=$?
    echo "$code"
}

# ------------------------------------------------------------------ 2. dry run
step "2. --dry-run"
check "exit 0" test "$(klug_cleanup dry --dry-run </dev/null)" == 0
for want in "remove  $OLD1" "remove  $OLD2" "remove  $SVC cookies-aaaaaaaaaaaa" \
    "remove  $SVC db-key-0123456789ab" "remove  $SVC2 17-bbbbbbbbbbbb" \
    "to remove: 2 certificates, 3 Keychain items" "nothing was removed"; do
    check "lists: $want" grep -qF -- "$want" "$OUTPUTS/dry"
done
check "never lists $NEW, $STRAY, db-key, 17 or $OTHER" \
    bash -c "! grep -E '$NEW|$STRAY|$SVC db-key\$|$SVC2 17\$|$OTHER' '$OUTPUTS/dry'"
check "the identities are unchanged" test "$(identities)" == "$ALL_IDS"
check "the items are unchanged" test "$(items)" == "$ALL_ITEMS"

# ---------------------------------------------------------------- 3. the real one
step "3. cleanup, Enter, then y"
check "Enter: exit 0" test "$(printf '\n' | klug_cleanup enter)" == 0
check "  it asked once" test "$(grep -c 'Remove these? \[y/N\]' "$OUTPUTS/enter")" == 1
check "  and removed nothing" test "$(identities) $(items)" == "$ALL_IDS $ALL_ITEMS"
check "y: exit 0" test "$(printf 'y\n' | klug_cleanup yes)" == 0
check "  it says it removed 5 of 5" grep -q "klug cleanup: removed 5 of 5" "$OUTPUTS/yes"
check "  the old identities are gone; the klugutils-style one and the stray stay" \
    test "$(identities)" == "$(printf '%s\n' "$NEW" "$STRAY" | sort | tr '\n' ' ')"
check "  the scratch items are gone; db-key, 17 and the other service's stay" \
    test "$(items)" == "$(printf '%s\n' "$OTHER db-key-0123456789ab" "$SVC db-key" "$SVC2 17" | sort | tr '\n' ';')"
check "  no password was asked" bash -c "! grep -q 'Login keychain password' '$OUTPUTS/yes'"
check "again: nothing to remove" test "$(klug_cleanup again </dev/null)" == 0
check "  says so" grep -q "nothing to remove" "$OUTPUTS/again"

# ---------------------------------------------------------- 4. refused, password
step "4. --refuse-once: refused, then the password, then the retry"
identity "$OLD1"
scratch_items
before_ids="$(identities)"
before_items="$(items)"
check "an empty line at the password: exit 1" \
    test "$(printf 'y\n\n' | klug_cleanup skip --refuse-once)" == 1
check "  it asked the password once" \
    test "$(grep -o 'Login keychain password (usually your Mac login password' "$OUTPUTS/skip" | wc -l | tr -d ' ')" == 1
check "  it names what it left" grep -q "left alone: $OLD1" "$OUTPUTS/skip"
check "  and every item" test "$(grep -c "left alone: $SVC" "$OUTPUTS/skip")" == 3
check "  and says why" grep -q "keychain: skipped; what macOS refused is left alone" "$OUTPUTS/skip"
check "  nothing changed" test "$(identities) $(items)" == "$before_ids $before_items"
check "wrong, then right: exit 0" \
    test "$(printf 'y\nnot the password\n%s\n' "$PW" | klug_cleanup retry --refuse-once)" == 0
check "  refused 4 deletes first" grep -q "macOS refused 4 deletes without asking" "$OUTPUTS/retry"
check "  the wrong password is asked again" \
    grep -q "the Keychain did not accept that password (2 more tries)" "$OUTPUTS/retry"
check "  the right one is checked by a write to $NEW's key" \
    grep -q "password checked (the Keychain accepted it for $NEW's key)" "$OUTPUTS/retry"
check "  removed 4 of 4" grep -q "klug cleanup: removed 4 of 4" "$OUTPUTS/retry"
check "  the old identity is gone, the others stay" \
    test "$(identities)" == "$(printf '%s\n' "$NEW" "$STRAY" | sort | tr '\n' ';' | tr ';' ' ')"
check "  the scratch items are gone, the rest stay" \
    test "$(items)" == "$(printf '%s\n' "$OTHER db-key-0123456789ab" "$SVC db-key" "$SVC2 17" | sort | tr '\n' ';')"

# ------------------------------------------------------------------- 5. the rest
step "5. the login keychain, the password"
login="$HOME/Library/Keychains/login.keychain-db"
if out="$(HOME="$SCRATCH/home" KLUG_REPO="$SCRATCH/repo" KLUG_HOME="$SCRATCH/klughome" \
        "$KLUG" cleanup --dry-run --keychain "$login" </dev/null 2>&1)"; then
    bad "--keychain took the login keychain"
else
    check "--keychain refuses the login keychain" grep -q "never uses the login keychain" <<<"$out"
fi
check "the password is in no output" \
    bash -c "! grep -rqF -- '$(printf '%s' "$PW" | sed "s/'/'\\\\''/g")' '$OUTPUTS'"

if [[ "$FAIL" != "0" ]]; then
    for f in "$OUTPUTS"/*; do
        printf -- '--- %s\n' "$(basename "$f")"
        cat "$f"
    done
fi
echo
echo "cleanup-test: $PASS passed, $FAIL failed"
[[ "$FAIL" == "0" ]]
