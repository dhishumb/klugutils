#!/usr/bin/env bash
#
# Builds a macOS .app bundle for Hoarder.
#
# Output: ./Hoarder.app at the repo root, copyable into /Applications.
#
# Why a bundle?
#   - LSUIElement=true in Info.plist eliminates the brief Dock-icon flash at
#     launch (the unbundled binary toggles activation policy from Rust, which
#     happens after AppKit has already shown the icon).
#   - Proper Finder/Spotlight icon and metadata.
#   - Standard double-click-to-launch UX.

set -euo pipefail

cd "$(dirname "$0")/.."
REPO_ROOT="$PWD"

if [[ "$(uname)" != "Darwin" ]]; then
    echo "error: this script only builds macOS .app bundles." >&2
    exit 1
fi

VERSION=$(grep -E '^version = ' Cargo.toml | head -1 | sed 's/version = "\(.*\)"/\1/')
BUNDLE_ID="com.dhishumb.hoarder"
APP_NAME="Hoarder"
APP_DIR="${REPO_ROOT}/${APP_NAME}.app"

echo "==> Building Hoarder v${VERSION} (release)..."
cargo build --release --locked

BINARY="${REPO_ROOT}/target/release/hoarder"
ICONS_DIR="${REPO_ROOT}/target/icons"

if [[ ! -x "$BINARY" ]]; then
    echo "error: binary not found at $BINARY" >&2
    exit 1
fi
if [[ ! -d "$ICONS_DIR" ]]; then
    echo "error: icon outputs not found at $ICONS_DIR (build.rs should have written them)" >&2
    exit 1
fi

# --- .iconset → .icns -----------------------------------------------------

echo "==> Building .icns from generated PNGs..."
ICONSET="$(mktemp -d)/Hoarder.iconset"
mkdir -p "$ICONSET"
# iconutil naming scheme (1x and 2x variants per logical size).
cp "$ICONS_DIR/icon-16.png"    "$ICONSET/icon_16x16.png"
cp "$ICONS_DIR/icon-32.png"    "$ICONSET/icon_16x16@2x.png"
cp "$ICONS_DIR/icon-32.png"    "$ICONSET/icon_32x32.png"
cp "$ICONS_DIR/icon-64.png"    "$ICONSET/icon_32x32@2x.png"
cp "$ICONS_DIR/icon-128.png"   "$ICONSET/icon_128x128.png"
cp "$ICONS_DIR/icon-256.png"   "$ICONSET/icon_128x128@2x.png"
cp "$ICONS_DIR/icon-256.png"   "$ICONSET/icon_256x256.png"
cp "$ICONS_DIR/icon-512.png"   "$ICONSET/icon_256x256@2x.png"
cp "$ICONS_DIR/icon-512.png"   "$ICONSET/icon_512x512.png"
cp "$ICONS_DIR/icon-1024.png"  "$ICONSET/icon_512x512@2x.png"
ICNS="$(dirname "$ICONSET")/icon.icns"
iconutil -c icns -o "$ICNS" "$ICONSET"

# --- Assemble the .app ----------------------------------------------------

echo "==> Assembling $APP_DIR..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS"
mkdir -p "$APP_DIR/Contents/Resources"
cp "$BINARY" "$APP_DIR/Contents/MacOS/hoarder"
cp "$ICNS"   "$APP_DIR/Contents/Resources/icon.icns"

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleExecutable</key>
    <string>hoarder</string>
    <key>CFBundleIconFile</key>
    <string>icon</string>
    <key>CFBundleIdentifier</key>
    <string>${BUNDLE_ID}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSAppleEventsUsageDescription</key>
    <string>Hoarder uses accessibility APIs to synthesize ⌘V into your previously-focused app.</string>
</dict>
</plist>
EOF

echo
echo "==> Built: $APP_DIR"
echo
echo "To install into /Applications:"
echo "    cp -R \"$APP_DIR\" /Applications/"
echo
echo "Run from terminal:"
echo "    open \"$APP_DIR\""
echo
echo "First launch: grant Accessibility permission when macOS prompts."
