#!/usr/bin/env bash
# Build Pluck.app — the macOS bundle around the release binary.
#
# Why a bundle: `LSUIElement=true` in Info.plist is the only way to have no
# Dock icon from the very first frame (the bare binary flips the activation
# policy from Rust, after AppKit has already shown the icon), and a bundle
# is what Spotlight, Launchpad and Login Items understand.
#
# Output: dist/Pluck.app  (gitignored)
#
# Usage:
#   ./scripts/bundle-app.sh              # build release binary + bundle
#   ./scripts/bundle-app.sh --install    # …and copy into /Applications
#
# Knobs:
#   SKIP_BUILD=1          reuse target/release/pluck instead of building
#   PLUCK_BIN=<path>      bundle this prebuilt binary instead
#   PLUCK_SKIP_CODESIGN=1 / PLUCK_CODESIGN_CERT=<name>
#                         see scripts/codesign-lib.sh
#
# Normally you don't run this directly — scripts/install.sh calls it.

set -euo pipefail

INSTALL=0
for arg in "$@"; do
    case "$arg" in
        --install) INSTALL=1 ;;
        -h|--help)
            sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"
# shellcheck source=scripts/codesign-lib.sh
source "$REPO_ROOT/scripts/codesign-lib.sh"

info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

if [[ "$(uname -s)" != "Darwin" ]]; then
    warn "bundle-app.sh is macOS-only; nothing to do on $(uname -s)."
    exit 1
fi

# The names (src/brand.rs has the same ones).
APP_NAME="Pluck"
CLI="pluck"
BUNDLE_ID="com.dhishumb.pluck"

VERSION="$(grep -E '^version = ' Cargo.toml | head -1 | sed -E 's/^version = "([^"]+)"/\1/')"
DIST="$REPO_ROOT/dist"
APP_DIR="$DIST/${APP_NAME}.app"
ICONS_DIR="$REPO_ROOT/target/icons"   # written by build.rs

# 1. The binary.
if [[ -n "${PLUCK_BIN:-}" ]]; then
    BINARY="$PLUCK_BIN"
    info "using prebuilt binary $BINARY"
elif [[ "${SKIP_BUILD:-0}" == "1" ]]; then
    BINARY="$REPO_ROOT/target/release/$CLI"
    info "SKIP_BUILD=1 — reusing $BINARY"
else
    info "building ${APP_NAME} v${VERSION} (release)…"
    cargo build --release --locked
    BINARY="$REPO_ROOT/target/release/$CLI"
fi
if [[ ! -x "$BINARY" ]]; then
    warn "binary not found at $BINARY"
    exit 1
fi
if [[ ! -d "$ICONS_DIR" ]]; then
    warn "icon PNGs not found at $ICONS_DIR (build.rs writes them during a build)"
    exit 1
fi

# 2. .iconset → .icns
info "building icon.icns…"
ICONSET="$(mktemp -d)/${APP_NAME}.iconset"
mkdir -p "$ICONSET"
cp "$ICONS_DIR/icon-16.png"   "$ICONSET/icon_16x16.png"
cp "$ICONS_DIR/icon-32.png"   "$ICONSET/icon_16x16@2x.png"
cp "$ICONS_DIR/icon-32.png"   "$ICONSET/icon_32x32.png"
cp "$ICONS_DIR/icon-64.png"   "$ICONSET/icon_32x32@2x.png"
cp "$ICONS_DIR/icon-128.png"  "$ICONSET/icon_128x128.png"
cp "$ICONS_DIR/icon-256.png"  "$ICONSET/icon_128x128@2x.png"
cp "$ICONS_DIR/icon-256.png"  "$ICONSET/icon_256x256.png"
cp "$ICONS_DIR/icon-512.png"  "$ICONSET/icon_256x256@2x.png"
cp "$ICONS_DIR/icon-512.png"  "$ICONSET/icon_512x512.png"
cp "$ICONS_DIR/icon-1024.png" "$ICONSET/icon_512x512@2x.png"
ICNS="$(dirname "$ICONSET")/icon.icns"
iconutil -c icns -o "$ICNS" "$ICONSET"

# 3. Assemble.
info "assembling ${APP_DIR}…"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
install -m 755 "$BINARY" "$APP_DIR/Contents/MacOS/$CLI"
cp "$ICNS" "$APP_DIR/Contents/Resources/icon.icns"
rm -rf "$(dirname "$ICONSET")"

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
    <string>${CLI}</string>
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
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.productivity</string>
    <key>NSAppleEventsUsageDescription</key>
    <string>${APP_NAME} pastes the item you pick into the app you were using, by sending it ⌘V.</string>
</dict>
</plist>
EOF
touch "$APP_DIR"   # Finder caches icons by mtime

# 4. Sign — stable identity if we can, ad-hoc otherwise (so Gatekeeper
#    never reports the bundle as "damaged").
if ! sign_for_tcc "$APP_DIR"; then
    codesign --force --deep --sign - "$APP_DIR"
    info "ad-hoc signed (Accessibility grant will need re-approving after each upgrade)"
fi

ok "built $APP_DIR (v$VERSION)"

# 5. Optional install.
if [[ "$INSTALL" == "1" ]]; then
    rm -rf "/Applications/${APP_NAME}.app"
    cp -R "$APP_DIR" /Applications/
    ok "installed /Applications/${APP_NAME}.app"
fi
