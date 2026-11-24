#!/usr/bin/env bash
# yoink install script (what `klug install` / `klug update` run).
#
# 2.0.0 installs ~/.local/bin/yoink (BIN_DIR), signed with one stable
# identity, and on the way moves a Yoink 1.x vault (vault.yoink) to the
# SQLCipher vault (vault.db + vault.key) whose key is in the login keychain
# (on Linux the Secret Service: gnome-keyring, unlocked at login; there is
# no code signing there):
#
#   default, --upgrade  (the same: yoink runs no daemon)
#     1. build (or take YOINK_BIN), stage it as <bin dir>/yoink.new, sign
#        it, and check it runs (`--version`);
#     2. back up the data folder (and a 1.x vault_path outside it);
#     3. a 1.x vault: `<staged> migrate` in the foreground: it asks the
#        master password twice (to confirm it), makes vault.db and vault.key, checks every
#        entry, and only then renames vault.yoink to vault.yoink.pre-2.0.0;
#     4. `<staged> store unlock` in the foreground: the one Keychain prompt
#        a new build gets (answer Always Allow);
#     5. swap: yoink -> yoink.prev, yoink.new -> yoink;
#     6. tighten: the data folder 0700, every file in it 0600;
#     7. check: `yoink store status --json` says the key opens the vault;
#     8. remove the 1.x copy cargo installed (~/.cargo/bin/yoink), now that
#        the new one is proven.
#     A failure at any step before 8 puts the previous binary back and the
#     data folder as it was (vault.yoink un-renamed; the files the failed
#     run made are kept in the backup folder it names), and exits non-zero:
#     the yoink you had (1.2.0 in ~/.cargo/bin) runs as before.
#   --migrate  once per machine (klug migrate runs it): first renames
#     ~/.yoink to ~/.klugutils/data/yoink and points a vault_path / db_path
#     in config.toml that named the old folder at the new one; then as
#     --upgrade. A failure also renames the folder back. Run again, it is
#     --upgrade.
#
# Knobs:
#   PREFIX=dir / BIN_DIR=dir      where yoink goes (default ~/.local/bin)
#   YOINK_BIN=path                install this binary instead of building
#   YOINK_DEBUG=1                 a debug build (tests: the test keys work
#                                 only in debug builds)
#   SIGN_IDENTITY / YOINK_CODESIGN_CERT / YOINK_SKIP_CODESIGN=1
#                                 scripts/codesign-lib.sh
#   KLUG_HOME=dir                 the klugutils root (default ~/.klugutils)
#   KLUG_SCRATCH=1                an install into a scratch HOME (klugutils'
#                                 tests): refused when HOME is the real home;
#                                 ad-hoc signing; no pgrep
#   CARGO_INSTALL_ROOT=dir        where 1.x's cargo install put yoink
#                                 (default ~/.cargo; never $CARGO_HOME)
# For the installer's own tests (never for an install):
#   YOINK_INSTALL_FAIL_AT=stage|backup|migrate|unlock|swap|check
#   KLUG_MIGRATE_FAIL_AFTER=rename|install   (--migrate)

set -euo pipefail

MODE="install"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="install" ;;
        --migrate) MODE="migrate" ;;
        -h|--help)
            sed -n '2,/^set -euo pipefail/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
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

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

[[ -n "${HOME:-}" ]] || { warn "HOME is not set"; exit 1; }
SCRATCH="${KLUG_SCRATCH:-0}"

# This uid's home from the password database, never $HOME.
passwd_home() {
    local user
    user="$(id -un)"
    if [[ "$(uname -s)" == "Darwin" ]]; then
        dscl . -read "/Users/$user" NFSHomeDirectory 2>/dev/null | sed -n 's/^NFSHomeDirectory: //p'
    else
        getent passwd "$user" | cut -d: -f6
    fi
}
REAL_HOME="$(passwd_home)"
REAL_HOME_P="$(cd "$REAL_HOME" 2>/dev/null && pwd -P || true)"
HOME_P="$(cd "$HOME" 2>/dev/null && pwd -P || true)"
if [[ "$SCRATCH" == "1" ]]; then
    if [[ -z "$REAL_HOME_P" || -z "$HOME_P" || "$HOME_P" == "$REAL_HOME_P" ]]; then
        warn "KLUG_SCRATCH=1 needs a scratch HOME, and HOME=$HOME is your real home (or it could not be told): nothing done"
        exit 1
    fi
    info "KLUG_SCRATCH=1: scratch install into HOME=$HOME (ad-hoc signing)"
fi

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="${BIN_DIR:-$PREFIX/bin}"
BIN="$BIN_DIR/yoink"
NEW_BIN="$BIN_DIR/yoink.new"
PREV_BIN="$BIN_DIR/yoink.prev"
# 1.x's `cargo install` put yoink here; never $CARGO_HOME, which a scratch
# run shares with the real home.
OLD_CARGO_ROOT="${CARGO_INSTALL_ROOT:-$HOME/.cargo}"
OLD_CARGO_BIN="$OLD_CARGO_ROOT/bin/yoink"

# --- state, for the way back --------------------------------------------
ACTIVE=0          # something changed: a failure rolls back
STAGED=0          # yoink.new is ours
HAD_BIN=0         # there was a yoink in BIN_DIR before (now yoink.prev)
SWAPPED=0         # the new binary is in place
MOVED=0           # --migrate renamed OLD_DIR to NEW_DIR
CONFIG_SAVED=0    # --migrate rewrote config.toml (original in the backup)
MADE=()           # folders --migrate made (removed on the way back when empty)
BACKUP=""         # the backup folder
DATA_DIR=""       # the data folder, as the new build sees it
HAD_DATA=0        # it existed, and is in the backup
LEGACY=""         # a 1.x vault outside the data folder
LEGACY_KEPT_BEFORE=0  # its .pre-2.0.0 existed before this run
OLD_DIR=""
NEW_DIR=""

fail() {
    warn "install failed: $*"
    exit 1
}
fail_at() {
    if [[ "${YOINK_INSTALL_FAIL_AT:-}" == "$1" ]]; then
        fail "YOINK_INSTALL_FAIL_AT=$1 (failing on purpose)"
    fi
}
migrate_fail_after() {
    if [[ "$MODE" == "migrate" && "${KLUG_MIGRATE_FAIL_AFTER:-}" == "$1" ]]; then
        fail "KLUG_MIGRATE_FAIL_AFTER=$1 (failing on purpose)"
    fi
}

rollback() {
    set +e
    warn "rolling back: yoink goes back to how it was"
    # The binary.
    if [[ "$SWAPPED" == "1" ]]; then
        mv -f "$BIN" "$NEW_BIN"
        if [[ "$HAD_BIN" == "1" ]]; then
            mv -f "$PREV_BIN" "$BIN" && info "the previous $BIN is back"
        fi
    elif [[ "$STAGED" == "1" ]]; then
        rm -f "$NEW_BIN"
    fi
    # The data folder, as the backup has it; what the failed run made is
    # kept beside the backup.
    if [[ "$HAD_DATA" == "1" && -n "$BACKUP" && -d "$BACKUP/data" ]]; then
        if [[ -e "$DATA_DIR" ]]; then
            mv "$DATA_DIR" "$BACKUP/failed" || warn "could not move $DATA_DIR aside"
        fi
        if cp -Rp "$BACKUP/data" "$DATA_DIR"; then
            info "restored $DATA_DIR from the backup"
        else
            warn "could not restore $DATA_DIR: the backup is $BACKUP/data, copy it back by hand"
        fi
    elif [[ "$HAD_DATA" == "0" && -n "$DATA_DIR" && -d "$DATA_DIR" && -n "$BACKUP" && "$MOVED" == "0" ]]; then
        # There was no folder before; one made by the failed run goes aside.
        mv "$DATA_DIR" "$BACKUP/failed" 2>/dev/null
    fi
    if [[ -n "$LEGACY" && -n "$BACKUP" && -f "$BACKUP/legacy" ]]; then
        if [[ ! -e "$LEGACY" ]]; then
            cp -p "$BACKUP/legacy" "$LEGACY" && info "restored $LEGACY"
        fi
        if [[ "$LEGACY_KEPT_BEFORE" == "0" ]]; then
            rm -f "$LEGACY.pre-2.0.0"
        fi
    fi
    # --migrate: the folder goes back where it was.
    if [[ "$MOVED" == "1" ]]; then
        if [[ -e "$OLD_DIR" ]]; then
            warn "could not move $NEW_DIR back: $OLD_DIR exists again; move it by hand"
        elif mv "$NEW_DIR" "$OLD_DIR"; then
            info "moved $NEW_DIR back to $OLD_DIR"
            if [[ "$CONFIG_SAVED" == "1" ]]; then
                cp -p "$BACKUP/config.toml" "$OLD_DIR/config.toml" && info "restored $OLD_DIR/config.toml"
            fi
        else
            warn "could not move $NEW_DIR back to $OLD_DIR; do it by hand"
        fi
    fi
    local i
    for (( i=${#MADE[@]}-1; i>=0; i-- )); do
        if [[ -z "$(find "${MADE[$i]}" -type f -print -quit 2>/dev/null)" ]]; then
            rm -rf "${MADE[$i]}"
        fi
    done
    if [[ -n "$BACKUP" ]]; then
        if [[ -e "$BACKUP/failed" ]]; then
            warn "the backup and what the failed run made are kept in $BACKUP"
        else
            rm -rf "$BACKUP"
        fi
    fi
    if [[ -x "$OLD_CARGO_BIN" ]]; then
        info "the 1.x yoink at $OLD_CARGO_BIN is untouched"
    fi
}
on_exit() {
    local rc=$?
    if [[ "$ACTIVE" == "1" && "$rc" != "0" ]]; then
        ACTIVE=0
        rollback
        warn "yoink is as it was before this install"
    elif [[ "$ACTIVE" == "0" && -n "$BACKUP" && "$rc" == "0" ]]; then
        rm -rf "$BACKUP"
    fi
    exit "$rc"
}
trap on_exit EXIT

# --- 1. the binary ---------------------------------------------------------
SOURCE_BIN=""
if [[ -n "${YOINK_BIN:-}" ]]; then
    [[ -x "$YOINK_BIN" ]] || fail "YOINK_BIN=$YOINK_BIN is not an executable"
    SOURCE_BIN="$YOINK_BIN"
    info "using the binary at $SOURCE_BIN"
else
    command -v cargo >/dev/null 2>&1 || fail "cargo not found (or pass YOINK_BIN=<path>)"
    if [[ "${YOINK_DEBUG:-0}" == "1" ]]; then
        info "building yoink (debug)…"
        cargo build --locked -p yoink-desktop
        SOURCE_BIN="target/debug/yoink"
    else
        info "building yoink…"
        cargo build --locked --release -p yoink-desktop
        SOURCE_BIN="target/release/yoink"
    fi
fi

mkdir -p "$BIN_DIR"
install -m 755 "$SOURCE_BIN" "$NEW_BIN"
STAGED=1
ACTIVE=1
# One stable identity, so the Keychain item's grant survives upgrades as
# far as it can (see scripts/codesign-lib.sh); ad-hoc for KLUG_SCRATCH=1.
if [[ "$(uname -s)" == "Darwin" ]]; then
    # shellcheck source=codesign-lib.sh
    source "$REPO_ROOT/scripts/codesign-lib.sh"
    if ! sign_for_tcc "$NEW_BIN"; then
        warn "yoink is not signed with a stable identity: the Keychain will ask (or refuse)"
        warn "each time a rebuilt yoink reads the vault key."
    fi
else
    info "$(uname -s): no code signing (the vault key is in the Secret Service, which has no per-binary access list)"
fi
version_out="$("$NEW_BIN" --version 2>&1)" || fail "\`$NEW_BIN --version\` did not run"
ok "staged $NEW_BIN ($version_out)"
fail_at stage

# --- 1'. --migrate: the folder move ------------------------------------------
if [[ "$MODE" == "migrate" ]]; then
    OLD_DIR="${HOME%/}/.yoink"
    KLUG_ROOT="${KLUG_HOME:-${HOME%/}/.klugutils}"
    KLUG_ROOT="${KLUG_ROOT%/}"
    NEW_DIR="$KLUG_ROOT/data/yoink"
    if [[ -n "${YOINK_DIR:-}" ]]; then
        fail "YOINK_DIR is set ($YOINK_DIR): the vault lives where it names; --migrate moves only ~/.yoink"
    fi
    if [[ "$SCRATCH" != "1" ]] && pgrep -x yoink >/dev/null 2>&1; then
        fail "yoink is running; quit it first (it would write the vault back to $OLD_DIR)"
    fi
    if [[ -d "$NEW_DIR" ]]; then
        if [[ -d "$OLD_DIR" && -z "$(find "$OLD_DIR" \( -type f -o -type l \) -print -quit 2>/dev/null)" ]]; then
            rm -rf "$OLD_DIR" && info "removed the empty leftover $OLD_DIR"
        elif [[ -e "$OLD_DIR" ]]; then
            fail "both $OLD_DIR and $NEW_DIR exist; nothing moved. Merge by hand, then run again"
        fi
        ok "already migrated: $NEW_DIR"
    else
        BACKUP="$(mktemp -d "${TMPDIR:-/tmp}/yoink-install.XXXXXX")"
        for d in "$KLUG_ROOT" "$KLUG_ROOT/data"; do
            if [[ ! -d "$d" ]]; then
                (umask 077; mkdir -p "$d") || fail "could not make $d"
                MADE+=("$d")
            fi
        done
        if [[ -e "$OLD_DIR" ]]; then
            mv "$OLD_DIR" "$NEW_DIR" || fail "could not rename $OLD_DIR to $NEW_DIR"
            MOVED=1
            ok "moved $OLD_DIR → $NEW_DIR"
            # A vault_path / db_path inside the old folder follows it.
            if [[ -f "$NEW_DIR/config.toml" ]] && grep -qF "$OLD_DIR/" "$NEW_DIR/config.toml"; then
                cp -p "$NEW_DIR/config.toml" "$BACKUP/config.toml"
                CONFIG_SAVED=1
                OLD_P="$OLD_DIR/" NEW_P="$NEW_DIR/" perl -pi -e 's/\Q$ENV{OLD_P}\E/$ENV{NEW_P}/g if /^\s*(vault_path|db_path)\s*=/' "$NEW_DIR/config.toml" \
                    || fail "could not rewrite $NEW_DIR/config.toml"
                ok "pointed config.toml at $NEW_DIR"
            fi
        else
            (umask 077; mkdir "$NEW_DIR") || fail "could not make $NEW_DIR"
            MADE+=("$NEW_DIR")
            info "no $OLD_DIR; made $NEW_DIR for a vault to come"
        fi
        migrate_fail_after rename
    fi
fi

# --- 2. where the vault is, as the new build sees it; the backup ------------
where_out="$("$NEW_BIN" store where 2>&1)" || { printf '%s\n' "$where_out" | sed 's/^/    /' >&2; fail "\`yoink store where\` did not run"; }
field() { printf '%s\n' "$where_out" | sed -n "s/^$1: //p" | head -1; }
DATA_DIR="$(field dir)"
STATE="$(field state)"
LEGACY_NOW="$(field legacy)"
[[ -n "$DATA_DIR" ]] || fail "the new build names no data folder"
info "the vault: $(field db) ($STATE; key account $(field account))"
if [[ "$MODE" == "migrate" && -d "$NEW_DIR" ]]; then
    [[ "$(cd "$DATA_DIR" 2>/dev/null && pwd -P)" == "$(cd "$NEW_DIR" && pwd -P)" ]] \
        || fail "the new build reads its vault from $DATA_DIR, not $NEW_DIR"
fi
if [[ "$STATE" == "legacy" && "$SCRATCH" != "1" ]] && pgrep -x yoink >/dev/null 2>&1; then
    fail "yoink is running; quit it first (a running 1.x yoink would write vault.yoink back after the migration)"
fi

[[ -n "$BACKUP" ]] || BACKUP="$(mktemp -d "${TMPDIR:-/tmp}/yoink-install.XXXXXX")"
chmod 700 "$BACKUP"
if [[ -d "$DATA_DIR" ]]; then
    cp -Rp "$DATA_DIR" "$BACKUP/data" || fail "could not back up $DATA_DIR"
    HAD_DATA=1
fi
case "$LEGACY_NOW" in
    "") ;;
    "$DATA_DIR"/*) ;;
    *)
        LEGACY="$LEGACY_NOW"
        cp -p "$LEGACY" "$BACKUP/legacy" || fail "could not back up $LEGACY"
        if [[ -e "$LEGACY.pre-2.0.0" ]]; then LEGACY_KEPT_BEFORE=1; fi
        ;;
esac
ok "backed up the vault folder to $BACKUP"
fail_at backup

# --- 3. a 1.x vault: migrate it (the master password, twice) ----------------
if [[ "$STATE" == "legacy" ]]; then
    echo
    info "Yoink 1.x vault: moving it to 2.0's vault.db + vault.key."
    info "It asks your master password twice; it becomes the transfer password."
    "$NEW_BIN" migrate || fail "the migration did not finish (vault.yoink is untouched)"
fi
fail_at migrate

# --- 4. this build reads the key (the one Keychain prompt) ------------------
echo
if [[ "$(uname -s)" == "Darwin" ]]; then
    info "the new build reads the vault key (a Keychain prompt may come now: Always Allow)…"
else
    info "the new build reads the vault key from the Secret Service…"
fi
unlock_rc=0
"$NEW_BIN" store unlock || unlock_rc=$?
[[ "$unlock_rc" == "0" ]] || fail "\`yoink store unlock\` did not open the vault"
fail_at unlock

# --- 5. swap ---------------------------------------------------------------
if [[ -e "$BIN" ]]; then
    mv -f "$BIN" "$PREV_BIN"
    HAD_BIN=1
fi
mv -f "$NEW_BIN" "$BIN"
SWAPPED=1
ok "installed $BIN"
fail_at swap
migrate_fail_after install

# --- 6. tighten: the data folder 0700, its files 0600 -----------------------
if [[ -d "$DATA_DIR" ]]; then
    chmod 700 "$DATA_DIR"
    find "$DATA_DIR" -maxdepth 1 -type f -exec chmod 600 {} +
fi

# --- 7. check --------------------------------------------------------------
status="$("$BIN" store status --json 2>/dev/null)" || fail "\`yoink store status --json\` did not run"
fail_at check
if [[ "$STATE" == "empty" ]]; then
    grep -q '"exists":false' <<<"$status" || fail "store status: $status"
    ok "no vault yet: \`yoink init\` makes one in $DATA_DIR"
else
    if ! grep -q '"key":"ok"' <<<"$status"; then
        printf '    %s\n' "$status" >&2
        fail "the installed yoink does not open the vault with its key"
    fi
    entries="$(sed -n 's/.*"entries":\([0-9]*\).*/\1/p' <<<"$status")"
    ok "the installed yoink opens the vault with its key ($entries entries)"
fi
ACTIVE=0

# --- 8. the 1.x copy in ~/.cargo/bin goes ----------------------------------
if [[ -e "$OLD_CARGO_BIN" ]] && ! [[ "$OLD_CARGO_BIN" -ef "$BIN" ]]; then
    old_dir_p="$(cd "$(dirname "$OLD_CARGO_BIN")" 2>/dev/null && pwd -P)"
    # A scratch run never touches the real home's ~/.cargo/bin/yoink.
    if [[ "$SCRATCH" == "1" && ( -z "$old_dir_p" || "$old_dir_p/" == "$REAL_HOME_P"/* ) ]]; then
        warn "not removing $OLD_CARGO_BIN: a scratch run leaves the real home alone"
    else
        if command -v cargo >/dev/null 2>&1 \
            && cargo uninstall --root "$OLD_CARGO_ROOT" yoink-desktop >/dev/null 2>&1; then
            ok "removed the 1.x yoink from $OLD_CARGO_ROOT/bin (cargo uninstall)"
        fi
        if [[ -e "$OLD_CARGO_BIN" ]]; then
            rm -f "$OLD_CARGO_BIN" && ok "removed the 1.x $OLD_CARGO_BIN"
        fi
    fi
fi
rm -rf "$BACKUP"
BACKUP=""

# --- 9. the one installed is the one `yoink` runs ---------------------------
if resolved="$(command -v yoink 2>/dev/null)" && [[ -n "$resolved" ]] && ! [[ "$resolved" -ef "$BIN" ]]; then
    warn "\`yoink\` on your PATH is not the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN"
fi
case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *) warn "$BIN_DIR is not on your PATH. Add it: export PATH=\"$BIN_DIR:\$PATH\"" ;;
esac
echo
if [[ "$MODE" == "migrate" && "$MOVED" == "1" ]]; then
    bold "yoink installed ($version_out); its vault is now in $NEW_DIR."
else
    bold "yoink installed ($version_out)."
fi
if [[ -n "$LEGACY" ]]; then
    echo "The 1.x vault stays where it was, renamed: $LEGACY.pre-2.0.0"
fi
if [[ "$HAD_BIN" == "1" ]]; then
    echo "The previous binary stays at $PREV_BIN."
fi
