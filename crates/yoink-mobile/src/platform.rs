//! Platform bridge for parts of yoink-mobile that aren't pure UI.
//!
//! Each target (desktop preview, Android, iOS) implements [`Platform`]
//! with its own way of securing the master key behind a biometric (or,
//! on the desktop preview, an in-memory cache).
//!
//! UI components consume only the trait — they never see platform-specific
//! types. Swapping desktop for Android only swaps the `Platform` impl.

use std::sync::OnceLock;

/// Outcome of a biometric prompt.
#[derive(Debug)]
#[allow(dead_code)]
pub enum BiometricResult {
    /// User authenticated; here's the master key.
    Authenticated(Vec<u8>),
    /// No key is stored for this device yet.
    NotStored,
    /// User cancelled / biometric failed / not enrolled / etc.
    Denied(String),
    /// The platform itself doesn't support biometrics (desktop preview).
    Unsupported,
}

pub trait Platform: Send + Sync + 'static {
    // --- biometric ---------------------------------------------------

    /// True if this platform can store a key behind biometric. Desktop
    /// preview returns `false` (we'll fall back to an in-memory cache).
    fn biometric_available(&self) -> bool;

    /// Persist the master key behind a biometric gate (AndroidKeyStore
    /// on Android, in-memory cache on the desktop preview).
    fn store_master_key(&self, key: &[u8]) -> Result<(), String>;

    /// Retrieve a previously-stored master key, prompting biometric if
    /// the platform supports it. Returns `NotStored` if no key has been
    /// stored on this device yet.
    fn retrieve_master_key(&self) -> BiometricResult;

    /// Forget any stored key. Called from "forget this device" and
    /// on explicit lock.
    fn clear_master_key(&self) -> Result<(), String>;

    // --- vault picker ------------------------------------------------

    /// Show a native picker for the user to select their vault file.
    /// Returns a human-readable label for the chosen location (a
    /// filesystem path on desktop, a content URI on Android). The
    /// platform is responsible for persisting the selection so
    /// subsequent calls to [`Self::read_vault_bytes`] succeed without
    /// re-prompting.
    fn pick_vault(&self) -> Option<String>;

    /// Read the bytes of the previously-picked vault. Returns an error
    /// if no vault has been picked yet.
    fn read_vault_bytes(&self) -> Result<Vec<u8>, String>;

    /// The display label of the last picked vault, if one is known.
    /// On Android this survives app restarts (URI permission is
    /// persisted); on desktop it's in-memory only.
    fn last_vault_location(&self) -> Option<String>;

    /// Forget the picked vault — next launch will show the picker.
    fn clear_vault_location(&self) -> Result<(), String>;
}

/// Process-wide platform singleton. Set once in `main`, accessed from
/// anywhere in the UI via [`current`].
static PLATFORM: OnceLock<Box<dyn Platform>> = OnceLock::new();

pub fn install(p: Box<dyn Platform>) {
    PLATFORM.set(p).ok();
}

pub fn current() -> &'static dyn Platform {
    PLATFORM
        .get()
        .map(|p| p.as_ref())
        .expect("platform not installed — call platform::install() in main")
}

// ---------------------------------------------------------------------
// Desktop preview implementation: in-memory cache, no biometric prompt.
// The user opts in via the "remember" checkbox on unlock; this just
// avoids re-typing the master password while the desktop preview window
// is open. Nothing is persisted across launches.
// ---------------------------------------------------------------------

#[cfg(feature = "desktop")]
pub mod desktop {
    use super::{BiometricResult, Platform};
    use std::path::PathBuf;
    use std::sync::Mutex;

    pub struct DesktopPlatform {
        cached_key: Mutex<Option<Vec<u8>>>,
        picked_vault: Mutex<Option<PathBuf>>,
    }

    impl DesktopPlatform {
        pub fn new() -> Self {
            Self {
                cached_key: Mutex::new(None),
                picked_vault: Mutex::new(None),
            }
        }
    }

    impl Default for DesktopPlatform {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Platform for DesktopPlatform {
        fn biometric_available(&self) -> bool {
            // Desktop preview has no real biometric. We expose the
            // remember-toggle in the UI as "session cache" instead.
            false
        }

        fn store_master_key(&self, key: &[u8]) -> Result<(), String> {
            *self.cached_key.lock().map_err(|e| e.to_string())? = Some(key.to_vec());
            Ok(())
        }

        fn retrieve_master_key(&self) -> BiometricResult {
            match self.cached_key.lock() {
                Ok(g) => match g.clone() {
                    Some(k) => BiometricResult::Authenticated(k),
                    None => BiometricResult::NotStored,
                },
                Err(e) => BiometricResult::Denied(e.to_string()),
            }
        }

        fn clear_master_key(&self) -> Result<(), String> {
            *self.cached_key.lock().map_err(|e| e.to_string())? = None;
            Ok(())
        }

        fn pick_vault(&self) -> Option<String> {
            let path = rfd::FileDialog::new()
                .add_filter("yoink vault", &["yoink"])
                .set_title("Choose vault.yoink")
                .pick_file()?;
            let label = path.display().to_string();
            *self.picked_vault.lock().ok()? = Some(path);
            Some(label)
        }

        fn read_vault_bytes(&self) -> Result<Vec<u8>, String> {
            let path = self
                .picked_vault
                .lock()
                .map_err(|e| e.to_string())?
                .clone()
                .ok_or_else(|| "no vault picked".to_string())?;
            std::fs::read(&path).map_err(|e| e.to_string())
        }

        fn last_vault_location(&self) -> Option<String> {
            self.picked_vault
                .lock()
                .ok()?
                .as_ref()
                .map(|p| p.display().to_string())
        }

        fn clear_vault_location(&self) -> Result<(), String> {
            *self.picked_vault.lock().map_err(|e| e.to_string())? = None;
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------
// Android implementation.
//
// All the Android API work — AndroidKeyStore key generation, encrypt /
// decrypt with auth requirement, BiometricPrompt — happens in a
// companion Kotlin class `dev.yoink.BiometricBridge` (see
// crates/yoink-mobile/android-bridge/BiometricBridge.kt). This Rust
// module is a thin JNI wrapper that finds the class, calls its static
// methods, and marshals the byte arrays.
//
// Why a Kotlin helper instead of pure JNI:
// - BiometricPrompt is async and needs an Activity / FragmentActivity
//   context plus an Executor. Writing the callback wiring purely in
//   JNI is painful; Kotlin handles it in 20 lines.
// - KeyGenParameterSpec and Cipher.init use a lot of Java enums and
//   builder patterns. JNI-only would be 4× the code.
//
// The Activity is provided by Dioxus's mobile entry point and exposed
// via `ndk_context::android_context()`.
// ---------------------------------------------------------------------

#[cfg(all(target_os = "android", feature = "mobile"))]
pub mod android {
    use super::{BiometricResult, Platform};
    use jni::objects::{JByteArray, JClass, JObject, JString, JValue};
    use jni::sys::jboolean;
    use jni::{JNIEnv, JavaVM};

    pub struct AndroidPlatform;

    impl AndroidPlatform {
        pub fn new() -> Self {
            Self
        }
    }

    impl Platform for AndroidPlatform {
        fn biometric_available(&self) -> bool {
            with_env(|env, ctx| {
                let bridge = bridge_class(env)?;
                let result = env.call_static_method(
                    bridge,
                    "isBiometricAvailable",
                    "(Landroid/content/Context;)Z",
                    &[JValue::Object(&ctx)],
                );
                Ok(result.and_then(|v| v.z()).unwrap_or(false))
            })
            .unwrap_or(false)
        }

        fn store_master_key(&self, key: &[u8]) -> Result<(), String> {
            with_env(|env, ctx| {
                let bridge = bridge_class(env)?;
                let bytes = env.byte_array_from_slice(key).map_err(jerr)?;
                env.call_static_method(
                    bridge,
                    "storeMasterKey",
                    "(Landroid/content/Context;[B)V",
                    &[JValue::Object(&ctx), JValue::Object(&JObject::from(bytes))],
                )
                .map_err(jerr)?;
                Ok(())
            })
        }

        fn retrieve_master_key(&self) -> BiometricResult {
            match with_env(|env, ctx| {
                let bridge = bridge_class(env)?;
                // Static method returns Result<byte[], String>-ish via a
                // small RetrieveResult wrapper in the Kotlin side; here we
                // call retrieveMasterKey which returns a byte[] or null,
                // and falls through to NotStored on null.
                let jv = env
                    .call_static_method(
                        bridge,
                        "retrieveMasterKey",
                        "(Landroid/content/Context;)[B",
                        &[JValue::Object(&ctx)],
                    )
                    .map_err(jerr)?;
                let arr = jv.l().map_err(jerr)?;
                if arr.is_null() {
                    return Ok(BiometricResult::NotStored);
                }
                let bytes: Vec<u8> = env
                    .convert_byte_array(JByteArray::from(arr))
                    .map_err(jerr)?;
                Ok(BiometricResult::Authenticated(bytes))
            }) {
                Ok(r) => r,
                Err(e) => BiometricResult::Denied(e),
            }
        }

        fn clear_master_key(&self) -> Result<(), String> {
            with_env(|env, ctx| {
                let bridge = bridge_class(env)?;
                env.call_static_method(
                    bridge,
                    "clearMasterKey",
                    "(Landroid/content/Context;)V",
                    &[JValue::Object(&ctx)],
                )
                .map_err(jerr)?;
                Ok(())
            })
        }

        // --- vault picker -------------------------------------------

        fn pick_vault(&self) -> Option<String> {
            with_env(|env, ctx| {
                let bridge = picker_class(env)?;
                let result = env
                    .call_static_method(
                        bridge,
                        "pickVault",
                        "(Landroid/content/Context;)Ljava/lang/String;",
                        &[JValue::Object(&ctx)],
                    )
                    .map_err(jerr)?;
                let obj = result.l().map_err(jerr)?;
                if obj.is_null() {
                    return Ok(None);
                }
                let s: String = env
                    .get_string(&JString::from(obj))
                    .map_err(jerr)?
                    .into();
                Ok(Some(s))
            })
            .ok()
            .flatten()
        }

        fn read_vault_bytes(&self) -> Result<Vec<u8>, String> {
            with_env(|env, ctx| {
                let bridge = picker_class(env)?;
                let jv = env
                    .call_static_method(
                        bridge,
                        "readVaultBytes",
                        "(Landroid/content/Context;)[B",
                        &[JValue::Object(&ctx)],
                    )
                    .map_err(jerr)?;
                let arr = jv.l().map_err(jerr)?;
                if arr.is_null() {
                    return Err("no vault selected".to_string());
                }
                env.convert_byte_array(JByteArray::from(arr)).map_err(jerr)
            })
        }

        fn last_vault_location(&self) -> Option<String> {
            with_env(|env, ctx| {
                let bridge = picker_class(env)?;
                let result = env
                    .call_static_method(
                        bridge,
                        "lastPickedLabel",
                        "(Landroid/content/Context;)Ljava/lang/String;",
                        &[JValue::Object(&ctx)],
                    )
                    .map_err(jerr)?;
                let obj = result.l().map_err(jerr)?;
                if obj.is_null() {
                    return Ok(None);
                }
                let s: String = env
                    .get_string(&JString::from(obj))
                    .map_err(jerr)?
                    .into();
                Ok(Some(s))
            })
            .ok()
            .flatten()
        }

        fn clear_vault_location(&self) -> Result<(), String> {
            with_env(|env, ctx| {
                let bridge = picker_class(env)?;
                env.call_static_method(
                    bridge,
                    "clearPickedVault",
                    "(Landroid/content/Context;)V",
                    &[JValue::Object(&ctx)],
                )
                .map_err(jerr)?;
                Ok(())
            })
        }
    }

    fn picker_class<'a>(env: &mut JNIEnv<'a>) -> Result<JClass<'a>, String> {
        env.find_class("dev/yoink/DocumentPickerBridge")
            .map_err(jerr)
    }

    /// Locate the `dev.yoink.BiometricBridge` class through the current
    /// JNI environment. The class is loaded automatically because it's
    /// part of the app's APK.
    fn bridge_class<'a>(env: &mut JNIEnv<'a>) -> Result<JClass<'a>, String> {
        env.find_class("dev/yoink/BiometricBridge").map_err(jerr)
    }

    /// Run `f` with a fresh `JNIEnv` and the Android `Context`.
    fn with_env<R>(
        f: impl FnOnce(&mut JNIEnv, JObject) -> Result<R, String>,
    ) -> Result<R, String> {
        let ctx = ndk_context::android_context();
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.map_err(jerr)?;
        let mut env = vm.attach_current_thread().map_err(jerr)?;
        // SAFETY: ndk_context guarantees this is a valid Context jobject
        // for the lifetime of the process.
        let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
        f(&mut env, activity)
    }

    fn jerr<E: std::fmt::Display>(e: E) -> String {
        e.to_string()
    }
}

// iOS is not supported. yoink-mobile targets Android for biometric
// integration; iOS sideloading is out of scope for this project.
