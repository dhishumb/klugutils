//! The master (recovery) key (docs/plans/security-baseline.md section 2c,
//! the shared contract in docs/plans/pluck-move-mac.md).
//!
//! An age X25519 key pair. `pluck recovery create` makes it, prints the
//! secret half (`AGE-SECRET-KEY-1…`) once and never stores it; the public
//! half (`age1…`) goes to `~/.klugutils/recovery.pub` (0600, its dir 0700;
//! klug copied the old `~/.config/dhishumb/recovery.pub` there), or to
//! `$DHISHUMB_RECOVERY_PUB` when that is set (tests point it at a scratch
//! file; honoured in every build, as in every product).
//!
//! Pluck seals its own data key to that recipient: `<data dir>/db-key.age`
//! (the 32 key bytes, age-encrypted) and `<data dir>/db-key.age.recipient`
//! (the recipient it was sealed to; X25519 stanzas do not name it), both
//! 0600. The daemon reseals at start when the blob is missing or sealed to
//! another recipient, and on request (`ipc::Request::Seal`, 3.17.4) right
//! after Settings › Security or `pluck recovery create | rotate` wrote a
//! new recipient, with the key it already holds (`seal_now`); `pluck store
//! seal` does it by hand. Sealing needs only
//! the public half, so Pluck never holds the secret one after printing it.
//! `pluck store recover` takes the secret (TTY with echo off, or one stdin
//! line), opens the blob, proves the key opens the store and puts it into
//! this Mac's Keychain under the data dir's account (`paths::key_account`).

use std::path::{Path, PathBuf};
use std::str::FromStr;

use age::secrecy::ExposeSecret;
use serde::Serialize;
use zeroize::Zeroizing;

/// Overrides the recipient file's path.
pub const PUB_ENV: &str = "DHISHUMB_RECOVERY_PUB";
pub const BLOB_FILE: &str = "db-key.age";
pub const BLOB_RECIPIENT_FILE: &str = "db-key.age.recipient";

/// `$DHISHUMB_RECOVERY_PUB` (an empty value is unset), else
/// `~/.klugutils/recovery.pub` (`klug_paths::recovery_pub`; `klug migrate`
/// copied the old `~/.config/dhishumb/recovery.pub` there).
/// Under `cargo test` an unset variable never means the real file.
pub fn recipient_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        if let Some(p) = std::env::var_os(PUB_ENV).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(p));
        }
        Some(std::env::temp_dir().join(format!("pluck-unit-{}-recovery.pub", std::process::id())))
    }
    #[cfg(not(test))]
    {
        recipient_path_in(&klug_paths::System)
    }
}

/// `recipient_path` with the environment given.
fn recipient_path_in(env: &dyn klug_paths::Env) -> Option<PathBuf> {
    if let Some(p) = env.var_os(PUB_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    klug_paths::recovery_pub_in(env)
}

/// The recipient in `path`: its first line that starts `age1`. None when
/// the file is missing.
pub fn read_recipient(path: &Path) -> Result<Option<String>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("age1"))
        .ok_or_else(|| format!("{}: no age1… recipient in it", path.display()))?;
    age::x25519::Recipient::from_str(line)
        .map_err(|e| format!("{}: not an age recipient ({e})", path.display()))?;
    Ok(Some(line.to_string()))
}

/// A new key pair: (secret `AGE-SECRET-KEY-1…`, recipient `age1…`).
pub fn generate() -> (Zeroizing<String>, String) {
    let id = age::x25519::Identity::generate();
    let secret = Zeroizing::new(id.to_string().expose_secret().to_string());
    (secret, id.to_public().to_string())
}

/// Why `create` did not write.
#[derive(Debug, PartialEq, Eq)]
pub enum CreateError {
    /// `recovery create` with a recipient already there.
    Exists(PathBuf),
    Io(String),
}

impl std::fmt::Display for CreateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CreateError::Exists(p) => write!(
                f,
                "a recovery key already exists ({}); use: pluck recovery rotate",
                p.display()
            ),
            CreateError::Io(e) => f.write_str(e),
        }
    }
}

/// A new pair written to `path` (`rotate`: replacing what is there).
/// Returns the secret, to show once, and the recipient.
pub fn create_at(path: &Path, rotate: bool) -> Result<(Zeroizing<String>, String), CreateError> {
    if !rotate && path.exists() {
        return Err(CreateError::Exists(path.to_path_buf()));
    }
    let (secret, recipient) = generate();
    if let Some(parent) = path.parent() {
        crate::paths::create_private_dir(parent);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    crate::paths::atomic_write(path, format!("{recipient}\n").as_bytes())
        .map_err(|e| CreateError::Io(format!("{}: {e}", path.display())))?;
    Ok((secret, recipient))
}

/// The status in the shared shape: `{"recovery": "sealed"|"stale"|"none",
/// "recipient", "sealed_to", "blob"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub recovery: &'static str,
    pub recipient: Option<String>,
    pub sealed_to: Option<String>,
    pub blob: String,
}

impl Status {
    /// The one-line text form (as Kludge's `db seal` prints it).
    pub fn line(&self) -> String {
        match (self.recovery, &self.recipient, &self.sealed_to) {
            ("sealed", Some(r), _) => format!("recovery: sealed to {r}"),
            ("stale", Some(r), Some(old)) => {
                format!("recovery: sealed to an old recipient ({old}); current is {r}")
            }
            ("stale", Some(r), None) => format!("recovery: not sealed yet; current is {r}"),
            _ => "recovery: not sealed (no recovery.pub)".into(),
        }
    }
}

/// The seal of the data dir `dir` against `recipient` (None: no
/// `recovery.pub`).
pub fn status_of(dir: &Path, recipient: Option<&str>) -> Status {
    let blob = dir.join(BLOB_FILE);
    let sealed_to = blob
        .exists()
        .then(|| std::fs::read_to_string(dir.join(BLOB_RECIPIENT_FILE)).ok())
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let recovery = match (recipient, &sealed_to) {
        (None, _) => "none",
        (Some(r), Some(s)) if r == s => "sealed",
        (Some(_), _) => "stale",
    };
    Status {
        recovery,
        recipient: recipient.map(str::to_string),
        sealed_to,
        blob: blob.display().to_string(),
    }
}

/// This data dir's status against the current `recovery.pub`.
pub fn status() -> Result<Status, String> {
    let dir = crate::paths::dir().ok_or("no data directory")?;
    let recipient = match recipient_path() {
        Some(p) => read_recipient(&p)?,
        None => None,
    };
    Ok(status_of(&dir, recipient.as_deref()))
}

/// Seal `key` to `recipient` into `dir` (both files 0600).
pub fn seal_into(dir: &Path, key: &[u8; 32], recipient: &str) -> Result<(), String> {
    let r = age::x25519::Recipient::from_str(recipient)
        .map_err(|e| format!("not an age recipient ({e})"))?;
    let blob = age::encrypt(&r, key).map_err(|e| format!("age: {e}"))?;
    crate::paths::atomic_write(&dir.join(BLOB_FILE), &blob)
        .map_err(|e| format!("{BLOB_FILE}: {e}"))?;
    crate::paths::atomic_write(
        &dir.join(BLOB_RECIPIENT_FILE),
        format!("{recipient}\n").as_bytes(),
    )
    .map_err(|e| format!("{BLOB_RECIPIENT_FILE}: {e}"))
}

/// Seal when the blob is missing or sealed to another recipient. Ok(None):
/// nothing to do (sealed, or no `recovery.pub`); Ok(Some(r)): sealed now.
pub fn reseal(
    dir: &Path,
    key: &[u8; 32],
    recipient: Option<&str>,
) -> Result<Option<String>, String> {
    let st = status_of(dir, recipient);
    match (st.recovery, recipient) {
        ("stale", Some(r)) => {
            seal_into(dir, key, r)?;
            Ok(Some(r.to_string()))
        }
        _ => Ok(None),
    }
}

/// The daemon's start: reseal if needed, one log line when it did.
pub fn seal_on_start(key: &[u8; 32]) {
    let Some(dir) = crate::paths::dir() else {
        return;
    };
    let recipient = match recipient_path().map(|p| read_recipient(&p)) {
        Some(Ok(r)) => r,
        Some(Err(e)) => {
            say!("recovery: {e}; not sealing");
            return;
        }
        None => None,
    };
    match reseal(&dir, key, recipient.as_deref()) {
        Ok(Some(r)) => say!("recovery: key sealed to {r}"),
        Ok(None) => {}
        Err(e) => say!("recovery: could not seal the key ({e})"),
    }
}

/// The daemon's seal on request (3.17.4: a recovery key was just made or
/// rotated): `key` is the one it already holds (None: its store is
/// closed), never the Keychain read again. The line to show.
pub fn seal_now(
    dir: &Path,
    key: Option<&[u8; 32]>,
    recipient: Result<Option<String>, String>,
) -> Result<String, String> {
    let recipient = recipient?.ok_or("there is no recovery key (recovery.pub) to seal to")?;
    let key = key.ok_or("Pluck's store is closed, so its key is not here to seal")?;
    match reseal(dir, key, Some(&recipient)) {
        Ok(Some(r)) => {
            say!("recovery: key sealed to {r} (on request)");
            Ok("Pluck: sealed to the current key".into())
        }
        Ok(None) => Ok("Pluck: already sealed to the current key".into()),
        Err(e) => {
            say!("recovery: could not seal the key on request ({e})");
            Err(format!("could not seal ({e})"))
        }
    }
}

/// `seal_now` for this daemon: its data dir, its key, `recovery.pub`.
pub fn seal_held(key: Option<&[u8; 32]>) -> Result<String, String> {
    let dir = crate::paths::dir().ok_or("no data directory")?;
    let recipient = match recipient_path() {
        Some(p) => read_recipient(&p),
        None => Ok(None),
    };
    seal_now(&dir, key, recipient)
}

/// Why `unseal` failed. Each has one stable line (the CLI's).
#[derive(Debug, PartialEq, Eq)]
pub enum UnsealError {
    NotASecret,
    NoBlob(PathBuf),
    WrongSecret,
}

/// A typed secret as an age identity (`AGE-SECRET-KEY-1…`).
pub fn parse_secret(text: &str) -> Result<age::x25519::Identity, UnsealError> {
    let t = text.trim();
    if !t.starts_with("AGE-SECRET-KEY-1") {
        return Err(UnsealError::NotASecret);
    }
    age::x25519::Identity::from_str(t).map_err(|_| UnsealError::NotASecret)
}

/// The data key sealed in `dir`, opened with `secret`.
pub fn unseal(dir: &Path, secret: &str) -> Result<[u8; 32], UnsealError> {
    let id = parse_secret(secret)?;
    let path = dir.join(BLOB_FILE);
    let blob = std::fs::read(&path).map_err(|_| UnsealError::NoBlob(path.clone()))?;
    let plain = Zeroizing::new(age::decrypt(&id, &blob).map_err(|_| UnsealError::WrongSecret)?);
    <[u8; 32]>::try_from(plain.as_slice()).map_err(|_| UnsealError::WrongSecret)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_recipient_is_the_variable_then_klugutils() {
        use klug_paths::MapEnv;
        let home = std::env::temp_dir().join(format!("pluck-test-{}-recpath", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let env = MapEnv::new().with_var("HOME", &home);
        let old = home.join(".config/dhishumb/recovery.pub");
        let new = home.join(".klugutils/recovery.pub");
        // The old file alone is never the answer.
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "age1x\n").unwrap();
        assert_eq!(super::recipient_path_in(&env), Some(new.clone()));
        // An empty variable is unset, as before.
        let empty = env.clone().with_var(super::PUB_ENV, "");
        assert_eq!(super::recipient_path_in(&empty), Some(new.clone()));
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "age1x\n").unwrap();
        assert_eq!(super::recipient_path_in(&env), Some(new));
        let set = env.clone().with_var(super::PUB_ENV, "/tmp/r.pub");
        assert_eq!(
            super::recipient_path_in(&set),
            Some(PathBuf::from("/tmp/r.pub"))
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    use super::*;
    use crate::crypto;

    #[test]
    fn create_refuses_an_existing_recipient_and_rotate_replaces_it() {
        let d = crate::paths::test_dir("recovery-create");
        let p = d.join("cfg").join("dhishumb").join("recovery.pub");
        let (s1, r1) = create_at(&p, false).unwrap();
        assert!(s1.starts_with("AGE-SECRET-KEY-1"));
        assert!(r1.starts_with("age1"));
        assert_eq!(read_recipient(&p).unwrap().as_deref(), Some(r1.as_str()));
        assert!(matches!(create_at(&p, false), Err(CreateError::Exists(_))));
        let (s2, r2) = create_at(&p, true).unwrap();
        assert_ne!(r1, r2);
        assert_ne!(*s1, *s2);
        assert_eq!(read_recipient(&p).unwrap().as_deref(), Some(r2.as_str()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&p), 0o600);
            assert_eq!(mode(p.parent().unwrap()), 0o700);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn seal_status_and_recover_into_a_second_dir() {
        let root = crate::paths::test_dir("recovery-seal");
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let key = [0x21u8; 32];
        let (secret, r) = generate();

        assert_eq!(status_of(&a, None).recovery, "none");
        assert_eq!(status_of(&a, Some(&r)).recovery, "stale");
        assert_eq!(reseal(&a, &key, Some(&r)).unwrap(), Some(r.clone()));
        let st = status_of(&a, Some(&r));
        assert_eq!(st.recovery, "sealed");
        assert_eq!(st.line(), format!("recovery: sealed to {r}"));
        assert_eq!(reseal(&a, &key, Some(&r)).unwrap(), None, "already sealed");
        // The blob holds no key a scanner would read: not the hex, not raw.
        let blob = std::fs::read(a.join(BLOB_FILE)).unwrap();
        assert!(blob.starts_with(b"age-encryption.org/v1"));
        assert!(!blob.windows(32).any(|w| w == key));

        // A rotated recipient makes it stale, and a reseal follows it.
        let (_s2, r2) = generate();
        let st = status_of(&a, Some(&r2));
        assert_eq!(st.recovery, "stale");
        assert!(st.line().contains("sealed to an old recipient"));
        // The old secret still opens the old blob (a backup copy).
        assert_eq!(unseal(&a, &secret).unwrap(), key);

        // Recover on "another Mac": the data dir copied across.
        std::fs::copy(a.join(BLOB_FILE), b.join(BLOB_FILE)).unwrap();
        let items = crypto::encrypt_with(&key, b"[]").unwrap();
        std::fs::write(b.join("items.json"), &items).unwrap();
        let got = unseal(&b, &secret).unwrap();
        assert!(crypto::opens(&got, &crypto::probes(&b)));

        // A wrong secret, a non-secret, no blob.
        let (wrong, _) = generate();
        assert_eq!(unseal(&b, &wrong), Err(UnsealError::WrongSecret));
        assert_eq!(unseal(&b, "hunter2"), Err(UnsealError::NotASecret));
        assert!(matches!(
            unseal(&root, &secret),
            Err(UnsealError::NoBlob(_))
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_seal_on_request_uses_the_key_held_and_follows_a_rotation() {
        let root = crate::paths::test_dir("recovery-seal-now");
        let dir = root.join("data");
        std::fs::create_dir_all(&dir).unwrap();
        let pubf = root.join("cfg").join("recovery.pub");
        let key = [0x37u8; 32];
        let current = || read_recipient(&pubf);
        // No recovery key yet: nothing to seal to, nothing written.
        assert!(
            seal_now(&dir, Some(&key), current())
                .unwrap_err()
                .contains("no recovery key")
        );
        assert!(!dir.join(BLOB_FILE).exists());
        // Created: sealed at once, to it.
        let (secret, r1) = create_at(&pubf, false).unwrap();
        assert_eq!(status_of(&dir, Some(&r1)).recovery, "stale");
        assert_eq!(
            seal_now(&dir, Some(&key), current()).unwrap(),
            "Pluck: sealed to the current key"
        );
        assert_eq!(status_of(&dir, Some(&r1)).recovery, "sealed");
        assert_eq!(unseal(&dir, &secret).unwrap(), key);
        assert_eq!(
            seal_now(&dir, Some(&key), current()).unwrap(),
            "Pluck: already sealed to the current key"
        );
        // Rotated: sealed to the new one at once.
        let (secret2, r2) = create_at(&pubf, true).unwrap();
        assert_eq!(status_of(&dir, Some(&r2)).recovery, "stale");
        seal_now(&dir, Some(&key), current()).unwrap();
        assert_eq!(
            status_of(&dir, Some(&r2)).sealed_to.as_deref(),
            Some(r2.as_str())
        );
        assert_eq!(unseal(&dir, &secret2).unwrap(), key);
        // A closed store has no key to seal: said, nothing changed.
        let (_s3, r3) = create_at(&pubf, true).unwrap();
        let e = seal_now(&dir, None, current()).unwrap_err();
        assert!(e.contains("store is closed"), "{e}");
        assert_eq!(status_of(&dir, Some(&r3)).recovery, "stale");
        // An unreadable recovery.pub is said as such.
        std::fs::write(&pubf, "not a key\n").unwrap();
        assert!(
            seal_now(&dir, Some(&key), current())
                .unwrap_err()
                .contains("no age1")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_status_json_has_the_shared_shape() {
        let st = Status {
            recovery: "none",
            recipient: None,
            sealed_to: None,
            blob: "/x/db-key.age".into(),
        };
        assert_eq!(
            serde_json::to_string(&st).unwrap(),
            r#"{"recovery":"none","recipient":null,"sealed_to":null,"blob":"/x/db-key.age"}"#
        );
    }

    #[test]
    fn a_unit_test_never_resolves_the_real_recipient_file() {
        if std::env::var_os(PUB_ENV).is_none() {
            let p = recipient_path().unwrap();
            assert!(p.starts_with(std::env::temp_dir()), "{}", p.display());
        }
    }
}
