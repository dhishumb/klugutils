#!/usr/bin/env bash
# Hoarder uninstaller.
#
# Stops a running Hoarder, removes the binary (~/.local/bin, or $PREFIX/bin,
# plus the 1.0.x ~/.cargo/bin location), removes /Applications/Hoarder.app
# and the repo-local dist/ bundle, and disables the login item.
#
# User data in ~/.hoarder/ is kept unless you say otherwise:
#
#   ./scripts/uninstall.sh            # asks before deleting ~/.hoarder/
#   ./scripts/uninstall.sh --purge    # deletes ~/.hoarder/ without asking
#   ./scripts/uninstall.sh --keep     # never asks, keeps ~/.hoarder/
#
# Secret values saved with ⌘E live in the macOS Keychain (service
# "Hoarder") and are never touched here — remove them in Keychain Access.

set -euo pipefail

DATA="ask"
for arg in "$@"; do
    case "$arg" in
        --purge) DATA="purge" ;;
        --keep)  DATA="keep" ;;
        -h|--help)
            sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
DATA_DIR="$HOME/.hoarder"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

bold "Uninstalling Hoarder"

# 1. Stop it. The 2.6.0+ LaunchAgent has KeepAlive, so unload it first or
#    launchd restarts the process we are about to kill.
if [[ "$(uname -s)" == "Darwin" ]]; then
    launchctl bootout "gui/$(id -u)/Hoarder" >/dev/null 2>&1 \
        && info "unloaded the Hoarder LaunchAgent" || true
fi
if pgrep -x hoarder >/dev/null 2>&1; then
    info "stopping the running Hoarder…"
    pkill -TERM -x hoarder 2>/dev/null || true
    for _ in $(seq 1 20); do
        pgrep -x hoarder >/dev/null 2>&1 || break
        sleep 0.25
    done
    pkill -KILL -x hoarder 2>/dev/null || true
    ok "stopped"
fi

# 2. Login item. Done before the binary goes away so there's nothing
#    left pointing at a path that no longer exists.
if [[ "$(uname -s)" == "Darwin" ]]; then
    osascript -e 'tell application "System Events" to delete (every login item whose name is "Hoarder")' >/dev/null 2>&1 \
        && info "removed the Hoarder login item" || true
    rm -f "$HOME/Library/LaunchAgents/Hoarder.plist" "$HOME/Library/LaunchAgents/com.dhishumb.hoarder.plist" 2>/dev/null || true
fi

# 3. Binaries and bundles.
for b in "$BIN_DIR/hoarder" "$HOME/.cargo/bin/hoarder" /usr/local/bin/hoarder; do
    if [[ -e "$b" ]]; then
        rm -f "$b" && ok "removed $b"
    fi
done
for app in "/Applications/Hoarder.app" "$HOME/Applications/Hoarder.app" \
           "$REPO_ROOT/dist/Hoarder.app" "$REPO_ROOT/Hoarder.app"; do
    if [[ -d "$app" ]]; then
        rm -rf "$app" && ok "removed $app"
    fi
done

# 4. Data.
if [[ -d "$DATA_DIR" ]]; then
    case "$DATA" in
        keep)
            info "kept $DATA_DIR"
            ;;
        purge)
            rm -rf "$DATA_DIR" && ok "deleted $DATA_DIR"
            ;;
        ask)
            echo
            echo "Found $DATA_DIR containing:"
            ls -1A "$DATA_DIR" | sed 's/^/    /'
            echo
            read -r -p "Delete $DATA_DIR (history, pinned items, secret labels, encryption key)? [y/N] " yn
            if [[ "$yn" =~ ^[Yy]$ ]]; then
                rm -rf "$DATA_DIR" && ok "deleted $DATA_DIR"
            else
                info "kept $DATA_DIR"
            fi
            ;;
    esac
fi

cat <<'EOF'

Note: Secret values saved with ⌘E are still in the macOS Keychain under
service "Hoarder" (one entry per secret). To remove them, open Keychain
Access, search for "Hoarder", and delete the entries. The "hoarder-codesign"
certificate the installer created can be deleted there too.

Done.
EOF
