#!/usr/bin/env bash
# Build Plyterm.app: the real macOS app, with ply, plyd and ply-ai inside.
#
# Why the binaries live in the app (3.20.0). macOS keeps a privacy grant
# (Screen Recording, Automation, Accessibility, Camera, …) for the process
# responsible for the request, and every program in a Ply pane is plyd's
# child, so plyd is that process. Up to 3.19 Plyterm.app was a shell
# script that exec'd ~/.local/bin/ply, signed `com.dhishumb.plyterm`
# while the binary it became was signed `ply`, and plyd was a bare binary
# beside it: System Settings showed Plyterm (or ply, or plyd) switched on
# and the process that asked matched none of them, so the grant never
# held. Now plyd is Plyterm.app's, the window spawns it as responsible
# for itself (crates/ply-gui/src/client.rs `spawn_plyd`), and every code
# object in the app is signed with one designated requirement (below),
# so a grant made for Plyterm, or for plyd, keeps matching every later
# build signed with the same certificate.
#
# What gets built:
#
#   <target>/Plyterm.app/
#     Contents/
#       Info.plist          bundle id com.dhishumb.plyterm, the icon, and
#                           the usage strings macOS shows when a program
#                           in a pane asks for something
#       PkgInfo
#       MacOS/
#         ply               the window (the app's executable)
#         plyd              the daemon: every pane's shell is its child
#         ply-ai            the AI sidecar
#       Resources/
#         plyterm.icns
#
# Signing. Nested code first, then the app:
#   plyd, ply-ai   --identifier plyd / ply-ai: unchanged from the bare
#                  binaries, because the session state's Keychain item
#                  trusts `identifier plyd and certificate leaf = H"…"`,
#                  and klug's grant adds each build to it only while that
#                  holds (no Keychain prompt per update).
#   the app        its identifier is the bundle id (com.dhishumb.plyterm);
#                  `ply` is signed as part of it.
# Each one's designated requirement is the same explicit one:
#   certificate leaf = H"<sha1 of the signing certificate>" and
#   (identifier "com.dhishumb.plyterm" or identifier "plyd" or identifier "ply-ai")
# macOS stores a grant with the requirement of the code it was made for
# (the app when it is added in System Settings, plyd when plyd asked) and
# checks the process that asks against it; with one requirement for all
# three, either way matches. Ad hoc (`-`, a scratch install) has no
# certificate, so it keeps codesign's default requirement.
#
# Usage:
#   ./scripts/macapp.sh                       # build dist/Plyterm.app from target/release
#   ./scripts/macapp.sh --bins <dir>          # take ply, plyd and ply-ai from <dir>
#   ./scripts/macapp.sh --target <dir>        # write <dir>/Plyterm.app instead of dist/
#   ./scripts/macapp.sh --install             # also put it in $APP_DIR (by hand;
#                                             # scripts/install.sh does its own)
#
# Environment (scripts/install.sh sets these):
#   PLY_APP_BINS   same as --bins
#   APP_DIR        where --install puts it: /Applications when writable,
#                  else ~/Applications
#   SIGN_IDENTITY  the code-signing identity (PLY_CODESIGN_CERT wins;
#                  default klugutils-codesign when it exists, else
#                  ply-codesign; `-` signs ad hoc)
#   PLY_SKIP_CODESIGN=1  leave it unsigned (grants will not persist)
#   KLUG_SCRATCH=1 a scratch HOME: ad-hoc signing, never /Applications
#
# Exit codes:
#   0  built (and installed with --install), signed and verified
#   1  usage / missing input / wrong platform / signing or verify failed

set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
    printf '\033[33m⚠\033[0m macapp.sh is macOS-only; nothing to do on %s.\n' "$(uname -s)" >&2
    exit 1
fi

BUNDLE_ID="com.dhishumb.plyterm"
INSTALL=0
TARGET_DIR=""
BINS_DIR="${PLY_APP_BINS:-}"
PREV=""
for arg in "$@"; do
    case "$PREV" in
        --target) TARGET_DIR="$arg"; PREV=""; continue ;;
        --bins)   BINS_DIR="$arg"; PREV=""; continue ;;
    esac
    case "$arg" in
        --install) INSTALL=1 ;;
        --target|--bins) PREV="$arg" ;;
        --target=*) TARGET_DIR="${arg#--target=}" ;;
        --bins=*)   BINS_DIR="${arg#--bins=}" ;;
        -h|--help)
            sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

ICNS="$REPO_ROOT/assets/plyterm.icns"
if [[ ! -f "$ICNS" ]]; then
    warn "missing $ICNS — run \`iconutil -c icns assets/plyterm.iconset -o assets/plyterm.icns\`"
    exit 1
fi
BINS_DIR="${BINS_DIR:-$REPO_ROOT/target/release}"
for b in ply plyd ply-ai; do
    if [[ ! -x "$BINS_DIR/$b" || -L "$BINS_DIR/$b" ]]; then
        warn "no $b binary at $BINS_DIR/$b (cargo build --release, or --bins <dir>)"
        exit 1
    fi
done

# The release, from the window binary itself (`ply 3.20.0`), so the
# bundle never says another version than what it holds.
VERSION="$("$BINS_DIR/ply" --version 2>/dev/null | head -1 | awk '{print $2}' || true)"
if [[ -z "$VERSION" && -f Cargo.toml ]]; then
    VERSION="$(grep -E '^version = ' Cargo.toml | head -1 | sed -E 's/^version = "([^"]+)"/\1/')"
fi
VERSION="${VERSION:-0.0.0}"

TARGET_DIR="${TARGET_DIR:-$REPO_ROOT/dist}"
APP="$TARGET_DIR/Plyterm.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
for b in ply plyd ply-ai; do
    install -m 755 "$BINS_DIR/$b" "$APP/Contents/MacOS/$b"
done
cp "$ICNS" "$APP/Contents/Resources/plyterm.icns"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# The usage strings are what macOS shows in its prompt when a program in a
# pane asks for that resource: Plyterm is the app responsible for it, as
# Terminal is for its shells. Without one, some of those requests are
# refused without a prompt. Screen Recording, Accessibility, Input
# Monitoring and Full Disk Access have no string; they are asked by name.
usage() {
    printf '    <key>%s</key>\n    <string>A program running in Plyterm wants to use %s.</string>\n' "$1" "$2"
}
{
    cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Plyterm</string>
    <key>CFBundleDisplayName</key>
    <string>Plyterm</string>
    <key>CFBundleIdentifier</key>
    <string>$BUNDLE_ID</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleExecutable</key>
    <string>ply</string>
    <key>CFBundleIconFile</key>
    <string>plyterm</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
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
EOF
    usage NSAppleEventsUsageDescription "AppleScript to control other apps"
    usage NSSystemAdministrationUsageDescription "administrator privileges"
    usage NSCameraUsageDescription "the camera"
    usage NSMicrophoneUsageDescription "the microphone"
    usage NSContactsUsageDescription "your contacts"
    usage NSCalendarsUsageDescription "your calendars"
    usage NSRemindersUsageDescription "your reminders"
    usage NSPhotoLibraryUsageDescription "your photo library"
    usage NSLocationUsageDescription "your location"
    usage NSLocationWhenInUseUsageDescription "your location"
    usage NSBluetoothAlwaysUsageDescription "Bluetooth"
    usage NSLocalNetworkUsageDescription "the local network"
    usage NSSpeechRecognitionUsageDescription "speech recognition"
    usage NSDesktopFolderUsageDescription "files in your Desktop folder"
    usage NSDocumentsFolderUsageDescription "files in your Documents folder"
    usage NSDownloadsFolderUsageDescription "files in your Downloads folder"
    usage NSNetworkVolumesUsageDescription "files on a network volume"
    usage NSRemovableVolumesUsageDescription "files on a removable volume"
    cat <<EOF
</dict>
</plist>
EOF
} > "$APP/Contents/Info.plist"
if ! plutil -lint -s "$APP/Contents/Info.plist"; then
    warn "Info.plist does not parse"
    exit 1
fi
touch "$APP"

SCRATCH="${KLUG_SCRATCH:-0}"
has_identity() {
    security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$1\""
}
# The signing certificate's SHA-1, as `security find-identity` lists it
# (the hash a `certificate leaf = H"…"` requirement names). Empty when not
# found.
identity_sha1() {
    security find-identity -p codesigning -v 2>/dev/null \
        | grep -F "\"$1\"" | head -1 | awk '{print $2}' | tr 'A-F' 'a-f'
}
signing_identity() {
    if [[ "$SCRATCH" == "1" ]]; then echo "-"; return; fi
    if [[ -n "${PLY_CODESIGN_CERT:-}" ]]; then echo "$PLY_CODESIGN_CERT"; return; fi
    if [[ -n "${SIGN_IDENTITY:-}" ]]; then echo "$SIGN_IDENTITY"; return; fi
    if has_identity klugutils-codesign; then echo "klugutils-codesign"; return; fi
    echo "ply-codesign"
}
# The requirement every code object in the app is signed with (see the
# top of this file); empty for ad hoc.
designated_requirement() {
    local sha1
    sha1="$(identity_sha1 "$1")"
    [[ -n "$sha1" ]] || return 1
    printf 'designated => certificate leaf = H"%s" and (identifier "%s" or identifier "plyd" or identifier "ply-ai")' \
        "$sha1" "$BUNDLE_ID"
}

sign_app() {
    local cert req="" b
    local -a dr=()
    if [[ "${PLY_SKIP_CODESIGN:-0}" == "1" ]]; then
        info "PLY_SKIP_CODESIGN=1 — Plyterm.app is not signed (privacy grants will not persist)"
        return 0
    fi
    cert="$(signing_identity)"
    if [[ "$cert" != "-" ]]; then
        if ! has_identity "$cert"; then
            warn "no '$cert' code-signing identity in the login keychain; Plyterm.app is not signed"
            warn "(scripts/install.sh creates ply-codesign; klug creates klugutils-codesign)"
            return 1
        fi
        if ! req="$(designated_requirement "$cert")"; then
            warn "could not read the SHA-1 of '$cert'; Plyterm.app is not signed"
            return 1
        fi
        dr=(-r="$req")
    fi
    for b in plyd ply-ai; do
        if ! codesign --force --sign "$cert" --identifier "$b" ${dr[@]+"${dr[@]}"} \
                "$APP/Contents/MacOS/$b" 2>/dev/null; then
            warn "codesign failed for $APP/Contents/MacOS/$b"
            return 1
        fi
    done
    if ! codesign --force --sign "$cert" ${dr[@]+"${dr[@]}"} "$APP" 2>/dev/null; then
        warn "codesign failed for $APP"
        return 1
    fi
    if ! codesign --verify --deep --strict "$APP" 2>/dev/null; then
        warn "Plyterm.app does not verify (\`codesign --verify --deep --strict --verbose=2 $APP\`)"
        return 1
    fi
    ok "signed Plyterm.app with '$cert'"
}
sign_app || exit 1
ok "built $APP ($VERSION)"

if [[ "$INSTALL" == "1" ]]; then
    if [[ -z "${APP_DIR:-}" ]]; then
        if [[ "$SCRATCH" != "1" && -w /Applications ]]; then
            APP_DIR="/Applications"
        else
            APP_DIR="$HOME/Applications"
        fi
    fi
    APP_DIR="${APP_DIR%/}"
    if [[ "$SCRATCH" == "1" && ( "$APP_DIR" == "/Applications" || "$APP_DIR" == /Applications/* ) ]]; then
        warn "KLUG_SCRATCH=1 never installs into /Applications"
        exit 1
    fi
    mkdir -p "$APP_DIR"
    # Staged beside it, then renamed: a running window or plyd keeps the
    # files it started from, and the path never names half an app.
    rm -rf "$APP_DIR/.Plyterm.app.new"
    ditto "$APP" "$APP_DIR/.Plyterm.app.new"
    rm -rf "$APP_DIR/.Plyterm.app.prev"
    if [[ -e "$APP_DIR/Plyterm.app" ]]; then
        mv "$APP_DIR/Plyterm.app" "$APP_DIR/.Plyterm.app.prev"
    fi
    mv "$APP_DIR/.Plyterm.app.new" "$APP_DIR/Plyterm.app"
    ok "installed $APP_DIR/Plyterm.app (the one it replaced is $APP_DIR/.Plyterm.app.prev)"
    info "~/.local/bin/{ply,plyd,ply-ai} are links into it when scripts/install.sh installed it"
fi
