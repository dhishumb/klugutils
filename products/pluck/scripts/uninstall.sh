#!/usr/bin/env bash
# Pluck uninstaller.
#
# Stops the daemon (boots out the LaunchAgent first: with KeepAlive,
# launchd would restart a killed daemon), removes the LaunchAgent plist,
# the ~/.local/bin/pluck link (or $PREFIX/bin/pluck), /Applications/Pluck.app (and the
# Pluck.app.prev an upgrade kept) and the repo-local dist/Pluck.app. A pre-3.0 Hoarder install that
# install.sh never retired goes the same way (its agent, login item, CLI,
# app bundle and caches; see scripts/hoarder-lib.sh).
#
# User data is kept unless you ask for it to go:
#
# The data folder is ~/.klugutils/data/pluck once `install.sh --migrate`
# moved it there (3.34.0), else ~/.pluck.
#
#   ./scripts/uninstall.sh              # data in ~/.pluck (and ~/.hoarder) kept
#   ./scripts/uninstall.sh --purge      # also deletes ~/.pluck, the pre-3.0
#                                       # ~/.hoarder and Application Support
#                                       # folder, the Secret values in the
#                                       # Keychain (services "Pluck" and
#                                       # "Hoarder") and the "hoarder-codesign"
#                                       # certificate; asks first
#   ./scripts/uninstall.sh --purge --yes   # …without asking

set -euo pipefail

PURGE=0
YES=0
for arg in "$@"; do
    case "$arg" in
        --purge) PURGE=1 ;;
        --yes|-y) YES=1 ;;
        -h|--help)
            sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

# The names (src/brand.rs has the same ones).
APP_NAME="Pluck"
CLI="pluck"
AGENT_LABEL="com.dhishumb.pluck"
KEYCHAIN_SERVICE="Pluck"
# The data files' key (3.17.0+; account db-key, db-key-<hex> for scratch dirs).
DATA_KEY_SERVICE="dev.dhishumb.pluck"
# Pluck's folder: data/pluck under ~/.klugutils (or $KLUG_HOME), as the
# app finds it (klug-paths); else, on a Mac whose files were never moved
# there, ~/.pluck, so a full uninstall still finds the data.
DATA_DIR="${KLUG_HOME:-$HOME/.klugutils}/data/pluck"
[[ -d "$DATA_DIR" ]] || DATA_DIR="$HOME/.pluck"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
IS_MAC=0; [[ "$(uname -s)" == "Darwin" ]] && IS_MAC=1
UID_NUM="$(id -u)"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# The pre-3.0 install (OLD_* names, hoarder_* functions, purge_keychain).
# shellcheck source=scripts/hoarder-lib.sh
source "$REPO_ROOT/scripts/hoarder-lib.sh"

# Unload label $1, stop processes named $2, remove the plist for $1.
stop_app() {
    local label="$1" proc="$2"
    if [[ "$IS_MAC" == "1" ]]; then
        launchctl bootout "gui/$UID_NUM/$label" >/dev/null 2>&1 \
            && info "unloaded the $label LaunchAgent" || true
    fi
    if pgrep -x "$proc" >/dev/null 2>&1; then
        info "stopping ${proc}…"
        pkill -TERM -x "$proc" 2>/dev/null || true
        for _ in $(seq 1 20); do
            pgrep -x "$proc" >/dev/null 2>&1 || break
            sleep 0.25
        done
        pkill -KILL -x "$proc" 2>/dev/null || true
        ok "stopped $proc"
    fi
    local plist="$HOME/Library/LaunchAgents/${label}.plist"
    if [[ -e "$plist" ]]; then
        rm -f "$plist" && ok "removed $plist"
    fi
}

remove_paths() {
    local p
    for p in "$@"; do
        if [[ -e "$p" || -L "$p" ]]; then
            rm -rf "$p" && ok "removed $p"
        fi
    done
}

bold "Uninstalling ${APP_NAME}"

# 1. Stop it and remove the LaunchAgent.
stop_app "$AGENT_LABEL" "$CLI"

# 2. The CLI link and the bundles.
remove_paths "$BIN_DIR/$CLI" "/Applications/${APP_NAME}.app" \
    "/Applications/${APP_NAME}.app.prev" "$BIN_DIR/$CLI.prev" "$BIN_DIR/.$CLI.new" \
    "$HOME/Applications/${APP_NAME}.app" "$HOME/Applications/${APP_NAME}.app.prev" \
    "$REPO_ROOT/dist/${APP_NAME}.app"

# 2a. The pre-3.0 install too, in case install.sh never retired it (its
#     data, keychain entries and certificate only with --purge).
if hoarder_present; then
    hoarder_stop
    hoarder_remove_cli
    hoarder_remove_app
fi

# 3. Data, only with --purge.
if [[ "$PURGE" != "1" ]]; then
    if [[ -d "$DATA_DIR" ]]; then info "kept $DATA_DIR (--purge deletes it)"; fi
    cat <<EOF

Secret values saved with Ctrl+s are still in the macOS Keychain under service
"$KEYCHAIN_SERVICE" (and "$OLD_KEYCHAIN_SERVICE" for ones not used since the
3.0 migration). --purge deletes them, or remove them in Keychain Access.

Done.
EOF
    exit 0
fi

echo
echo "--purge deletes:"
for d in "$DATA_DIR" "$OLD_DATA_DIR" "$OLD_APP_SUPPORT"; do
    [[ -e "$d" ]] && echo "    $d"
done
echo "    the Keychain items of services \"$KEYCHAIN_SERVICE\" and \"$OLD_KEYCHAIN_SERVICE\" (Secret values)"
echo "    the Keychain items of service \"$DATA_KEY_SERVICE\" (the data key; without it no export opens here)"
echo "    the \"$OLD_CERT\" certificate, if there is one"
if [[ "$YES" != "1" ]]; then
    read -r -p "Delete all of that (history, pinned items, secrets, encryption keys)? [y/N] " yn
    if [[ ! "$yn" =~ ^[Yy]$ ]]; then
        info "kept the data"
        exit 0
    fi
fi

remove_paths "$DATA_DIR"
hoarder_remove_data
purge_keychain "$KEYCHAIN_SERVICE"
purge_keychain "$DATA_KEY_SERVICE"
hoarder_purge_keychain
hoarder_remove_cert

cat <<'EOF'

The "pluck-codesign" certificate the installer created is still in your
login keychain; delete it in Keychain Access if you no longer build Pluck.

Done.
EOF
