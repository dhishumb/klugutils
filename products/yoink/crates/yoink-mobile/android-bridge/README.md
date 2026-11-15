# Android bridge

This directory holds the Kotlin source + Gradle additions that pair
with the Rust JNI calls in `src/platform.rs` (the `android` module).

## Files

- **`BiometricBridge.kt`** — `dev.yoink.BiometricBridge` object with
  four `@JvmStatic` methods: `isBiometricAvailable`, `storeMasterKey`,
  `retrieveMasterKey`, `clearMasterKey`. Wraps AndroidKeyStore + GCM +
  BiometricPrompt.
- **`DocumentPickerBridge.kt`** — `dev.yoink.DocumentPickerBridge`
  object exposing `register`, `pickVault`, `lastPickedLabel`,
  `readVaultBytes`, `clearPickedVault`. Wraps Storage Access
  Framework + ContentResolver, persists URI permission across launches.

## How it gets into the APK

`dx build --platform android` generates an Android Gradle project at
`gen/android/`. You need to:

1. Copy both Kotlin files into the generated project:

   ```bash
   mkdir -p gen/android/app/src/main/java/dev/yoink
   cp crates/yoink-mobile/android-bridge/BiometricBridge.kt \
      crates/yoink-mobile/android-bridge/DocumentPickerBridge.kt \
      gen/android/app/src/main/java/dev/yoink/
   ```

2. Add the AndroidX dependencies to `gen/android/app/build.gradle.kts`
   (or `build.gradle` — depending on what dx generates):

   ```kotlin
   dependencies {
       implementation("androidx.biometric:biometric:1.2.0-alpha05")
       implementation("androidx.fragment:fragment-ktx:1.6.2")
       implementation("androidx.core:core-ktx:1.12.0")
       implementation("androidx.activity:activity-ktx:1.8.2")
   }
   ```

3. Ensure the launching activity extends `FragmentActivity` (Dioxus's
   default `MainActivity` should — verify in the generated source).

4. Wire `DocumentPickerBridge.register(this)` into `MainActivity.onCreate`
   — it has to happen before the activity reaches STARTED state, or the
   ActivityResultLauncher registration throws:

   ```kotlin
   class MainActivity : FragmentActivity() {
       override fun onCreate(savedInstanceState: Bundle?) {
           super.onCreate(savedInstanceState)
           dev.yoink.DocumentPickerBridge.register(this)
           // ...rest of Dioxus's generated bootstrap
       }
   }
   ```

5. Add the biometric permission to `AndroidManifest.xml`:

   ```xml
   <uses-permission android:name="android.permission.USE_BIOMETRIC" />
   ```

6. Rebuild: `dx build --platform android` (or `dx serve --platform android`
   to deploy + hot-reload onto a connected device).

## Why this is a separate dir

`dx` regenerates the `gen/android/` directory on first build. Anything
we put there directly risks being overwritten. Keeping our additions
here as the canonical source and copying them in is more robust until
Dioxus has a stable mechanism for "extra Kotlin files."

A future refinement: a small `dx` post-build hook that copies these
files automatically. Or a Gradle convention plugin. Both are nice-to-have;
the manual copy is fine while we iterate.
