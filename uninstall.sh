#!/usr/bin/env bash
#
# Hoarder uninstaller — removes the binary and optionally wipes user data.

set -euo pipefail

echo "==> Uninstalling Hoarder"

# --- Kill running instance ------------------------------------------------

if pgrep -f 'hoarder$' >/dev/null 2>&1; then
    echo "    stopping running Hoarder..."
    pkill -f 'hoarder$' || true
    sleep 1
fi

# --- Remove binary --------------------------------------------------------

if cargo uninstall hoarder 2>/dev/null; then
    echo "    removed cargo-installed binary"
else
    echo "    no cargo-installed binary found (or cargo unavailable)"
fi

if [ -d "/Applications/Hoarder.app" ]; then
    echo "    removing /Applications/Hoarder.app"
    rm -rf "/Applications/Hoarder.app"
fi
if [ -d "$(dirname "$0")/Hoarder.app" ]; then
    echo "    removing repo-local Hoarder.app"
    rm -rf "$(dirname "$0")/Hoarder.app"
fi

# --- Optional: wipe data --------------------------------------------------

if [ -d "$HOME/.hoarder" ]; then
    echo
    echo "Found ~/.hoarder/ containing:"
    ls -1 "$HOME/.hoarder/" | sed 's/^/    /'
    echo
    read -r -p "Delete ~/.hoarder/ (history, permanent, secrets metadata, key)? [y/N] " yn
    if [[ "$yn" =~ ^[Yy]$ ]]; then
        rm -rf "$HOME/.hoarder"
        echo "    deleted ~/.hoarder/"
    else
        echo "    kept ~/.hoarder/"
    fi
fi

# --- Note about keychain --------------------------------------------------

cat <<'EOF'

Note: any Secret values you saved are still in the macOS Keychain under
service "Hoarder". To remove them, open Keychain Access.app, search
for "Hoarder", and delete the entries (one per saved secret + one
encryption-key entry).

==> Done.
EOF
