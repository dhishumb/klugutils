#!/usr/bin/env bash
# The path the user's Mac takes to Yoink 2.0.x, in a scratch HOME: Yoink
# 1.2.0 in ~/.cargo/bin (cargo install's records too) with its vault in
# $KLUG_HOME/data/yoink/vault.yoink (the migrated layout) and klug's
# registry recording that install; then `./klug update` from this checkout,
# driven through a terminal (expect) as a person would, the master password
# typed at the two prompts that reach it through klug (2.0.1: the second
# confirms it).
#
# Checks: klug sees 1.2.0 and plans this checkout's version ($VERSION, from
# Cargo.toml; klug.toml's pin must match); exactly two password prompts,
# the master password's and its confirmation;
# vault.db + vault.key, vault.yoink.pre-2.0.0 (byte for byte) and .bak kept;
# every entry and setting equal (an independent checker built against
# yoink-core reads vault.yoink.pre-2.0.0 with the master password and
# vault.db with the key, and compares); ~/.local/bin/yoink is $VERSION and
# ~/.cargo/bin/yoink (and cargo's record of it) gone; klug status, history
# and verify afterwards; a second `klug update` leaves yoink alone.
#
# Debug Yoink on a scratch test keystore (YOINK_BIN, YOINK_TEST_KEYSTORE):
# never the login keychain. KLUG_SCRATCH=1, KEEP_BUILD=1, XDG_RUNTIME_DIR
# and PLY_STATE_DIR in the scratch dir. Needs expect(1) and sqlite3(1).
#
# Usage: products/yoink/scripts/klug-update-test.sh   (KEEP=1 keeps the scratch dir)
set -uo pipefail

YOINK="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
WT="$(git -C "$YOINK" rev-parse --show-toplevel)"
MASTER="klug-update-master-1"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$YOINK/Cargo.toml" | head -1)"
[[ -n "$VERSION" ]] || { echo "no version in $YOINK/Cargo.toml" >&2; exit 1; }
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
REAL_CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
REAL_RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"

pass=0 fail=0
ok()   { printf '  ok   %s\n' "$*"; pass=$((pass + 1)); }
bad()  { printf '  FAIL %s\n' "$*"; fail=$((fail + 1)); }
die()  { printf '  FAIL %s\n' "$*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }
show() { sed 's/^/       | /'; }
command -v expect >/dev/null || die "expect(1) not found"
command -v sqlite3 >/dev/null || die "sqlite3(1) not found"

S="$(mktemp -d /tmp/yoink-klug-update.XXXXXX)"
S="$(cd -P "$S" && pwd)"
cleanup() {
    if [[ "${KEEP:-0}" == "1" ]]; then echo "kept $S"; else rm -rf "$S"; fi
}
trap cleanup EXIT

step "build: Yoink $VERSION (debug), klug (release), Yoink 1.2.0 (debug, from the tag)"
(cd "$YOINK" && cargo build -q --locked -p yoink-desktop) || die "yoink $VERSION build"
NEW="$YOINK/target/debug/yoink"
[[ "$("$NEW" --version)" == "yoink $VERSION" ]] || die "not $VERSION: $("$NEW" --version)"
env -u CARGO_TARGET_DIR cargo build -q --release --locked --manifest-path "$WT/tools/klug/Cargo.toml" || die "klug build"
mkdir -p "$S/v120"
git -C "$WT" archive yoink-v1.2.0 products/yoink shared/klug-paths | tar -x -C "$S/v120"
(cd "$S/v120/products/yoink" && CARGO_TARGET_DIR="$S/v120/target" cargo build -q --locked -p yoink-desktop) || die "1.2.0 build"
OLD="$S/v120/target/debug/yoink"
[[ "$("$OLD" --version)" == "yoink 1.2.0" ]] || die "not 1.2.0"
ok "yoink $VERSION, klug, and yoink 1.2.0 built"

# The checker: the 1.x file read with the master password (the 1.x reader,
# unchanged since 1.2.0) against vault.db read with the key; every entry
# and the settings must be equal.
mkdir -p "$S/check/src"
cat > "$S/check/Cargo.toml" <<EOF
[package]
name = "yoink-update-check"
version = "0.0.0"
edition = "2024"
publish = false
[dependencies]
yoink-core = { path = "$YOINK/crates/yoink-core", features = ["store"] }
[workspace]
EOF
cat > "$S/check/src/main.rs" <<'EOF'
use yoink_core::{key::Key, store::Store, vault, MemoryStorage};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (legacy, password, db, key_hex) = (&a[1], &a[2], &a[3], &a[4]);
    let old = vault::load(&MemoryStorage::with_bytes(std::fs::read(legacy).unwrap()), password.as_bytes())
        .expect("the master password opens the 1.x vault");
    let new = Store::open(std::path::Path::new(db), &Key::from_hex(key_hex).unwrap())
        .expect("the key opens vault.db")
        .load_vault()
        .unwrap();
    assert_eq!(old.entries.len(), new.entries.len(), "entry count");
    for e in &old.entries {
        let n = new.entries.iter().find(|n| n.id == e.id).expect("every 1.x entry is in vault.db");
        assert_eq!(e, n, "entry {} differs", e.title);
        println!("equal: {} ({}; tags {:?}; card {}; password {} chars)", e.title, e.category.label(), e.tags, e.card.is_some(), e.password.len());
    }
    assert_eq!(old.settings, new.settings, "settings");
    println!("equal: settings (idle {}s, clipboard {}s)", old.settings.idle_lock_secs, old.settings.clipboard_clear_secs);
    println!("ALL EQUAL: {} entries", old.entries.len());
}
EOF
(cd "$S/check" && CARGO_TARGET_DIR="$S/check/target" cargo build -q) || die "checker build"
CHECK="$S/check/target/debug/yoink-update-check"
ok "the checker built"

step "a scratch HOME: Yoink 1.2.0 as the user's Mac has it"
for v in $(compgen -e); do
    case "$v" in
        PLY|PLY_*|KLUDGE_*|PLUCK_*|ISSEI_*|TATAMI_*|YOINK_*|ERMINE_*|KLUG_*|DHISHUMB_*|XDG_*|ZDOTDIR|\
        PREFIX|BIN_DIR|APP_DIR|SIGN_IDENTITY|SKIP_BUILD|KEEP_BUILD|CARGO_TARGET_DIR|CARGO_INSTALL_ROOT|UV_PROJECT_ENVIRONMENT)
            unset "$v" ;;
    esac
done
H="$S/h"
mkdir -p "$H/.cargo/bin" "$S/keystore" "$S/tmp" "$S/run" "$S/ply" "$S/tools" "$H/Applications"
for t in cargo rustc rustup rustdoc; do
    [[ -x "$REAL_CARGO_HOME/bin/$t" ]] && ln -s "$REAL_CARGO_HOME/bin/$t" "$S/tools/$t"
done
export HOME="$H" KLUG_HOME="$H/.klugutils" KLUG_SCRATCH=1 KEEP_BUILD=1 APP_DIR="$H/Applications"
export CARGO_HOME="$REAL_CARGO_HOME" RUSTUP_HOME="$REAL_RUSTUP_HOME" TMPDIR="$S/tmp/"
export XDG_RUNTIME_DIR="$S/run" PLY_STATE_DIR="$S/ply"
export YOINK_BIN="$NEW" YOINK_TEST_KEYSTORE="$S/keystore" DHISHUMB_RECOVERY_PUB="$S/no-recovery.pub"
export PATH="$H/.local/bin:$H/.cargo/bin:$S/tools:/usr/bin:/bin:/usr/sbin:/sbin"
case "$HOME" in "$S"/*) ;; *) die "HOME is not scratch" ;; esac
D="$KLUG_HOME/data/yoink"
mkdir -p "$D"

# 1.2.0 as `cargo install` left it.
cp "$OLD" "$H/.cargo/bin/yoink"
printf '[v1]\n"yoink-desktop 1.2.0 (path+file:///old)" = ["yoink"]\n' > "$H/.cargo/.crates.toml"
printf '{"installs":{"yoink-desktop 1.2.0 (path+file:///old)":{"version_req":null,"bins":["yoink"],"features":[],"all_features":false,"no_default_features":false,"profile":"release","target":"aarch64-apple-darwin","rustc":"rustc"}}}\n' > "$H/.cargo/.crates2.json"

cat > "$S/pw.exp" <<'EXP'
set timeout 900
log_user 0
set out ""
set asked 0
spawn {*}$argv
expect {
    -re {[^\r\n]*\r?\n} { append out $expect_out(0,string); exp_continue }
    -re {[^\r\n]*[Pp]assword[^:\r\n]*: $} { incr asked; append out "<<PROMPT: $expect_out(0,string)>>\n"; send "$env(TEST_PW)\r"; exp_continue }
    eof { append out $expect_out(buffer) }
}
puts -nonewline $out
puts "password prompts answered: $asked"
catch wait result
exit [lindex $result 3]
EXP
cat > "$S/card.exp" <<'EXP'
set timeout 120
log_user 0
spawn {*}$argv
expect -re {[Pp]assword: $} { send "$env(TEST_PW)\r" }
expect "Title: " { send "amex\r" }
expect "Cardholder: " { send "Pat Example\r" }
expect "Number: " { send "3782 822463 10005\r" }
expect "Expiry (MM/YY): " { send "12/29\r" }
expect "CVV: " { send "1234\r" }
expect eof
catch wait result
exit [lindex $result 3]
EXP
with_pw() { TEST_PW="$MASTER" expect "$S/pw.exp" "$@"; }

printf 'name,url,username,password,note\ngithub,https://github.com,pat,s3cret-test,\nbank,https://bank.example,pat@example.com,"p,w""x","two\nlines"\n' > "$S/logins.csv"
with_pw yoink init > "$S/init.out" 2>&1 || die "1.2.0 init: $(cat "$S/init.out")"
with_pw yoink import "$S/logins.csv" --tag work > "$S/import.out" 2>&1 || die "1.2.0 import: $(cat "$S/import.out")"
TEST_PW="$MASTER" expect "$S/card.exp" yoink add --category card > /dev/null 2>&1 || die "1.2.0 add card"
rm -f "$S/logins.csv"
[[ "$(command -v yoink)" == "$H/.cargo/bin/yoink" && "$(yoink --version)" == "yoink 1.2.0" ]] && ok "yoink is 1.2.0 in ~/.cargo/bin" || die "1.2.0 not on PATH"
[[ -f "$D/vault.yoink" && -f "$D/vault.yoink.bak" && ! -e "$H/.yoink" ]] && ok "1.2.0's vault is in \$KLUG_HOME/data/yoink (vault.yoink, .bak), no ~/.yoink" || die "vault layout"
listed="$(with_pw yoink ls)"
grep -q github <<<"$listed" && grep -q bank <<<"$listed" && grep -q amex <<<"$listed" && ok "1.2.0 lists github, bank, amex" || die "1.2.0 ls: $listed"
before_pw="$(with_pw yoink get github --show | grep -v 'password prompts' | tr -d '\r' | tail -1)"
cp -p "$D/vault.yoink" "$S/vault.yoink.orig"

KLUG="$WT/klug"
# klug's registry as a klug-installed 1.2.0 leaves it (`record_ok`).
"$KLUG" select yoink > /dev/null || die "klug select"
sqlite3 "$KLUG_HOME/registry.db" "UPDATE tenants SET selected = NULL, state = 'ok', installed_version = '1.2.0',
    installed_tree = '$(git -C "$WT" rev-parse yoink-v1.2.0:products/yoink)',
    installed_commit = '$(git -C "$WT" rev-parse 'yoink-v1.2.0^{commit}')',
    binaries_json = '[\"~/.cargo/bin/yoink\"]',
    binaries_sha256_json = '{\"~/.cargo/bin/yoink\":\"$(shasum -a 256 < "$H/.cargo/bin/yoink" | cut -d' ' -f1)\"}',
    installed_at = strftime('%s','now') WHERE name = 'yoink';" || die "registry row"
ok "klug's registry records yoink 1.2.0 at ~/.cargo/bin/yoink"
"$KLUG" snapshot before-update > "$S/snapshot.out" 2>&1 || { show < "$S/snapshot.out"; die "klug snapshot"; }
ok "klug snapshot before-update"

step "klug before the update"
"$KLUG" status > "$S/status-before.out" 2>&1
show < "$S/status-before.out"
grep -E '^ *yoink' "$S/status-before.out" | grep -q '1\.2\.0' && ok "klug status: yoink installed 1.2.0" || bad "klug status does not show yoink 1.2.0"
"$KLUG" update --dry-run > "$S/dry.out" 2>&1
show < "$S/dry.out"
grep -q 'yoink' "$S/dry.out" && grep -q '1\.2\.0' "$S/dry.out" && grep -qF "$VERSION" "$S/dry.out" && ok "klug update --dry-run plans yoink 1.2.0 -> $VERSION" || bad "the dry run does not plan yoink 1.2.0 -> $VERSION"

step "./klug update, at a terminal (expect), the master password typed at its two prompts"
t0=$(date +%s)
(cd "$WT" && with_pw ./klug update) > "$S/update.out" 2>&1
rc=$?
show < "$S/update.out"
echo "       ($(($(date +%s) - t0))s)"
[[ "$rc" == 0 ]] && ok "klug update: exit 0" || bad "klug update: exit $rc"
grep -qF "==> [1/1] yoink 1.2.0 -> $VERSION" "$S/update.out" && ok "klug ran yoink 1.2.0 -> $VERSION" || bad "no '==> [1/1] yoink 1.2.0 -> $VERSION' line"
grep -q 'password prompts answered: 2$' "$S/update.out" && ok "exactly two password prompts reached the terminal through klug" || bad "not exactly two password prompts"
prompts="$(sed -n 's/^.*<<PROMPT: \(.*\)>>.*$/\1/p' "$S/update.out" | tr -d '\r')"
[[ "$prompts" == $'Master password (Yoink 1.x): \nConfirm the master password: ' ]] \
    && ok "they were the migration's: 'Master password (Yoink 1.x):', then 'Confirm the master password:'" \
    || { printf '%s\n' "$prompts" | show; bad "the prompts were not the migration's two"; }
grep -qF "ok: yoink $VERSION" "$S/update.out" && ok "klug: ok: yoink $VERSION" || bad "no 'ok: yoink $VERSION'"

step "after"
[[ -f "$D/vault.db" && -f "$D/vault.key" ]] && ok "vault.db and vault.key in \$KLUG_HOME/data/yoink" || bad "no vault.db / vault.key"
cmp -s "$D/vault.yoink.pre-2.0.0" "$S/vault.yoink.orig" && ok "vault.yoink.pre-2.0.0 kept, byte for byte" || bad "vault.yoink.pre-2.0.0"
[[ -f "$D/vault.yoink.bak" && ! -e "$D/vault.yoink" ]] && ok ".bak kept; vault.yoink renamed" || bad ".bak / vault.yoink"
modes_ok=1
[[ "$(stat -f %Lp "$D")" == 700 ]] || modes_ok=0
while IFS= read -r f; do [[ "$(stat -f %Lp "$f")" == 600 ]] || { modes_ok=0; echo "       | $f $(stat -f %Lp "$f")"; }; done < <(find "$D" -maxdepth 1 -type f)
((modes_ok)) && ok "the data folder 0700, every file 0600" || bad "modes"
acct="$(ls "$S/keystore")"
[[ "$(wc -l <<<"$acct" | tr -d ' ')" == 1 && "$acct" == db-key-* ]] && ok "the key is in the test keystore under $acct (never db-key)" || bad "keystore: $acct"
"$CHECK" "$D/vault.yoink.pre-2.0.0" "$MASTER" "$D/vault.db" "$(cat "$S/keystore/$acct")" > "$S/check.out" 2>&1 \
    && ok "every entry and setting equal (independent checker):" || bad "the checker found a difference"
show < "$S/check.out"
gid="$(yoink get github --json </dev/null | sed -n 's/.*"id":"\([0-9a-f-]*\)".*/\1/p')"
[[ "$(yoink reveal "$gid" --field password </dev/null)" == "$before_pw" ]] && ok "reveal github = what 1.2.0's get --show printed" || bad "reveal github"
[[ "$(command -v yoink)" == "$H/.local/bin/yoink" && "$(yoink --version)" == "yoink $VERSION" ]] && ok "yoink is $VERSION at ~/.local/bin/yoink" || bad "yoink on PATH: $(command -v yoink) $(yoink --version 2>&1)"
[[ ! -e "$H/.cargo/bin/yoink" ]] && ok "~/.cargo/bin/yoink is gone" || bad "~/.cargo/bin/yoink is still there"
grep -q yoink-desktop "$H/.cargo/.crates.toml" 2>/dev/null && bad "cargo still records yoink-desktop" || ok "cargo's install record of yoink-desktop is gone (cargo uninstall)"
grep -q '"key":"ok"' <<<"$(yoink store status --json </dev/null)" && ok "yoink store status: key ok" || bad "store status"

step "klug after the update"
"$KLUG" status > "$S/status-after.out" 2>&1; show < "$S/status-after.out"
grep -E '^ *yoink' "$S/status-after.out" | grep -qF "$VERSION" && ok "klug status: yoink $VERSION" || bad "klug status after"
"$KLUG" history > "$S/history.out" 2>&1; tail -4 "$S/history.out" | show
"$KLUG" verify > "$S/verify.out" 2>&1
vrc=$?
show < "$S/verify.out"
[[ "$vrc" == 0 ]] && ok "klug verify before-update: exit 0 (the upgrade's changes are expected)" || bad "klug verify: exit $vrc"
"$KLUG" update > "$S/update2.out" 2>&1
rc2=$?
show < "$S/update2.out"
[[ "$rc2" == 0 ]] && ! grep -q '==> ' "$S/update2.out" && ok "a second klug update runs nothing" || bad "the second klug update ran something (exit $rc2)"
[[ "$(yoink --version)" == "yoink $VERSION" && -f "$D/vault.db" ]] && ok "and yoink is still $VERSION on its vault" || bad "after the second update"

step "strays"
left="$(ps -axo pid=,command= | awk -v t="$S/" 'index($0, t) > 0 && $2 !~ /(^|\/)(awk|ps)$/')"
[[ -z "$left" ]] && ok "no process from $S" || { printf '%s\n' "$left" | show; bad "processes from $S"; }
printf '\nklug-update-test: %d passed, %d failed\n' "$pass" "$fail"
((fail == 0))
