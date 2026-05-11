use crate::{
    config::Paths,
    crypto,
    model::{Entry, Settings, Vault},
    Error, Result,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::Path;

/// Vault schema before `Settings` was added (yoink ≤ phase 2).
#[derive(Serialize, Deserialize)]
struct LegacyVaultV1 {
    entries: Vec<Entry>,
}

/// `Settings` schema before `custom_categories` was added.
#[derive(Serialize, Deserialize)]
struct LegacySettingsV1 {
    idle_lock_secs: u64,
    clipboard_clear_secs: u64,
}

/// Vault schema after `Settings` was added but before `custom_categories`.
#[derive(Serialize, Deserialize)]
struct LegacyVaultV2 {
    entries: Vec<Entry>,
    settings: LegacySettingsV1,
}

impl From<LegacyVaultV1> for Vault {
    fn from(v: LegacyVaultV1) -> Self {
        Vault { entries: v.entries, settings: Settings::default() }
    }
}

impl From<LegacyVaultV2> for Vault {
    fn from(v: LegacyVaultV2) -> Self {
        Vault {
            entries: v.entries,
            settings: Settings {
                idle_lock_secs: v.settings.idle_lock_secs,
                clipboard_clear_secs: v.settings.clipboard_clear_secs,
                custom_categories: Vec::new(),
            },
        }
    }
}

/// Try every on-disk format we've ever shipped. Order matters — newest
/// format first so the common case is fast.
///
/// **Current format**: MessagePack with named fields (`rmp-serde`). Honors
/// `#[serde(default)]`, so adding fields to `Vault` or `Settings` is a
/// no-op for existing vaults.
///
/// **Legacy formats**: bincode, which is positional and broke whenever a
/// field was added. We kept structs around for each historical schema so
/// existing users don't lose data.
fn try_decode(bytes: &[u8]) -> Result<Vault> {
    if let Ok(v) = rmp_serde::from_slice::<Vault>(bytes) {
        return Ok(v);
    }
    if let Ok(v) = bincode::deserialize::<Vault>(bytes) {
        return Ok(v);
    }
    if let Ok(v) = bincode::deserialize::<LegacyVaultV2>(bytes) {
        return Ok(v.into());
    }
    if let Ok(v) = bincode::deserialize::<LegacyVaultV1>(bytes) {
        return Ok(v.into());
    }
    // Surface the MessagePack error so the message is meaningful for
    // current-format corruption.
    rmp_serde::from_slice::<Vault>(bytes).map(|_| unreachable!()).map_err(Error::from)
}

/// Load and decrypt the vault at `path`. Transparently upgrades older
/// on-disk schemas to the current `Vault` representation in memory; the
/// next `save()` rewrites the file in the current format.
pub fn load(path: &Path, password: &[u8]) -> Result<Vault> {
    let blob = fs::read(path)?;
    let mut plaintext = crypto::decrypt(password, &blob)?;
    let vault = try_decode(&plaintext)?;
    crypto::scrub(&mut plaintext);
    Ok(vault)
}

/// Encrypt and write the vault atomically: write to `path.tmp`, fsync,
/// rename over `path`. Rotate the existing file to `.bak` first.
pub fn save(paths: &Paths, vault: &Vault, password: &[u8]) -> Result<()> {
    paths.ensure_data_dir()?;
    // Always write in the current format (MessagePack with named fields).
    let mut plaintext = rmp_serde::to_vec_named(vault)?;
    let blob = crypto::encrypt(password, &plaintext)?;
    crypto::scrub(&mut plaintext);

    if paths.vault.exists() {
        // Rotate previous vault to .bak (best effort; ignore missing).
        let _ = fs::rename(&paths.vault, &paths.backup);
    }

    let tmp = paths.tmp_for(&paths.vault);
    {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(&blob)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &paths.vault)?;
    Ok(())
}

/// Initialize a brand-new empty vault at `paths.vault`. Fails if one exists.
pub fn init(paths: &Paths, password: &[u8]) -> Result<()> {
    if paths.vault.exists() {
        return Err(Error::Msg(format!(
            "vault already exists at {}",
            paths.vault.display()
        )));
    }
    save(paths, &Vault::new(), password)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Category, Entry};
    use tempfile::TempDir;

    fn paths_in(dir: &TempDir) -> Paths {
        Paths::with_data_dir(dir.path().to_path_buf())
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = TempDir::new().unwrap();
        let paths = paths_in(&dir);

        let mut v = Vault::new();
        let mut e = Entry::new(Category::Login, "github");
        e.username = Some("vikram".into());
        e.password = "swordfish".into();
        v.add(e);

        save(&paths, &v, b"master").unwrap();
        let loaded = load(&paths.vault, b"master").unwrap();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].title, "github");
        assert_eq!(loaded.entries[0].password, "swordfish");
    }

    #[test]
    fn wrong_password_does_not_decrypt() {
        let dir = TempDir::new().unwrap();
        let paths = paths_in(&dir);
        save(&paths, &Vault::new(), b"right").unwrap();
        assert!(matches!(load(&paths.vault, b"wrong"), Err(Error::BadPassword)));
    }

    #[test]
    fn save_rotates_backup() {
        let dir = TempDir::new().unwrap();
        let paths = paths_in(&dir);
        save(&paths, &Vault::new(), b"pw").unwrap();
        assert!(paths.vault.exists());
        assert!(!paths.backup.exists());
        save(&paths, &Vault::new(), b"pw").unwrap();
        assert!(paths.vault.exists());
        assert!(paths.backup.exists());
    }

    #[test]
    fn init_refuses_overwrite() {
        let dir = TempDir::new().unwrap();
        let paths = paths_in(&dir);
        init(&paths, b"pw").unwrap();
        assert!(init(&paths, b"pw").is_err());
    }

    /// Constructs a vault file using the *pre-Settings* schema and confirms
    /// the current `load()` decodes it, populating defaults.
    #[test]
    fn loads_legacy_v1_vault_pre_settings() {
        let dir = TempDir::new().unwrap();
        let paths = paths_in(&dir);
        paths.ensure_data_dir().unwrap();

        let mut e = Entry::new(Category::Login, "github");
        e.password = "swordfish".into();
        let legacy = LegacyVaultV1 { entries: vec![e] };
        let plaintext = bincode::serialize(&legacy).unwrap();
        let blob = crypto::encrypt(b"pw", &plaintext).unwrap();
        fs::write(&paths.vault, &blob).unwrap();

        let v = load(&paths.vault, b"pw").unwrap();
        assert_eq!(v.entries.len(), 1);
        assert_eq!(v.entries[0].password, "swordfish");
        assert_eq!(v.settings.idle_lock_secs, 300);
        assert!(v.settings.custom_categories.is_empty());
    }

    /// Constructs a vault file using the schema with `Settings` but no
    /// `custom_categories` and confirms the current `load()` upgrades it.
    #[test]
    fn loads_legacy_v2_vault_pre_custom_categories() {
        let dir = TempDir::new().unwrap();
        let paths = paths_in(&dir);
        paths.ensure_data_dir().unwrap();

        let legacy = LegacyVaultV2 {
            entries: vec![],
            settings: LegacySettingsV1 { idle_lock_secs: 120, clipboard_clear_secs: 5 },
        };
        let plaintext = bincode::serialize(&legacy).unwrap();
        let blob = crypto::encrypt(b"pw", &plaintext).unwrap();
        fs::write(&paths.vault, &blob).unwrap();

        let v = load(&paths.vault, b"pw").unwrap();
        assert_eq!(v.settings.idle_lock_secs, 120);
        assert_eq!(v.settings.clipboard_clear_secs, 5);
        assert!(v.settings.custom_categories.is_empty());
    }

    /// After loading a legacy bincode vault and saving once, the file is
    /// in MessagePack format (decodes via the fast path).
    #[test]
    fn save_after_legacy_load_writes_messagepack() {
        let dir = TempDir::new().unwrap();
        let paths = paths_in(&dir);
        paths.ensure_data_dir().unwrap();

        let legacy = LegacyVaultV1 { entries: vec![] };
        let plaintext = bincode::serialize(&legacy).unwrap();
        let blob = crypto::encrypt(b"pw", &plaintext).unwrap();
        fs::write(&paths.vault, &blob).unwrap();

        let v = load(&paths.vault, b"pw").unwrap();
        save(&paths, &v, b"pw").unwrap();

        // After save, the file decodes directly as MessagePack and *not* as
        // current-schema bincode (proves we migrated, not just round-tripped).
        let raw = fs::read(&paths.vault).unwrap();
        let pt = crypto::decrypt(b"pw", &raw).unwrap();
        rmp_serde::from_slice::<Vault>(&pt).expect("messagepack");
        assert!(
            bincode::deserialize::<Vault>(&pt).is_err(),
            "save should produce MessagePack, not bincode"
        );
    }

    /// MessagePack with named fields honors `#[serde(default)]` — adding a
    /// new field to `Settings` won't break decoding of vaults written before
    /// that field existed. We simulate this by stripping a field from a
    /// freshly-saved vault's plaintext and confirming it still decodes.
    #[test]
    fn messagepack_decode_uses_default_for_missing_fields() {
        // Encode the current Vault, then re-encode as a map without the
        // `custom_categories` field and verify it still decodes with default.
        let v = Vault::new();
        let bytes = rmp_serde::to_vec_named(&v).unwrap();

        // Decode to a generic Value, drop a field from settings, re-encode.
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let mut value = rmpv::decode::read_value(&mut cursor).unwrap();
        if let rmpv::Value::Map(top) = &mut value {
            for (k, v) in top.iter_mut() {
                if k.as_str() == Some("settings") {
                    if let rmpv::Value::Map(inner) = v {
                        inner.retain(|(kk, _)| kk.as_str() != Some("custom_categories"));
                    }
                }
            }
        }
        let mut stripped = Vec::new();
        rmpv::encode::write_value(&mut stripped, &value).unwrap();

        let decoded: Vault = rmp_serde::from_slice(&stripped).expect("default fills missing");
        assert!(decoded.settings.custom_categories.is_empty());
    }
}
