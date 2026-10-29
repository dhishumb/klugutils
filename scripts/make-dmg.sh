#!/usr/bin/env bash
# Pack dist/Pluck.app into a drag-to-Applications .dmg.
#
# For handing a build to someone on another Mac without having them
# clone and build. The repo is private and there are no GitHub releases;
# share the .dmg however you like.
#
# Output: dist/Pluck-<version>.dmg  (gitignored)
#
# Usage:
#   ./scripts/make-dmg.sh          # builds dist/Pluck.app first if missing
#
# Only the .dmg is kept: when this script built dist/Pluck.app itself, it
# removes the bundle afterwards and runs cargo clean (target/ is ~22 GB).
# A bundle that was already there is left alone. KEEP_BUILD=1 keeps both.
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

# The name (src/brand.rs has the same one).
APP_NAME="Pluck"

APP="$REPO_ROOT/dist/${APP_NAME}.app"
BUILT=0
if [[ ! -d "$APP" ]]; then
    info "dist/${APP_NAME}.app not found — building it first…"
    ./scripts/bundle-app.sh
    BUILT=1
fi

VERSION="$(grep -E '^version = ' Cargo.toml | head -1 | sed -E 's/^version = "([^"]+)"/\1/')"
DMG="$REPO_ROOT/dist/${APP_NAME}-${VERSION}.dmg"

STAGING="$(mktemp -d)/${APP_NAME}-${VERSION}"
mkdir -p "$STAGING"
cp -R "$APP" "$STAGING/"
ln -s /Applications "$STAGING/Applications"

rm -f "$DMG"
info "packing $(basename "$DMG")…"
hdiutil create \
    -volname "${APP_NAME} ${VERSION}" \
    -srcfolder "$STAGING" \
    -ov -format UDZO \
    "$DMG" >/dev/null
rm -rf "$(dirname "$STAGING")"

ok "wrote $DMG"

# Keep the .dmg, not what it was made from.
if [[ "$BUILT" == "1" ]]; then
    if [[ "${KEEP_BUILD:-0}" == "1" ]]; then
        info "KEEP_BUILD=1 — keeping ${APP} and target/"
    else
        rm -rf "$APP"
        ok "removed ${APP}"
        if [[ -d "$REPO_ROOT/target" ]]; then
            info "removing the build (cargo clean; KEEP_BUILD=1 keeps it)…"
            cargo clean
        fi
    fi
fi
echo "    To install: open the dmg, drag ${APP_NAME}.app onto Applications."
