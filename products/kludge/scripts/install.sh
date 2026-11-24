#!/usr/bin/env bash
# kludge install script.
#
# Two install modes:
#
#   default   Full install — build the release binary, install it,
#             print the next steps. Nothing is seeded: config lives in the
#             database, ~/.kludge/kludge.db is created the first time the
#             server starts, and unsaved documents use built-in defaults. A
#             pre-v3.8 ~/.kludge/*.toml is imported then, once, and moved
#             to ~/.kludge/imported/. Safe to re-run.
#
#   --upgrade Binary-only — install the binary and stop, without the
#             next-steps text. Pair with KLUDGE_BIN when running from a
#             release tarball.
#
#   --migrate (8.8.0; `klug migrate` runs it in place of --upgrade, once
#             per machine) --upgrade, moving the data dir ~/.kludge to
#             ~/.klugutils/data/kludge ($KLUG_HOME/data/kludge) on the way:
#             build; refuse a store whose Keychain account is hashed (it
#             would not open after the move); stop the server; rename the
#             folder (one rename, models/ with it); install as --upgrade
#             does (key proof, backup, restart) - the new server rewrites a
#             model_dir under ~/.kludge to the new folder; then check that
#             the store opens from the new folder, the socket answers and
#             the embedder still finds its model. On any failure: stop it,
#             rename the folder back (and the model path), put the previous
#             binary back, start the old server, exit 1. Run again after a
#             success, or with only the new folder there: --upgrade.
#
# The data dir (8.8.0): ~/.klugutils/data/kludge once that folder exists,
# else ~/.kludge - as kludge itself finds it (shared/klug-paths).
#
# Linux (8.10.0): the binary goes to ~/.local/bin as on macOS; the server
# still starts itself on the first `kludge` (no systemd unit). The store
# key lives in the Secret Service (gnome-keyring, KeePassXC, ...) under the
# Keychain's names (service dev.dhishumb.kludge, account db-key); with none
# on the session bus the install stops before anything changes. A fresh
# install writes the key there first (`db unlock --no-migrate`, read back);
# an upgrade's store steps are the macOS ones. No code signing (macOS
# only: one line says so). A plaintext store (Kludge before 7.0, e.g.
# 5.5.0) is the safe upgrade's first-upgrade path: a dry run, the key
# minted into the Secret Service and read back, an encrypted backup, the
# plaintext kept as kludge.db.rollback-6x until the new server is proven.
#
# The binary (7.1.1): $KLUDGE_BIN when set (release tarballs set it to
# ./kludge); otherwise this checkout is always built - `cargo build
# --release [--features ...]`, a no-op when the build is current - and the
# result must report the workspace version in Cargo.toml, or nothing is
# installed. A stale target/release/kludge is never reused.
#
# Features, in this order (one `features:` line says which and why):
#   1. --features <list>, then $KLUDGE_FEATURES, passed to cargo as given;
#   2. the features the last install recorded in ~/.kludge/install.json
#      (every install records them there, beside the checkout);
#   3. the default features.
#
# Override targets:
#   PREFIX=/usr/local      ./scripts/install.sh   # install to /usr/local/bin
#   ./scripts/install.sh --features agent-azure  # a build with the Azure agent
#   KLUDGE_FEATURES=agent-azure ./scripts/install.sh   # the same
#   KLUDGE_BIN=./kludge    ./scripts/install.sh --upgrade   # release-tarball flow
#   KLUDGE_SKIP_SERVER_STOP=1 ./scripts/install.sh # leave a running server alone
#   KLUDGE_KEEP_IMAGE_PROTOCOL=1 ./scripts/install.sh # don't touch image_protocol
#   ./scripts/install.sh --upgrade --yes   # restart without asking (no terminal)
#   ./scripts/install.sh --migrate --yes   # move to ~/.klugutils/data/kludge
#   SIGN_IDENTITY=klugutils-codesign ./scripts/install.sh   # sign with it
#                     (default: klugutils-codesign when it exists, else
#                     kludge-codesign; KLUDGE_CODESIGN_CERT wins over both)
#   KLUG_SCRATCH=1 HOME=/tmp/x PREFIX=/tmp/x/.local ./scripts/install.sh
#                     a scratch install (tests): an ad-hoc signature, no
#                     certificate made; refused when HOME is your real home
#   KLUG_MIGRATE_FAIL_AFTER=rename|install   --migrate fails there (tests)
#
# With a store (~/.kludge/kludge.db, or $KLUDGE_DB_PATH) the install is the
# safe upgrade (7.1): the new binary is staged and signed; `db unlock
# --dry-run` migrates a copy; `db unlock --no-migrate` gets the store key
# (macOS asks once: login password, Always Allow); `db backup` writes
# kludge.db.pre-<version>; running sessions are listed with what a
# restart loses and you are asked (default No; no terminal needs --yes);
# a plaintext 6.x store is then migrated in the foreground keeping
# kludge.db.rollback-6x, the binary installed, the server started and
# checked - and on any failure the old store and binary are put back.
# v3 fixed inline images on daemon clients, so the `image_protocol =
# "halfblocks"` workaround this project previously recommended is no
# longer needed. If your existing config still carries it, this script
# rewrites it to "auto" (announced, reversible, opt out with
# KLUDGE_KEEP_IMAGE_PROTOCOL=1). Any other explicit value is left alone.
#
# kludge runs a daemon (one server, N terminal clients). Installing a new
# binary while an old server is still running would leave the two
# speaking different protocol versions, so this script stops the running
# server for you. Sessions checkpoint on the way out, and the next
# `kludge` starts a fresh server automatically.
#
# Inside a release tarball:
#   tar xzf kludge-1.1.0-aarch64-apple-darwin.tar.gz
#   cd kludge-1.1.0-aarch64-apple-darwin
#   KLUDGE_BIN=./kludge ./scripts/install.sh           # full install for a new user
#   KLUDGE_BIN=./kludge ./scripts/install.sh --upgrade # binary-only for an existing user

set -euo pipefail

MODE="full"
ASSUME_YES=0
CLI_FEATURES=""
while (( $# > 0 )); do
    arg="$1"
    shift
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --migrate) MODE="migrate" ;;
        --full)    MODE="full" ;;
        --yes|-y)  ASSUME_YES=1 ;;
        --features)
            if (( $# == 0 )) || [[ -z "$1" ]]; then
                printf '\033[33m⚠\033[0m --features needs a list (see --help)\n' >&2
                exit 1
            fi
            CLI_FEATURES="$1"
            shift
            ;;
        --features=*)
            CLI_FEATURES="${arg#--features=}"
            if [[ -z "$CLI_FEATURES" ]]; then
                printf '\033[33m⚠\033[0m --features needs a list (see --help)\n' >&2
                exit 1
            fi
            ;;
        -h|--help)
            # The header comment, up to its first blank line.
            awk 'NR > 1 && /^$/ { exit } NR > 1' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
# The data dir (8.8.0; shared/klug-paths, crates/kludge-storage
# `default_data_dir`): ~/.klugutils/data/kludge ($KLUG_HOME/data/kludge)
# once that folder exists, else ~/.kludge.
LEGACY_DIR="$HOME/.kludge"
NEW_DIR="${KLUG_HOME:-$HOME/.klugutils}/data/kludge"
if [[ -d "$NEW_DIR" ]]; then
    KLUDGE_DIR="$NEW_DIR"
else
    KLUDGE_DIR="$LEGACY_DIR"
fi
# Only a pre-v3.8 install has this; the halfblocks migration below edits
# it before the new server imports it into the database.
LEGACY_CONFIG_FILE="$KLUDGE_DIR/config.toml"

# Where the store key lives, as the messages name it.
if [[ "$(uname -s)" == "Darwin" ]]; then
    KEY_STORE_NAME="Keychain"
else
    KEY_STORE_NAME="Secret Service"
fi

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# shellcheck source=scripts/install-lib.sh
source "$REPO_ROOT/scripts/install-lib.sh"

# This user's home from the password database (never $HOME): what the
# store's Keychain account is reckoned against (crates/kludge-storage
# key.rs). Empty when it cannot be found.
real_home_dir() {
    local u
    u="$(id -un 2>/dev/null)" || return 0
    [[ "$u" =~ ^[A-Za-z0-9._-]+$ ]] || return 0
    eval "printf '%s' ~$u"
}

# `cd <dir> && pwd -P`, empty when it does not exist.
canonical_dir() {
    (cd "$1" 2>/dev/null && pwd -P) || true
}

# A store kludge has not encrypted yet (6.x and older, e.g. Linux's 5.5.0):
# the plain SQLite header. Such a store has no key yet.
is_plaintext_store() {
    [[ "$(head -c 15 "$1" 2>/dev/null)" == "SQLite format 3" ]]
}

# KLUG_SCRATCH=1 (8.8.0): a scratch install for tests - an ad-hoc
# signature and no certificate (scripts/codesign-lib.sh); HOME and PREFIX
# come from the environment, and HOME must not be the real one.
if [[ "${KLUG_SCRATCH:-0}" == "1" ]]; then
    REAL_HOME="$(real_home_dir)"
    if [[ -z "$HOME" || -z "$REAL_HOME" || "$(canonical_dir "$HOME")" == "$(canonical_dir "$REAL_HOME")" ]]; then
        warn "KLUG_SCRATCH=1 needs a scratch HOME, not your real one (${REAL_HOME:-unknown}); nothing changed"
        exit 2
    fi
    info "KLUG_SCRATCH=1: a scratch install (HOME=$HOME, bin $BIN_DIR)"
fi

# 1. The binary: KLUDGE_BIN, else this checkout built (always: cargo is
# incremental) with the features select_features picks.
INSTALL_JSON="$KLUDGE_DIR/install.json"
select_features "$CLI_FEATURES" "$INSTALL_JSON"
BUILT=0
SOURCE_BIN=""
if [[ -n "${KLUDGE_BIN:-}" ]]; then
    # Accept either the binary itself or a directory containing it, so
    # both `KLUDGE_BIN=./kludge` and `KLUDGE_BIN=.` work from inside an
    # extracted release tarball.
    if [[ -d "$KLUDGE_BIN" ]]; then
        if [[ ! -x "$KLUDGE_BIN/kludge" ]]; then
            warn "KLUDGE_BIN=$KLUDGE_BIN is a directory but has no kludge binary in it"
            warn "(was the tarball extracted intact?)"
            exit 1
        fi
        SOURCE_BIN="$KLUDGE_BIN/kludge"
    elif [[ -x "$KLUDGE_BIN" ]]; then
        SOURCE_BIN="$KLUDGE_BIN"
    else
        warn "KLUDGE_BIN=$KLUDGE_BIN — not a directory or an executable file"
        exit 1
    fi
    info "using prebuilt binary at $SOURCE_BIN"
    # Its features are not known here: the last record is kept.
    if [[ -n "$CLI_FEATURES" || -n "${KLUDGE_FEATURES:-}" ]]; then
        warn "--features / KLUDGE_FEATURES do nothing with KLUDGE_BIN (nothing is built)"
    fi
    SELECTED_FEATURES="$(recorded_features "$INSTALL_JSON" || true)"
else
    if [[ "${SKIP_BUILD:-0}" == "1" ]]; then
        warn "SKIP_BUILD=1 only applies with KLUDGE_BIN; building this checkout"
    fi
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass KLUDGE_BIN=<path-to-kludge> to skip the build step"
        exit 1
    fi
    info "$(features_line)"
    info "building release binary (a no-op when it is current; a full build takes a few minutes)…"
    if [[ -n "$SELECTED_FEATURES" ]]; then
        cargo build --release --features "$SELECTED_FEATURES"
    else
        cargo build --release
    fi
    SOURCE_BIN="target/release/kludge"
    BUILT=1
    ok "built $SOURCE_BIN"
fi
if [[ ! -x "$SOURCE_BIN" ]]; then
    warn "binary not found at $SOURCE_BIN"
    exit 1
fi
# The binary must be this checkout's version (a tarball without
# Cargo.toml has nothing to compare against).
if (( BUILT )) || [[ -f "$REPO_ROOT/Cargo.toml" ]]; then
    check_built_version "$SOURCE_BIN" "$REPO_ROOT/Cargo.toml" || exit 1
fi

sign_binary() {
    # 2a. Sign with a stable identity (7.0): SIGN_IDENTITY, by default
    # klugutils-codesign when it exists, else kludge-codesign (8.8.0).
    # KLUDGE_SKIP_CODESIGN=1 / KLUDGE_CODESIGN_CERT=<name> / KLUG_SCRATCH=1:
    # see scripts/codesign-lib.sh.
    if [[ "$(uname -s)" != "Darwin" ]]; then
        info "code signing: macOS only (the Keychain trusts a signature); skipped here"
        return 0
    fi
    # shellcheck source=scripts/codesign-lib.sh
    source "$REPO_ROOT/scripts/codesign-lib.sh"
    if ! sign_for_keychain "$1"; then
        warn "kludge is NOT signed with a stable identity: the Keychain will ask"
        warn "before it hands kludge its store key, again after every rebuild"
    fi
}

# Put binary $1 back as $BIN_DIR/kludge: copied beside it, then renamed
# over it - a new file, never the installed one overwritten in place
# (macOS kills a binary whose file changed under its cached code
# signature: "Killed: 9" on the next run).
put_back_binary() {
    local tmp="$BIN_DIR/.kludge.restore.$$"
    cp -p "$1" "$tmp" && mv -f "$tmp" "$BIN_DIR/kludge"
}

link_kl() {
    # The second name: `kl` = `kludge`, `kl e` / `kl http` = a new session
    # on that tab. A relative link, so it follows the binary beside it.
    ln -sfn kludge "$BIN_DIR/kl"
    ok "installed $BIN_DIR/kl -> kludge"
}

# Mirrors crates/kludge-core/src/paths.rs: the data dir's run/ (8.8.0).
server_socket() {
    if [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
        printf '%s/kludge/server.sock' "$XDG_RUNTIME_DIR"
    else
        printf '%s/run/server.sock' "$KLUDGE_DIR"
    fi
}

# --- --migrate (8.8.0; docs/plans/klug-migrate.md in klugutils) -----------
#
# The steps around the safe upgrade below: 2 the preflight (nothing
# changes when it refuses), 3 stop the server, 4 rename the folder, 5 the
# model path (the new server rewrites it when it starts), 6 the safe
# upgrade, 7 the checks. From the rename on, MIGRATING=1 and an EXIT trap
# undoes the move on any failure ([migrate_rollback]).
MIGRATING=0         # 1 from the rename until the checks pass
MOVED=0             # 1 while the folder is at $NEW_DIR because of this run
NEW_INSTALLED=0     # 1 once the new binary is in $BIN_DIR
OLD_SERVER_RAN=0    # a server was running before the migrate
OLD_EMBED_STATE=""  # its embedder state (server status --json)
PREV_BIN=""         # a copy of the binary the migrate replaces
MIG_STAGE=""

# `stat`'s device number of a path itself (not following a symlink).
device_of() {
    if [[ "$(uname -s)" == "Darwin" ]]; then stat -f %d "$1"; else stat -c %d "$1"; fi
}

# The nearest existing ancestor of a path (the path itself when it exists).
existing_ancestor() {
    local p="$1"
    while [[ ! -e "$p" && "$p" != "/" && -n "$p" ]]; do p="$(dirname "$p")"; done
    printf '%s' "$p"
}

# A `"key": "value"` inside the `"<object>": {...}` of server status --json
# (one level, no nested object in it).
status_field() {
    tr -d '\n' | sed -n "s/.*\"$1\": *{[^}]*\"$2\": *\"\([^\"]*\)\".*/\1/p"
}

# 2. Nothing changes when any of these refuse.
migrate_preflight() {
    if [[ -n "${KLUDGE_DB_PATH:-}" ]]; then
        warn "--migrate moves $LEGACY_DIR; KLUDGE_DB_PATH=$KLUDGE_DB_PATH keeps the store elsewhere - unset it; nothing changed"
        exit 2
    fi
    if [[ -e "$NEW_DIR" && ! -d "$NEW_DIR" ]]; then
        warn "--migrate: $NEW_DIR is not a folder; nothing changed"
        exit 1
    fi
    if [[ -d "$NEW_DIR" ]]; then
        # (A symlink to a folder counts: a ~/.kludge symlink moves as one.)
        if [[ ! -e "$LEGACY_DIR" && ! -L "$LEGACY_DIR" ]]; then
            info "--migrate: kludge already uses $NEW_DIR; installing as --upgrade"
            MODE="upgrade"
            return
        fi
        if [[ -L "$NEW_DIR" || -n "$(ls -A "$NEW_DIR" 2>/dev/null)" ]]; then
            warn "--migrate: both $LEGACY_DIR and $NEW_DIR hold files; move one aside by hand; nothing changed"
            exit 1
        fi
        rmdir "$NEW_DIR"
        KLUDGE_DIR="$LEGACY_DIR"
    fi
    if [[ ! -e "$LEGACY_DIR" && ! -L "$LEGACY_DIR" ]]; then
        info "--migrate: no $LEGACY_DIR to move; installing into $NEW_DIR"
        (umask 077 && mkdir -p "$NEW_DIR")
        KLUDGE_DIR="$NEW_DIR"
        MODE="upgrade"
        return
    fi
    if [[ ! -d "$LEGACY_DIR" ]]; then
        warn "--migrate: $LEGACY_DIR is not a folder; nothing changed"
        exit 1
    fi
    # One rename, never a copy: the same filesystem.
    if [[ "$(device_of "$LEGACY_DIR")" != "$(device_of "$(existing_ancestor "$NEW_DIR")")" ]]; then
        warn "--migrate: $LEGACY_DIR and $NEW_DIR are on different filesystems (a rename would copy); nothing changed"
        exit 1
    fi
    # The store's Keychain account (crates/kludge-storage key.rs): db-key
    # only for the real folder, old or new, under the password database's
    # home, with neither KLUDGE_DB_PATH nor KLUG_HOME set; any other
    # folder's is a hash of its path, which the rename would change - the
    # moved store would look for another item and not open. A plaintext
    # store (8.10.0) has no key yet: it is minted after the move, under the
    # new folder's account, so any account will do.
    if [[ -e "$LEGACY_DIR/kludge.db" ]] && is_plaintext_store "$LEGACY_DIR/kludge.db"; then
        info "the store in $LEGACY_DIR is not encrypted yet: its key is made after the move"
    elif [[ -e "$LEGACY_DIR/kludge.db" && -z "${KLUDGE_TEST_DB_KEY:-}" ]]; then
        local real why=""
        real="$(real_home_dir)"
        if [[ -n "${KLUG_HOME:-}" ]]; then
            why="KLUG_HOME is set"
        elif [[ -z "$real" ]]; then
            why="no home for $(id -un) in the password database"
        elif [[ "$(canonical_dir "$HOME")" != "$(canonical_dir "$real")" ]]; then
            why="HOME=$HOME is not your home ($real)"
        fi
        if [[ -n "$why" ]]; then
            warn "--migrate: the store in $LEGACY_DIR is keyed under a hashed $KEY_STORE_NAME account ($why); after the move it would look for another item and not open. Nothing changed"
            exit 1
        fi
    elif [[ -n "${KLUDGE_TEST_DB_KEY:-}" ]]; then
        info "KLUDGE_TEST_DB_KEY is set: a debug build's test key opens the store whatever its account (tests)"
    fi
    ok "2. preflight: $LEGACY_DIR moves to $NEW_DIR (one rename)"
}

# 3 and 4: stop the server, keep the installed binary, rename.
migrate_move() {
    if [[ -S "$(server_socket)" ]]; then
        local listed=""
        if [[ -x "$BIN_DIR/kludge" ]]; then
            listed="$("$BIN_DIR/kludge" --list 2>/dev/null || true)"
        fi
        if [[ -n "$listed" && "$listed" != "no kludge sessions running" ]]; then
            printf '%s\n' "$listed"
            info "the migrate restarts the server: every session ends (unsaved editor buffers are lost)"
            if (( ASSUME_YES == 0 )); then
                if [[ ! -t 0 ]]; then
                    warn "--migrate: no terminal to ask 'restart now?' - rerun with --yes; nothing changed"
                    exit 1
                fi
                local answer=""
                read -r -p "restart now? any unsaved buffer(s) will be lost [y/N] " answer || answer=""
                case "$answer" in
                    y|Y|yes|YES) ;;
                    *) warn "--migrate: not restarted; nothing changed"; exit 1 ;;
                esac
            fi
        fi
        if [[ -x "$BIN_DIR/kludge" ]]; then
            OLD_EMBED_STATE="$("$BIN_DIR/kludge" server status --json 2>/dev/null | status_field embeddings state || true)"
        fi
        # As --upgrade's stop: `server stop` reads server.json, checks the
        # pid is kludge's and waits; it never speaks the protocol.
        if ! "$SOURCE_BIN" server stop >/dev/null 2>&1; then
            warn "--migrate: the server did not stop; nothing changed"
            exit 1
        fi
        OLD_SERVER_RAN=1
        ok "3. stopped the server"
    else
        ok "3. no server running"
    fi
    MIG_STAGE="$(mktemp -d "${TMPDIR:-/tmp}/kludge-migrate.XXXXXX")"
    chmod 700 "$MIG_STAGE"
    if [[ -x "$BIN_DIR/kludge" ]]; then
        PREV_BIN="$MIG_STAGE/kludge.prev"
        cp -p "$BIN_DIR/kludge" "$PREV_BIN"
    fi
    (umask 077 && mkdir -p "$(dirname "$NEW_DIR")")
    if [[ -e "$NEW_DIR" ]]; then
        # (mv would move the folder INTO it.)
        warn "--migrate: $NEW_DIR appeared meanwhile; nothing moved"
        migrate_start_old_server
        exit 1
    fi
    MIGRATING=1
    trap 'migrate_rollback_on_exit' EXIT
    if ! mv "$LEGACY_DIR" "$NEW_DIR"; then
        migrate_fail "4 (rename)" "$LEGACY_DIR could not be renamed to $NEW_DIR"
    fi
    MOVED=1
    KLUDGE_DIR="$NEW_DIR"
    ok "4. moved $LEGACY_DIR to $NEW_DIR (models/ with it)"
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "rename" ]]; then
        migrate_fail "4 (rename)" "KLUG_MIGRATE_FAIL_AFTER=rename (a test)"
    fi
    info "5. the model path: the new server rewrites a model_dir under $LEGACY_DIR to $NEW_DIR when it starts (checked at step 7)"
}

# Start the old server again when one ran before the migrate.
migrate_start_old_server() {
    (( OLD_SERVER_RAN )) || return 0
    [[ -x "$BIN_DIR/kludge" ]] || return 0
    # (`server status --json` is exit 1 with no server; without --json,
    # 0 either way.)
    if "$BIN_DIR/kludge" server status --json >/dev/null 2>&1; then
        return 0
    fi
    if "$BIN_DIR/kludge" server start >/dev/null 2>&1; then
        ok "the previous server is running"
    else
        warn "the previous server did not start: run kludge server start"
    fi
}

# Stop the server on the new folder and rename it back, with the config's
# paths: once the new binary $1 was installed (and so its server may have
# rewritten them), the store is opened once with it - crates/kludge-core
# data_move puts a model_dir back under ~/.kludge, which the previous
# binary knows nothing of. Safe to call twice. STORE and a safe upgrade's
# backup_path follow the folder.
migrate_move_back() {
    local newbin="${1:-}"
    (( MOVED )) || return 0
    (( NEW_INSTALLED )) || newbin=""
    if [[ -S "$(server_socket)" ]]; then
        "$BIN_DIR/kludge" server stop >/dev/null 2>&1 \
            || "$SOURCE_BIN" server stop >/dev/null 2>&1 \
            || warn "could not stop the server on $NEW_DIR"
    fi
    if [[ -e "$LEGACY_DIR" || -L "$LEGACY_DIR" ]]; then
        warn "$LEGACY_DIR exists again: $NEW_DIR is left where it is - move it back by hand"
        return 0
    fi
    if ! mv "$NEW_DIR" "$LEGACY_DIR"; then
        warn "could not move $NEW_DIR back to $LEGACY_DIR - move it back by hand"
        return 0
    fi
    MOVED=0
    KLUDGE_DIR="$LEGACY_DIR"
    STORE="$LEGACY_DIR/kludge.db"
    if [[ -n "${backup_path:-}" ]]; then
        backup_path="$LEGACY_DIR${backup_path#"$NEW_DIR"}"
    fi
    ok "moved $NEW_DIR back to $LEGACY_DIR"
    if [[ -n "$newbin" && -x "$newbin" && -s "$STORE" ]]; then
        if "$newbin" config list >/dev/null 2>"$MIG_STAGE/paths.err"; then
            ok "the config's paths are back under $LEGACY_DIR"
        else
            warn "the config's paths were not put back ($(tr '\n' ' ' <"$MIG_STAGE/paths.err")); a model_dir may still name $NEW_DIR"
        fi
    fi
}

# Undo everything this run did: the folder (and its paths), the binary,
# the old server. Runs from the EXIT trap while MIGRATING=1.
migrate_rollback() {
    set +e
    MIGRATING=0
    local newbin="$BIN_DIR/kludge"
    if [[ -n "${new:-}" && -x "${new:-}" ]]; then
        newbin="$new"
    fi
    migrate_move_back "$newbin"
    if (( NEW_INSTALLED )); then
        if [[ -n "$PREV_BIN" ]]; then
            if cmp -s "$PREV_BIN" "$BIN_DIR/kludge" || put_back_binary "$PREV_BIN"; then
                ok "the previous binary is back at $BIN_DIR/kludge"
            else
                warn "could not put the previous binary back ($PREV_BIN)"
            fi
        else
            info "there was no previous binary; the new one stays at $BIN_DIR/kludge (it reads $LEGACY_DIR)"
        fi
    fi
    migrate_start_old_server
    if (( MOVED == 0 )) && [[ -n "$MIG_STAGE" ]]; then
        rm -rf "$MIG_STAGE"
    fi
}

migrate_rollback_on_exit() {
    local rc=$?
    if (( MIGRATING )); then
        migrate_rollback
        (( rc == 0 )) && rc=1
        warn "--migrate failed and was undone: $LEGACY_DIR and the previous binary are back"
    fi
    exit "$rc"
}

# A failed step: say which and why; the EXIT trap undoes the migrate.
migrate_fail() {
    warn "--migrate stopped at step $1: $2"
    exit 1
}

# 7. The store opens from the new folder, the socket answers, the
# embedder finds its model, and no model_dir names the old folder.
migrate_check() {
    local bin="$BIN_DIR/kludge" json store state
    if [[ ! -s "$STORE" ]]; then
        ok "7. no store to check yet (the first start makes $STORE)"
        return 0
    fi
    "$bin" db list 2>/dev/null | grep '^store: encrypted' >/dev/null \
        || migrate_fail 7 "the store does not open from $NEW_DIR (kludge db list)"
    json="$("$bin" server status --json 2>/dev/null)" \
        || migrate_fail 7 "the server does not answer on $(server_socket)"
    store="$(printf '%s' "$json" | status_field store path)"
    [[ -n "$store" && "$(canonical_dir "$(dirname "$store")")" == "$(canonical_dir "$NEW_DIR")" ]] \
        || migrate_fail 7 "the server's store is ${store:-unknown}, not $NEW_DIR/kludge.db"
    state="$(printf '%s' "$json" | status_field embeddings state)"
    case "$state" in
        failed:*) migrate_fail 7 "the embedder failed: $state" ;;
        *"$LEGACY_DIR/"*) migrate_fail 7 "the embedder still looks in $LEGACY_DIR: $state" ;;
    esac
    if [[ "$state" == disabled:* && -n "$OLD_EMBED_STATE" && "$OLD_EMBED_STATE" != disabled:* ]]; then
        migrate_fail 7 "the embedder worked before ($OLD_EMBED_STATE) and is now $state"
    fi
    if "$bin" config export config 2>/dev/null \
        | grep -E '^[[:space:]]*model_dir[[:space:]]*=.*(~|'"$HOME"')/\.kludge(/|["'"'"'])' >/dev/null; then
        migrate_fail 7 "the config's model_dir still names $LEGACY_DIR"
    fi
    ok "7. the store opens from $NEW_DIR, the server answers, the embedder: ${state:-unknown}"
}

if [[ "$MODE" == "migrate" ]]; then
    migrate_preflight
fi
if [[ "$MODE" == "migrate" ]]; then
    migrate_move
fi

# The store the server opens; with one, the install is the safe upgrade.
STORE="${KLUDGE_DB_PATH:-$KLUDGE_DIR/kludge.db}"
SAFE_UPGRADE=0
[[ -s "$STORE" ]] && SAFE_UPGRADE=1

# --- The safe upgrade (7.1; Pluck's baseline section 2) --------------------
#
# Every abort names its step and why, and leaves the old server running
# unless the step says otherwise. Steps 7-10 of a plaintext (6.x) store's
# first upgrade can be undone exactly: the plaintext is kept as
# kludge.db.rollback-6x until the new server is proven.
abort_at() {
    warn "install stopped at step $1: $2"
    # --migrate: the EXIT trap moves the folder back and starts the old
    # server (nothing was installed before this step).
    exit 1
}

safe_upgrade() {
    local stage new old_copy new_version plaintext=0 backup_line backup_path
    mkdir -p "$BIN_DIR"
    stage="$(mktemp -d "${TMPDIR:-/tmp}/kludge-stage.XXXXXX")"
    chmod 700 "$stage"
    new="$stage/kludge"
    old_copy=""

    # 1. Stage and sign the new binary. A byte copy keeps its cdhash, so
    # the Keychain's "Always Allow" (step 3) carries to the installed copy.
    install -m 755 "$SOURCE_BIN" "$new"
    sign_binary "$new"
    new_version="$("$new" --version 2>/dev/null | awk '{print $NF}')"
    [[ -n "$new_version" ]] || abort_at "1 (stage)" "the new binary did not run ($new --version)"
    ok "1. staged kludge $new_version at $new"
    if is_plaintext_store "$STORE"; then
        plaintext=1
    fi

    # 2. A dry run: a copy migrated under a throwaway key; no Keychain.
    info "2. dry run of the store's conversion (a copy; nothing changes)"
    if ! "$new" db unlock --dry-run; then
        abort_at "2 (dry run)" "the new build could not convert a copy of the store; nothing has changed and the old server is untouched"
    fi

    # 3. The key, in the foreground: the one Keychain prompt. On Linux the
    # Secret Service: minted there for a plaintext store (written, read
    # back); a locked keyring may ask for its password.
    if [[ "$(uname -s)" == "Darwin" ]]; then
        info "macOS will ask once whether kludge may read its store key: enter your login password and choose Always Allow"
    else
        info "3. the store key: in the Secret Service (dev.dhishumb.kludge); a locked keyring may ask for its password"
    fi
    if ! "$new" db unlock --no-migrate; then
        abort_at "3 (store key)" "the new build cannot read the store key from the $KEY_STORE_NAME (denied, missing or failed); nothing has changed and the old server keeps running"
    fi

    # 4. A backup, encrypted under the store key.
    if ! backup_line="$("$new" db backup --tag "$new_version" --keep 2)"; then
        abort_at "4 (backup)" "kludge db backup failed; the old server keeps running"
    fi
    ok "4. $backup_line"
    backup_path="$(printf '%s' "$backup_line" | sed -n 's/^backup: \(.*\) ([0-9]* tables, [0-9]* rows)$/\1/p')"

    # 5. Running sessions end with the restart.
    if [[ -S "$(server_socket)" ]]; then
        local listed="" n_sessions=0
        if [[ -x "$BIN_DIR/kludge" ]]; then
            listed="$("$BIN_DIR/kludge" --list 2>/dev/null || true)"
        fi
        if [[ "$listed" != "no kludge sessions running" ]]; then
            if [[ -n "$listed" ]]; then
                n_sessions=$(( $(printf '%s\n' "$listed" | wc -l) - 1 ))
                printf '%s\n' "$listed"
            else
                info "a kludge server is running; its sessions could not be listed"
            fi
            info "the restart ends every session (${n_sessions} listed, detached ones too):"
            info "  kept: files on disk; each project's open-file list (opening a file there"
            info "        reopens them); the HTTP tab's unsaved request edits; profiles, notes,"
            info "        history and everything else in the store"
            info "  lost: UNSAVED EDITOR BUFFERS (kludge cannot count them: save them first),"
            info "        the chat transcript (unless !save'd), the inline terminal and its"
            info "        programs, split layouts, and the sessions themselves"
            if (( ASSUME_YES == 0 )); then
                if [[ ! -t 0 ]]; then
                    abort_at "5 (sessions)" "no terminal to ask 'restart now?' - rerun with --yes; the new binary is staged at $new and the old server keeps running"
                fi
                local answer=""
                read -r -p "restart now? any unsaved buffer(s) will be lost [y/N] " answer || answer=""
                case "$answer" in
                    y|Y|yes|YES) ;;
                    *) abort_at "5 (sessions)" "not restarted; the new binary is staged at $new and the old server keeps running" ;;
                esac
            fi
        fi
    fi

    # Keep the installed binary, to put back on a failure.
    if [[ -x "$BIN_DIR/kludge" ]]; then
        old_copy="$stage/kludge.old"
        cp -p "$BIN_DIR/kludge" "$old_copy"
    fi

    restore_plaintext() {
        # 12. Undo steps 7-10 of a first (plaintext) upgrade.
        warn "the upgrade failed at step $1: $2 - putting the old store and binary back"
        "$new" server stop >/dev/null 2>&1 || true
        # --migrate: the folder back first, so what follows works on it.
        # No binary opens the store here: the plaintext coming back never
        # had its paths moved (that copy predates the new server), and an
        # opener would encrypt it.
        migrate_move_back ""
        local kept=""
        if [[ -f "$STORE.rollback-6x" ]]; then
            if [[ -f "$STORE" ]]; then
                mv "$STORE" "$STORE.failed-$new_version"
                for s in -wal -shm; do
                    if [[ -e "$STORE$s" ]]; then
                        mv "$STORE$s" "$STORE.failed-$new_version$s"
                    fi
                done
                kept="$STORE.failed-$new_version (the encrypted attempt)"
            fi
            mv "$STORE.rollback-6x" "$STORE"
            ok "the plaintext store is back at $STORE"
        else
            info "the store was not converted; it is as it was"
        fi
        if [[ -n "$old_copy" ]]; then
            put_back_binary "$old_copy"
            ok "the previous binary is back at $BIN_DIR/kludge"
            "$BIN_DIR/kludge" server start >/dev/null 2>&1 \
                && ok "the previous server is running" \
                || warn "the previous server did not start: run kludge server start"
        fi
        warn "kept: ${kept:-nothing new}; the backup ${backup_path:-(none)}; the new binary $new"
        exit 1
    }

    restore_encrypted() {
        # A later (7.x -> 7.x) upgrade: the previous binary, and the backup
        # when the previous binary cannot read the store any more.
        warn "the upgrade failed at step $1: $2 - putting the previous binary back"
        "$BIN_DIR/kludge" server stop >/dev/null 2>&1 || true
        # --migrate: the folder back first, so what follows works on it.
        migrate_move_back "$new"
        if [[ -n "$old_copy" ]]; then
            put_back_binary "$old_copy"
            if ! "$BIN_DIR/kludge" db list >/dev/null 2>&1 && [[ -n "$backup_path" && -f "$backup_path" ]]; then
                mv "$STORE" "$STORE.failed-$new_version"
                cp -p "$backup_path" "$STORE"
                ok "the store is back from $backup_path (the failed one kept as $STORE.failed-$new_version)"
            fi
            "$BIN_DIR/kludge" server start >/dev/null 2>&1 \
                && ok "the previous server is running" \
                || warn "the previous server did not start: run kludge server start"
        fi
        warn "kept: the backup ${backup_path:-(none)}; the new binary $new"
        exit 1
    }

    post_check() {
        # 10. The new server answers and the store is encrypted.
        if [[ "${KLUDGE_INSTALL_TEST_FAIL_POSTCHECK:-0}" == "1" ]]; then
            return 1 # the dry harness's simulated failure
        fi
        "$BIN_DIR/kludge" db list 2>/dev/null | grep '^store: encrypted' >/dev/null || return 1
        "$BIN_DIR/kludge" server status >/dev/null 2>&1 || return 1
    }

    if (( plaintext )); then
        # 6. Stop the old server (it cannot read what step 7 writes).
        if [[ -S "$(server_socket)" ]]; then
            "$new" server stop >/dev/null 2>&1 || abort_at "6 (stop)" "the old server did not stop; nothing has changed"
            ok "6. stopped the old server"
        fi
        # 7. The conversion, in the foreground, keeping the plaintext.
        info "7. encrypting the store (the plaintext kept as $STORE.rollback-6x until the new server is proven)"
        "$new" db unlock --keep-rollback || restore_plaintext 7 "the conversion failed"
        # 8. Install.
        install -m 755 "$new" "$BIN_DIR/kludge" || restore_plaintext 8 "the binary could not be installed"
        NEW_INSTALLED=1
        ok "8. installed $BIN_DIR/kludge"
        link_kl
        # 9. Start (the key crosses on --key-fd from this foreground).
        "$BIN_DIR/kludge" server start >/dev/null || restore_plaintext 9 "the new server did not start"
        post_check || restore_plaintext 10 "the post-check failed (db list: store: encrypted, server status)"
        ok "10. the new server answers and the store is encrypted"
        # 11. Proven: drop the plaintext copy and the lance.bak-* dirs.
        "$BIN_DIR/kludge" db unlock --drop-rollback || warn "kludge db unlock --drop-rollback failed; run it again later"
    else
        # 6. Install, then restart (the key crosses on --key-fd).
        install -m 755 "$new" "$BIN_DIR/kludge"
        NEW_INSTALLED=1
        ok "6. installed $BIN_DIR/kludge"
        link_kl
        if [[ -S "$(server_socket)" ]]; then
            "$BIN_DIR/kludge" server restart >/dev/null || restore_encrypted 6 "the new server did not start"
        else
            "$BIN_DIR/kludge" server start >/dev/null || restore_encrypted 6 "the new server did not start"
        fi
        post_check || restore_encrypted 7 "the post-check failed (db list: store: encrypted, server status)"
        ok "7. the new server answers and the store is encrypted"
    fi
    rm -rf "$stage"
}

# 2. Install binary.
if (( SAFE_UPGRADE )); then
    safe_upgrade
else
    # Linux (8.10.0): the store key first - minted into the Secret Service
    # and read back - so a box with none stops here, nothing installed, not
    # at the first start.
    if [[ "$(uname -s)" != "Darwin" ]]; then
        if ! "$SOURCE_BIN" db unlock --no-migrate; then
            warn "install stopped: kludge keeps its store key in the Secret Service and could not keep it there (above)."
            warn "Start one (gnome-keyring with --components=secrets, unlocked at login; or KeePassXC) and run the install again. Nothing was installed."
            exit 1
        fi
    fi
    mkdir -p "$BIN_DIR"
    install -m 755 "$SOURCE_BIN" "$BIN_DIR/kludge"
    NEW_INSTALLED=1
    ok "installed $BIN_DIR/kludge"
    sign_binary "$BIN_DIR/kludge"
    link_kl
fi

# 7. --migrate: the checks, then it is done (the trap stands down).
if (( MIGRATING )); then
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "install" ]]; then
        migrate_fail "6 (install)" "KLUG_MIGRATE_FAIL_AFTER=install (a test)"
    fi
    migrate_check
    MIGRATING=0
    trap - EXIT
    [[ -n "$MIG_STAGE" ]] && rm -rf "$MIG_STAGE"
    ok "migrated: kludge's data dir is $NEW_DIR"
fi

# 2b. Record the checkout this install came from, for the server's daily
# update check (`[ui] update_check`: `git ls-remote --tags` against this
# checkout's origin; `kludge --check-update` asks now), and the features
# it was built with, for the next install (7.1.1). Only a git checkout is
# recorded - a release tarball has no remote to ask, nor a build whose
# features to keep, so it leaves an earlier record alone.
if [[ -e "$REPO_ROOT/.git" ]]; then
    mkdir -p "$KLUDGE_DIR"
    write_install_json "$INSTALL_JSON" "$REPO_ROOT" "$SELECTED_FEATURES"
    ok "recorded the checkout and its features in $INSTALL_JSON"
fi

# 3a. Stop a server left running by the previous install.
#
# kludge is a daemon plus thin clients, and the two handshake on a
# protocol version. A server still running the old binary refuses the
# new client outright ("run kludge server restart") — correct, but a
# lousy first impression right after an install. Stopping it here means
# the next `kludge` just spawns a fresh one.
#
# Safe to do with the *new* binary: `server stop` reads the pid from
# ~/.kludge/run/server.json and sends SIGTERM, so it never speaks the
# protocol and can't mismatch. Sessions checkpoint on the way out.
#
# Gated on the socket actually existing, so this is a no-op on a fresh
# machine and when upgrading from a pre-daemon kludge (which never
# created one).
stop_running_server() {
    if [[ "${KLUDGE_SKIP_SERVER_STOP:-0}" == "1" ]]; then
        info "KLUDGE_SKIP_SERVER_STOP=1 — leaving any running server alone"
        return
    fi
    local sock
    sock="$(server_socket)"
    [[ -S "$sock" ]] || return 0

    info "a kludge server is running — stopping it so the new binary takes over"
    if "$BIN_DIR/kludge" server stop >/dev/null 2>&1; then
        ok "stopped the running kludge server"
    else
        warn "couldn't stop the running server automatically"
        warn "run \`kludge server restart\` before attaching, or you'll get a"
        warn "protocol-mismatch refusal from the old daemon"
    fi
}
# With a store, the safe upgrade above stopped / restarted the server and
# ran the one Keychain prompt (`db unlock --no-migrate`, step 3): a
# self-signed rebuild has a new cdhash, which the Keychain item's
# partition list does not name, and the server never waits on a prompt.
(( SAFE_UPGRADE )) || stop_running_server

# 3a2. Retire the `image_protocol = "halfblocks"` workaround.
#
# Inline images were blank on daemon clients until v3 (ratatui's diff
# dropped the image's skip cells before they reached the wire), and the
# fix INSTALL.md / the changelog recommended was to force halfblocks.
# That's now undoing our own advice, so an upgrade clears it back to
# "auto". Narrow on purpose: only the exact halfblocks value is
# touched — a deliberate "kitty"/"sixel"/"iterm2" choice is never
# changed — and KLUDGE_KEEP_IMAGE_PROTOCOL=1 skips it entirely.
#
# Since v3.8 the config lives in the database, so this only ever finds a
# legacy file an upgrade from <= v3.7 left behind — edited here, then
# imported by the new server on its first start.
migrate_image_protocol() {
    [[ "${KLUDGE_KEEP_IMAGE_PROTOCOL:-0}" == "1" ]] && return 0
    local CONFIG_FILE="$LEGACY_CONFIG_FILE"
    [[ -f "$CONFIG_FILE" ]] || return 0
    # Match `image_protocol = "halfblocks"` with any surrounding
    # whitespace; leave commented lines and other values untouched.
    if grep -Eq '^[[:space:]]*image_protocol[[:space:]]*=[[:space:]]*"halfblocks"' "$CONFIG_FILE"; then
        # In-place, portable across GNU/BSD sed (no -i arg differences):
        # write to a temp and move back, preserving the rest verbatim.
        local tmp
        tmp="$(mktemp)"
        sed -E 's/^([[:space:]]*image_protocol[[:space:]]*=[[:space:]]*)"halfblocks"/\1"auto"/' \
            "$CONFIG_FILE" > "$tmp" && mv "$tmp" "$CONFIG_FILE"
        ok "image_protocol: halfblocks → auto (v3 renders images on daemon clients)"
        info "  keep halfblocks? \`kludge config edit\` after the first start, or KLUDGE_KEEP_IMAGE_PROTOCOL=1"
    fi
}
migrate_image_protocol

# 3b. Smoke-test the freshly-installed binary. `--version` is a pure
# `println!` — no store / tokio / TUI bring-up — so a clean exit
# confirms the binary spawns end-to-end.
if version_out="$("$BIN_DIR/kludge" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$BIN_DIR/kludge --version\` did not run cleanly"
fi

# 4. Upgrade mode (and a finished --migrate) stops here.
if [[ "$MODE" == "upgrade" || "$MODE" == "migrate" ]]; then
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *)
            echo
            warn "$BIN_DIR is not on your PATH. Add it:"
            echo "    export PATH=\"$BIN_DIR:\$PATH\""
            ;;
    esac
    echo
    if [[ "$MODE" == "migrate" ]]; then
        bold "kludge upgraded and moved to $KLUDGE_DIR."
    else
        bold "kludge upgraded."
    fi
    echo "Run \`kludge\` to attach — a server on the new binary starts automatically."
    if [[ ! -e "$KLUDGE_DIR/kludge.db" ]] && [[ -d "$KLUDGE_DIR/lance" || -f "$KLUDGE_DIR/db/conf" ]]; then
        echo
        warn "This build no longer reads the old store in $KLUDGE_DIR (lance/ or db/)"
        echo "and will not start over it. Install v6.0.1 once to convert it"
        echo "(git checkout v6.0.1 && ./scripts/install.sh --upgrade && kludge server start;"
        echo "a sled db/ also needs \`kludge migrate-sled\`), then upgrade again."
    fi
    exit 0
fi

# 5. Nothing to seed: the server creates ~/.kludge/kludge.db on its first
# start, unsaved config documents use built-in defaults (and a pre-v3.8
# ~/.kludge/*.toml once, moving the files to ~/.kludge/imported/). A 3.x
# ~/.kludge/lance/ (or a pre-v2 sled ~/.kludge/db/) is converted only by
# v6.0.1; this build refuses to start over one with no kludge.db.

# 6. Tell the user what to do next.
echo
bold "kludge installed."
echo

case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *)
        warn "$BIN_DIR is not on your PATH. Add it:"
        echo "    export PATH=\"$BIN_DIR:\$PATH\""
        echo
        ;;
esac

cat <<EOF
Next steps:

  - Try it:               kludge          (attaches a client; starts the
                                           server on first run)
  - Sessions:             kludge --list
                          kludge --attach <id>    reattach after a terminal dies
  - The daemon:           kludge server status | stop | restart
                          kludge --standalone     one-off, no server
  - Edit your config:     kludge config edit            (\$EDITOR; validated)
                          kludge config list | export [doc] | import <doc> <file>
                          through a running server, import / edit reload it
                          for you; otherwise \`!reload\` in the chat pane
  - Set up a real chat agent, a routing strategy or coder-loop rules:
      see docs/guides/agents.md, docs/guides/chat.md and docs/guides/rules.md
  - Configure repos for the Git tab:
      set [git] repos = [...] with \`kludge config edit\`
  - Optional helpers (auto-detected):
      fzf · fd · rg          — Files-tab fuzzy search (f / /)
      rust-analyzer / gopls / pyright-langserver / typescript-language-server
                              — Editor LSP completion + hover + diagnostics
      gh                     — Git tab PR popup (H key)
      ollama + nomic-embed-text — !index repo RAG for the chat coder loop

kludge runs one server and a thin client per terminal, Emacs-style.
Ten terminals share one database, one language server per project and
one chat conversation — and a session outlives the terminal it was
launched from, so a closed or crashed terminal reattaches with
\`kludge --attach\`.

Layout under $KLUDGE_DIR (created on first run):
  kludge.db            the database (SQLCipher, keyed from the $KEY_STORE_NAME item
                       dev.dhishumb.kludge / db-key): config documents
                       (config, keymaps, debug, rules, profile:<name>) with
                       history, HTTP collections, transcripts, workspaces,
                       the index. \`kludge db export\` moves it to a new Mac
  models/              bundled embedding model (\`kludge fetch-models\`)
  run/                 server socket + pid (0700; \$XDG_RUNTIME_DIR/kludge
                       instead when your platform sets it)
  server.log           daemon stdout/stderr — first place to look if
                       \`kludge\` can't reach a server it just started
  imported/            pre-v3.8 *.toml files, moved here after import
                       (7.0: everything here is 0700 / 0600; the encryption
                       on first start removes any lance.bak-<time>/ copy)

Uninstall: kludge server stop && rm $BIN_DIR/kludge $BIN_DIR/kl
           (and $KLUDGE_DIR if you want a clean slate)
EOF
