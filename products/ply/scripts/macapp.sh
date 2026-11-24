#!/usr/bin/env bash
# Build a macOS app bundle (Plyterm.app) around the installed binaries.
#
# Why an .app: macOS Dock icons come from a bundle's `Contents/
# Resources/<icon>.icns` + `Info.plist`. Running the raw `ply`
# binary from $PATH shows the generic Terminal icon in the Dock; an
# .app gives the user the real ply flame.
#
# What gets built:
#
#   dist/Plyterm.app/
#     Contents/
#       Info.plist          — bundle metadata + CFBundleIconFile
#       MacOS/
#         ply              — thin shim that execs the real binary so
#                             config lives in ~/.ply/ and ~/.local/bin
#                             stays the canonical install location.
#       Resources/
#         plyterm.icns         — copied from assets/
#
# The shim model means the .app stays ~6 KiB; reinstalling the
# real binary via `./scripts/install.sh` updates Plyterm.app
# automatically (because it just calls the binary on PATH).
#
# Usage:
#   ./scripts/macapp.sh                   # build dist/Plyterm.app
#   ./scripts/macapp.sh --install         # also copy it into $APP_DIR
#   ./scripts/macapp.sh --target <path>   # write to a custom dir instead
#
# Environment (install.sh sets these):
#   APP_DIR        where --install puts it: /Applications when writable,
#                  else ~/Applications
#   PLY_SHIM_BIN   the installed `ply` the shim execs first
#   SIGN_IDENTITY  the code-signing identity (PLY_CODESIGN_CERT wins;
#                  default klugutils-codesign when it exists, else
#                  ply-codesign; `-` signs ad hoc)
#   KLUG_SCRATCH=1 a scratch HOME: ad-hoc signing, never /Applications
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
ICNS="$REPO_ROOT/assets/plyterm.icns"
if [[ ! -f "$ICNS" ]]; then
    warn "missing $ICNS — run \`iconutil -c icns assets/plyterm.iconset -o assets/plyterm.icns\`"
    warn "(the iconset comes from rsvg-convert + assets/plyterm.svg; see RELEASING.md)"
    exit 1
fi

# Resolve a `ply` binary so the .app's shim can exec it. Preference:
#   1. ~/.local/bin/ply   — what install.sh dropped
#   2. /usr/local/bin/ply — PREFIX=/usr/local install
#   3. target/release/ply — dev builds
#   4. `ply` on PATH       — anything else; fall back to letting the
#                             shim resolve at run-time.
RESOLVED=""
for candidate in \
    "${PLY_SHIM_BIN:-}" \
    "$HOME/.local/bin/ply" \
    "/usr/local/bin/ply" \
    "$REPO_ROOT/target/release/ply" \
    "$(command -v ply 2>/dev/null || true)"; do
    if [[ -n "$candidate" && -x "$candidate" ]]; then
        RESOLVED="$candidate"
        break
    fi
done
if [[ -z "$RESOLVED" ]]; then
    info "no installed ply found — the .app shim will resolve \`ply\` from PATH at launch"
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
APP="$TARGET_DIR/Plyterm.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

# The shim. It does ONE thing: exec the real ply with the same
# argv. Using a shim (vs copying the binary in) keeps Plyterm.app
# tiny and lets a fresh `./scripts/install.sh` update the .app
# without us having to rebuild the bundle.
cat > "$APP/Contents/MacOS/ply" <<EOF
#!/usr/bin/env bash
# Plyterm.app shim. Find the real binary and exec it.
set -e
for cand in \\
    "$RESOLVED" \\
    "\$HOME/.local/bin/ply" \\
    "/usr/local/bin/ply" \\
    "\$(command -v ply 2>/dev/null || true)"; do
    if [[ -n "\$cand" && -x "\$cand" ]]; then
        exec "\$cand" "\$@"
    fi
done
osascript -e 'display alert "ply binary not found" message "Install via ./scripts/install.sh in the ply source tree, then re-launch Plyterm.app." as critical'
exit 1
EOF
chmod 755 "$APP/Contents/MacOS/ply"

# Icon.
cp "$ICNS" "$APP/Contents/Resources/plyterm.icns"

# Info.plist. Minimal but correct — enough for the Dock to pick up
# the icon, for Spotlight to index, and for macOS to treat it as
# a real app rather than a sandbox-restricted toy.
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Plyterm</string>
    <key>CFBundleDisplayName</key>
    <string>Plyterm</string>
    <key>CFBundleIdentifier</key>
    <string>com.dhishumb.plyterm</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleExecutable</key>
    <string>ply</string>
    <key>CFBundleIconFile</key>
    <string>ply</string>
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
SCRATCH="${KLUG_SCRATCH:-0}"
has_identity() {
    security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$1\""
}
sign_app_for_tcc() {
    local target="$1" cert
    if [[ "$SCRATCH" == "1" ]]; then
        cert="-"
    elif [[ -n "${PLY_CODESIGN_CERT:-}" ]]; then
        cert="$PLY_CODESIGN_CERT"
    elif [[ -n "${SIGN_IDENTITY:-}" ]]; then
        cert="$SIGN_IDENTITY"
    elif has_identity klugutils-codesign; then
        cert="klugutils-codesign"
    else
        cert="ply-codesign"
    fi
    if [[ "$cert" != "-" ]] && ! has_identity "$cert"; then
        return
    fi
    if codesign --force --deep --sign "$cert" "$target" 2>/dev/null; then
        ok "signed $(basename "$target") with '$cert'"
        if [[ "$cert" != "-" ]]; then
            # klug's Keychain grant (klugutils docs/plans/klug-one-password.md): in a
            # klug run, adds this build to the product's Keychain items so macOS
            # doesn't ask for them; a no-op (`:`) otherwise. Never fails the install.
            "${KLUG_GRANT:-:}" "$target" >&2 || true
        fi
    else
        warn "codesign failed for $target — bundle stays unsigned"
    fi
}
sign_app_for_tcc "$APP"

ok "built $APP"

if [[ "$INSTALL" == "1" ]]; then
    if [[ -z "${APP_DIR:-}" ]]; then
        if [[ "$SCRATCH" != "1" && -w /Applications ]]; then
            APP_DIR="/Applications"
        else
            APP_DIR="$HOME/Applications"
        fi
    fi
    if [[ "$SCRATCH" == "1" && "$APP_DIR" == "/Applications" ]]; then
        warn "KLUG_SCRATCH=1 never installs into /Applications"
        exit 1
    fi
    mkdir -p "$APP_DIR"
    DEST="$APP_DIR/Plyterm.app"
    info "installing to $DEST (will overwrite any existing Plyterm.app)"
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
  - Spotlight / Launchpad: search for "Plyterm"
  - Finder:                open $DEST
  - Drag $DEST onto the Dock to pin it

The .app is a thin shim — it execs whatever \`ply\` is on PATH,
so re-running ./scripts/install.sh updates the bundle for free.
EOF
else
    cat <<EOF

Next:
  - Test by launching:  open $APP
  - Drop it in /Applications:
      cp -R $APP /Applications/
      open /Applications/Plyterm.app
  - Or pin the dist copy: drag $APP onto the Dock.
EOF
fi
