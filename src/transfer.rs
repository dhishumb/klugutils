//! `pluck store export` / `pluck store import`: moving the data to a new
//! Mac (docs/plans/security-baseline.md section 2b).
//!
//! An export is one file, 0600:
//!
//! ```text
//! PLUCK-EXPORT1\n
//! {"format":1,"kdf":"argon2id","m_kib":…,"t":…,"p":…,"salt":"…","nonce":"…","pluck":"3.17.0"}\n
//! XChaCha20-Poly1305(argon2id(passphrase, salt), nonce, payload, aad = the two lines above)
//! ```
//!
//! The payload is JSON: every data file decrypted (`items.json`,
//! `notes.json`, `secrets.json`, `artifactory.json`, `blobs/<id>.png`) and
//! the Secret values out of the Keychain, so they move too. The Keychain
//! data key itself is never in it. An import checks the passphrase,
//! checks every file, writes them re-encrypted under this Mac's key into
//! a staging dir, puts the Secret values into this Mac's Keychain (the
//! data dir's account rule), and then renames the files into place. It
//! runs only while the daemon is stopped (the caller holds the instance
//! lock), so no running daemon can write its in-memory history over the
//! imported one. `--replace` first moves the current files into
//! `before-import-<stamp>/` (still encrypted, plus their Secret values in
//! `secret-values.json`, encrypted the same way).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chacha20poly1305::aead::{Aead, KeyInit, Payload as AeadPayload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::crypto::{self, Vault};
use crate::secrets::SecretRef;

const MAGIC: &[u8] = b"PLUCK-EXPORT1\n";
/// The data files an export carries (besides `blobs/`).
pub const DATA_FILES: &[&str] = &[
    "items.json",
    "notes.json",
    "secrets.json",
    "artifactory.json",
];
const SECRETS_FILE: &str = "secrets.json";
/// In a `--replace` backup dir: the replaced Secrets' values.
pub const ASIDE_SECRETS: &str = "secret-values.json";

/// Argon2id cost, stored in each export's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kdf {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

/// 64 MiB, 3 passes, 1 lane (RFC 9106's second recommendation, one lane):
/// about half a second on an Apple silicon Mac.
pub const KDF: Kdf = Kdf {
    m_kib: 64 * 1024,
    t: 3,
    p: 1,
};

/// The largest cost an import accepts from a header (a hostile file must
/// not make it allocate without bound).
const MAX_M_KIB: u32 = 1024 * 1024;
const MAX_T: u32 = 16;
const MAX_P: u32 = 8;

#[derive(Serialize, Deserialize)]
struct Header {
    format: u32,
    kdf: String,
    m_kib: u32,
    t: u32,
    p: u32,
    #[serde(with = "b64")]
    salt: Vec<u8>,
    #[serde(with = "b64")]
    nonce: Vec<u8>,
    pluck: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Payload {
    /// Published path → plaintext bytes.
    files: BTreeMap<String, B64>,
    /// Secret id → value.
    secret_values: BTreeMap<u64, String>,
}

#[derive(Serialize, Deserialize)]
struct B64(#[serde(with = "b64")] Vec<u8>);

mod b64 {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

/// What an export or import moved (`--json` prints it).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub items: usize,
    pub pinned: usize,
    pub notes: usize,
    pub secrets: usize,
    pub images: usize,
    pub login: bool,
}

impl Counts {
    pub fn words(&self) -> String {
        format!(
            "{} items ({} pinned), {} notes, {} secrets, {} images, Artifactory login {}",
            self.items,
            self.pinned,
            self.notes,
            self.secrets,
            self.images,
            if self.login { "yes" } else { "no" }
        )
    }
}

/// `blobs/<digits>.png`, the only other path an export may carry.
fn is_blob_path(name: &str) -> bool {
    name.strip_prefix("blobs/")
        .and_then(|n| n.strip_suffix(".png"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// The data files present in `dir`, by published path.
fn present(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = DATA_FILES
        .iter()
        .filter(|n| dir.join(n).is_file())
        .map(|n| n.to_string())
        .collect();
    if let Ok(rd) = std::fs::read_dir(dir.join(crate::paths::BLOBS_DIR)) {
        let mut blobs: Vec<String> = rd
            .flatten()
            .map(|e| format!("blobs/{}", e.file_name().to_string_lossy()))
            .filter(|n| is_blob_path(n))
            .collect();
        blobs.sort();
        out.extend(blobs);
    }
    out
}

/// The counts of a set of plaintext files.
fn count(files: &BTreeMap<String, B64>) -> Result<Counts, String> {
    let mut c = Counts::default();
    if let Some(b) = files.get("items.json") {
        let items: Vec<crate::store::Item> = serde_json::from_slice(&b.0)
            .map_err(|e| format!("items.json: not Pluck's items ({e})"))?;
        c.items = items.len();
        c.pinned = items.iter().filter(|i| i.pinned).count();
    }
    if let Some(b) = files.get("notes.json") {
        let notes: Vec<serde_json::Value> = serde_json::from_slice(&b.0)
            .map_err(|_| "notes.json: not a list of notes".to_string())?;
        c.notes = notes.len();
    }
    if let Some(b) = files.get(SECRETS_FILE) {
        let refs: Vec<SecretRef> = serde_json::from_slice(&b.0)
            .map_err(|_| "secrets.json: not Pluck's secrets".to_string())?;
        c.secrets = refs.len();
    }
    if let Some(b) = files.get("artifactory.json") {
        serde_json::from_slice::<serde_json::Value>(&b.0)
            .map_err(|_| "artifactory.json: not JSON".to_string())?;
        c.login = true;
    }
    c.images = files.keys().filter(|n| is_blob_path(n)).count();
    Ok(c)
}

fn derive(pass: &str, salt: &[u8], kdf: Kdf) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = argon2::Params::new(kdf.m_kib, kdf.t, kdf.p, Some(32))
        .map_err(|e| format!("argon2 parameters: {e}"))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    a.hash_password_into(pass.as_bytes(), salt, out.as_mut())
        .map_err(|e| format!("argon2: {e}"))?;
    Ok(out)
}

/// Where the Secret values live: (service of a ref, account of an id).
pub trait SecretPlace {
    fn service(&self, r: &SecretRef) -> String;
    fn account(&self, id: u64) -> String;
}

/// This process's data dir (`secrets::service_of`, `secrets::account`).
pub struct Here;

impl SecretPlace for Here {
    fn service(&self, r: &SecretRef) -> String {
        crate::secrets::service_of(r).to_string()
    }
    fn account(&self, id: u64) -> String {
        crate::secrets::account(id)
    }
}

/// Every data file of `dir`, decrypted with `key`, plus the Secret
/// values. Returns the plaintext files, the values and how many values
/// were missing from the Keychain.
fn gather(
    dir: &Path,
    key: &[u8; 32],
    vault: &dyn Vault,
    place: &dyn SecretPlace,
) -> Result<(Payload, usize), String> {
    let mut p = Payload::default();
    for name in present(dir) {
        let bytes = std::fs::read(dir.join(&name)).map_err(|e| format!("{name}: {e}"))?;
        let plain = crypto::decrypt_with(key, &bytes)
            .ok_or_else(|| format!("{name} does not open with this Mac's store key"))?;
        p.files.insert(name, B64(plain));
    }
    let mut missing = 0;
    if let Some(b) = p.files.get(SECRETS_FILE) {
        let refs: Vec<SecretRef> = serde_json::from_slice(&b.0)
            .map_err(|_| "secrets.json: not Pluck's secrets".to_string())?;
        for r in &refs {
            match vault.get(&place.service(r), &place.account(r.id)) {
                Ok(Some(v)) => {
                    p.secret_values.insert(r.id, v);
                }
                Ok(None) => missing += 1,
                Err(e) => return Err(format!("secret #{}: {e}", r.id)),
            }
        }
    }
    Ok((p, missing))
}

/// What `export` did.
#[derive(Debug, Serialize)]
pub struct Exported {
    pub file: String,
    #[serde(flatten)]
    pub counts: Counts,
    /// Secrets whose value was not in the Keychain (their refs still move).
    pub secret_values_missing: usize,
}

/// Write the export of `dir` to `out` (refused when `out` exists).
pub fn export(
    dir: &Path,
    out: &Path,
    pass: &str,
    key: &[u8; 32],
    vault: &dyn Vault,
    place: &dyn SecretPlace,
    kdf: Kdf,
) -> Result<Exported, String> {
    if out.exists() {
        return Err(format!("{} already exists", out.display()));
    }
    let (payload, missing) = gather(dir, key, vault, place)?;
    let counts = count(&payload.files)?;
    let plain = Zeroizing::new(serde_json::to_vec(&payload).map_err(|e| format!("export: {e}"))?);
    drop(payload);
    let salt: [u8; 16] = crypto::random_bytes();
    let nonce: [u8; 24] = crypto::random_bytes();
    let header = Header {
        format: 1,
        kdf: "argon2id".into(),
        m_kib: kdf.m_kib,
        t: kdf.t,
        p: kdf.p,
        salt: salt.to_vec(),
        nonce: nonce.to_vec(),
        pluck: env!("CARGO_PKG_VERSION").into(),
    };
    let mut head = MAGIC.to_vec();
    head.extend(serde_json::to_vec(&header).map_err(|e| format!("export: {e}"))?);
    head.push(b'\n');
    let k = derive(pass, &salt, kdf)?;
    let cipher = XChaCha20Poly1305::new_from_slice(k.as_ref()).map_err(|_| "export: key")?;
    let sealed = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            AeadPayload {
                msg: &plain,
                aad: &head,
            },
        )
        .map_err(|_| "export: encryption failed")?;
    let mut file = head;
    file.extend(sealed);
    crate::paths::atomic_write(out, &file).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(Exported {
        file: out.display().to_string(),
        counts,
        secret_values_missing: missing,
    })
}

/// Why an import refused (each has the CLI's stable line).
#[derive(Debug, PartialEq, Eq)]
pub enum ImportError {
    WrongPassphrase,
    /// Data here, no `--replace`; where `--replace` would keep it.
    HasData(PathBuf),
    Other(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::WrongPassphrase => {
                f.write_str("store import: wrong passphrase or not a pluck export")
            }
            ImportError::HasData(p) => write!(
                f,
                "store import: the store already has data; use --replace (the current store is kept as {})",
                p.display()
            ),
            ImportError::Other(e) => write!(f, "store import: {e}"),
        }
    }
}

fn open_archive(bytes: &[u8], pass: &str) -> Result<Payload, ImportError> {
    let rest = bytes
        .strip_prefix(MAGIC)
        .ok_or(ImportError::WrongPassphrase)?;
    let nl = rest
        .iter()
        .position(|&b| b == b'\n')
        .ok_or(ImportError::WrongPassphrase)?;
    let header: Header =
        serde_json::from_slice(&rest[..nl]).map_err(|_| ImportError::WrongPassphrase)?;
    if header.format != 1
        || header.kdf != "argon2id"
        || header.nonce.len() != 24
        || header.salt.len() < 16
        || header.m_kib > MAX_M_KIB
        || header.t > MAX_T
        || header.p > MAX_P
    {
        return Err(ImportError::WrongPassphrase);
    }
    let head = &bytes[..MAGIC.len() + nl + 1];
    let kdf = Kdf {
        m_kib: header.m_kib,
        t: header.t,
        p: header.p,
    };
    let k = derive(pass, &header.salt, kdf).map_err(|_| ImportError::WrongPassphrase)?;
    let cipher =
        XChaCha20Poly1305::new_from_slice(k.as_ref()).map_err(|_| ImportError::WrongPassphrase)?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                XNonce::from_slice(&header.nonce),
                AeadPayload {
                    msg: &rest[nl + 1..],
                    aad: head,
                },
            )
            .map_err(|_| ImportError::WrongPassphrase)?,
    );
    let payload: Payload =
        serde_json::from_slice(&plain).map_err(|_| ImportError::WrongPassphrase)?;
    if let Some(bad) = payload
        .files
        .keys()
        .find(|n| !DATA_FILES.contains(&n.as_str()) && !is_blob_path(n))
    {
        return Err(ImportError::Other(format!(
            "unexpected file {bad:?} in the export"
        )));
    }
    Ok(payload)
}

/// What `import` did.
#[derive(Debug, Serialize)]
pub struct Imported {
    pub file: String,
    #[serde(flatten)]
    pub counts: Counts,
    /// Where `--replace` kept the previous store (None without one).
    pub backup: Option<String>,
}

/// Import `file` into `dir` under `key` (see the module docs). The caller
/// holds the instance lock. `stamp` names a `--replace` backup.
#[allow(clippy::too_many_arguments)]
pub fn import(
    dir: &Path,
    file: &Path,
    pass: &str,
    key: &[u8; 32],
    vault: &dyn Vault,
    place: &dyn SecretPlace,
    replace: bool,
    stamp: &str,
) -> Result<Imported, ImportError> {
    let other = ImportError::Other;
    let bytes = std::fs::read(file).map_err(|e| other(format!("{}: {e}", file.display())))?;
    let mut payload = open_archive(&bytes, pass)?;
    let counts = count(&payload.files).map_err(other)?;
    let aside = dir.join(format!("before-import-{stamp}"));
    let current = present(dir);
    if !current.is_empty() && !replace {
        return Err(ImportError::HasData(aside));
    }

    // Refs carried from a pre-3.0 install name the old service; their
    // values move under this Mac's current one, so the refs say so.
    let mut refs: Vec<SecretRef> = match payload.files.get(SECRETS_FILE) {
        Some(b) => serde_json::from_slice(&b.0).map_err(|_| other("secrets.json".into()))?,
        None => Vec::new(),
    };
    let legacy = refs.iter().any(|r| r.service.is_some());
    for r in &mut refs {
        r.service = None;
    }
    if legacy {
        let json = serde_json::to_vec(&refs).map_err(|e| other(e.to_string()))?;
        payload.files.insert(SECRETS_FILE.into(), B64(json));
    }

    // 1. Stage every file, encrypted under this Mac's key.
    let stage = dir.join(format!("import.tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    crate::paths::create_private_dir(&stage.join(crate::paths::BLOBS_DIR));
    let cleanup = |e: String| {
        let _ = std::fs::remove_dir_all(&stage);
        ImportError::Other(e)
    };
    for (name, plain) in &payload.files {
        let blob =
            crypto::encrypt_with(key, &plain.0).ok_or_else(|| cleanup("encrypt failed".into()))?;
        crate::paths::atomic_write(&stage.join(name), &blob)
            .map_err(|e| cleanup(format!("{name}: {e}")))?;
    }

    // 2. Keep the current Secret values (an imported id may reuse one).
    let mut previous: BTreeMap<u64, Option<String>> = BTreeMap::new();
    let current_refs: Vec<SecretRef> = std::fs::read(dir.join(SECRETS_FILE))
        .ok()
        .and_then(|b| crypto::decrypt_with(key, &b))
        .and_then(|p| serde_json::from_slice(&p).ok())
        .unwrap_or_default();
    let mut kept: BTreeMap<u64, String> = BTreeMap::new();
    for r in &current_refs {
        if let Ok(Some(v)) = vault.get(&place.service(r), &place.account(r.id)) {
            kept.insert(r.id, v);
        }
    }
    if replace && !current.is_empty() {
        crate::paths::create_private_dir(&aside.join(crate::paths::BLOBS_DIR));
        let json = Zeroizing::new(serde_json::to_vec(&kept).map_err(|e| cleanup(e.to_string()))?);
        let blob =
            crypto::encrypt_with(key, &json).ok_or_else(|| cleanup("encrypt failed".into()))?;
        crate::paths::atomic_write(&aside.join(ASIDE_SECRETS), &blob)
            .map_err(|e| cleanup(format!("{ASIDE_SECRETS}: {e}")))?;
    }

    // 3. The imported values into this Mac's Keychain; undone on failure.
    let current_service = crate::brand::KEYCHAIN_SERVICE;
    for r in &refs {
        let Some(v) = payload.secret_values.get(&r.id) else {
            continue;
        };
        let account = place.account(r.id);
        previous.insert(r.id, vault.get(current_service, &account).ok().flatten());
        if let Err(e) = vault.set(current_service, &account, v) {
            for (id, old) in &previous {
                let a = place.account(*id);
                let _ = match old {
                    Some(o) => vault.set(current_service, &a, o),
                    None => vault.delete(current_service, &a),
                };
            }
            return Err(cleanup(format!("secret #{}: {e}", r.id)));
        }
    }
    drop(payload);

    // 4. The current files aside, 5. the staged ones into place.
    let backup = if replace && !current.is_empty() {
        for name in &current {
            let _ = std::fs::rename(dir.join(name), aside.join(name));
        }
        Some(aside.display().to_string())
    } else {
        None
    };
    let staged = present(&stage);
    crate::paths::create_private_dir(&dir.join(crate::paths::BLOBS_DIR));
    for name in &staged {
        std::fs::rename(stage.join(name), dir.join(name))
            .map_err(|e| ImportError::Other(format!("{name}: {e}")))?;
    }
    let _ = std::fs::remove_dir_all(&stage);
    Ok(Imported {
        file: file.display().to_string(),
        counts,
        backup,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// An in-memory Keychain.
    #[derive(Default)]
    pub(crate) struct FakeVault(pub Mutex<HashMap<(String, String), String>>);

    impl Vault for FakeVault {
        fn get(&self, s: &str, a: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(&(s.into(), a.into())).cloned())
        }
        fn set(&self, s: &str, a: &str, v: &str) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert((s.into(), a.into()), v.into());
            Ok(())
        }
        fn delete(&self, s: &str, a: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(&(s.into(), a.into()));
            Ok(())
        }
    }

    /// Accounts tagged like a scratch data dir's.
    struct Tagged(&'static str);

    impl SecretPlace for Tagged {
        fn service(&self, r: &SecretRef) -> String {
            r.service
                .clone()
                .unwrap_or_else(|| crate::brand::KEYCHAIN_SERVICE.into())
        }
        fn account(&self, id: u64) -> String {
            format!("{id}-{}", self.0)
        }
    }

    /// Cheap enough for a debug build.
    const TEST_KDF: Kdf = Kdf {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    const PASS: &str = "correct horse battery";

    fn items_json() -> Vec<u8> {
        br#"[{"id":3,"kind":{"Text":"fake clipboard text"},"captured_at":{"secs_since_epoch":1,"nanos_since_epoch":0},"pinned":true},{"id":2,"kind":{"Text":"another"},"captured_at":{"secs_since_epoch":1,"nanos_since_epoch":0}}]"#.to_vec()
    }

    fn secrets_json() -> Vec<u8> {
        br#"[{"id":9,"label":"fake label","created_at":{"secs_since_epoch":1,"nanos_since_epoch":0}}]"#.to_vec()
    }

    /// A data dir with fake data under `key`, its Secret value in `vault`.
    fn fixture(dir: &Path, key: &[u8; 32], vault: &FakeVault, place: &dyn SecretPlace) {
        crate::paths::create_private_dir(&dir.join("blobs"));
        let put = |name: &str, plain: &[u8]| {
            std::fs::write(dir.join(name), crypto::encrypt_with(key, plain).unwrap()).unwrap();
        };
        put("items.json", &items_json());
        put(
            "notes.json",
            br#"[{"id":1,"label":"n","text":"fake note"}]"#,
        );
        put("secrets.json", &secrets_json());
        put(
            "artifactory.json",
            br#"{"user":"fake-user","password":"fake-pass"}"#,
        );
        put("blobs/5.png", b"\x89PNG fake");
        vault
            .set(
                crate::brand::KEYCHAIN_SERVICE,
                &place.account(9),
                "fake secret value",
            )
            .unwrap();
    }

    fn plain_files(dir: &Path, key: &[u8; 32]) -> BTreeMap<String, Vec<u8>> {
        present(dir)
            .into_iter()
            .map(|n| {
                let b = std::fs::read(dir.join(&n)).unwrap();
                let p = crypto::decrypt_with(key, &b).unwrap_or_else(|| panic!("{n} decrypts"));
                (n, p)
            })
            .collect()
    }

    #[test]
    fn export_then_import_into_a_second_dir_with_other_accounts_matches() {
        let root = crate::paths::test_dir("transfer-roundtrip");
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&b).unwrap();
        let (ka, kb) = ([1u8; 32], [2u8; 32]);
        let (va, vb) = (FakeVault::default(), FakeVault::default());
        let (pa, pb) = (Tagged("aaaaaaaaaaaa"), Tagged("bbbbbbbbbbbb"));
        fixture(&a, &ka, &va, &pa);
        let out = root.join("pluck.export");

        let e = export(&a, &out, PASS, &ka, &va, &pa, TEST_KDF).unwrap();
        assert_eq!(e.counts.items, 2);
        assert_eq!(e.counts.pinned, 1);
        assert_eq!(e.counts.notes, 1);
        assert_eq!(e.counts.secrets, 1);
        assert_eq!(e.counts.images, 1);
        assert!(e.counts.login);
        assert_eq!(e.secret_values_missing, 0);
        let raw = std::fs::read(&out).unwrap();
        for needle in [
            &b"fake clipboard text"[..],
            b"fake secret value",
            b"fake-pass",
            &ka[..],
        ] {
            assert!(
                !raw.windows(needle.len()).any(|w| w == needle),
                "plaintext in the export"
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&out).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(
            export(&a, &out, PASS, &ka, &va, &pa, TEST_KDF).is_err(),
            "no overwrite"
        );

        let i = import(&b, &out, PASS, &kb, &vb, &pb, false, "s").unwrap();
        assert_eq!(i.counts, e.counts);
        assert_eq!(i.backup, None);
        assert_eq!(
            plain_files(&a, &ka),
            plain_files(&b, &kb),
            "same data, other key"
        );
        assert_eq!(
            vb.get(crate::brand::KEYCHAIN_SERVICE, "9-bbbbbbbbbbbb")
                .unwrap()
                .as_deref(),
            Some("fake secret value")
        );
        assert!(
            vb.get(crate::brand::KEYCHAIN_SERVICE, "9-aaaaaaaaaaaa")
                .unwrap()
                .is_none()
        );
        assert!(!root.join("b").read_dir().unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("import.tmp")
        }));

        // Data there now: refused without --replace, nothing touched.
        let before = plain_files(&b, &kb);
        let err = import(&b, &out, PASS, &kb, &vb, &pb, false, "s").unwrap_err();
        assert!(matches!(err, ImportError::HasData(_)), "{err}");
        assert_eq!(plain_files(&b, &kb), before);

        // --replace keeps the current store aside, encrypted, with values.
        let i = import(&b, &out, PASS, &kb, &vb, &pb, true, "20261105T000000Z").unwrap();
        let aside = b.join("before-import-20261105T000000Z");
        assert_eq!(
            i.backup.as_deref(),
            Some(aside.display().to_string().as_str())
        );
        assert_eq!(plain_files(&aside, &kb), before);
        let kept =
            crypto::decrypt_with(&kb, &std::fs::read(aside.join(ASIDE_SECRETS)).unwrap()).unwrap();
        assert!(
            String::from_utf8(kept)
                .unwrap()
                .contains("fake secret value")
        );
        assert_eq!(plain_files(&b, &kb), plain_files(&a, &ka));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_wrong_passphrase_or_a_damaged_file_is_refused_and_nothing_changes() {
        let root = crate::paths::test_dir("transfer-wrong");
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&b).unwrap();
        let (ka, kb) = ([1u8; 32], [2u8; 32]);
        let (va, vb) = (FakeVault::default(), FakeVault::default());
        let (pa, pb) = (Tagged("aaaaaaaaaaaa"), Tagged("bbbbbbbbbbbb"));
        fixture(&a, &ka, &va, &pa);
        fixture(&b, &kb, &vb, &pb);
        let before = plain_files(&b, &kb);
        let out = root.join("pluck.export");
        export(&a, &out, PASS, &ka, &va, &pa, TEST_KDF).unwrap();

        for pass in ["wrong passphrase!", ""] {
            let err = import(&b, &out, pass, &kb, &vb, &pb, true, "s").unwrap_err();
            assert_eq!(err, ImportError::WrongPassphrase);
            assert_eq!(
                err.to_string(),
                "store import: wrong passphrase or not a pluck export"
            );
        }
        let mut damaged = std::fs::read(&out).unwrap();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        std::fs::write(root.join("damaged"), &damaged).unwrap();
        assert_eq!(
            import(&b, &root.join("damaged"), PASS, &kb, &vb, &pb, true, "s").unwrap_err(),
            ImportError::WrongPassphrase
        );
        std::fs::write(root.join("junk"), b"not an export").unwrap();
        assert_eq!(
            import(&b, &root.join("junk"), PASS, &kb, &vb, &pb, true, "s").unwrap_err(),
            ImportError::WrongPassphrase
        );
        assert_eq!(plain_files(&b, &kb), before, "store untouched");
        assert!(!b.join("before-import-s").exists());
        assert_eq!(vb.0.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_hostile_header_cannot_ask_for_unbounded_memory() {
        let mut f = MAGIC.to_vec();
        f.extend(br#"{"format":1,"kdf":"argon2id","m_kib":4294967295,"t":1,"p":1,"salt":"AAAAAAAAAAAAAAAAAAAAAA==","nonce":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","pluck":"x"}"#);
        f.push(b'\n');
        assert!(matches!(
            open_archive(&f, PASS),
            Err(ImportError::WrongPassphrase)
        ));
    }

    #[test]
    fn only_data_paths_count_as_blobs() {
        assert!(is_blob_path("blobs/12.png"));
        assert!(!is_blob_path("blobs/../x.png"));
        assert!(!is_blob_path("blobs/.png"));
        assert!(!is_blob_path("config.json"));
    }
}
