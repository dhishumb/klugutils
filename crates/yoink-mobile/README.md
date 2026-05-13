# yoink-mobile

Read-only Dioxus UI on top of `yoink-core`. Targets Android (iOS is
explicitly out of scope). The desktop preview is the default
`cargo run` target so you can iterate on UX without an Android
toolchain installed.

## Status

| Target | Status | Notes |
| --- | --- | --- |
| Desktop preview | ✅ working | `cargo run -p yoink-mobile` |
| Android APK | 🟡 scaffolded | Code ready; needs Android SDK/NDK + manual Kotlin bridge copy to test |
| iOS | ❌ not planned | dropped — biometric/sideload was more friction than value |

## Desktop preview

The fastest iteration loop. No Android tooling needed.

```bash
cargo run -p yoink-mobile --release
```

Opens a 420×720 window. Walks through pick-vault → unlock → grouped
list → entry detail. Includes a "remember during this session"
checkbox that caches the decrypted master key in memory for the
running session (no biometric on desktop — that's mobile-only).

## Android build

Real biometric + the actual on-phone experience.

### Prerequisites

1. **Android Studio** (~5 GB) — installs the Android SDK + NDK +
   platform-tools (`adb`).
2. **Dioxus CLI**: `cargo install dioxus-cli`.
3. **Rust Android targets**:
   ```bash
   rustup target add aarch64-linux-android armv7-linux-androideabi
   ```
4. **A test device or emulator.** Physical devices iterate faster.
   Enable Developer Options + USB Debugging on the phone, plug it in,
   confirm with `adb devices`.

### Build pipeline

```bash
# From the workspace root:
dx build --platform android -p yoink-mobile
```

First run generates `gen/android/` — a full Gradle project. The build
will fail at the JNI link step until you copy the Kotlin bridge in:

```bash
mkdir -p gen/android/app/src/main/java/dev/yoink
cp crates/yoink-mobile/android-bridge/BiometricBridge.kt \
   gen/android/app/src/main/java/dev/yoink/
```

Then add the AndroidX deps to the generated `app/build.gradle.kts`
(see `crates/yoink-mobile/android-bridge/README.md` for the exact
snippet) and the `USE_BIOMETRIC` permission to `AndroidManifest.xml`.

Re-run `dx build --platform android`, then `dx serve --platform android`
to deploy to the connected device with hot reload.

### What still needs to be done before it can run on a phone

This commit lays down all the **Rust side** of Android biometric
support. The platform bridge code in `src/platform.rs` calls into the
Kotlin file via JNI; the Kotlin file does the AndroidKeyStore /
BiometricPrompt work.

Remaining work to actually see it run:

1. **Document picker** — currently a stub on `mobile` builds.
   Needs JNI to fire `Intent.ACTION_OPEN_DOCUMENT` and read the
   resulting URI through `ContentResolver`. Same Kotlin-helper pattern.
2. **Activity-as-FragmentActivity** — Dioxus's default
   `WryActivity` may not extend `FragmentActivity`; the
   biometric prompt requires it. If not, swap the activity or
   subclass to make it so.
3. **First-build adjustments** — Android Gradle setup is finicky;
   expect a round or two of "missing dependency" / "wrong API level"
   fixes the first time.

These are real-mobile-pipeline tasks. The Rust scaffolding is in
place — the work above is integration, not architecture.

## Architecture

```
┌────────────────────────────────────────────────────┐
│  yoink-mobile (this crate)                         │
│                                                    │
│  ┌──────────────────────────────────────────────┐  │
│  │  Dioxus components (main.rs)                 │  │
│  │     PickVault → Unlock → List → Detail       │  │
│  └──────────────┬───────────────────────────────┘  │
│                 │                                  │
│                 ▼                                  │
│         platform::current() : &dyn Platform        │
│                 │                                  │
│       ┌─────────┴─────────┐                        │
│       ▼                   ▼                        │
│  DesktopPlatform     AndroidPlatform               │
│  (in-memory)         (JNI → Kotlin bridge)         │
└────────────────────────────────────────────────────┘
                            │
                            ▼ JNI
                ┌─────────────────────────────┐
                │  dev.yoink.BiometricBridge  │
                │  (Kotlin, in android-bridge/)│
                │                             │
                │  AndroidKeyStore            │
                │  Cipher (AES/GCM)           │
                │  BiometricPrompt            │
                └─────────────────────────────┘
```

`yoink-core` (vault format, crypto) is consumed unchanged. The mobile
crate adds only:
- Dioxus UI components.
- A `Platform` trait + per-target impls.
- The Kotlin bridge (Android only).
