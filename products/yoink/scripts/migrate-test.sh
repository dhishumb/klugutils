#!/usr/bin/env bash
# Scratch-HOME test of `scripts/install.sh --migrate` (klugutils'
# docs/plans/klug-migrate.md, wave 2). Makes a real test vault with a known
# test password in a scratch ~/.yoink (one imported login, so there is a
# .bak too, and a config.toml whose vault_path names the old folder, as
# `yoink adopt` writes it), then:
#
#   1. KLUG_MIGRATE_FAIL_AFTER=rename, then =install: each fails and leaves
#      ~/.yoink, the binary and cargo's install record as they were;
#   2. --migrate: the folder is ~/.klugutils/data/yoink, byte for byte,
#      vault_path follows it, `yoink path` finds the vault there, and the
#      test password unlocks it and lists the login;
#   3. --migrate again: nothing changes;
#   4. a vault_path outside ~/.yoink stays as it is; no ~/.yoink at all
#      gets an empty data/yoink.
#
# KLUG_SCRATCH=1 and CARGO_INSTALL_ROOT in the scratch dir: nothing is
# installed into the real ~/.cargo/bin. Needs expect(1) (macOS has it):
# yoink reads the password from the terminal.
#
# Usage: scripts/migrate-test.sh   (KEEP=1 keeps the scratch dir)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

pass=0
ok()   { printf '  ok   %s\n' "$*"; pass=$((pass + 1)); }
die()  { printf '  FAIL %s\n' "$*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

command -v expect >/dev/null || die "expect(1) not found"
real_yoink="$(pgrep -x yoink 2>/dev/null | sort | tr '\n' ' ' || true)"
TEST_PW="klug-test-password-1"

step "build (debug)"
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo build -q --locked -p yoink-desktop
DEV="$ROOT/target/debug/yoink"
NEW_VERSION="$("$DEV" --version | awk '{print $2}')"
echo "built yoink $NEW_VERSION"

# cargo and rustup live in the real home; the scratch HOME has neither.
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"

SCR="$(mktemp -d "${TMPDIR:-/tmp}/yoink-migrate-test.XXXXXX")"
SCR="$(cd "$SCR" && pwd -P)"
cleanup() {
    if [[ "${KEEP:-0}" == "1" ]]; then echo "kept $SCR"; else rm -rf "$SCR"; fi
}
trap cleanup EXIT

scratch_env() {
    export HOME="$SCR/$1/home"
    export KLUG_HOME="$HOME/.klugutils"
    export KLUG_SCRATCH=1
    export CARGO_INSTALL_ROOT="$SCR/$1/cargo"
    export YOINK_DEBUG=1
    unset KLUG_MIGRATE_FAIL_AFTER
    mkdir -p "$HOME" "$CARGO_INSTALL_ROOT/bin"
    case "$HOME" in "$SCR"/*) ;; *) die "HOME is not in the scratch dir" ;; esac
    BIN="$CARGO_INSTALL_ROOT/bin/yoink"
    # What the previous release left: a stand-in binary and cargo's record.
    printf '#!/bin/sh\necho "yoink 1.1.0"\n' > "$BIN"
    chmod 755 "$BIN"
    printf '[v1]\n"yoink-desktop 1.1.0 (path+file:///old)" = ["yoink"]\n' > "$CARGO_INSTALL_ROOT/.crates.toml"
}

# Run yoink with the test password typed at its prompt(s); its output
# (prompts aside) on stdout, its exit status as ours.
with_password() {
    cat > "$SCR/pw.exp" <<'EXP'
set timeout 300
log_user 0
set out ""
spawn {*}$argv
expect {
    -re {[Pp]assword[^:\r\n]*: $} { send "$env(TEST_PW)\r"; exp_continue }
    -re {[^\r\n]*\r?\n} { append out $expect_out(0,string); exp_continue }
    eof { append out $expect_out(buffer) }
}
puts -nonewline $out
catch wait result
exit [lindex $result 3]
EXP
    TEST_PW="$TEST_PW" expect "$SCR/pw.exp" "$@"
}

make_vault() {
    printf 'name,url,username,password,note\ngithub,https://github.com,pat,s3cret-test,\n' > "$SCR/logins.csv"
    with_password "$DEV" init > "$SCR/init.out" || die "yoink init: $(cat "$SCR/init.out")"
    with_password "$DEV" import "$SCR/logins.csv" > "$SCR/import.out" \
        || die "yoink import: $(cat "$SCR/import.out")"
    rm -f "$SCR/logins.csv"
}

tree_hash() {
    (cd "$SCR/$1" && find . -print0 | sort -z | xargs -0 -n1 sh -c \
        'if [ -f "$0" ]; then shasum -a 256 "$0"; else echo "$0"; fi') | shasum -a 256 | awk '{print $1}'
}

run_install() {
    : > "$SCR/out.log"
    "$ROOT/scripts/install.sh" "$@" > "$SCR/out.log" 2>&1
}

# ---------------------------------------------------------------------------
step "a test vault in ~/.yoink"
scratch_env a
make_vault
"$DEV" adopt "$HOME/.yoink/vault.yoink" > /dev/null
[[ -f "$HOME/.yoink/vault.yoink" && -f "$HOME/.yoink/vault.yoink.bak" ]] && ok "vault and .bak made" || die "no vault"
grep -qF "vault_path = \"$HOME/.yoink/vault.yoink\"" "$HOME/.yoink/config.toml" \
    && ok "config.toml names the vault in ~/.yoink" || die "config.toml: $(cat "$HOME/.yoink/config.toml")"
[[ "$("$DEV" path)" == "$HOME/.yoink/vault.yoink" ]] && ok "the new build reads ~/.yoink before the move" || die "path before"
cp -R "$HOME/.yoink" "$SCR/original"
before="$(tree_hash a)"

for point in rename install; do
    step "--migrate with KLUG_MIGRATE_FAIL_AFTER=$point"
    if KLUG_MIGRATE_FAIL_AFTER="$point" run_install --migrate; then
        cat "$SCR/out.log"; die "--migrate succeeded with a failure injected after $point"
    fi
    ok "exits non-zero"
    grep -q "KLUG_MIGRATE_FAIL_AFTER=$point" "$SCR/out.log" && ok "says why" || die "no reason given"
    grep -q "rolling back" "$SCR/out.log" && ok "rolled back" || die "no rollback"
    [[ ! -e "$KLUG_HOME" ]] && ok "no ~/.klugutils left behind" || die "$KLUG_HOME left behind"
    if [[ "$before" != "$(tree_hash a)" ]]; then
        cat "$SCR/out.log"; diff -r "$SCR/original" "$HOME/.yoink" || true
        die "the scratch HOME or cargo root changed"
    fi
    ok "the old .yoink, config.toml, the binary and .crates.toml are as they were"
done

step "--migrate"
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed"; }
ok "exits 0"
NEW="$KLUG_HOME/data/yoink"
[[ ! -e "$HOME/.yoink" ]] && ok "the old .yoink is gone" || die "the old .yoink is still there"
cmp -s "$SCR/original/vault.yoink" "$NEW/vault.yoink" && ok "vault.yoink arrived unchanged" || die "vault changed"
cmp -s "$SCR/original/vault.yoink.bak" "$NEW/vault.yoink.bak" && ok "vault.yoink.bak arrived unchanged" || die ".bak changed"
grep -qF "vault_path = \"$NEW/vault.yoink\"" "$NEW/config.toml" && ok "vault_path follows the folder" || die "config: $(cat "$NEW/config.toml")"
[[ "$("$BIN" --version)" == "yoink $NEW_VERSION" ]] && ok "installed yoink $NEW_VERSION" || die "version: $("$BIN" --version)"
[[ "$("$BIN" path)" == "$NEW/vault.yoink" ]] && ok "yoink path: $NEW/vault.yoink" || die "path: $("$BIN" path)"
grep -q "readable at" "$SCR/out.log" && ok "the installer checked the vault (not unlocked)" || die "no vault check"
listed="$(with_password "$BIN" ls)" || die "the test password did not unlock the moved vault"
grep -q "github" <<<"$listed" && ok "the test password unlocks it; the login is there" || die "ls: $listed"

step "--migrate again"
snap="$(cd "$NEW" && find . -type f -exec shasum {} + | sort)"
run_install --migrate || { cat "$SCR/out.log"; die "second --migrate failed"; }
grep -q "already migrated" "$SCR/out.log" && ok "says it is already migrated" || die "no 'already migrated'"
[[ "$snap" == "$(cd "$NEW" && find . -type f -exec shasum {} + | sort)" ]] && ok "the data folder is untouched" || die "data changed"
[[ ! -e "$HOME/.yoink" ]] && ok "the old .yoink is not re-created" || die "the old .yoink was re-created"

# ---------------------------------------------------------------------------
step "a vault_path outside ~/.yoink stays"
scratch_env b
mkdir -p "$HOME/Drive" "$HOME/.yoink"
make_vault
mv "$HOME/.yoink/vault.yoink" "$HOME/Drive/vault.yoink"
rm -f "$HOME/.yoink/vault.yoink.bak"
"$DEV" adopt "$HOME/Drive/vault.yoink" > /dev/null
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed (outside)"; }
NEW="$KLUG_HOME/data/yoink"
grep -qF "vault_path = \"$HOME/Drive/vault.yoink\"" "$NEW/config.toml" && ok "config.toml moved, vault_path unchanged" || die "config: $(cat "$NEW/config.toml")"
[[ "$("$BIN" path)" == "$HOME/Drive/vault.yoink" ]] && ok "yoink path still finds it" || die "path: $("$BIN" path)"

step "no ~/.yoink at all"
scratch_env c
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed (fresh)"; }
[[ -d "$KLUG_HOME/data/yoink" ]] && ok "an empty data/yoink is made" || die "no data/yoink"
[[ "$("$BIN" path 2>/dev/null)" == "$KLUG_HOME/data/yoink/vault.yoink" ]] && ok "a new vault would go there" || die "path"
if "$BIN" path >/dev/null 2>&1; then die "yoink path succeeded with no vault"; else ok "yoink path fails with no vault"; fi

step "the cargo root is the scratch one"
grep -q "$SCR" <<<"$CARGO_INSTALL_ROOT" && ok "installs went to $CARGO_INSTALL_ROOT" || die "install root"

step "the user's yoink"
now="$(pgrep -x yoink 2>/dev/null | sort | tr '\n' ' ' || true)"
[[ "$now" == "$real_yoink" ]] && ok "same yoink processes as before: ${now:-none}" || die "yoink processes changed"

printf '\n%d checks passed\n' "$pass"
