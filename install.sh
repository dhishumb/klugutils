#!/usr/bin/env bash
#
# Hoarder installer.
#
# Default:   builds and installs the binary to ~/.cargo/bin via `cargo install`.
# --app:     macOS only — builds Hoarder.app (no Dock-icon flash, drag-to-
#            Applications install). Skips `cargo install`.

set -euo pipefail

cd "$(dirname "$0")"

MODE="bin"
for arg in "$@"; do
    case "$arg" in
        --app)  MODE="app" ;;
        --help|-h)
            cat <<'EOF'
Usage: ./install.sh [--app]

  (no flag)  Install the `hoarder` binary into ~/.cargo/bin.
  --app      Build Hoarder.app (macOS) for double-click launch and
             install into /Applications.

EOF
            exit 0
            ;;
        *) echo "unknown flag: $arg" >&2; exit 1 ;;
    esac
done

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

# --- .app path ------------------------------------------------------------

if [[ "$MODE" == "app" ]]; then
    if [[ "$(uname)" != "Darwin" ]]; then
        echo "error: --app is macOS only." >&2
        exit 1
    fi
    ./scripts/bundle-app.sh
    echo
    read -r -p "Install Hoarder.app to /Applications? [Y/n] " yn
    if [[ ! "$yn" =~ ^[Nn]$ ]]; then
        rm -rf "/Applications/Hoarder.app"
        cp -R Hoarder.app /Applications/
        echo "==> Copied to /Applications/Hoarder.app"
        echo "    Launch it from Spotlight, Launchpad, or:"
        echo "    open /Applications/Hoarder.app"
    else
        echo "==> Skipped install. The bundle is at: $PWD/Hoarder.app"
    fi
    exit 0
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
