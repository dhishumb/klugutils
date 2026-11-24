#!/usr/bin/env bash
# grant-test.sh: klug's one password per update (docs/plans/klug-one-password.md),
# proved on a scratch keychain with no dialog and nothing of the user's
# touched.
#
#   tools/klug/scripts/grant-test.sh
#
# What it does, in a fresh scratch folder:
#   1. a keychain at <scratch>/Library/Keychains/t.keychain-db (only there
#      do items get partition lists), never added to the search list or
#      made default; three throwaway self-signed identities in it: A signs
#      the readers, B signs a build klug must refuse, C has a key without
#      `codesign:` for the key step;
#   2. a reader (C, below) built three times (v1, v2, v3: one cdhash each)
#      and signed by A with one identifier, plus one signed by B. v1
#      creates a generic item, an internet item (creator KlTs) and a
#      scratch-account item (`db-key-<12 hex>`); v2 and v3 are denied;
#   3. `klug grant --serve` (the test-only parent: this keychain, A's
#      SHA-1, a scratch klug.toml whose tenant `demo` owns those items) runs
#      the installers' hook, `"${KLUG_GRANT:-:}" <path>`:
#        - with a wrong password: nothing changes;
#        - for v2's bytes outside products/demo, and for B's build: both
#          refused, nothing changes;
#        - for v2 in products/demo: granted; v2 reads both items, not the
#          scratch account's; v3 is still denied; v1 still reads;
#   4. for C: the key step leaves `codesign:` on C's key;
#   5. the login keychain is refused as --keychain; the password appears in
#      no output; every reader runs with user interaction off, so a read
#      that needed a dialog fails with a code instead (and `timeout` would
#      catch a hang).
# At the end (always, by trap) the scratch keychain is deleted by path and
# the user's search list and default keychain are checked unchanged.
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "grant-test: macOS only; nothing to test on $(uname -s)"
    exit 0
fi

KLUG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/klug-grant-test.XXXXXX")"
SCRATCH="$(cd "$SCRATCH" && pwd -P)"
KC="$SCRATCH/Library/Keychains/t.keychain-db"
# Quotes, a backslash and spaces: proves the `security -i` quoting.
PW='pw "one" \two'"'"'s three'
SVC="dev.klug.granttest"
SRV="granttest.klug.invalid"
SCRATCH_ACCT="db-key-0123456789ab"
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

mkdir -p "$SCRATCH/Library/Keychains" "$SCRATCH/id" "$SCRATCH/build" "$OUTPUTS" \
    "$SCRATCH/repo/products/demo/target" "$SCRATCH/elsewhere" "$SCRATCH/klughome"
chmod 700 "$SCRATCH/id"

step "klug: building tools/klug (debug)"
env -u CARGO_TARGET_DIR cargo build --quiet --manifest-path "$KLUG_DIR/Cargo.toml"
KLUG="$KLUG_DIR/target/debug/klug"

# ------------------------------------------------------------------ 1. keychain
step "1. a scratch keychain and three throwaway identities"
security create-keychain -p "$PW" "$KC"
security set-keychain-settings "$KC"         # no auto-lock during the test
check "the search list is unchanged by creating it" \
    test "$(security list-keychains -d user)" == "$LIST_BEFORE"

# identity <name> <set-codesign-partition 0|1>: prints the certificate's SHA-1.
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
subjectKeyIdentifier = hash
EOF
    /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 2 -keyout "$d/k.pem" \
        -out "$d/c.pem" -config "$d/cnf" >/dev/null 2>&1
    /usr/bin/openssl pkcs12 -export -inkey "$d/k.pem" -in "$d/c.pem" -out "$d/b.p12" \
        -password pass:scratch -name "$name" >/dev/null 2>&1
    security import "$d/b.p12" -k "$KC" -P scratch -T /usr/bin/codesign >/dev/null
    if [[ "$2" == "1" ]]; then
        # codesign may use it with no dialog (what klug's key step does).
        security set-key-partition-list -S apple-tool:,apple:,codesign: -l "$name" \
            -t private -k "$PW" "$KC" >/dev/null
    fi
    /usr/bin/openssl x509 -noout -fingerprint -sha1 -in "$d/c.pem" | sed 's/.*=//; s/://g'
}
tag="$$"
SHA_A="$(identity "klug-grant-test-a-$tag" 1)"
SHA_B="$(identity "klug-grant-test-b-$tag" 1)"
SHA_C="$(identity "klug-grant-test-c-$tag" 0)"
rm -rf "$SCRATCH/id"/*/k.pem "$SCRATCH/id"/*/b.p12
check "three identities (A $SHA_A)" test -n "$SHA_A" -a -n "$SHA_B" -a -n "$SHA_C"

# ------------------------------------------------------------------- 2. readers
step "2. the reader, built three times and signed"
cat > "$SCRATCH/build/reader.c" <<'EOF'
// The grant test's reader: opens the keychain FILE by path (never the
// search list), with user interaction off for the whole process, so an
// access that would need a dialog fails with a code instead.
//   reader <kc> create-genp <account> | create-inet
//   reader <kc> read-genp <account>   | read-inet
// It never prints a secret. BUILD_TAG makes each build's cdhash differ.
#include <Security/Security.h>
#include <stdio.h>
#include <string.h>
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
#ifndef BUILD_TAG
#define BUILD_TAG "v1"
#endif
static const char *SVC = "dev.klug.granttest", *SRV = "granttest.klug.invalid";

static CFMutableDictionaryRef inet_query(SecKeychainRef kc) {
    CFMutableDictionaryRef q = CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks,
                                                         &kCFTypeDictionaryValueCallBacks);
    CFStringRef srv = CFStringCreateWithCString(NULL, SRV, kCFStringEncodingUTF8);
    const void *k = kc;
    CFArrayRef list = CFArrayCreate(NULL, &k, 1, &kCFTypeArrayCallBacks);
    CFDictionarySetValue(q, kSecClass, kSecClassInternetPassword);
    CFDictionarySetValue(q, kSecAttrServer, srv);
    CFDictionarySetValue(q, kSecAttrAccount, CFSTR("acct"));
    CFDictionarySetValue(q, kSecAttrProtocol, kSecAttrProtocolHTTPS);
    CFDictionarySetValue(q, kSecMatchSearchList, list);
    CFRelease(srv);
    CFRelease(list);
    return q;
}

int main(int argc, char **argv) {
    if (argc < 3) return 2;
    SecKeychainSetUserInteractionAllowed(false);
    SecKeychainRef kc = NULL;
    OSStatus st = SecKeychainOpen(argv[1], &kc);
    if (st) { printf("[%s] open -> %d\n", BUILD_TAG, (int)st); return 1; }
    const char *op = argv[2];
    if (!strcmp(op, "create-genp") && argc > 3) {
        st = SecKeychainAddGenericPassword(kc, (UInt32)strlen(SVC), SVC, (UInt32)strlen(argv[3]),
                                           argv[3], 6, "secret", NULL);
    } else if (!strcmp(op, "read-genp") && argc > 3) {
        UInt32 len = 0; void *data = NULL;
        st = SecKeychainFindGenericPassword(kc, (UInt32)strlen(SVC), SVC, (UInt32)strlen(argv[3]),
                                            argv[3], &len, &data, NULL);
        if (!st) SecKeychainItemFreeContent(NULL, data);
    } else if (!strcmp(op, "create-inet")) {
        CFMutableDictionaryRef q = inet_query(kc);
        SInt32 port = 443, creator = 'KlTs';
        CFNumberRef p = CFNumberCreate(NULL, kCFNumberSInt32Type, &port);
        CFNumberRef c = CFNumberCreate(NULL, kCFNumberSInt32Type, &creator);
        CFDataRef secret = CFDataCreate(NULL, (const UInt8 *)"secret", 6);
        CFDictionaryRemoveValue(q, kSecMatchSearchList);
        CFDictionarySetValue(q, kSecUseKeychain, kc);
        CFDictionarySetValue(q, kSecAttrPort, p);
        CFDictionarySetValue(q, kSecAttrCreator, c);
        CFDictionarySetValue(q, kSecValueData, secret);
        st = SecItemAdd(q, NULL);
        CFRelease(p); CFRelease(c); CFRelease(secret); CFRelease(q);
    } else if (!strcmp(op, "read-inet")) {
        CFMutableDictionaryRef q = inet_query(kc);
        CFDictionarySetValue(q, kSecReturnData, kCFBooleanTrue);
        CFTypeRef data = NULL;
        st = SecItemCopyMatching(q, &data);
        if (data) CFRelease(data);
        CFRelease(q);
    } else {
        return 2;
    }
    printf("[%s] %s -> %d\n", BUILD_TAG, op, (int)st);
    CFRelease(kc);
    return st ? 1 : 0;
}
EOF
security unlock-keychain -p "$PW" "$KC"
for v in v1 v2 v3 vb; do
    clang -Wall -O1 -DBUILD_TAG="\"$v\"" -framework Security -framework CoreFoundation \
        -o "$SCRATCH/build/reader-$v" "$SCRATCH/build/reader.c"
    sha="$SHA_A"; [[ "$v" == "vb" ]] && sha="$SHA_B"
    timeout 60 codesign --force --keychain "$KC" --sign "$sha" --identifier "$SVC" \
        "$SCRATCH/build/reader-$v" 2>/dev/null
done
V1="$SCRATCH/build/reader-v1"
V2="$SCRATCH/repo/products/demo/target/reader-v2"
V3="$SCRATCH/repo/products/demo/target/reader-v3"
VB="$SCRATCH/repo/products/demo/target/reader-vb"
OUTSIDE="$SCRATCH/elsewhere/reader-v2"
cp "$SCRATCH/build/reader-v2" "$V2"
cp "$SCRATCH/build/reader-v2" "$OUTSIDE"
cp "$SCRATCH/build/reader-v3" "$V3"
cp "$SCRATCH/build/reader-vb" "$VB"
cdhash() { codesign -dvvv "$1" 2>&1 | sed -n 's/^CDHash=//p'; }
CD2="$(cdhash "$V2")"
check "v2 and its copy outside have one cdhash; v3's differs" \
    test -n "$CD2" -a "$(cdhash "$OUTSIDE")" == "$CD2" -a "$(cdhash "$V3")" != "$CD2"

# read <reader> <op> [account]: prints the OSStatus.
read_as() {
    local s
    s="$({ timeout 20 "$@" 2>&1 || true; } | sed -n 's/.* -> //p')"
    printf '%s\n' "${s:-no answer (a hang?)}"
}
check "v1 creates the generic item" test "$(read_as "$V1" "$KC" create-genp acct)" == 0
check "v1 creates the scratch account's item" test "$(read_as "$V1" "$KC" create-genp "$SCRATCH_ACCT")" == 0
check "v1 creates the internet item (creator KlTs)" test "$(read_as "$V1" "$KC" create-inet)" == 0
check "v1 reads all three" test "$(read_as "$V1" "$KC" read-genp acct) $(read_as "$V1" "$KC" read-genp "$SCRATCH_ACCT") $(read_as "$V1" "$KC" read-inet)" == "0 0 0"
denied() { local s; s="$(read_as "$@")"; [[ "$s" == "-25293" || "$s" == "-25308" ]]; }
D2="$(read_as "$V2" "$KC" read-genp acct)"
check "v2 is denied the generic item ($D2, no dialog)" denied "$V2" "$KC" read-genp acct
check "v2 is denied the internet item" denied "$V2" "$KC" read-inet
check "v3 is denied" denied "$V3" "$KC" read-genp acct

# ---------------------------------------------------------------- 3. klug grant
step "3. klug grant --serve and the installers' hook"
cat > "$SCRATCH/repo/klug.toml" <<EOF
[klug]
identity = "klug-grant-test-a-$tag"

[tenant.demo]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/.local/bin/klug-grant-test-demo"]
version = ["true"]
install = ["true"]
keychain = [["$SVC", "acct"]]
keychain_services = ["$SVC"]
keychain_internet_creators = ["KlTs"]
EOF
dump() { security dump-keychain -a "$KC" 2>/dev/null | grep -v '"mdat"\|"cdat"'; }
serve() { # serve <password> <sha1> <out> <paths...>
    local pw="$1" sha="$2" out="$3"
    shift 3
    printf '%s\n' "$pw" | KLUG_REPO="$SCRATCH/repo" KLUG_HOME="$SCRATCH/klughome" \
        timeout 120 "$KLUG" grant --serve --keychain "$KC" --identity "$sha" --tenant demo \
        -- /bin/sh -c '"${KLUG_GRANT:-:}" "$@"' hook "$@" > "$OUTPUTS/$out" 2>&1 || true
}

before="$(dump)"
serve "not the password" "$SHA_A" wrong "$V2"
check "a wrong password: klug says so and grants nothing" \
    grep -q "wrong password" "$OUTPUTS/wrong"
check "a wrong password: the installer got no hook (it ran as \`:\`)" \
    bash -c "! grep -q 'granted\\|refused\\|already' '$OUTPUTS/wrong'"
check "a wrong password changes nothing in the keychain" test "$(dump)" == "$before"
check "a wrong password: v2 is still denied" denied "$V2" "$KC" read-genp acct

serve "$PW" "$SHA_A" refused "$OUTSIDE" "$VB"
check "v2's bytes outside products/demo are refused" \
    grep -q "reader-v2: refused: not in products/demo" "$OUTPUTS/refused"
check "a build signed by another identity is refused" \
    grep -q "reader-vb: refused: not signed with klug's identity" "$OUTPUTS/refused"
check "refusals change no item" test "$(dump | grep -c "cdhash:$CD2" || true)" == 0
check "after the refusals v2 is still denied" denied "$V2" "$KC" read-genp acct

serve "$PW" "$SHA_A" granted "$V2"
check "v2 is granted both items" \
    grep -q "granted $SVC acct, $SRV acct" "$OUTPUTS/granted"
check "klug's summary names them" grep -q "keychain: demo: granted" "$OUTPUTS/granted"
check "v2 reads the generic item" test "$(read_as "$V2" "$KC" read-genp acct)" == 0
check "v2 reads the internet item" test "$(read_as "$V2" "$KC" read-inet)" == 0
check "the scratch account was never granted" denied "$V2" "$KC" read-genp "$SCRATCH_ACCT"
check "v3 is still denied" denied "$V3" "$KC" read-genp acct
check "v1 still reads (its partition stays)" test "$(read_as "$V1" "$KC" read-genp acct)" == 0
check "the lists kept apple-tool: and v1's cdhash" \
    test "$(dump | grep -c "cdhash:$(cdhash "$V1")")" -ge 2

serve "$PW" "$SHA_A" again "$V2"
check "a second grant of the same build is a no-op" \
    grep -q "already allowed: $SVC acct, $SRV acct" "$OUTPUTS/again"

# ------------------------------------------------------------------ 4. key step
step "4. codesign's key"
check "C's key has no codesign: yet" \
    test "$(dump | grep -c 'codesign:')" == 2
serve "$PW" "$SHA_C" key "$V2"
check "the key step says so once" grep -q "codesign may now use the" "$OUTPUTS/key"
check "C's key now has codesign: (A's and B's kept theirs)" \
    test "$(dump | grep -c 'apple-tool:, apple:, codesign:')" == 3
serve "$PW" "$SHA_C" key2 "$V2"
check "and is silent the next time" bash -c "! grep -q 'codesign may now use' '$OUTPUTS/key2'"

# ------------------------------------------------------------------- 5. the rest
step "5. the login keychain, the password, the hook"
login="$HOME/Library/Keychains/login.keychain-db"
if out="$(printf 'x\n' | KLUG_REPO="$SCRATCH/repo" KLUG_HOME="$SCRATCH/klughome" \
        "$KLUG" grant --serve --keychain "$login" --identity "$SHA_A" --tenant demo -- true 2>&1)"; then
    bad "--serve took the login keychain"
else
    check "--serve refuses the login keychain" grep -q "never uses the login keychain" <<<"$out"
fi
check "the password is in no output" bash -c "! grep -rqF -- '$(printf '%s' "$PW" | sed "s/'/'\\\\''/g")' '$OUTPUTS'"
check "the hook outside klug is a no-op" bash -c '"${KLUG_GRANT:-:}" /x'
check "klug grant outside a run exits 0" \
    bash -c "env -u KLUG_GRANT_SOCK '$KLUG' grant /x | grep -q 'nothing granted'"

if [[ "$FAIL" != "0" ]]; then
    for f in "$OUTPUTS"/*; do
        printf -- '--- %s\n' "$(basename "$f")"
        cat "$f"
    done
fi
echo
echo "grant-test: $PASS passed, $FAIL failed"
[[ "$FAIL" == "0" ]]
