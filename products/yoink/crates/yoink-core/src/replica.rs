//! Replicas: what travels from the master (`yoink serve`) to a replica,
//! and how a replica takes it in. No network here: the desktop brings it.
//!
//! - **A snapshot** is the vault as the master has it on disk: `vault.db`
//!   and its write-ahead log `vault.db-wal`, both still encrypted, in one
//!   body: [`SNAPSHOT_MAGIC`], the two lengths (u64 little-endian), then
//!   the two files. The server has no key, and SQLite's backup cannot read
//!   a page without one, so the server copies the files instead: only when
//!   no rollback journal is there and neither file changed in the last
//!   [`QUIET`], and the copy counts only when device, inode, length and
//!   modification time of both files are the same after it as before.
//!   What it copied is then exactly what a crash at that moment would have
//!   left, which SQLite opens whole: the old entries or the new, never a
//!   torn set.
//! - **Taking it in** ([`install`]): the two files written beside the
//!   replica's copy as `vault.db.pulling` (+ `-wal`), opened with the key
//!   (SQLite folds the log in), checked, put in rollback-journal mode
//!   ([`crate::store::settle_copy`]), then renamed over `vault.db`. Any
//!   failure leaves the old copy and no temp file.

use crate::key::Key;
use crate::{Error, Result, fsutil, store};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// A snapshot body's first eight bytes.
pub const SNAPSHOT_MAGIC: &[u8; 8] = b"YOINKS01";
/// Magic and the two lengths.
pub const HEADER_LEN: u64 = 24;
/// The largest snapshot either side handles (a vault of tens of thousands
/// of entries is a few MiB).
pub const MAX_SNAPSHOT: u64 = 256 * 1024 * 1024;
/// How long both files must have been still before a copy is trusted.
pub const QUIET: Duration = Duration::from_millis(150);
/// The suffix of the temp copy a pull writes beside `vault.db`.
pub const PULLING: &str = ".pulling";

/// One file as the copy saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime: Option<SystemTime>,
}

/// The vault's files as the copy saw them: the database, its log, and
/// whether a rollback journal was there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub db: Option<FileStamp>,
    pub wal: Option<FileStamp>,
    pub journal: bool,
}

fn file_stamp(p: &Path) -> Result<Option<FileStamp>> {
    match fs::metadata(p) {
        Ok(m) => {
            #[cfg(unix)]
            let (dev, ino) = {
                use std::os::unix::fs::MetadataExt;
                (m.dev(), m.ino())
            };
            #[cfg(not(unix))]
            let (dev, ino) = (0, 0);
            Ok(Some(FileStamp {
                dev,
                ino,
                len: m.len(),
                mtime: m.modified().ok(),
            }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// How the vault at `db` stands on disk now. Reads no byte of it.
pub fn stamp(db: &Path) -> Result<Stamp> {
    Ok(Stamp {
        db: file_stamp(db)?,
        wal: file_stamp(&fsutil::with_suffix(db, "-wal"))?,
        journal: fsutil::with_suffix(db, "-journal").exists(),
    })
}

impl Stamp {
    /// A file changed within `quiet` of `now` (or is dated ahead of it).
    fn hot(&self, now: SystemTime, quiet: Duration) -> bool {
        [self.db, self.wal].iter().flatten().any(|f| match f.mtime {
            Some(t) => now.duration_since(t).map(|d| d < quiet).unwrap_or(true),
            None => true,
        })
    }
}

/// A snapshot on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub path: PathBuf,
    /// sha256 of the body, hex.
    pub hash: String,
    pub len: u64,
    /// The files it was copied from.
    pub source: Stamp,
}

/// Copy the vault at `db` into the snapshot file `out` (0600, through a
/// temp file), trying for at most `deadline` while it keeps changing.
pub fn take_snapshot(db: &Path, out: &Path, deadline: Duration) -> Result<Snapshot> {
    let quiet = QUIET;
    let start = Instant::now();
    let tmp = fsutil::with_suffix(out, ".tmp");
    loop {
        if start.elapsed() > deadline {
            let _ = fs::remove_file(&tmp);
            return Err(Error::Msg(format!(
                "the vault kept changing for {}s; no snapshot taken",
                deadline.as_secs().max(1)
            )));
        }
        let before = stamp(db)?;
        let Some(db_stamp) = before.db else {
            return Err(Error::Missing(format!("no vault at {}", db.display())));
        };
        if before.journal || before.hot(SystemTime::now(), quiet) {
            std::thread::sleep(quiet.max(Duration::from_millis(10)) / 3);
            continue;
        }
        let wal_len = before.wal.map(|w| w.len).unwrap_or(0);
        if db_stamp.len + wal_len + HEADER_LEN > MAX_SNAPSHOT {
            return Err(Error::Msg(format!(
                "the vault is over {} MiB; not served",
                MAX_SNAPSHOT / (1024 * 1024)
            )));
        }
        match write_body(db, &tmp, db_stamp.len, wal_len) {
            Ok(Some((hash, len))) if stamp(db)? == before => {
                fs::rename(&tmp, out)?;
                fsutil::sync_dir(out);
                return Ok(Snapshot {
                    path: out.to_path_buf(),
                    hash,
                    len,
                    source: before,
                });
            }
            Ok(_) => {}
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
        let _ = fs::remove_file(&tmp);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The body into `tmp`; `None` when a file was shorter than its stamp
/// said (it changed under the copy).
fn write_body(db: &Path, tmp: &Path, db_len: u64, wal_len: u64) -> Result<Option<(String, u64)>> {
    let _ = fs::remove_file(tmp);
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(tmp)?;
    let mut h = Sha256::new();
    let mut head = Vec::with_capacity(HEADER_LEN as usize);
    head.extend_from_slice(SNAPSHOT_MAGIC);
    head.extend_from_slice(&db_len.to_le_bytes());
    head.extend_from_slice(&wal_len.to_le_bytes());
    h.update(&head);
    f.write_all(&head)?;
    for (p, len) in [
        (db.to_path_buf(), db_len),
        (fsutil::with_suffix(db, "-wal"), wal_len),
    ] {
        if len == 0 {
            continue;
        }
        let src = match File::open(&p) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if copy_exact(src.take(len), &mut f, &mut h)? != len {
            return Ok(None);
        }
    }
    f.sync_all()?;
    Ok(Some((hex(&h.finalize()), HEADER_LEN + db_len + wal_len)))
}

/// Copy `from` into `to`, hashing it; the bytes copied.
fn copy_exact(mut from: impl Read, to: &mut impl Write, h: &mut Sha256) -> Result<u64> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    loop {
        let k = match from.read(&mut buf) {
            Ok(0) => return Ok(n),
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        h.update(&buf[..k]);
        to.write_all(&buf[..k])?;
        n += k as u64;
    }
}

/// Lowercase hex.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// sha256 of the file at `p`, hex.
pub fn hash_file(p: &Path) -> Result<String> {
    let mut h = Sha256::new();
    copy_exact(File::open(p)?, &mut std::io::sink(), &mut h)?;
    Ok(hex(&h.finalize()))
}

/// The two lengths in a snapshot body's header; an error when it is not
/// one, or when they do not add up to `total`.
pub fn parse_header(head: &[u8], total: u64) -> Result<(u64, u64)> {
    if head.len() < HEADER_LEN as usize || &head[..8] != SNAPSHOT_MAGIC {
        return Err(Error::Msg("not a yoink snapshot".into()));
    }
    let db = u64::from_le_bytes(head[8..16].try_into().unwrap_or_default());
    let wal = u64::from_le_bytes(head[16..24].try_into().unwrap_or_default());
    if db.checked_add(wal).and_then(|n| n.checked_add(HEADER_LEN)) != Some(total) {
        return Err(Error::Msg(
            "the snapshot is cut short or padded (its lengths do not add up)".into(),
        ));
    }
    Ok((db, wal))
}

/// What [`install`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub entries: usize,
}

/// Take the snapshot body at `body` in as the copy at `dest` (a replica's
/// `vault.db`): written as `dest.pulling` (+ `-wal`), opened and checked
/// with `key`, then renamed over `dest`. On any failure `dest` is as it
/// was and no temp file is left. [`Error::WrongKey`] when `key` does not
/// open it.
pub fn install(body: &Path, key: &Key, dest: &Path) -> Result<Installed> {
    let tmp = fsutil::with_suffix(dest, PULLING);
    fsutil::remove_db_files(&tmp);
    let done = (|| {
        let total = fs::metadata(body)?.len();
        let mut f = File::open(body)?;
        let mut head = [0u8; HEADER_LEN as usize];
        f.read_exact(&mut head)
            .map_err(|_| Error::Msg("not a yoink snapshot (too short)".into()))?;
        let (db_len, wal_len) = parse_header(&head, total)?;
        for (p, len) in [
            (tmp.clone(), db_len),
            (fsutil::with_suffix(&tmp, "-wal"), wal_len),
        ] {
            if len == 0 && p != tmp {
                continue;
            }
            let mut o = fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            let mut out = o.open(&p)?;
            let mut sink = Sha256::new();
            if copy_exact((&mut f).take(len), &mut out, &mut sink)? != len {
                return Err(Error::Msg("the snapshot is cut short".into()));
            }
            out.sync_all()?;
        }
        let entries = store::settle_copy(&tmp, key)?;
        fs::rename(&tmp, dest)?;
        fsutil::sync_dir(dest);
        Ok(Installed { entries })
    })();
    fsutil::remove_db_files(&tmp);
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Category, Entry, Vault};
    use crate::store::Store;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn set_of(n: usize, tag: &str) -> Vault {
        let mut v = Vault::new();
        for i in 0..n {
            let mut e = Entry::new(Category::Login, format!("{tag}-{i}"));
            e.password = format!("pw-{tag}-{i}");
            // Enough text that a set spans many pages.
            e.notes = Some(format!("{tag}-{i} ").repeat(40));
            v.add(e);
        }
        v
    }

    #[test]
    fn a_snapshot_round_trips_into_a_replica_copy() {
        let t = tempfile::tempdir().unwrap();
        let db = t.path().join("vault.db");
        let k = Key::generate();
        let mut s = Store::create(&db, &k).unwrap();
        s.replace_all(&set_of(3, "a")).unwrap();
        // The master's connection stays open: the entries sit in the log.
        assert!(fsutil::with_suffix(&db, "-wal").exists());
        let snap = take_snapshot(&db, &t.path().join("snap"), Duration::from_secs(5)).unwrap();
        assert_eq!(snap.hash, hash_file(&snap.path).unwrap());
        assert_eq!(snap.len, fs::metadata(&snap.path).unwrap().len());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = fs::metadata(&snap.path).unwrap().permissions().mode() & 0o777;
            assert_eq!(m, 0o600);
        }
        let dest = t.path().join("replica/vault.db");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        assert_eq!(install(&snap.path, &k, &dest).unwrap().entries, 3);
        let ro = Store::open_read_only(&dest, &k).unwrap();
        assert_eq!(
            ro.load_vault().unwrap().entries,
            s.load_vault().unwrap().entries
        );
        drop(s);
    }

    #[test]
    fn a_bad_snapshot_leaves_the_old_copy_and_no_temp_file() {
        let t = tempfile::tempdir().unwrap();
        let db = t.path().join("vault.db");
        let k = Key::generate();
        let mut s = Store::create(&db, &k).unwrap();
        s.replace_all(&set_of(2, "a")).unwrap();
        let snap = take_snapshot(&db, &t.path().join("snap"), Duration::from_secs(5)).unwrap();
        let dest = t.path().join("r/vault.db");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        install(&snap.path, &k, &dest).unwrap();
        let before = fs::read(&dest).unwrap();
        let listing = |d: &Path| {
            let mut v: Vec<_> = fs::read_dir(d)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        let files = listing(dest.parent().unwrap());

        // Cut short.
        let body = fs::read(&snap.path).unwrap();
        let cut = t.path().join("cut");
        fs::write(&cut, &body[..body.len() / 2]).unwrap();
        assert!(install(&cut, &k, &dest).is_err());
        // Another key.
        assert!(matches!(
            install(&snap.path, &Key::generate(), &dest),
            Err(Error::WrongKey)
        ));
        // Not a snapshot at all.
        let junk = t.path().join("junk");
        fs::write(&junk, b"<html>hello</html>").unwrap();
        assert!(install(&junk, &k, &dest).is_err());

        assert_eq!(fs::read(&dest).unwrap(), before, "the old copy is kept");
        assert_eq!(listing(dest.parent().unwrap()), files, "no temp file left");
        drop(s);
    }

    /// The master rewrites its whole entry set in one transaction, folding
    /// the log into the database after each, in bursts of 300 ms with
    /// 250 ms still between them, while snapshots are taken: each must open
    /// whole and hold one set or the other.
    fn snapshots_during_writes() -> std::result::Result<usize, String> {
        let t = tempfile::tempdir().unwrap();
        let db = t.path().join("vault.db");
        let k = Key::generate();
        let a = set_of(150, "a");
        let b = set_of(220, "b");
        let mut s = Store::create(&db, &k).unwrap();
        s.replace_all(&a).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (db, k, a, b, stop) = (db.clone(), k.clone(), a.clone(), b.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut s = Store::open(&db, &k).unwrap();
                let mut flip = false;
                while !stop.load(Ordering::SeqCst) {
                    let burst = Instant::now();
                    while burst.elapsed() < Duration::from_millis(300) {
                        s.replace_all(if flip { &a } else { &b }).unwrap();
                        flip = !flip;
                        let _ = s.checkpoint();
                    }
                    // End each burst on set `a` or `b`, whole.
                    std::thread::sleep(Duration::from_millis(250));
                }
            })
        };
        let titles = |v: &Vault| {
            v.entries
                .iter()
                .map(|e| e.title.clone())
                .collect::<Vec<_>>()
        };
        let (ta, tb) = (titles(&a), titles(&b));
        let mut good = 0;
        let mut verdict = Ok(());
        for i in 0..16 {
            std::thread::sleep(Duration::from_millis(37));
            let snap = match take_snapshot(&db, &t.path().join("snap"), Duration::from_secs(10)) {
                Ok(s) => s,
                Err(e) => {
                    verdict = Err(format!("snapshot {i}: {e}"));
                    break;
                }
            };
            let dest = t.path().join(format!("r{i}.db"));
            match install(&snap.path, &k, &dest) {
                Ok(_) => {
                    let got = titles(
                        &Store::open_read_only(&dest, &k)
                            .unwrap()
                            .load_vault()
                            .unwrap(),
                    );
                    if got != ta && got != tb {
                        verdict = Err(format!("snapshot {i}: a torn set of {}", got.len()));
                        break;
                    }
                    good += 1;
                }
                Err(e) => {
                    verdict = Err(format!("snapshot {i} did not open: {e}"));
                    break;
                }
            }
        }
        stop.store(true, Ordering::SeqCst);
        writer.join().unwrap();
        drop(s);
        verdict.map(|()| good)
    }

    #[test]
    fn a_snapshot_taken_during_writes_holds_the_old_set_or_the_new_never_a_torn_one() {
        assert_eq!(snapshots_during_writes(), Ok(16));
    }

    #[test]
    fn the_header_must_add_up() {
        let mut h = Vec::new();
        h.extend_from_slice(SNAPSHOT_MAGIC);
        h.extend_from_slice(&10u64.to_le_bytes());
        h.extend_from_slice(&5u64.to_le_bytes());
        assert_eq!(parse_header(&h, 39).unwrap(), (10, 5));
        assert!(parse_header(&h, 38).is_err());
        assert!(parse_header(b"YOINKS02xxxxxxxxxxxxxxxx", 24).is_err());
        let mut huge = Vec::new();
        huge.extend_from_slice(SNAPSHOT_MAGIC);
        huge.extend_from_slice(&u64::MAX.to_le_bytes());
        huge.extend_from_slice(&5u64.to_le_bytes());
        assert!(parse_header(&huge, 24).is_err(), "no overflow");
    }
}
