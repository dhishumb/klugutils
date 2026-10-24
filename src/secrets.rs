use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use keyring_core::Entry;
use serde::{Deserialize, Serialize};

const SERVICE: &str = "Hoarder";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretRef {
    pub id: u64,
    pub label: String,
    pub created_at: SystemTime,
    /// Explicit slot hotkey (1–9) assigned with ⌘N. See `Snapshot::nth`.
    #[serde(default)]
    pub slot: Option<u8>,
}

pub fn init() {
    if let Err(e) = pick_default_store() {
        eprintln!("hoarder: no OS keychain available ({e}); secrets disabled");
    }
}

// The `keyring` facade crate enables an embedded SQL keystore by default
// (which drags a C `zstd` build into every target), so we wire the one
// native store per platform straight into `keyring-core` instead.

#[cfg(target_os = "macos")]
fn pick_default_store() -> Result<(), keyring_core::Error> {
    use apple_native_keyring_store::keychain::Store;
    keyring_core::set_default_store(Store::new_with_configuration(&HashMap::new())?);
    Ok(())
}

#[cfg(target_os = "windows")]
fn pick_default_store() -> Result<(), keyring_core::Error> {
    use windows_native_keyring_store::Store;
    keyring_core::set_default_store(Store::new_with_configuration(&HashMap::new())?);
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn pick_default_store() -> Result<(), keyring_core::Error> {
    Err(keyring_core::Error::PlatformFailure(std::sync::Arc::new(
        std::io::Error::other("no keychain store for this platform"),
    )))
}

/// Save `value` to the OS keychain under `id`. Returns Ok on success.
pub fn save(id: u64, value: &str) -> Result<(), String> {
    let entry = Entry::new(SERVICE, &id.to_string()).map_err(|e| format!("{e}"))?;
    entry.set_password(value).map_err(|e| format!("{e}"))
}

/// Fetch the value for `id` from the OS keychain.
pub fn fetch(id: u64) -> Result<String, String> {
    let entry = Entry::new(SERVICE, &id.to_string()).map_err(|e| format!("{e}"))?;
    entry.get_password().map_err(|e| format!("{e}"))
}

/// Delete the value for `id` from the OS keychain. Ignores "not found".
pub fn delete(id: u64) -> Result<(), String> {
    let entry = Entry::new(SERVICE, &id.to_string()).map_err(|e| format!("{e}"))?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("{e}")),
    }
}

pub fn metadata_path() -> Option<PathBuf> {
    crate::paths::file("secrets.json")
}

pub fn load_metadata() -> Vec<SecretRef> {
    let Some(p) = metadata_path() else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(&p) else {
        return Vec::new();
    };
    if let Some(plain) = crate::crypto::decrypt(&bytes) {
        return serde_json::from_slice(&plain).unwrap_or_default();
    }
    // Legacy plaintext fallback (one-time migration). Re-save immediately so
    // the on-disk file is encrypted from now on.
    if let Ok(items) = serde_json::from_slice::<Vec<SecretRef>>(&bytes) {
        eprintln!("hoarder: migrating secrets.json from plaintext to encrypted");
        save_metadata(&items);
        return items;
    }
    Vec::new()
}

pub fn save_metadata(refs: &[SecretRef]) {
    let Some(p) = metadata_path() else {
        return;
    };
    let Ok(json) = serde_json::to_vec(refs) else {
        eprintln!("hoarder: failed to serialize secrets metadata");
        return;
    };
    let Some(blob) = crate::crypto::encrypt(&json) else {
        eprintln!("hoarder: encrypt failed; refusing to write plaintext secrets metadata");
        return;
    };
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = crate::paths::atomic_write(&p, &blob) {
        eprintln!("hoarder: failed to save secrets metadata: {e}");
    }
}
