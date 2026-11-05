//! The Artifactory login (3.15.0): a user ID and a password (or an API
//! key or identity token, which Artifactory takes in Basic auth the same
//! way), in `~/.pluck/artifactory.json`, encrypted as Pluck's other data
//! files are (`crypto`, the `HRDR1` format) and written with
//! `paths::atomic_write` (mode 0600).
//!
//! Neither is ever logged, shown or put on a command line: the user ID is
//! drawn masked (`sources::mask`), the password never at all, and `Debug`
//! prints neither. `Store` takes its file and key as values so tests run
//! it in a scratch dir with a fixed key, never the user's `~/.pluck`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "artifactory.json";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Creds {
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for Creds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Creds {{ user: {}, password: (hidden) }}",
            self.user_shown()
        )
    }
}

impl Creds {
    /// The user ID as rows show it: masked.
    pub fn user_shown(&self) -> String {
        crate::sources::mask(&self.user)
    }
}

/// Where the login is kept: the file, and the key (None: Pluck's own,
/// `crypto::encrypt`; a test passes a fixed one).
pub struct Store {
    path: Option<PathBuf>,
    key: Option<[u8; 32]>,
}

impl Store {
    /// `~/.pluck/artifactory.json` (or under `$PLUCK_HOME`) with Pluck's key.
    pub fn pluck() -> Store {
        Store {
            path: crate::paths::file(FILE),
            key: None,
        }
    }

    /// A store at `path` with `key` (tests).
    #[cfg(test)]
    pub fn at(path: PathBuf, key: [u8; 32]) -> Store {
        Store {
            path: Some(path),
            key: Some(key),
        }
    }

    fn encrypt(&self, b: &[u8]) -> Option<Vec<u8>> {
        match &self.key {
            Some(k) => crate::crypto::encrypt_with(k, b),
            None => crate::crypto::encrypt(b),
        }
    }

    fn decrypt(&self, b: &[u8]) -> Option<Vec<u8>> {
        match &self.key {
            Some(k) => crate::crypto::decrypt_with(k, b),
            None => crate::crypto::decrypt(b),
        }
    }

    /// The saved login; None when none was saved. Err: the file is there
    /// but does not decrypt or read (another key, a damaged file).
    pub fn load(&self) -> Result<Option<Creds>, String> {
        let Some(p) = &self.path else {
            return Err("no data directory for the credentials".into());
        };
        let bytes = match std::fs::read(p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{FILE}: {e}")),
        };
        let c: Creds = self
            .decrypt(&bytes)
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .ok_or_else(|| {
                format!("{FILE} could not be read: Update credentials saves it again")
            })?;
        Ok((!c.user.is_empty() && !c.password.is_empty()).then_some(c))
    }

    /// Save the login, encrypted, atomically; never plaintext.
    pub fn save(&self, c: &Creds) -> Result<(), String> {
        let Some(p) = &self.path else {
            return Err("no data directory for the credentials".into());
        };
        let json = serde_json::to_vec(c).map_err(|e| format!("{FILE}: {e}"))?;
        let blob = self
            .encrypt(&json)
            .ok_or("encrypt failed; refusing to write the credentials in plaintext")?;
        crate::paths::atomic_write(p, &blob).map_err(|e| format!("write {FILE}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_round_trips_encrypted_and_owner_only() {
        let dir = crate::paths::test_dir("artifactory-creds");
        let file = dir.join(FILE);
        let s = Store::at(file.clone(), [5u8; 32]);
        assert_eq!(s.load(), Ok(None), "no file: no login");
        let c = Creds {
            user: "user1".into(),
            password: "fake-pass".into(),
        };
        s.save(&c).unwrap();
        assert_eq!(s.load(), Ok(Some(c.clone())));
        let raw = std::fs::read(&file).unwrap();
        assert!(crate::crypto::has_magic(&raw));
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("user1") && !text.contains("fake-pass"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Another key: an error, never a login made up.
        let other = Store::at(file.clone(), [6u8; 32]);
        assert!(other.load().is_err());
        // Debug shows neither.
        let d = format!("{c:?}");
        assert!(!d.contains("user1") && !d.contains("fake-pass"), "{d}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
