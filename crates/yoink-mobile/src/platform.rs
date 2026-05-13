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
    /// True if this platform can store a key behind biometric. Desktop
    /// preview returns `false` (we'll fall back to an in-memory cache).
    fn biometric_available(&self) -> bool;

    /// Persist the master key behind a biometric gate (Keychain on iOS,
    /// AndroidKeyStore on Android). On desktop preview this is a no-op
    /// or an in-memory cache.
    fn store_master_key(&self, key: &[u8]) -> Result<(), String>;

    /// Retrieve a previously-stored master key, prompting biometric if
    /// the platform supports it. Returns `NotStored` if no key has been
    /// stored on this device yet.
    fn retrieve_master_key(&self) -> BiometricResult;

    /// Forget any stored key. Called from a "forget this device"
    /// action and on explicit lock.
    fn clear_master_key(&self) -> Result<(), String>;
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
    use std::sync::Mutex;

    pub struct DesktopPlatform {
        cached: Mutex<Option<Vec<u8>>>,
    }

    impl DesktopPlatform {
        pub fn new() -> Self {
            Self { cached: Mutex::new(None) }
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
            *self.cached.lock().map_err(|e| e.to_string())? = Some(key.to_vec());
            Ok(())
        }

        fn retrieve_master_key(&self) -> BiometricResult {
            match self.cached.lock() {
                Ok(g) => match g.clone() {
                    Some(k) => BiometricResult::Authenticated(k),
                    None => BiometricResult::NotStored,
                },
                Err(e) => BiometricResult::Denied(e.to_string()),
            }
        }

        fn clear_master_key(&self) -> Result<(), String> {
            *self.cached.lock().map_err(|e| e.to_string())? = None;
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------
// Android implementation — stub for now.
// Real impl will JNI-call AndroidKeyStore + BiometricPrompt. The plumbing
// is more involved than iOS because BiometricPrompt is async and needs
// an Activity context; the Dioxus mobile launcher must hand that off.
// ---------------------------------------------------------------------

#[cfg(all(target_os = "android", feature = "mobile"))]
pub mod android {
    use super::{BiometricResult, Platform};

    pub struct AndroidPlatform;

    impl AndroidPlatform {
        pub fn new() -> Self {
            Self
        }
    }

    impl Platform for AndroidPlatform {
        fn biometric_available(&self) -> bool {
            // TODO: JNI call to BiometricManager.canAuthenticate(BIOMETRIC_STRONG).
            false
        }

        fn store_master_key(&self, _key: &[u8]) -> Result<(), String> {
            // TODO: KeyStore.getInstance("AndroidKeyStore"), generate a
            // symmetric key with setUserAuthenticationRequired(true),
            // encrypt the master key, persist ciphertext.
            Err("android biometric not yet implemented".into())
        }

        fn retrieve_master_key(&self) -> BiometricResult {
            // TODO: BiometricPrompt.authenticate(...) → on success,
            // decrypt + return the master key bytes.
            BiometricResult::Unsupported
        }

        fn clear_master_key(&self) -> Result<(), String> {
            // TODO: KeyStore.deleteEntry(alias)
            Err("android biometric not yet implemented".into())
        }
    }
}

// ---------------------------------------------------------------------
// iOS implementation — stub for now.
// Real impl will use security-framework crate or direct Security/
// LocalAuthentication FFI via objc2.
// ---------------------------------------------------------------------

#[cfg(all(target_os = "ios", feature = "mobile"))]
pub mod ios {
    use super::{BiometricResult, Platform};

    pub struct IosPlatform;

    impl IosPlatform {
        pub fn new() -> Self {
            Self
        }
    }

    impl Platform for IosPlatform {
        fn biometric_available(&self) -> bool {
            // TODO: LAContext.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics)
            false
        }

        fn store_master_key(&self, _key: &[u8]) -> Result<(), String> {
            // TODO: SecItemAdd with kSecAccessControl
            // (SecAccessControlCreateWithFlags + kSecAccessControlBiometryCurrentSet).
            Err("ios biometric not yet implemented".into())
        }

        fn retrieve_master_key(&self) -> BiometricResult {
            // TODO: SecItemCopyMatching with the same access control;
            // OS prompts Face ID / Touch ID automatically.
            BiometricResult::Unsupported
        }

        fn clear_master_key(&self) -> Result<(), String> {
            // TODO: SecItemDelete
            Err("ios biometric not yet implemented".into())
        }
    }
}
