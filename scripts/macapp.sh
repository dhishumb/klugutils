#!/usr/bin/env bash
# Build a macOS app bundle (Pyre.app) around the installed binaries.
#
# Why an .app: macOS Dock icons come from a bundle's `Contents/
# Resources/<icon>.icns` + `Info.plist`. Running the raw `pyre`
# binary from $PATH shows the generic Terminal icon in the Dock; an
# .app gives the user the real pyre flame.
#
# What gets built:
#
#   dist/Pyre.app/
#     Contents/
#       Info.plist          — bundle metadata + CFBundleIconFile
#       MacOS/
#         pyre              — thin shim that execs the real binary so
#                             config lives in ~/.pyre/ and ~/.local/bin
#                             stays the canonical install location.
#       Resources/
#         pyre.icns         — copied from assets/
#
# The shim model means the .app stays ~6 KiB; reinstalling the
# real binary via `./scripts/install.sh` updates Pyre.app
# automatically (because it just calls the binary on PATH).
#
# Usage:
#   ./scripts/macapp.sh                   # build dist/Pyre.app
#   ./scripts/macapp.sh --install         # also copy it into /Applications
#   ./scripts/macapp.sh --target <path>   # write to a custom dir instead
#
# Exit codes:
#   0  success
#   1  usage / missing dependency / wrong platform

set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
    printf '\033[33m⚠\033[0m macapp.sh is macOS-only; nothing to do on %s.\n' "$(uname -s)" >&2
    exit 1
fi

INSTALL=0
TARGET_DIR=""
for arg in "$@"; do
    case "$arg" in
        --install) INSTALL=1 ;;
        --target)  ;;            # value handled below
        --target=*) TARGET_DIR="${arg#--target=}" ;;
        -h|--help)
            sed -n '2,28p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            if [[ "${PREV:-}" == "--target" ]]; then
                TARGET_DIR="$arg"
            else
                printf '\033[33m⚠\033[0m unknown arg: %s\n' "$arg" >&2
                exit 1
            fi
            ;;
    esac
    PREV="$arg"
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# Requirements: an .icns + a binary on PATH (or in target/release).
ICNS="$REPO_ROOT/assets/pyre.icns"
if [[ ! -f "$ICNS" ]]; then
    warn "missing $ICNS — run \`iconutil -c icns assets/pyre.iconset -o assets/pyre.icns\`"
    warn "(the iconset comes from rsvg-convert + assets/pyre.svg; see RELEASING.md)"
    exit 1
fi

# Resolve a `pyre` binary so the .app's shim can exec it. Preference:
#   1. ~/.local/bin/pyre   — what install.sh dropped
#   2. /usr/local/bin/pyre — PREFIX=/usr/local install
#   3. target/release/pyre — dev builds
#   4. `pyre` on PATH       — anything else; fall back to letting the
#                             shim resolve at run-time.
RESOLVED=""
for candidate in \
    "$HOME/.local/bin/pyre" \
    "/usr/local/bin/pyre" \
    "$REPO_ROOT/target/release/pyre" \
    "$(command -v pyre 2>/dev/null || true)"; do
    if [[ -n "$candidate" && -x "$candidate" ]]; then
        RESOLVED="$candidate"
        break
    fi
done
if [[ -z "$RESOLVED" ]]; then
    info "no installed pyre found — the .app shim will resolve \`pyre\` from PATH at launch"
else
    info "shim will exec: $RESOLVED"
fi

# Version: prefer the source-tree's Cargo.toml when we're running from
# a checkout; fall back to the resolved binary's `--version` output for
# release-tarball flows where there's no Cargo.toml in tree.
VERSION=""
if [[ -f "Cargo.toml" ]]; then
    VERSION="$(grep -E '^version = ' Cargo.toml | head -1 | sed -E 's/^version = "([^"]+)"/\1/')"
fi
if [[ -z "$VERSION" && -n "$RESOLVED" ]]; then
    VERSION="$("$RESOLVED" --version 2>/dev/null | awk '{print $2}')"
fi
VERSION="${VERSION:-0.0.0}"

# Stage.
DEFAULT_TARGET="$REPO_ROOT/dist"
TARGET_DIR="${TARGET_DIR:-$DEFAULT_TARGET}"
APP="$TARGET_DIR/Pyre.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

# The shim. It does ONE thing: exec the real pyre with the same
# argv. Using a shim (vs copying the binary in) keeps Pyre.app
# tiny and lets a fresh `./scripts/install.sh` update the .app
# without us having to rebuild the bundle.
cat > "$APP/Contents/MacOS/pyre" <<EOF
#!/usr/bin/env bash
# Pyre.app shim. Find the real binary and exec it.
set -e
for cand in \\
    "$RESOLVED" \\
    "\$HOME/.local/bin/pyre" \\
    "/usr/local/bin/pyre" \\
    "\$(command -v pyre 2>/dev/null || true)"; do
    if [[ -n "\$cand" && -x "\$cand" ]]; then
        exec "\$cand" "\$@"
    fi
done
osascript -e 'display alert "pyre binary not found" message "Install via ./scripts/install.sh in the pyre source tree, then re-launch Pyre.app." as critical'
exit 1
EOF
chmod 755 "$APP/Contents/MacOS/pyre"

# Icon.
cp "$ICNS" "$APP/Contents/Resources/pyre.icns"

# Info.plist. Minimal but correct — enough for the Dock to pick up
# the icon, for Spotlight to index, and for macOS to treat it as
# a real app rather than a sandbox-restricted toy.
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>pyre</string>
    <key>CFBundleDisplayName</key>
    <string>Pyre</string>
    <key>CFBundleIdentifier</key>
    <string>com.dhishumb.pyre</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleExecutable</key>
    <string>pyre</string>
    <key>CFBundleIconFile</key>
    <string>pyre</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
</dict>
</plist>
EOF

# Make Finder pick up the new icon. `touch` on the .app bumps its
# mtime; without it Finder sometimes caches the previous icon.
touch "$APP"

# Code-sign the bundle with a stable self-signed identity so macOS TCC
# grants persist across rebuilds (mirrors what install.sh does for the
# loose binaries). Skipped silently if the cert isn't around — see
# docs/CODE_SIGNING.md for the one-time setup.
sign_app_for_tcc() {
    local target="$1"
    local cert="${PYRE_CODESIGN_CERT:-pyre-codesign}"
    if ! security find-identity -p codesigning -v 2>/dev/null \
            | grep -q "\"$cert\""; then
        return
    fi
    if codesign --force --deep --sign "$cert" "$target" 2>/dev/null; then
        ok "signed $(basename "$target") with '$cert'"
    else
        warn "codesign failed for $target — bundle stays unsigned"
    fi
}
sign_app_for_tcc "$APP"

ok "built $APP"

if [[ "$INSTALL" == "1" ]]; then
    DEST="/Applications/Pyre.app"
    info "installing to $DEST (will overwrite any existing Pyre.app)"
    rm -rf "$DEST"
    cp -R "$APP" "$DEST"
    # Re-sign the installed copy. `cp -R` preserves the extended
    # attributes that carry the signature, but re-signing is cheap
    # and pins the identity to the canonical /Applications path so
    # TCC's bundle-path heuristic kicks in.
    sign_app_for_tcc "$DEST"
    ok "installed $DEST"
    cat <<EOF

Launch options:
  - Spotlight / Launchpad: search for "Pyre"
  - Finder:                open /Applications/Pyre.app
  - Drag $DEST onto the Dock to pin it

The .app is a thin shim — it execs whatever \`pyre\` is on PATH,
so re-running ./scripts/install.sh updates the bundle for free.
EOF
else
    cat <<EOF

Next:
  - Test by launching:  open $APP
  - Drop it in /Applications:
      cp -R $APP /Applications/
      open /Applications/Pyre.app
  - Or pin the dist copy: drag $APP onto the Dock.
EOF
fi
