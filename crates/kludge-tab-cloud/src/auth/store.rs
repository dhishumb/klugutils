//! Generated credentials in the store: `cloud/creds`, one row per
//! profile, so a login is shared by every session and survives a
//! restart until the credentials expire (like `~/.aws/cli/cache`).
//!
//! Row key: the profile name. Value (JSON):
//!
//! ```text
//! { "v": 1, "profile": "dev", "kind": "token",
//!   "access_key_id": "ASIA...", "secret_access_key": "...", "session_token": "...",
//!   "region": "eu-west-1", "expires_at": <unix s>, "obtained_at": <unix s>,
//!   "fingerprint": { "salt": "<32 hex>", "rounds": 4096, "hash": "<64 hex>" } }
//! ```
//!
//! `fingerprint` binds the row to the source's inputs (what
//! [`super::CredCache`] keys memory by): a row whose inputs changed (the
//! profile was edited) is removed on lookup. The in-memory fingerprint
//! hashes the profile's values, the password among them, so on disk it
//! is salted and stretched (PBKDF2-HMAC-SHA256) rather than stored as
//! is. Static keys are never written: they already live in the profile.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kludge_storage::{CLOUD_CREDS_TABLE, KvHandle, bump_cloud_creds_generation};
use serde_json::{Value, json};

use super::{CredKind, Creds, REFRESH_MARGIN, sigv4};

/// The table (`cloud/creds`).
pub const TABLE: &str = CLOUD_CREDS_TABLE;

/// PBKDF2 rounds for the stored fingerprint.
pub const ROUNDS: u32 = 4096;

/// The stored credentials over any [`KvHandle`]. Every method is sync
/// (the Lance backend `block_on`s): call from a blocking thread, never
/// from inside an async task.
#[derive(Clone)]
pub struct CredStore {
    kv: KvHandle,
}

/// What [`CredStore::list`] shows: no secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredInfo {
    pub profile: String,
    pub expires_at: SystemTime,
    pub obtained_at: SystemTime,
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn at(s: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(s)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// PBKDF2-HMAC-SHA256, one 32-byte block.
fn pbkdf2(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut msg = salt.to_vec();
    msg.extend_from_slice(&1u32.to_be_bytes());
    let mut u = sigv4::hmac_sha256(password, &msg);
    let mut t = u;
    for _ in 1..rounds.max(1) {
        u = sigv4::hmac_sha256(password, &u);
        for (a, b) in t.iter_mut().zip(u.iter()) {
            *a ^= b;
        }
    }
    t
}

#[doc(hidden)]
pub fn pbkdf2_for_tests(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    pbkdf2(password, salt, rounds)
}

/// 16 random bytes (the OS's, else a hash of the time and the pid).
fn salt() -> [u8; 16] {
    let mut out = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read;
        if std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut out))
            .is_ok()
        {
            return out;
        }
    }
    let seed = format!(
        "{:?} {} {:p}",
        SystemTime::now().duration_since(UNIX_EPOCH),
        std::process::id(),
        &out
    );
    out.copy_from_slice(&sigv4::sha256_hex(seed.as_bytes()).as_bytes()[..16]);
    out
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Does `row`'s fingerprint match `print`?
fn matches(row: &Value, print: &str) -> bool {
    let f = &row["fingerprint"];
    let (Some(salt), Some(rounds), Some(hash)) = (
        f["salt"].as_str().and_then(unhex),
        f["rounds"].as_u64(),
        f["hash"].as_str(),
    ) else {
        return false;
    };
    let rounds = u32::try_from(rounds).unwrap_or(ROUNDS).clamp(1, 1_000_000);
    hex(&pbkdf2(print.as_bytes(), &salt, rounds)) == hash
}

fn creds_of(row: &Value) -> Option<Creds> {
    let s = |k: &str| row[k].as_str().map(str::to_string);
    if row["kind"].as_str() != Some("token") {
        return None;
    }
    Some(Creds {
        access_key_id: s("access_key_id")?,
        secret_access_key: s("secret_access_key")?,
        session_token: s("session_token"),
        region: s("region")?,
        expires_at: Some(at(row["expires_at"].as_u64()?)),
        kind: CredKind::Token,
        stored: true,
    })
}

impl CredStore {
    /// The store over `kv`.
    pub fn new(kv: KvHandle) -> Self {
        Self { kv }
    }

    fn row(&self, profile: &str) -> Result<Option<Value>, String> {
        Ok(self
            .kv
            .get(TABLE, profile.as_bytes())?
            .map(|b| serde_json::from_slice(&b).unwrap_or(Value::Null)))
    }

    /// `profile`'s stored credentials when they were made from the
    /// inputs `print` names and are valid for more than
    /// [`REFRESH_MARGIN`] after `now`. A row from other inputs (the
    /// profile was edited) or one that no longer parses is removed; an
    /// expiring one is left for [`CredStore::save`] to replace.
    pub fn load(
        &self,
        profile: &str,
        print: &str,
        now: SystemTime,
    ) -> Result<Option<Creds>, String> {
        let Some(row) = self.row(profile)? else {
            return Ok(None);
        };
        let creds = creds_of(&row);
        if creds.is_none() || !matches(&row, print) {
            self.kv.delete(TABLE, profile.as_bytes())?;
            return Ok(None);
        }
        Ok(creds.filter(|c| c.expires_at.is_some_and(|at| at > now + REFRESH_MARGIN)))
    }

    /// Store `c` for `profile` (replacing what was there), bound to the
    /// inputs `print` names. Static keys and sets without an expiry are
    /// not written.
    pub fn save(
        &self,
        profile: &str,
        print: &str,
        c: &Creds,
        now: SystemTime,
    ) -> Result<(), String> {
        let Some(expires) = c.expires_at else {
            return Ok(());
        };
        if c.kind != CredKind::Token {
            return Ok(());
        }
        let salt = salt();
        let row = json!({
            "v": 1,
            "profile": profile,
            "kind": "token",
            "access_key_id": c.access_key_id,
            "secret_access_key": c.secret_access_key,
            "session_token": c.session_token,
            "region": c.region,
            "expires_at": secs(expires),
            "obtained_at": secs(now),
            "fingerprint": {
                "salt": hex(&salt),
                "rounds": ROUNDS,
                "hash": hex(&pbkdf2(print.as_bytes(), &salt, ROUNDS)),
            },
        });
        let bytes = serde_json::to_vec(&row).map_err(|e| e.to_string())?;
        self.kv.put(TABLE, profile.as_bytes(), &bytes)
    }

    /// Remove `profile`'s row. Returns rows removed (0 or 1).
    pub fn remove(&self, profile: &str) -> Result<usize, String> {
        let n = self.kv.delete_row(TABLE, profile.as_bytes())?;
        bump_cloud_creds_generation();
        Ok(n)
    }

    /// Remove every row. Returns how many.
    pub fn remove_all(&self) -> Result<usize, String> {
        let n = self.kv.delete_where_prefix(TABLE, b"")?;
        bump_cloud_creds_generation();
        Ok(n)
    }

    /// Remove the rows that expired by `now` (and any that no longer
    /// parse). Returns how many.
    pub fn prune_expired(&self, now: SystemTime) -> Result<usize, String> {
        let mut n = 0;
        for (k, v) in self.kv.iter(TABLE, 0, usize::MAX)? {
            let row: Value = serde_json::from_slice(&v).unwrap_or(Value::Null);
            let live = creds_of(&row)
                .and_then(|c| c.expires_at)
                .is_some_and(|at| at > now);
            if !live {
                self.kv.delete(TABLE, &k)?;
                n += 1;
            }
        }
        Ok(n)
    }

    /// Every stored row's profile and times (no secret), by profile.
    pub fn list(&self) -> Result<Vec<StoredInfo>, String> {
        let mut out: Vec<StoredInfo> = self
            .kv
            .iter(TABLE, 0, usize::MAX)?
            .into_iter()
            .filter_map(|(k, v)| {
                let row: Value = serde_json::from_slice(&v).ok()?;
                Some(StoredInfo {
                    profile: String::from_utf8_lossy(&k).into_owned(),
                    expires_at: at(row["expires_at"].as_u64()?),
                    obtained_at: at(row["obtained_at"].as_u64().unwrap_or(0)),
                })
            })
            .collect();
        out.sort_by(|a, b| a.profile.cmp(&b.profile));
        Ok(out)
    }

    /// Does the table exist with rows (worth compacting)?
    pub fn has_rows(&self) -> bool {
        self.kv.len(TABLE).is_ok_and(|n| n > 0)
    }
}

/// Startup housekeeping (the server's and standalone's start, beside
/// `EnvStore::prepare`): remove expired rows, then compact the table so
/// the removed secrets leave the old Lance versions too. Returns the log
/// lines (none when nothing expired).
pub fn prepare(kv: &KvHandle, now: SystemTime) -> Vec<String> {
    let store = CredStore::new(kv.clone());
    match store.prune_expired(now) {
        Ok(0) => Vec::new(),
        Ok(n) => {
            if kv.tables().is_ok_and(|t| t.iter().any(|t| t == TABLE)) {
                let _ = kv.compact(TABLE);
            }
            vec![format!("removed {n} expired cloud credential set(s)")]
        }
        Err(e) => vec![format!("cloud credentials: {e}")],
    }
}
