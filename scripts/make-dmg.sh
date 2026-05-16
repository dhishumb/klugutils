#!/usr/bin/env bash
#
# Build a distributable .dmg from Hoarder.app.
# Run after `scripts/bundle-app.sh`.

set -euo pipefail

cd "$(dirname "$0")/.."

if [[ "$(uname)" != "Darwin" ]]; then
    echo "error: macOS only." >&2
    exit 1
fi

if [[ ! -d "Hoarder.app" ]]; then
    echo "==> Hoarder.app not found, building first..."
    ./scripts/bundle-app.sh
fi

VERSION=$(grep -E '^version = ' Cargo.toml | head -1 | sed 's/version = "\(.*\)"/\1/')
DMG="Hoarder-${VERSION}.dmg"

# Ad-hoc sign so Gatekeeper doesn't reject as "damaged" on first open.
echo "==> Ad-hoc signing the bundle..."
codesign --force --deep --sign - Hoarder.app

STAGING="$(mktemp -d)/Hoarder-${VERSION}"
mkdir -p "$STAGING"
cp -R Hoarder.app "$STAGING/"
ln -s /Applications "$STAGING/Applications"

rm -f "$DMG"
echo "==> Packing $DMG..."
hdiutil create \
    -volname "Hoarder ${VERSION}" \
    -srcfolder "$STAGING" \
    -ov -format UDZO \
    "$DMG" >/dev/null

echo
echo "==> Wrote $PWD/$DMG"
echo "    To install: open the dmg, drag Hoarder.app onto Applications."
echo "    To upload to the GitHub release:"
echo "        gh release upload v${VERSION} \"$DMG\""
