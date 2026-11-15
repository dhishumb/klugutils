//! Secrets: the value lives in the OS keychain (one entry per secret,
//! service `brand::KEYCHAIN_SERVICE`, account = the id, or `<id>-<12 hex>`
//! for a data dir other than `~/.pluck`, see `account`), the label and
//! slot in `secrets.json` (encrypted like the other data files).

#[cfg(any(target_os = "macos", target_os = "windows"))]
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
    if let Err(e) = crate::crypto::keychain_ready() {
        say!("no OS keychain available ({e}); secrets disabled");
    }
}

/// The Keychain account of secret `id`'s value: the id for the default
/// data dir (as every version wrote it), `<id>-<tag>` for any other
/// (`paths::dir_tag`), so a scratch `$PLUCK_HOME` never reads, overwrites
/// or deletes the user's values.
pub fn account(id: u64) -> String {
    let tag = crate::paths::dir().and_then(|d| crate::paths::dir_tag(&d));
    account_with(id, tag.as_deref())
}

fn account_with(id: u64, tag: Option<&str>) -> String {
    match tag {
        None => id.to_string(),
        Some(t) => format!("{id}-{t}"),
    }
}

// The `keyring` facade crate enables an embedded SQL keystore by default
// (which drags a C `zstd` build into every target), so we wire the one
// native store per platform straight into `keyring-core` instead.

#[cfg(target_os = "macos")]
pub(crate) fn pick_default_store() -> Result<(), keyring_core::Error> {
    use apple_native_keyring_store::keychain::Store;
    keyring_core::set_default_store(Store::new_with_configuration(&HashMap::new())?);
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn pick_default_store() -> Result<(), keyring_core::Error> {
    use windows_native_keyring_store::Store;
    keyring_core::set_default_store(Store::new_with_configuration(&HashMap::new())?);
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn pick_default_store() -> Result<(), keyring_core::Error> {
    Err(keyring_core::Error::PlatformFailure(Box::new(
        std::io::Error::other("no keychain store for this platform"),
    )))
}

fn entry(service: &str, id: u64) -> Result<Entry, String> {
    crate::crypto::keychain_ready()?;
    Entry::new(service, &account(id)).map_err(crate::crypto::describe)
}

/// Save `value` to the OS keychain under `id` (current service). Returns
/// Ok on success.
pub fn save(id: u64, value: &str) -> Result<(), String> {
    entry(KEYCHAIN_SERVICE, id)?
        .set_password(value)
        .map_err(crate::crypto::describe)
}

/// Fetch the value for `id` from the keychain service `service` (see
/// `service_of`; callers go through `store::fetch_secret`).
pub fn fetch_from(service: &str, id: u64) -> Result<String, String> {
    entry(service, id)?
        .get_password()
        .map_err(crate::crypto::describe)
}

/// Delete the value for `id` under `service`. Ignores "not found".
pub fn delete_from(service: &str, id: u64) -> Result<(), String> {
    let entry = entry(service, id)?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(e) => Err(crate::crypto::describe(e)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scratch_dir_tags_its_secret_accounts() {
        assert_eq!(account_with(7, None), "7");
        assert_eq!(account_with(7, Some("0123456789ab")), "7-0123456789ab");
        // Under `cargo test` the data dir is never the default one.
        assert_ne!(account(7), "7");
    }
}
