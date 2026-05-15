#!/usr/bin/env bash
#
# Hoarder installer — builds and installs the binary to ~/.cargo/bin
# via `cargo install`. Run from inside the repo directory.

set -euo pipefail

cd "$(dirname "$0")"

# --- Prereqs --------------------------------------------------------------

if ! command -v cargo >/dev/null 2>&1; then
    cat >&2 <<'EOF'
error: cargo not found.

Hoarder is a Rust application — install Rust first:

    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

Then re-run ./install.sh.
EOF
    exit 1
fi

# --- Build + install ------------------------------------------------------

echo "==> Building Hoarder (release)..."
cargo install --path . --force --locked

INSTALLED_BIN="$(command -v hoarder || echo "$HOME/.cargo/bin/hoarder")"

# --- Already running? -----------------------------------------------------

if pgrep -f 'hoarder$' >/dev/null 2>&1; then
    echo "==> A Hoarder process is already running. Quit it with ⌘⇧Q (or the"
    echo "    tray menu) before relaunching to pick up the new build."
fi

# --- Done -----------------------------------------------------------------

cat <<EOF

==> Installed.
    Binary: $INSTALLED_BIN

Start it:
    hoarder &           # background

Quit it:
    ⌘⇧Q anywhere, or Settings → Quit Hoarder, or right-click tray icon.

First-paste setup (macOS only):
    The first time you press ⏎ on a clipboard row, macOS will prompt for
    Accessibility permission so Hoarder can synthesize ⌘V into your
    target app. Grant it in:
        System Settings → Privacy & Security → Accessibility

Launch on login:
    Open Hoarder, press ⌘⇧V → ⌘, → Startup → "Launch at login".

Keybinds (full docs: docs/USER_GUIDE.md):
    ⌘⇧V              toggle popup
    ⌘⇧1..9           paste slot N directly
    ⌘,               settings (inside popup)
    ⌘P               pin / unpin
    ⌘E               save selected as secret (in keychain)
    ⌘⌫               delete selected secret
    Tab              jump between Pinned / Recent / Secrets sections
    ⌘⇧Q              quit Hoarder

EOF
