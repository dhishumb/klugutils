# Android bridge

This directory holds the Kotlin source + Gradle additions that pair
with the Rust JNI calls in `src/platform.rs` (the `android` module).

## Files

- **`BiometricBridge.kt`** — `dev.yoink.BiometricBridge` object with
  three `@JvmStatic` methods: `isBiometricAvailable`, `storeMasterKey`,
  `retrieveMasterKey`, `clearMasterKey`. Wraps AndroidKeyStore + GCM +
  BiometricPrompt.

## How it gets into the APK

`dx build --platform android` generates an Android Gradle project at
`gen/android/`. You need to:

1. Copy `BiometricBridge.kt` into the generated project:

   ```bash
   mkdir -p gen/android/app/src/main/java/dev/yoink
   cp crates/yoink-mobile/android-bridge/BiometricBridge.kt \
      gen/android/app/src/main/java/dev/yoink/
   ```

2. Add the AndroidX dependencies to `gen/android/app/build.gradle.kts`
   (or `build.gradle` — depending on what dx generates):

   ```kotlin
   dependencies {
       implementation("androidx.biometric:biometric:1.2.0-alpha05")
       implementation("androidx.fragment:fragment-ktx:1.6.2")
       implementation("androidx.core:core-ktx:1.12.0")
   }
   ```

3. Ensure the launching activity extends `FragmentActivity` (Dioxus's
   default `MainActivity` should — verify in the generated source).

4. Add the biometric permission to `AndroidManifest.xml`:

   ```xml
   <uses-permission android:name="android.permission.USE_BIOMETRIC" />
   ```

5. Rebuild: `dx build --platform android` (or `dx serve --platform android`
   to deploy + hot-reload onto a connected device).

## Why this is a separate dir

`dx` regenerates the `gen/android/` directory on first build. Anything
we put there directly risks being overwritten. Keeping our additions
here as the canonical source and copying them in is more robust until
Dioxus has a stable mechanism for "extra Kotlin files."

A future refinement: a small `dx` post-build hook that copies these
files automatically. Or a Gradle convention plugin. Both are nice-to-have;
the manual copy is fine while we iterate.
