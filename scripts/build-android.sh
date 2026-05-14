#!/usr/bin/env bash
# Build the yoink-mobile Android APK and stage it for release.
#
# This is invoked by scripts/release.sh when --android is passed, but you
# can also run it directly:
#
#   scripts/build-android.sh v0.1.0 dist/v0.1.0
#
# Prerequisites (one-time setup):
#   1. Android Studio installed (SDK + NDK + platform-tools).
#      - brew install --cask android-studio
#      - From SDK Manager: install NDK + a recent build-tools + platform-33+.
#   2. Set ANDROID_HOME (or ANDROID_SDK_ROOT) and JAVA_HOME.
#      Typical macOS values:
#        export ANDROID_HOME="$HOME/Library/Android/sdk"
#        export JAVA_HOME="$(/usr/libexec/java_home -v 17)"
#   3. cargo install dioxus-cli
#   4. rustup target add aarch64-linux-android armv7-linux-androideabi
#   5. Kotlin bridges copied into gen/android/ — see
#      crates/yoink-mobile/android-bridge/README.md for the manual steps
#      (one-time after `dx build --platform android` generates gen/android).

set -euo pipefail

VERSION="${1:?usage: $0 vX.Y.Z <dist-dir>}"
DIST="${2:?usage: $0 vX.Y.Z <dist-dir>}"

# Prereq checks
command -v dx >/dev/null || {
  echo "✗ dx CLI not installed. cargo install dioxus-cli" >&2
  exit 1
}

if [[ -z "${ANDROID_HOME:-}${ANDROID_SDK_ROOT:-}" ]]; then
  echo "✗ ANDROID_HOME / ANDROID_SDK_ROOT not set. Install Android Studio first" >&2
  exit 1
fi

if [[ -z "${JAVA_HOME:-}" ]]; then
  echo "✗ JAVA_HOME not set. Try: export JAVA_HOME=\"\$(/usr/libexec/java_home -v 17)\"" >&2
  exit 1
fi

echo "    [android] dx build --platform android --release"
dx build --platform android --release -p yoink-mobile

# dx's output path has changed across versions. Try the known candidates.
apk_src=""
for candidate in \
  "target/dx/yoink-mobile/release/android/app/build/outputs/apk/release/app-release.apk" \
  "target/dx/yoink-mobile/release/android/app/build/outputs/apk/release/app-release-unsigned.apk" \
  "gen/android/app/build/outputs/apk/release/app-release.apk" \
  "gen/android/app/build/outputs/apk/release/app-release-unsigned.apk"
do
  if [[ -f "$candidate" ]]; then
    apk_src="$candidate"
    break
  fi
done

if [[ -z "$apk_src" ]]; then
  echo "✗ couldn't find the built APK in any expected location." >&2
  echo "  dx may have moved its output. Check the dx build log + adjust this script." >&2
  exit 1
fi

dest="$DIST/yoink-$VERSION-android.apk"
cp "$apk_src" "$dest"
echo "    APK staged at $dest"
