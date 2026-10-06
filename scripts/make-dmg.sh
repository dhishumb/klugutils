#!/usr/bin/env bash
# Pack dist/Hoarder.app into a drag-to-Applications .dmg.
#
# For handing a build to someone on another Mac without having them
# clone and build. The repo is private and there are no GitHub releases;
# share the .dmg however you like.
#
# Output: dist/Hoarder-<version>.dmg
#
# Usage:
#   ./scripts/make-dmg.sh          # builds dist/Hoarder.app first if missing
#
# The bundle is signed by bundle-app.sh (stable local cert when available,
# ad-hoc otherwise). Note that the local cert exists only in YOUR login
# keychain, so on the recipient's Mac the signature is as good as ad-hoc:
# Gatekeeper opens it (right-click → Open the first time), but their
# Accessibility grant will not survive the next .dmg they install. For
# that they should clone and run scripts/install.sh themselves.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

if [[ "$(uname -s)" != "Darwin" ]]; then
    warn "macOS only."
    exit 1
fi

APP="$REPO_ROOT/dist/Hoarder.app"
if [[ ! -d "$APP" ]]; then
    info "dist/Hoarder.app not found — building it first…"
    ./scripts/bundle-app.sh
fi

VERSION="$(grep -E '^version = ' Cargo.toml | head -1 | sed -E 's/^version = "([^"]+)"/\1/')"
DMG="$REPO_ROOT/dist/Hoarder-${VERSION}.dmg"

STAGING="$(mktemp -d)/Hoarder-${VERSION}"
mkdir -p "$STAGING"
cp -R "$APP" "$STAGING/"
ln -s /Applications "$STAGING/Applications"

rm -f "$DMG"
info "packing $(basename "$DMG")…"
hdiutil create \
    -volname "Hoarder ${VERSION}" \
    -srcfolder "$STAGING" \
    -ov -format UDZO \
    "$DMG" >/dev/null
rm -rf "$(dirname "$STAGING")"

ok "wrote $DMG"
echo "    To install: open the dmg, drag Hoarder.app onto Applications."
