#!/usr/bin/env bash
# Build the yoink-mobile Android APK and stage it for release.
#
# This is invoked by scripts/release.sh when --android is passed, but you
# can also run it directly:
#
#   scripts/build-android.sh v0.1.0 dist/v0.1.0
#
# Prerequisites (one-time setup):
#   1. Android SDK + NDK installed. The easy path is to install Android
#      Studio, run the First Run wizard, then install NDK via SDK Manager.
#      Or run scripts/setup-android.sh (TODO) to do it via cmdline-tools.
#   2. Set ANDROID_HOME (or ANDROID_SDK_ROOT) and JAVA_HOME.
#      Typical macOS values:
#        export ANDROID_HOME="$HOME/Library/Android/sdk"
#        export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/<version>"
#        export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
#   3. cargo install dioxus-cli
#   4. rustup target add aarch64-linux-android armv7-linux-androideabi
#
# What this does:
#   1. dx build --platform android --release  (Rust + Gradle template gen)
#   2. Copies android-bridge/*.kt into the generated project under
#      dev.yoink package.
#   3. Patches MainActivity.kt to call DocumentPickerBridge.register(this)
#      in onCreate.
#   4. Patches AndroidManifest.xml to add USE_BIOMETRIC permission.
#   5. Patches build.gradle.kts to add the AndroidX deps the bridges need.
#   6. Re-runs `gradlew assembleDebug` to produce a fresh APK with the
#      patched sources.
#   7. Copies the APK to $DIST/yoink-<VERSION>-android.apk.

set -euo pipefail

VERSION="${1:?usage: $0 vX.Y.Z <dist-dir>}"
DIST="${2:?usage: $0 vX.Y.Z <dist-dir>}"

command -v dx >/dev/null || {
  echo "✗ dx CLI not installed. cargo install dioxus-cli" >&2
  exit 1
}

if [[ -z "${ANDROID_HOME:-}${ANDROID_SDK_ROOT:-}" ]]; then
  echo "✗ ANDROID_HOME / ANDROID_SDK_ROOT not set. Install Android SDK first" >&2
  exit 1
fi

if [[ -z "${JAVA_HOME:-}" ]]; then
  echo "✗ JAVA_HOME not set. Try: export JAVA_HOME=\"/Applications/Android Studio.app/Contents/jbr/Contents/Home\"" >&2
  exit 1
fi

REPO_ROOT="$(git rev-parse --show-toplevel)"

echo "    [android] dx build --platform android --release"
dx build --platform android --release --package yoink-mobile

# Locate the generated Gradle project. dx's output path has shifted
# across versions; try the known candidates.
GEN=""
for candidate in \
  "target/dx/yoink-mobile/release/android/app" \
  "gen/android/app"
do
  if [[ -d "$candidate" ]]; then
    GEN="$candidate"
    break
  fi
done

if [[ -z "$GEN" ]]; then
  echo "✗ couldn't find the dx-generated Android project." >&2
  echo "  Check the dx build log + adjust this script's search paths." >&2
  exit 1
fi

echo "    [android] patching generated project at $GEN"

# 1. Copy Kotlin bridges into the project under dev.yoink.
mkdir -p "$GEN/app/src/main/kotlin/dev/yoink"
cp "$REPO_ROOT/crates/yoink-mobile/android-bridge/BiometricBridge.kt" \
   "$REPO_ROOT/crates/yoink-mobile/android-bridge/DocumentPickerBridge.kt" \
   "$GEN/app/src/main/kotlin/dev/yoink/"

# 2. Replace MainActivity.kt with one that registers the picker launcher.
cat > "$GEN/app/src/main/kotlin/dev/dioxus/main/MainActivity.kt" <<'EOF'
package dev.dioxus.main

import android.os.Bundle

typealias BuildConfig = com.example.YoinkMobile.BuildConfig

class MainActivity : WryActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Register the ActivityResultLauncher for the SAF document picker
        // *before* the activity reaches STARTED state.
        dev.yoink.DocumentPickerBridge.register(this)
    }
}
EOF

# 3. Add USE_BIOMETRIC permission if missing.
manifest="$GEN/app/src/main/AndroidManifest.xml"
if ! grep -q "USE_BIOMETRIC" "$manifest"; then
  sed -i.bak 's|<uses-permission android:name="android.permission.INTERNET" />|<uses-permission android:name="android.permission.INTERNET" />\
    <uses-permission android:name="android.permission.USE_BIOMETRIC" />|' "$manifest"
  rm -f "$manifest.bak"
fi

# 4. Add AndroidX deps if missing.
gradle="$GEN/app/build.gradle.kts"
if ! grep -q "androidx.biometric" "$gradle"; then
  sed -i.bak 's|implementation("androidx.appcompat:appcompat:[0-9.]*")|&\
    implementation("androidx.biometric:biometric:1.2.0-alpha05")\
    implementation("androidx.fragment:fragment-ktx:1.8.5")\
    implementation("androidx.activity:activity-ktx:1.9.3")|' "$gradle"
  rm -f "$gradle.bak"
fi

# 5. Rebuild with the patched sources.
echo "    [android] running gradle assembleDebug"
(cd "$GEN" && ./gradlew assembleDebug -q)

# 6. Stage the APK.
apk_src=""
for candidate in \
  "$GEN/app/build/outputs/apk/release/app-release.apk" \
  "$GEN/app/build/outputs/apk/release/app-release-unsigned.apk" \
  "$GEN/app/build/outputs/apk/debug/app-debug.apk"
do
  if [[ -f "$candidate" ]]; then
    apk_src="$candidate"
    break
  fi
done

if [[ -z "$apk_src" ]]; then
  echo "✗ couldn't find the built APK after gradle build." >&2
  exit 1
fi

dest="$DIST/yoink-$VERSION-android.apk"
cp "$apk_src" "$dest"
echo "    APK staged at $dest (signed debug build — fine for sideloading)"
