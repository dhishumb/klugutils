#!/usr/bin/env bash
# The scratch-HOME test of `scripts/install.sh --migrate` (8.8.0; wave 2 of
# klugutils' docs/plans/klug-migrate.md). Nothing outside one scratch dir
# is touched: HOME, KLUG_HOME, PREFIX and XDG_RUNTIME_DIR are under it;
# KLUG_SCRATCH=1 (an ad-hoc signature, no certificate, refused on the real
# HOME); debug builds on the public test key (KLUDGE_TEST_DB_KEY), so no
# Keychain call; DHISHUMB_RECOVERY_PUB empty, so no recovery recipient is
# read. The user's server, ~/.kludge, ~/.klugutils and ~/.config/dhishumb
# are never reached.
#
#   ./scripts/test-migrate.sh [--socket-in-data-dir]
#
# --socket-in-data-dir leaves XDG_RUNTIME_DIR unset, so the socket lives in
# the data dir's run/ and moves with it (when the scratch path is short
# enough for a socket); by default XDG_RUNTIME_DIR is a scratch dir.
#
# Binaries (debug builds - a release build ignores the test key):
#   KLUDGE_NEW_BIN  the build --migrate installs (default: this checkout,
#                   `cargo build -p kludge-core --bin kludge`)
#   KLUDGE_OLD_BIN  the build installed before (default: the new one). A
#                   build of the previous release makes the old folder
#                   exactly as it is today and shows the rollback put that
#                   binary back.
#
# The checks:
#   1. the old layout, made by the old binary: ~/.kludge/kludge.db holding
#      a collection `mig`, a fake models/ folder, the config's
#      model_dir = "~/.kludge/models", the old server running;
#   2. KLUG_MIGRATE_FAIL_AFTER=rename: exit 1, ~/.kludge back and no
#      data/kludge, the old binary, the old server answering on ~/.kludge's
#      store, the collection and model_dir as they were;
#   3. KLUG_MIGRATE_FAIL_AFTER=install (the new server ran and rewrote
#      model_dir): the same, model_dir back to "~/.kludge/models";
#   4. --migrate: exit 0, ~/.kludge gone, data/kludge holding the store and
#      models/, the new binary, its server's store in data/kludge, the
#      collection read from it, model_dir "~/.klugutils/data/kludge/models"
#      (the server log says so), the embedder finds model.onnx;
#   5. --migrate again: exit 0, nothing moved, the collection still there.
# At the end every kludge process it started is stopped (`ps` checked) and
# the scratch dir removed. Exit 0 when every check passes.

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SOCKET_IN_DATA_DIR=0
for a in "$@"; do
    case "$a" in
        --socket-in-data-dir) SOCKET_IN_DATA_DIR=1 ;;
        -h|--help) awk 'NR > 1 && /^$/ { exit } NR > 1' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "test-migrate: unknown arg $a" >&2; exit 2 ;;
    esac
done

PASSED=0
FAILED=0
pass() { PASSED=$((PASSED + 1)); printf '  ok   %s\n' "$1"; }
fail() { FAILED=$((FAILED + 1)); printf '  FAIL %s\n' "$1" >&2; }
check() {
    # check <name> <command...>: passes when the command exits 0.
    local name="$1"
    shift
    if "$@" >/dev/null 2>&1; then pass "$name"; else fail "$name"; fi
}
section() { printf '\n== %s\n' "$*"; }

# --- the binaries ----------------------------------------------------------
NEW_SRC="${KLUDGE_NEW_BIN:-}"
if [[ -z "$NEW_SRC" ]]; then
    echo "test-migrate: building this checkout (debug)"
    (cd "$REPO_ROOT" && CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo build -q -p kludge-core --bin kludge) || exit 1
    NEW_SRC="$REPO_ROOT/target/debug/kludge"
fi
OLD_SRC="${KLUDGE_OLD_BIN:-$NEW_SRC}"
for b in "$NEW_SRC" "$OLD_SRC"; do
    [[ -x "$b" ]] || { echo "test-migrate: no binary at $b" >&2; exit 2; }
done

# --- the scratch -----------------------------------------------------------
base="${TMPDIR:-/tmp}"
base="${base%/}"
S="$(mktemp -d "$base/kmig.XXXXXX")" || exit 1
S="$(cd "$S" && pwd -P)"
mkdir -p "$S/bins"
cp "$NEW_SRC" "$S/bins/new"
cp "$OLD_SRC" "$S/bins/old"
NEW="$S/bins/new"
OLD="$S/bins/old"

export HOME="$S/h"
export KLUG_HOME="$HOME/.klugutils"
export PREFIX="$HOME/.local"
export PLY_STATE_DIR="$S/ply"
export KLUG_SCRATCH=1
export KLUDGE_TEST_DB_KEY=6b6c756467652074657374206b6579202d206e6f742061207365637265742121
export DHISHUMB_RECOVERY_PUB=""
unset KLUDGE_DB_PATH KLUDGE_CONFIG_PATH KLUDGE_DEBUG_CONFIG KLUDGE_RULES_PATH \
    KLUDGE_MODELS_DIR KLUDGE_SLM_DIR KLUDGE_FEATURES KLUDGE_CODESIGN_CERT \
    SIGN_IDENTITY KLUDGE_SKIP_SERVER_STOP KLUDGE_SKIP_CODESIGN KLUG_MIGRATE_FAIL_AFTER \
    KLUDGE_PROFILE
OLD_DIR="$HOME/.kludge"
NEW_DIR="$KLUG_HOME/data/kludge"
BIN="$PREFIX/bin/kludge"
if (( SOCKET_IN_DATA_DIR )); then
    unset XDG_RUNTIME_DIR
    SOCK_OLD="$OLD_DIR/run/server.sock"
    SOCK_NEW="$NEW_DIR/run/server.sock"
    if (( ${#SOCK_NEW} + 1 > 104 )); then
        echo "test-migrate: $SOCK_NEW is too long for a socket; set TMPDIR to a shorter dir" >&2
        rm -rf "$S"
        exit 2
    fi
else
    export XDG_RUNTIME_DIR="$S/r"
    SOCK_OLD="$XDG_RUNTIME_DIR/kludge/server.sock"
    SOCK_NEW="$SOCK_OLD"
fi
REAL_HOME="$(eval "printf '%s' ~$(id -un)")"
case "$S" in
    "$REAL_HOME/.kludge"*|"$REAL_HOME/.klugutils"*)
        echo "test-migrate: the scratch dir is in a real data dir" >&2; exit 2 ;;
esac

# Stop every kludge this test started: the server through each binary
# (scratch env), then anything still running from the scratch dir.
cleanup() {
    local rc=$?
    for b in "$BIN" "$NEW" "$OLD"; do
        [[ -x "$b" ]] && "$b" server stop </dev/null >/dev/null 2>&1
    done
    local left
    left="$(pgrep -f "$S/" 2>/dev/null || true)"
    if [[ -n "$left" ]]; then
        echo "test-migrate: stopping leftover scratch processes: $left" >&2
        # shellcheck disable=SC2086
        kill $left 2>/dev/null
        sleep 1
    fi
    left="$(pgrep -f "$S/" 2>/dev/null || true)"
    if [[ -n "$left" ]]; then
        echo "test-migrate: STILL RUNNING from $S: $left" >&2
        rc=1
    else
        echo "ps: no process from the scratch dir is left"
    fi
    rm -rf "$S"
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

echo "scratch: $S"
echo "socket:  $SOCK_OLD -> $SOCK_NEW"
echo "old:     $("$OLD" --version | awk '{print $NF}')  new: $("$NEW" --version | awk '{print $NF}')"

CONFIG_LINE_OLD='model_dir = "~/.kludge/models"  # moved by klug migrate'
CONFIG_LINE_NEW='model_dir = "~/.klugutils/data/kludge/models"  # moved by klug migrate'

# The old layout, made by the old binary, with its server running.
make_old_layout() {
    "$BIN" server stop </dev/null >/dev/null 2>&1
    rm -rf "$HOME"
    mkdir -p "$HOME" "$PREFIX/bin" "$PLY_STATE_DIR"
    if [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
        mkdir -p "$XDG_RUNTIME_DIR"
        chmod 700 "$XDG_RUNTIME_DIR"
    fi
    cp "$OLD" "$BIN"
    cp "$OLD" "$S/bins/old.installed"
    "$BIN" http import --curl "curl -X POST https://example.invalid/api/v1/items -d '{\"a\":1}'" \
        --collection mig </dev/null >/dev/null 2>&1 || return 1
    local m="$OLD_DIR/models/bge-small-en-v1.5" f
    mkdir -p "$m"
    for f in model.onnx tokenizer.json tokenizer_config.json special_tokens_map.json; do
        printf 'not a real model' >"$m/$f"
    done
    printf '{"hidden_size": 384}' >"$m/config.json"
    printf '# scratch config\n[router.embeddings]\nbackend = "bundled"\nmodel = "bge-small-en-v1.5"\n\n[router.embeddings.bundled]\n%s\n' \
        "$CONFIG_LINE_OLD" >"$S/config.toml"
    "$BIN" config import config "$S/config.toml" </dev/null >/dev/null 2>&1 || return 1
    "$BIN" server start </dev/null >/dev/null 2>&1 || return 1
    [[ -S "$SOCK_OLD" ]]
}

# `"key": "value"` inside `"<object>": {...}` of server status --json.
status_field() {
    tr -d '\n' | sed -n "s/.*\"$1\": *{[^}]*\"$2\": *\"\\([^\"]*\\)\".*/\\1/p"
}

run_migrate() {
    # run_migrate <log> [FAIL_AFTER]: install.sh --migrate --yes; its exit code.
    local log="$1" fail_after="${2:-}"
    (
        cd "$REPO_ROOT" || exit 1
        if [[ -n "$fail_after" ]]; then export KLUG_MIGRATE_FAIL_AFTER="$fail_after"; fi
        KLUDGE_BIN="$NEW" ./scripts/install.sh --migrate --yes </dev/null
    ) >"$log" 2>&1
}

has_collection() { "$BIN" http ls --json </dev/null 2>/dev/null | grep -q '"collection": "mig"'; }
config_has() { "$BIN" config export config </dev/null 2>/dev/null | grep -qxF "$1"; }
store_dir_is() {
    local p
    p="$("$BIN" server status --json </dev/null 2>/dev/null | status_field store path)"
    [[ -n "$p" && "$(cd "$(dirname "$p")" 2>/dev/null && pwd -P)" == "$(cd "$1" 2>/dev/null && pwd -P)" ]]
}
embed_state_is() {
    [[ "$("$BIN" server status --json </dev/null 2>/dev/null | status_field embeddings state)" == "$1" ]]
}
installed_is() { cmp -s "$BIN" "$1"; }
installed_is_new() {
    # The new build's version and, when the old build differs, not the old.
    [[ "$("$BIN" --version 2>/dev/null | awk '{print $NF}')" == "$("$NEW" --version | awk '{print $NF}')" ]] \
        && { cmp -s "$OLD" "$NEW" || ! cmp -s "$BIN" "$S/bins/old.installed"; }
}
no_keychain_item() {
    # The account of a scratch data dir (crates/kludge-storage key.rs) has
    # no Keychain item: the test key never reached the Keychain. Metadata
    # only, and never the account `db-key`.
    [[ "$(uname -s)" == "Darwin" ]] || return 0
    local acct
    acct="db-key-$(printf '%s' "$1" | shasum -a 256 | cut -c1-12)"
    [[ "$acct" != "db-key" ]] || return 1
    ! security find-generic-password -s dev.dhishumb.kludge -a "$acct" >/dev/null 2>&1
}

rolled_back() {
    # The checks after an injected failure.
    local tag="$1"
    check "$tag: ~/.kludge is back" test -f "$OLD_DIR/kludge.db"
    check "$tag: no data/kludge" test ! -e "$NEW_DIR"
    check "$tag: models/ is back in ~/.kludge" test -f "$OLD_DIR/models/bge-small-en-v1.5/model.onnx"
    check "$tag: the previous binary is installed" installed_is "$S/bins/old.installed"
    check "$tag: the old server answers" test -S "$SOCK_OLD"
    check "$tag: ... on ~/.kludge's store" store_dir_is "$OLD_DIR"
    check "$tag: the collection reads" has_collection
    check "$tag: model_dir is ~/.kludge/models" config_has "$CONFIG_LINE_OLD"
    check "$tag: the embedder finds its model" embed_state_is unloaded
}

# --- 1. the old layout ---------------------------------------------------
section "1. the old layout, made by the old binary"
if make_old_layout; then pass "made: ~/.kludge with collection mig, models/, model_dir, a server"; else fail "make the old layout"; exit 1; fi
check "the old server's store is ~/.kludge" store_dir_is "$OLD_DIR"
check "the collection reads" has_collection
check "the embedder finds its model before the move" embed_state_is unloaded

# --- 2. a failure after the rename ---------------------------------------
section "2. KLUG_MIGRATE_FAIL_AFTER=rename"
run_migrate "$S/run-rename.log" rename
rc=$?
if (( rc == 1 )); then pass "exit 1"; else fail "exit $rc (want 1)"; fi
check "it said it was undone" grep -q 'migrate failed and was undone' "$S/run-rename.log"
rolled_back rename

# --- 3. a failure after the install ----------------------------------------
section "3. KLUG_MIGRATE_FAIL_AFTER=install (the new server ran)"
run_migrate "$S/run-install.log" install
rc=$?
if (( rc == 1 )); then pass "exit 1"; else fail "exit $rc (want 1)"; fi
check "the new server had rewritten the path" grep -q 'moved with the data dir: router.embeddings.bundled.model_dir: ~/.kludge/models -> ~/.klugutils/data/kludge/models' "$OLD_DIR/server.log"
check "the paths went back" grep -q "the config's paths are back under" "$S/run-install.log"
rolled_back install

# --- 4. the migrate ----------------------------------------------------------
section "4. --migrate"
run_migrate "$S/run-ok.log"
rc=$?
if (( rc == 0 )); then pass "exit 0"; else fail "exit $rc (want 0)"; fi
check "the old folder is gone" test ! -e "$OLD_DIR"
check "data/kludge holds the store" test -f "$NEW_DIR/kludge.db"
check "models/ moved with it" test -f "$NEW_DIR/models/bge-small-en-v1.5/model.onnx"
check "the new binary is installed" installed_is_new
check "the new server answers" test -S "$SOCK_NEW"
check "... on data/kludge's store" store_dir_is "$NEW_DIR"
check "the collection reads from data/kludge" has_collection
check "model_dir is rewritten" config_has "$CONFIG_LINE_NEW"
check "the server log says so" grep -q 'moved with the data dir: router.embeddings.bundled.model_dir: ~/.kludge/models -> ~/.klugutils/data/kludge/models' "$NEW_DIR/server.log"
check "the embedder finds its model" embed_state_is unloaded
check "no Keychain item for the old folder" no_keychain_item "$S/h/.kludge"
check "no Keychain item for the new folder" no_keychain_item "$NEW_DIR"

# --- 5. again ----------------------------------------------------------------
section "5. --migrate again"
run_migrate "$S/run-again.log"
rc=$?
if (( rc == 0 )); then pass "exit 0"; else fail "exit $rc (want 0)"; fi
check "it installed as --upgrade" grep -q 'already uses' "$S/run-again.log"
check "nothing moved back" test ! -e "$OLD_DIR"
check "the collection still reads" has_collection
check "model_dir unchanged" config_has "$CONFIG_LINE_NEW"

if (( FAILED )); then
    for l in "$S"/run-*.log; do
        printf '\n--- %s\n' "$(basename "$l")"
        cat "$l"
    done
fi
printf '\ntest-migrate: %d passed, %d failed\n' "$PASSED" "$FAILED"
(( FAILED == 0 ))
