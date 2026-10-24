//! Secrets: the value lives in the OS keychain (one entry per secret,
//! service `brand::KEYCHAIN_SERVICE`, account = the id), the label and
//! slot in `secrets.json` (encrypted like the other data files).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use keyring_core::Entry;
use serde::{Deserialize, Serialize};

use crate::brand::KEYCHAIN_SERVICE;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretRef {
    pub id: u64,
    pub label: String,
    pub created_at: SystemTime,
    /// Explicit slot hotkey (1–9) assigned with ⌘N. See `Snapshot::nth`.
    #[serde(default)]
    pub slot: Option<u8>,
    /// The keychain service holding the value when it is not
    /// `KEYCHAIN_SERVICE`: a ref carried over by `migrate` whose value
    /// still sits under the pre-3.0 service. The first successful fetch
    /// moves the value and clears this (`store::fetch_secret`). Absent in
    /// the file (None) means the current service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
}

/// The keychain service `r`'s value is stored under.
pub fn service_of(r: &SecretRef) -> &str {
    r.service.as_deref().unwrap_or(KEYCHAIN_SERVICE)
}

pub fn init() {
    if let Err(e) = pick_default_store() {
        say!("no OS keychain available ({e}); secrets disabled");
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

fn entry(service: &str, id: u64) -> Result<Entry, String> {
    Entry::new(service, &id.to_string()).map_err(|e| format!("{e}"))
}

/// Save `value` to the OS keychain under `id` (current service). Returns
/// Ok on success.
pub fn save(id: u64, value: &str) -> Result<(), String> {
    entry(KEYCHAIN_SERVICE, id)?
        .set_password(value)
        .map_err(|e| format!("{e}"))
}

/// Fetch the value for `id` from the keychain service `service` (see
/// `service_of`; callers go through `store::fetch_secret`).
pub fn fetch_from(service: &str, id: u64) -> Result<String, String> {
    entry(service, id)?
        .get_password()
        .map_err(|e| format!("{e}"))
}

/// Delete the value for `id` under `service`. Ignores "not found".
pub fn delete_from(service: &str, id: u64) -> Result<(), String> {
    let entry = entry(service, id)?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("{e}")),
    }
}

pub const METADATA_FILE: &str = "secrets.json";

pub fn metadata_path() -> Option<PathBuf> {
    crate::paths::file(METADATA_FILE)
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
        say!("migrating secrets.json from plaintext to encrypted");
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
        say!("failed to serialize secrets metadata");
        return;
    };
    let Some(blob) = crate::crypto::encrypt(&json) else {
        say!("encrypt failed; refusing to write plaintext secrets metadata");
        return;
    };
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = crate::paths::atomic_write(&p, &blob) {
        say!("failed to save secrets metadata: {e}");
    }
}
