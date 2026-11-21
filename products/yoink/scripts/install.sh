#!/usr/bin/env bash
# yoink install script (what `klug install` / `klug update` run).
#
# Installs the `yoink` binary the way klug always has:
# `cargo install --locked --force --path crates/yoink-desktop`, into cargo's
# bin dir ($CARGO_INSTALL_ROOT/bin, else $CARGO_HOME/bin, else ~/.cargo/bin).
#
#   default, --upgrade  the cargo install (yoink runs no daemon, so the two
#                       are the same)
#   --migrate           once per machine (klug migrate runs it): build, then
#                       rename ~/.yoink to ~/.klugutils/data/yoink, point a
#                       `vault_path` in config.toml that named the old folder
#                       at the new one, install, and check with `yoink path`
#                       that the vault is a yoink vault at the new path (no
#                       password is asked; it is not unlocked). Any failure
#                       renames the folder back, restores config.toml and the
#                       previous binary, and exits non-zero. Run again, it is
#                       --upgrade.
#
# Knobs:
#   KLUG_HOME=dir                 the klugutils root (default ~/.klugutils)
#   KLUG_SCRATCH=1                scratch-HOME tests: CARGO_INSTALL_ROOT must be
#                                 set (never the real ~/.cargo/bin), no pgrep
#   YOINK_DEBUG=1                 a debug build (tests)
#   KLUG_MIGRATE_FAIL_AFTER=rename|install   --migrate fails there on purpose

set -euo pipefail

MODE="install"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="install" ;;
        --migrate) MODE="migrate" ;;
        -h|--help)
            sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf 'yoink install: unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

SCRATCH="${KLUG_SCRATCH:-0}"
if [[ "$SCRATCH" == "1" && -z "${CARGO_INSTALL_ROOT:-}" ]]; then
    warn "KLUG_SCRATCH=1 needs CARGO_INSTALL_ROOT, so nothing lands in the real ~/.cargo/bin"
    exit 1
fi
[[ -n "${HOME:-}" ]] || { warn "HOME is not set"; exit 1; }

INSTALL_ROOT="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}"
BIN="$INSTALL_ROOT/bin/yoink"
if [[ "${YOINK_DEBUG:-0}" == "1" ]]; then
    BUILD_ARGS=(--locked -p yoink-desktop)
    INSTALL_ARGS=(--locked --force --debug --path crates/yoink-desktop)
    BUILT="target/debug/yoink"
else
    BUILD_ARGS=(--locked --release -p yoink-desktop)
    INSTALL_ARGS=(--locked --force --path crates/yoink-desktop)
    BUILT="target/release/yoink"
fi

# `cargo install --path` builds in this workspace's target/, so after
# build() the install only links what is there.
build() {
    info "building yoink…"
    cargo build "${BUILD_ARGS[@]}"
}
install_yoink() {
    info "installing into $INSTALL_ROOT/bin…"
    cargo install "${INSTALL_ARGS[@]}"
    local v
    v="$("$BIN" --version 2>&1)" || { warn "\`$BIN --version\` did not run"; return 1; }
    ok "installed $BIN ($v)"
}

if [[ "$MODE" == "install" ]]; then
    install_yoink
    exit 0
fi

# --- --migrate ----------------------------------------------------------
# klug-paths' folders: ~/.yoink before, <root>/data/yoink after (no
# trailing slash, so they compare equal to what the binary prints).
OLD="${HOME%/}/.yoink"
KLUG_ROOT="${KLUG_HOME:-${HOME%/}/.klugutils}"
KLUG_ROOT="${KLUG_ROOT%/}"
NEW="$KLUG_ROOT/data/yoink"

MIG_ACTIVE=0
MIG_BACKUP=""
MIG_MOVED=0           # OLD was renamed to NEW
MIG_MADE=()           # folders made for NEW, removed on rollback when empty
MIG_CONFIG_SAVED=0    # config.toml was rewritten; the original is in the backup

fail() {
    warn "migrate failed: $*"
    exit 1
}
fail_point() {
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "$1" ]]; then
        fail "KLUG_MIGRATE_FAIL_AFTER=$1 (failing on purpose)"
    fi
}

rollback() {
    set +e
    local i f
    warn "rolling back: yoink goes back to $OLD and its previous binary"
    if [[ "$MIG_MOVED" == "1" ]]; then
        if mv "$NEW" "$OLD"; then info "moved $NEW back to $OLD"; else warn "could not move $NEW back to $OLD — do it by hand"; fi
    fi
    if [[ "$MIG_CONFIG_SAVED" == "1" ]]; then
        cp -p "$MIG_BACKUP/config.toml" "$OLD/config.toml" && info "restored $OLD/config.toml"
    fi
    for (( i=${#MIG_MADE[@]}-1; i>=0; i-- )); do
        rmdir "${MIG_MADE[$i]}" 2>/dev/null
    done
    # The binary and cargo's record of it, as they were.
    for f in bin/yoink .crates.toml .crates2.json; do
        if [[ -e "$MIG_BACKUP/root/$f" ]]; then
            cp -p "$MIG_BACKUP/root/$f" "$INSTALL_ROOT/$f"
        else
            rm -f "$INSTALL_ROOT/$f"
        fi
    done
    info "restored the previous $BIN"
    rm -rf "$MIG_BACKUP"
}
on_exit() {
    local rc=$?
    if [[ "$MIG_ACTIVE" == "1" && "$rc" != "0" ]]; then
        MIG_ACTIVE=0
        rollback
        warn "yoink is as it was before --migrate"
    elif [[ -n "$MIG_BACKUP" ]]; then
        rm -rf "$MIG_BACKUP"
    fi
    exit "$rc"
}
trap on_exit EXIT

# What `yoink path` says the vault is once the folder moved: the same
# file, under NEW when it was under OLD.
moved_path() {
    case "$1" in
        "$OLD"/*) printf '%s\n' "$NEW/${1#"$OLD"/}" ;;
        *)        printf '%s\n' "$1" ;;
    esac
}

build

# An open vault would be saved back to ~/.yoink when it closes.
if [[ "$SCRATCH" != "1" ]] && pgrep -x yoink >/dev/null 2>&1; then
    fail "yoink is running; quit it first (it would save the vault back to $OLD)"
fi

if [[ -d "$NEW" ]]; then
    if [[ -d "$OLD" && -z "$(find "$OLD" \( -type f -o -type l \) -print -quit 2>/dev/null)" ]]; then
        rm -rf "$OLD" && info "removed the empty leftover $OLD"
    elif [[ -e "$OLD" ]]; then
        fail "both $OLD and $NEW exist; nothing moved. Merge by hand, then run again"
    fi
    ok "already migrated: $NEW"
    install_yoink
    exit 0
fi

# Where the vault is today, and whether it is one, as the new build sees
# it before anything moves (no password; the header only).
VAULT_BEFORE="" VAULT_OK=0
if VAULT_BEFORE="$("$BUILT" path 2>/dev/null)"; then VAULT_OK=1; fi
VAULT_BEFORE="$(printf '%s\n' "$VAULT_BEFORE" | head -1)"
[[ -n "$VAULT_BEFORE" ]] || fail "\`$BUILT path\` did not name a vault file"

MIG_BACKUP="$(mktemp -d "${TMPDIR:-/tmp}/yoink-migrate.XXXXXX")"
mkdir -p "$MIG_BACKUP/root/bin"
for f in bin/yoink .crates.toml .crates2.json; do
    if [[ -e "$INSTALL_ROOT/$f" ]]; then cp -p "$INSTALL_ROOT/$f" "$MIG_BACKUP/root/$f"; fi
done
MIG_ACTIVE=1

for d in "$KLUG_ROOT" "$KLUG_ROOT/data"; do
    if [[ ! -d "$d" ]]; then
        (umask 077; mkdir -p "$d") || fail "could not make $d"
        MIG_MADE+=("$d")
    fi
done
if [[ -e "$OLD" ]]; then
    mv "$OLD" "$NEW" || fail "could not rename $OLD to $NEW"
    MIG_MOVED=1
    ok "moved $OLD → $NEW"
else
    (umask 077; mkdir "$NEW") || fail "could not make $NEW"
    MIG_MADE+=("$NEW")
    info "no $OLD; made $NEW for a vault to come"
fi
fail_point rename

# `yoink adopt` writes the vault's absolute path; one inside the old
# folder follows the folder.
if [[ -f "$NEW/config.toml" ]] && grep -qF "$OLD/" "$NEW/config.toml"; then
    cp -p "$NEW/config.toml" "$MIG_BACKUP/config.toml"
    MIG_CONFIG_SAVED=1
    OLD_P="$OLD/" NEW_P="$NEW/" perl -pi -e 's/\Q$ENV{OLD_P}\E/$ENV{NEW_P}/g if /^\s*vault_path\s*=/' "$NEW/config.toml" \
        || fail "could not rewrite $NEW/config.toml"
    ok "pointed vault_path in config.toml at $NEW"
fi

install_yoink || fail "the install did not run"
fail_point install

want="$(moved_path "$VAULT_BEFORE")"
got="$("$BIN" path 2>/dev/null | head -1)" || true
[[ "$got" == "$want" ]] || fail "yoink looks for its vault at '${got}', not $want"
if [[ "$VAULT_OK" == "1" ]]; then
    "$BIN" path >/dev/null 2>&1 || fail "$want is not readable as a yoink vault"
    ok "the vault is readable at $want (not unlocked)"
else
    info "no vault yet; \`yoink init\` makes one at $want"
fi

MIG_ACTIVE=0
ok "yoink migrated to $NEW"
