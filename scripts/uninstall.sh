#!/usr/bin/env bash
# Pluck uninstaller.
#
# Stops the daemon (boots out the LaunchAgent first: with KeepAlive,
# launchd would restart a killed daemon), removes the LaunchAgent plist,
# the ~/.local/bin/pluck link (or $PREFIX/bin/pluck), /Applications/Pluck.app
# and the repo-local dist/Pluck.app.
#
# User data is kept unless you ask for it to go:
#
#   ./scripts/uninstall.sh              # data in ~/.pluck kept
#   ./scripts/uninstall.sh --purge      # also deletes ~/.pluck, the pre-3.0
#                                       # ~/.hoarder and /Applications/Hoarder.app,
#                                       # and the Secret values in the Keychain
#                                       # (services "Pluck" and "Hoarder");
#                                       # asks first
#   ./scripts/uninstall.sh --purge --yes   # …without asking

set -euo pipefail

PURGE=0
YES=0
for arg in "$@"; do
    case "$arg" in
        --purge) PURGE=1 ;;
        --yes|-y) YES=1 ;;
        -h|--help)
            sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'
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
DATA_DIR="$HOME/.pluck"
OLD_NAME="Hoarder"
OLD_CLI="hoarder"
OLD_LABEL="Hoarder"
OLD_KEYCHAIN_SERVICE="Hoarder"
OLD_DATA_DIR="$HOME/.hoarder"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
IS_MAC=0; [[ "$(uname -s)" == "Darwin" ]] && IS_MAC=1
UID_NUM="$(id -u)"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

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

# Delete every keychain item of service $1 (one per secret).
purge_keychain() {
    local service="$1" n=0
    if [[ "$IS_MAC" != "1" ]]; then return; fi
    while security delete-generic-password -s "$service" >/dev/null 2>&1; do
        n=$((n + 1))
        if [[ "$n" -ge 1000 ]]; then break; fi
    done
    if [[ "$n" -gt 0 ]]; then ok "deleted $n Keychain item(s) of service \"$service\""; fi
}

bold "Uninstalling ${APP_NAME}"

# 1. Stop it and remove the LaunchAgent.
stop_app "$AGENT_LABEL" "$CLI"

# 2. The CLI link and the bundles.
remove_paths "$BIN_DIR/$CLI" "/Applications/${APP_NAME}.app" \
    "$HOME/Applications/${APP_NAME}.app" "$REPO_ROOT/dist/${APP_NAME}.app"

# 3. Data, only with --purge.
if [[ "$PURGE" != "1" ]]; then
    if [[ -d "$DATA_DIR" ]]; then info "kept $DATA_DIR (--purge deletes it)"; fi
    cat <<EOF

Secret values saved with ⌃e are still in the macOS Keychain under service
"$KEYCHAIN_SERVICE" (and "$OLD_KEYCHAIN_SERVICE" for ones not used since the
3.0 migration). --purge deletes them, or remove them in Keychain Access.

Done.
EOF
    exit 0
fi

echo
echo "--purge deletes:"
for d in "$DATA_DIR" "$OLD_DATA_DIR" "/Applications/${OLD_NAME}.app"; do
    [[ -e "$d" ]] && echo "    $d"
done
echo "    the Keychain items of services \"$KEYCHAIN_SERVICE\" and \"$OLD_KEYCHAIN_SERVICE\" (Secret values)"
if [[ "$YES" != "1" ]]; then
    read -r -p "Delete all of that (history, pinned items, secrets, encryption keys)? [y/N] " yn
    if [[ ! "$yn" =~ ^[Yy]$ ]]; then
        info "kept the data"
        exit 0
    fi
fi

# The pre-3.0 install too, in case install.sh never retired it.
stop_app "$OLD_LABEL" "$OLD_CLI"
remove_paths "$BIN_DIR/$OLD_CLI" "/Applications/${OLD_NAME}.app" "$DATA_DIR" "$OLD_DATA_DIR"
purge_keychain "$KEYCHAIN_SERVICE"
purge_keychain "$OLD_KEYCHAIN_SERVICE"

cat <<'EOF'

The "pluck-codesign" certificate the installer created (and the older
"hoarder-codesign", if a pre-3.1 installer made one) is still in your
login keychain; delete it in Keychain Access if you no longer build Pluck.

Done.
EOF
