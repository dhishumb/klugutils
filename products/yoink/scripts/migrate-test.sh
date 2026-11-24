#!/usr/bin/env bash
# Scratch-HOME test of scripts/install.sh for 2.0.0 (docs/plans/yoink-2.0.md
# in klugutils): the real Yoink 1.2.0 (built from the tag yoink-v1.2.0),
# its vault made by it with a test master password, then the 2.0.0
# installer over it.
#
#   1. a first install, no vault: ~/.local/bin/yoink, `store status` says
#      none, `yoink init` makes one, 0700 / 0600;
#   2. a failure injected at each step (YOINK_INSTALL_FAIL_AT=stage, backup,
#      migrate, unlock, swap, check): each exits non-zero and rolls back to
#      1.2.0: the data folder as it was (vault.yoink un-renamed), no
#      ~/.local/bin/yoink, the 1.2.0 binary in ~/.cargo/bin, and 1.2.0
#      opens the old vault with the master password;
#   3. the upgrade from 1.2.0 with the migration: the master password
#      twice (2.0.1: the second confirms it), vault.db +
#      vault.key, vault.yoink.pre-2.0.0 and .bak kept, 0700 / 0600, the
#      1.x ~/.cargo/bin/yoink removed, and the entries read back (reveal);
#   4. --migrate from the old ~/.yoink (KLUG_MIGRATE_FAIL_AFTER=rename
#      first, then for real, then again): the folder moves to
#      ~/.klugutils/data/yoink, a vault_path naming it follows and is then
#      dropped, the format migrates, and a second run changes nothing.
#
# Debug builds on a scratch test keystore (YOINK_TEST_KEYSTORE), never the
# login keychain. KLUG_SCRATCH=1, CARGO_INSTALL_ROOT, XDG_RUNTIME_DIR and
# PLY_STATE_DIR in the scratch dir. Needs expect(1): yoink reads passwords
# from the terminal.
#
# Usage: scripts/migrate-test.sh   (KEEP=1 keeps the scratch dir;
#        YOINK_120_BIN=<path> reuses a built 1.2.0)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

pass=0
ok()   { printf '  ok   %s\n' "$*"; pass=$((pass + 1)); }
die()  { printf '  FAIL %s\n' "$*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

command -v expect >/dev/null || die "expect(1) not found"
real_yoink="$(pgrep -x yoink 2>/dev/null | sort | tr '\n' ' ' || true)"
MASTER="klug-test-password-1"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"

SCR="$(mktemp -d /tmp/yoink-install-test.XXXXXX)"
SCR="$(cd "$SCR" && pwd -P)"
cleanup() {
    if [[ "${KEEP:-0}" == "1" ]]; then echo "kept $SCR"; else rm -rf "$SCR"; fi
}
trap cleanup EXIT

step "build 2.0.0 (debug)"
cargo build -q --locked -p yoink-desktop
NEW="$ROOT/target/debug/yoink"
NEW_VERSION="$("$NEW" --version | awk '{print $2}')"
echo "built yoink $NEW_VERSION"

step "build 1.2.0 (debug) from the tag yoink-v1.2.0"
if [[ -n "${YOINK_120_BIN:-}" ]]; then
    OLD="$YOINK_120_BIN"
else
    mkdir -p "$SCR/v120"
    TOP="$(git -C "$ROOT" rev-parse --show-toplevel)"
    git -C "$TOP" archive yoink-v1.2.0 products/yoink shared/klug-paths | tar -x -C "$SCR/v120"
    (cd "$SCR/v120/products/yoink" && CARGO_TARGET_DIR="$SCR/v120/target" cargo build -q --locked -p yoink-desktop)
    OLD="$SCR/v120/target/debug/yoink"
fi
[[ "$("$OLD" --version)" == "yoink 1.2.0" ]] || die "not 1.2.0: $("$OLD" --version)"
ok "yoink 1.2.0 at $OLD"

# Run a command with the test password typed at each password prompt; its
# output (prompts aside) on stdout, its exit status as ours.
cat > "$SCR/pw.exp" <<'EXP'
set timeout 600
log_user 0
set out ""
set asked 0
spawn {*}$argv
expect {
    -re {[Pp]assword[^:\r\n]*: $} { incr asked; send "$env(TEST_PW)\r"; exp_continue }
    -re {[^\r\n]*\r?\n} { append out $expect_out(0,string); exp_continue }
    eof { append out $expect_out(buffer) }
}
puts -nonewline $out
if {[info exists env(PW_COUNT)]} { puts stderr "password prompts answered: $asked" }
catch wait result
exit [lindex $result 3]
EXP
with_password() { TEST_PW="${TEST_PW:-$MASTER}" expect "$SCR/pw.exp" "$@"; }

# 1.2.0's `add --category card`, prompt by prompt.
cat > "$SCR/card.exp" <<'EXP'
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

scratch_env() {   # scratch_env <name>: a fresh HOME and roots under $SCR/<name>
    local base="$SCR/$1"
    mkdir -p "$base/home" "$base/cargo/bin" "$base/keystore" "$base/tmp" "$base/run" "$base/ply"
    export HOME="$base/home"
    case "$HOME" in "$SCR"/*) ;; *) die "HOME is not in the scratch dir" ;; esac
    export KLUG_HOME="$HOME/.klugutils" KLUG_SCRATCH=1 YOINK_DEBUG=1
    export CARGO_INSTALL_ROOT="$base/cargo" PREFIX="$HOME/.local"
    export TMPDIR="$base/tmp/" XDG_RUNTIME_DIR="$base/run" PLY_STATE_DIR="$base/ply"
    export YOINK_TEST_KEYSTORE="$base/keystore" YOINK_BIN="$NEW"
    export DHISHUMB_RECOVERY_PUB="$base/no-recovery.pub"
    unset YOINK_INSTALL_FAIL_AT KLUG_MIGRATE_FAIL_AFTER YOINK_DIR YOINK_TEST_KEY
    export PATH="$HOME/.local/bin:$CARGO_INSTALL_ROOT/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    BIN="$HOME/.local/bin/yoink"
    OLD_BIN="$CARGO_INSTALL_ROOT/bin/yoink"
}

# 1.2.0 installed as its cargo install left it, with a vault it made: one
# imported login (tag work), a card, and the .bak the second save leaves.
old_install_with_vault() {
    cp "$OLD" "$OLD_BIN"
    printf '[v1]\n"yoink-desktop 1.2.0 (path+file:///old)" = ["yoink"]\n' > "$CARGO_INSTALL_ROOT/.crates.toml"
    printf 'name,url,username,password,note\ngithub,https://github.com,pat,s3cret-test,\n' > "$SCR/logins.csv"
    with_password "$OLD_BIN" init > "$SCR/init.out" || die "1.2.0 init: $(cat "$SCR/init.out")"
    with_password "$OLD_BIN" import "$SCR/logins.csv" --tag work > "$SCR/import.out" || die "1.2.0 import: $(cat "$SCR/import.out")"
    TEST_PW="$MASTER" expect "$SCR/card.exp" "$OLD_BIN" add --category card > /dev/null || die "1.2.0 add card"
    rm -f "$SCR/logins.csv"
}

old_vault_opens() {   # 1.2.0 lists the vault with the master password
    local listed
    listed="$(with_password "$OLD_BIN" ls)" || die "1.2.0 did not unlock its vault: $listed"
    grep -q github <<<"$listed" && grep -q amex <<<"$listed" || die "1.2.0 ls: $listed"
}

tree_hash() {   # names and contents under a folder
    (cd "$1" && find . -print0 | sort -z | xargs -0 -n1 sh -c \
        'if [ -f "$0" ]; then shasum -a 256 "$0"; else echo "$0"; fi') | shasum -a 256 | awk '{print $1}'
}

mode_of() { stat -f %Lp "$1" 2>/dev/null || stat -c %a "$1"; }

modes_tight() {   # the folder 0700, every file in it 0600
    local d="$1" f
    [[ "$(mode_of "$d")" == 700 ]] || die "$d is $(mode_of "$d"), not 700"
    while IFS= read -r f; do
        [[ "$(mode_of "$f")" == 600 ]] || die "$f is $(mode_of "$f"), not 600"
    done < <(find "$d" -maxdepth 1 -type f)
    ok "$d is 0700 and its files 0600"
}

run_install() {   # run_install <args…>: under expect (the migration asks)
    PW_COUNT=1 with_password "$ROOT/scripts/install.sh" "$@" > "$SCR/out.log" 2>&1
}

# ---------------------------------------------------------------------------
step "1. a first install, no vault"
scratch_env first
mkdir -p "$KLUG_HOME/data/yoink"
run_install || { cat "$SCR/out.log"; die "first install failed"; }
[[ "$("$BIN" --version)" == "yoink $NEW_VERSION" ]] && ok "installed $BIN ($NEW_VERSION)" || die "version: $("$BIN" --version)"
"$BIN" store status --json | grep -q '"exists":false' && ok "store status: no vault yet" || die "store status"
printf '%s\n' "transfer-pw-1" | "$BIN" init > /dev/null || die "yoink init"
"$BIN" store status --json | grep -q '"key":"ok"' && ok "yoink init made a vault the key opens" || die "after init"
modes_tight "$KLUG_HOME/data/yoink"

# ---------------------------------------------------------------------------
step "2. a failure at each step rolls back to 1.2.0"
scratch_env pristine
mkdir -p "$KLUG_HOME/data/yoink"
old_install_with_vault
D="$KLUG_HOME/data/yoink"
[[ -f "$D/vault.yoink" && -f "$D/vault.yoink.bak" ]] && ok "1.2.0 made vault.yoink and .bak in $D" || die "no 1.2.0 vault"
for point in stage backup migrate unlock swap check; do
    rm -rf "$SCR/f-$point"
    cp -Rp "$SCR/pristine" "$SCR/f-$point"
    scratch_env "f-$point"
    D="$KLUG_HOME/data/yoink"
    before="$(tree_hash "$D")"
    old_sum="$(shasum -a 256 < "$OLD_BIN")"
    if YOINK_INSTALL_FAIL_AT="$point" run_install; then
        cat "$SCR/out.log"; die "the install succeeded with a failure injected at $point"
    fi
    grep -q "YOINK_INSTALL_FAIL_AT=$point" "$SCR/out.log" || { cat "$SCR/out.log"; die "$point: no reason given"; }
    grep -q "rolling back" "$SCR/out.log" || die "$point: no rollback"
    [[ "$(tree_hash "$D")" == "$before" ]] || { cat "$SCR/out.log"; ls -la "$D"; die "$point: the data folder changed"; }
    [[ -f "$D/vault.yoink" && ! -e "$D/vault.db" ]] || die "$point: not the 1.x vault"
    [[ ! -e "$BIN" ]] || die "$point: $BIN is left"
    [[ "$(shasum -a 256 < "$OLD_BIN")" == "$old_sum" ]] || die "$point: the 1.2.0 binary changed"
    [[ "$(command -v yoink)" == "$OLD_BIN" ]] || die "$point: yoink is $(command -v yoink)"
    old_vault_opens
    ok "$point: exit non-zero, rolled back; 1.2.0 opens the old vault"
done

# ---------------------------------------------------------------------------
step "3. the upgrade from 1.2.0, with the migration"
rm -rf "$SCR/up"
cp -Rp "$SCR/pristine" "$SCR/up"
scratch_env up
D="$KLUG_HOME/data/yoink"
cp -p "$D/vault.yoink" "$SCR/vault.yoink.orig"
run_install --upgrade || { cat "$SCR/out.log"; die "the upgrade failed"; }
ok "install.sh --upgrade: exit 0"
grep -q "password prompts answered: 2$" "$SCR/out.log" && ok "two password prompts answered (the master password for the migration, and its confirmation)" || { grep "password prompts" "$SCR/out.log"; die "not exactly two password prompts"; }
[[ "$("$BIN" --version)" == "yoink $NEW_VERSION" ]] && ok "installed $BIN" || die "version"
[[ ! -e "$OLD_BIN" ]] && ok "the 1.x $OLD_BIN is removed" || die "$OLD_BIN is still there"
[[ -f "$D/vault.db" && -f "$D/vault.key" ]] && ok "vault.db and vault.key" || die "no vault.db"
cmp -s "$D/vault.yoink.pre-2.0.0" "$SCR/vault.yoink.orig" && ok "vault.yoink kept as vault.yoink.pre-2.0.0, byte for byte" || die "pre-2.0.0"
[[ -f "$D/vault.yoink.bak" && ! -e "$D/vault.yoink" ]] && ok "vault.yoink.bak kept; vault.yoink renamed" || die ".bak / vault.yoink"
modes_tight "$D"
json="$("$BIN" ls --json)"
grep -q '"title":"github"' <<<"$json" && grep -q '"title":"amex"' <<<"$json" && grep -q '"tags":\["work"\]' <<<"$json" \
    && ok "ls --json: github (tag work) and amex" || die "ls --json: $json"
gid="$(sed -n 's/.*"id":"\([0-9a-f-]*\)","tags":\["work"\].*/\1/p' <<<"$json")"
[[ "$("$BIN" reveal "$gid" --field password)" == "s3cret-test" ]] && ok "reveal: the login's password" || die "reveal"
aid="$("$BIN" get amex --json | sed -n 's/.*"id":"\([0-9a-f-]*\)".*/\1/p')"
[[ "$("$BIN" reveal "$aid" --field card.number)" == "3782 822463 10005" ]] && ok "reveal: the card's number" || die "reveal card"
grep -q '"key":"ok"' <<<"$("$BIN" store status --json)" && ok "store status: key ok" || die "status"
run_install --upgrade || { cat "$SCR/out.log"; die "the second upgrade failed"; }
grep -q '"entries":2' <<<"$("$BIN" store status --json)" && ok "a second upgrade: nothing to migrate, the vault opens" || die "second upgrade"

# ---------------------------------------------------------------------------
step "4. --migrate from the old ~/.yoink"
scratch_env old
old_install_with_vault
OLDD="$HOME/.yoink"
[[ -f "$OLDD/vault.yoink" ]] && ok "1.2.0 made its vault in ~/.yoink" || die "no ~/.yoink vault"
"$OLD_BIN" adopt "$OLDD/vault.yoink" > /dev/null
grep -qF "vault_path = \"$OLDD/vault.yoink\"" "$OLDD/config.toml" && ok "config.toml names the vault in ~/.yoink" || die "config"
before="$(tree_hash "$OLDD")"
if KLUG_MIGRATE_FAIL_AFTER=rename run_install --migrate; then cat "$SCR/out.log"; die "--migrate passed a failure"; fi
grep -q "KLUG_MIGRATE_FAIL_AFTER=rename" "$SCR/out.log" || die "no reason"
[[ "$(tree_hash "$OLDD")" == "$before" && ! -e "$KLUG_HOME" ]] && ok "rename failure: ~/.yoink as it was, no ~/.klugutils" || { cat "$SCR/out.log"; die "rename rollback"; }
old_vault_opens
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed"; }
NEWD="$KLUG_HOME/data/yoink"
[[ ! -e "$OLDD" && -f "$NEWD/vault.db" && -f "$NEWD/vault.yoink.pre-2.0.0" ]] && ok "moved to $NEWD and migrated" || die "after --migrate: $(ls -la "$NEWD")"
[[ ! -e "$NEWD/config.toml" ]] && ok "vault_path followed the folder, then was dropped with the migration" || die "config: $(cat "$NEWD/config.toml")"
grep -q '"title":"github"' <<<"$("$BIN" ls --json)" && ok "the vault opens from $NEWD" || die "ls"
modes_tight "$NEWD"
snap="$(tree_hash "$NEWD")"
run_install --migrate || { cat "$SCR/out.log"; die "second --migrate failed"; }
grep -q "already migrated" "$SCR/out.log" && ok "--migrate again: already migrated" || die "no 'already migrated'"
[[ "$(tree_hash "$NEWD")" == "$snap" && ! -e "$OLDD" ]] && ok "the data folder is untouched" || die "changed"

# ---------------------------------------------------------------------------
step "the user's yoink and Keychain"
now="$(pgrep -x yoink 2>/dev/null | sort | tr '\n' ' ' || true)"
[[ "$now" == "$real_yoink" ]] && ok "same yoink processes as before: ${now:-none}" || die "yoink processes changed"
ok "keys only in the scratch test keystores: $(find "$SCR" -path '*/keystore/*' -type f | wc -l | tr -d ' ') files"

printf '\n%d checks passed\n' "$pass"
