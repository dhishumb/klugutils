//! Handing the store's key to the daemon (7.1, Ply's pattern).
//!
//! A self-signed build has no team ID, so the Keychain item's partition
//! list names the binary's cdhash and every rebuild needs one prompt. The
//! daemon must never wait on that prompt, so the foreground process that
//! starts it (`kludge`, `kludge server start | restart`) resolves the key
//! where the terminal is and passes it over a pipe: `kludge server
//! --daemonize --key-fd N`, where `N` is the pipe's read end - the one fd
//! that crosses (`CLOEXEC` everywhere, cleared in the child only, after the
//! fork) - holding 64 hex digits and EOF. The daemon reads it once into a
//! buffer it zeroes, closes the fd and proves the key opens the store
//! before using it. Never argv, never env. Without `--key-fd` the daemon
//! reads the Keychain with the UI off (`kludge_storage::key::interaction_policy`).

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

use kludge_storage::DbKey;

/// The daemon's flag.
pub(crate) const KEY_FD_FLAG: &str = "--key-fd";

/// A pipe holding `key` (64 hex digits, then EOF): its read end, `CLOEXEC`
/// until [`daemon_command`]'s child clears it.
pub(crate) fn hand_over(key: &DbKey) -> io::Result<OwnedFd> {
    let mut p = [0i32; 2];
    // SAFETY: `p` is a valid two-int array.
    if unsafe { libc::pipe(p.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both fds were just created and are owned here.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
    for fd in [&read, &write] {
        // SAFETY: an open fd.
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let hex = key.hex();
    let mut f = std::fs::File::from(write);
    io::Write::write_all(&mut f, hex.as_str().as_bytes())?;
    drop(f);
    Ok(read)
}

/// `exe server --daemonize --key-fd <fd>`, `fd` made inheritable in the
/// child only (after the fork, so no other child of this process gets it).
pub(crate) fn daemon_command(exe: &Path, fd: &OwnedFd) -> std::process::Command {
    let raw = fd.as_raw_fd();
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("server")
        .arg("--daemonize")
        .arg(KEY_FD_FLAG)
        .arg(raw.to_string());
    use std::os::unix::process::CommandExt;
    // SAFETY: fcntl is async-signal-safe.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(raw, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}

/// The fd after [`KEY_FD_FLAG`] in the daemon's arguments.
pub(crate) fn key_fd_arg(args: &[String]) -> Option<i32> {
    let i = args.iter().position(|a| a == KEY_FD_FLAG)?;
    args.get(i + 1)?.parse().ok().filter(|fd| *fd > 2)
}

/// Read the key from `fd` (64 hex digits) and close it; the buffer is
/// zeroed.
pub(crate) fn read_key_fd(fd: i32) -> io::Result<DbKey> {
    // SAFETY: the fd was handed to this process to own (`--key-fd`).
    let mut f = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let mut buf = [0u8; 65];
    let mut n = 0;
    while n < buf.len() {
        match io::Read::read(&mut f, &mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                zero(&mut buf);
                return Err(e);
            }
        }
    }
    drop(f);
    let key = (n == 64)
        .then(|| {
            std::str::from_utf8(&buf[..64])
                .ok()
                .and_then(DbKey::from_hex)
        })
        .flatten();
    zero(&mut buf);
    key.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the handed key is not 64 hex digits",
        )
    })
}

fn zero(b: &mut [u8]) {
    for x in b.iter_mut() {
        // SAFETY: a valid, aligned `&mut u8`.
        unsafe { std::ptr::write_volatile(x, 0) };
    }
}

/// The daemon's start: the handed key for the store at `db`, when it was
/// passed and opens the store (`(account, key)` for `store_key::install`);
/// otherwise a log line saying why and which provider answers instead
/// (the platform's: the Keychain read with the UI off, the Secret
/// Service, or a debug build's `KLUDGE_TEST_DB_KEY`), and `None`.
pub(crate) fn daemon_key(args: &[String], db: &Path) -> Option<(String, DbKey)> {
    key_fd_arg(args)?;
    let account = kludge_storage::key::account_for(db);
    let fallback = crate::store_key::platform_name(&account);
    let (taken, line) = check_handed(args, db, &fallback);
    if let Some(line) = line {
        eprintln!("{line}");
    }
    taken.map(|key| (account, key))
}

/// Why a handed key is not used.
#[derive(Debug)]
enum NotUsed {
    /// The fd gave no key (the error).
    NotRead(String),
    /// No store at the path yet: there is nothing to prove it against.
    NoStore,
    /// The store is there and the key does not open it.
    WrongKey,
    /// The check itself failed (the error).
    Unchecked(String),
}

/// The log line for a handed key not used; `fallback` names the provider
/// that answers instead (`KeyProvider::describe`: `Keychain
/// dev.dhishumb.kludge/<account>`, `test key`, ...).
fn not_used_line(why: &NotUsed, db: &Path, fallback: &str) -> String {
    let why = match why {
        NotUsed::NotRead(e) => format!("the handed key was not read ({e})"),
        NotUsed::NoStore => format!(
            "no store at {} yet, so the handed key is not used",
            db.display()
        ),
        NotUsed::WrongKey => format!("the handed key does not open the store at {}", db.display()),
        NotUsed::Unchecked(e) => format!(
            "the handed key could not be checked against {} ({e})",
            db.display()
        ),
    };
    format!("kludge server: {why}; the key comes from the {fallback}")
}

/// [`daemon_key`] with the fallback's name given: the key taken, or the
/// line to log. No `--key-fd`: neither.
fn check_handed(args: &[String], db: &Path, fallback: &str) -> (Option<DbKey>, Option<String>) {
    let Some(fd) = key_fd_arg(args) else {
        return (None, None);
    };
    let why = match read_key_fd(fd) {
        Err(e) => NotUsed::NotRead(e.to_string()),
        Ok(_) if !db.exists() => NotUsed::NoStore,
        Ok(key) => match kludge_storage::encrypt_migration::key_opens(db, &key) {
            Ok(true) => return (Some(key), None),
            Ok(false) => NotUsed::WrongKey,
            Err(e) => NotUsed::Unchecked(e.text().to_string()),
        },
    };
    (None, Some(not_used_line(&why, db, fallback)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kludge_storage::key::TEST_DB_KEY_HEX;

    fn is_open(fd: i32) -> bool {
        // SAFETY: F_GETFD only asks.
        unsafe { libc::fcntl(fd, libc::F_GETFD) != -1 }
    }

    /// `fd` moved to a high number, so "closed" can be checked by number:
    /// fds are handed out lowest first and the tests run in parallel, so a
    /// low one closed by the read is at once another test's file (seen on
    /// Linux, 8.10.0).
    fn high(fd: i32) -> i32 {
        // SAFETY: getrlimit fills the struct; F_DUPFD_CLOEXEC and close act
        // on an fd this test owns.
        unsafe {
            let mut lim: libc::rlimit = std::mem::zeroed();
            assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim), 0);
            let floor = (lim.rlim_cur.min(4096) * 3 / 4) as i32;
            let h = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, floor);
            assert!(h >= floor, "dup {fd} to >= {floor}: {h}");
            libc::close(fd);
            h
        }
    }

    /// The key crosses the pipe, the fd is closed after the read, and it
    /// is in neither the command's argv nor its env.
    #[test]
    fn the_key_crosses_on_the_fd_only() {
        let key = DbKey::test_key();
        let fd = hand_over(&key).unwrap();
        let raw = fd.as_raw_fd();
        // CLOEXEC in this process: no other child inherits it.
        // SAFETY: F_GETFD only asks.
        assert_eq!(
            unsafe { libc::fcntl(raw, libc::F_GETFD) } & libc::FD_CLOEXEC,
            libc::FD_CLOEXEC
        );
        let cmd = daemon_command(Path::new("/nonexistent/kludge"), &fd);
        let argv: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            ["server", "--daemonize", "--key-fd", &raw.to_string()]
        );
        assert!(argv.iter().all(|a| !a.contains(&TEST_DB_KEY_HEX[..16])));
        assert!(cmd.get_envs().all(|(k, v)| {
            !k.to_string_lossy().contains(&TEST_DB_KEY_HEX[..16])
                && !v.is_some_and(|v| v.to_string_lossy().contains(&TEST_DB_KEY_HEX[..16]))
        }));
        assert_eq!(key_fd_arg(&argv), Some(raw));
        // The daemon side: the key arrives and the fd is closed.
        let r = high(fd.into_raw_fd_for_test());
        let got = read_key_fd(r).unwrap();
        assert!(got.same_as(&key));
        assert!(!is_open(r), "the fd is closed after the read");
    }

    #[test]
    fn a_bad_handoff_is_refused() {
        let mut p = [0i32; 2];
        // SAFETY: a valid array.
        assert_eq!(unsafe { libc::pipe(p.as_mut_ptr()) }, 0);
        // SAFETY: the write end is owned here.
        let mut w = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(p[1]) });
        io::Write::write_all(&mut w, b"not hex").unwrap();
        drop(w);
        let r = high(p[0]);
        assert!(read_key_fd(r).is_err());
        assert!(!is_open(r));
        assert_eq!(key_fd_arg(&["--key-fd".into(), "1".into()]), None);
        assert_eq!(key_fd_arg(&["--daemonize".into()]), None);
    }

    /// The daemon takes a handed key only when it opens the store.
    #[test]
    fn the_daemon_checks_the_handed_key() {
        let dir = std::env::temp_dir().join(format!("kludge-handoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("kludge.db");
        drop(kludge_storage::SqliteStore::open_keyed(&db, &DbKey::test_key()).unwrap());
        let fd = hand_over(&DbKey::test_key()).unwrap();
        let args = vec![
            "--key-fd".to_string(),
            fd.into_raw_fd_for_test().to_string(),
        ];
        let (account, k) = daemon_key(&args, &db).unwrap();
        assert!(k.same_as(&DbKey::test_key()));
        assert_eq!(account, kludge_storage::key::account_for(&db));
        let other = DbKey::generate().unwrap();
        let fd = hand_over(&other).unwrap();
        let args = vec![
            "--key-fd".to_string(),
            fd.into_raw_fd_for_test().to_string(),
        ];
        assert!(daemon_key(&args, &db).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each reason a handed key is not used has its own true line, naming
    /// the provider that answers instead; a key that opens the store and
    /// no `--key-fd` log nothing.
    #[test]
    fn the_log_line_says_why_and_what_answers_instead() {
        let dir = std::env::temp_dir().join(format!("kludge-handoff-why-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("kludge.db");
        let handed = |key: &DbKey| {
            let fd = hand_over(key).unwrap();
            vec![
                "--key-fd".to_string(),
                fd.into_raw_fd_for_test().to_string(),
            ]
        };
        // A brand-new store: nothing to check the key against.
        let (k, line) = check_handed(&handed(&DbKey::test_key()), &db, "test key");
        assert!(k.is_none());
        assert_eq!(
            line.unwrap(),
            format!(
                "kludge server: no store at {} yet, so the handed key is not used; \
                 the key comes from the test key",
                db.display()
            )
        );
        assert!(!db.exists(), "the check creates no store");
        // The store there, the key opens it: taken, nothing logged.
        drop(kludge_storage::SqliteStore::open_keyed(&db, &DbKey::test_key()).unwrap());
        let (k, line) = check_handed(&handed(&DbKey::test_key()), &db, "test key");
        assert!(k.is_some_and(|k| k.same_as(&DbKey::test_key())));
        assert_eq!(line, None);
        // Another key: does not open it.
        let other = DbKey::generate().unwrap();
        let (k, line) = check_handed(
            &handed(&other),
            &db,
            "Keychain dev.dhishumb.kludge/db-key-0123456789ab",
        );
        assert!(k.is_none());
        assert_eq!(
            line.unwrap(),
            format!(
                "kludge server: the handed key does not open the store at {}; \
                 the key comes from the Keychain dev.dhishumb.kludge/db-key-0123456789ab",
                db.display()
            )
        );
        // No `--key-fd`: no key, no line.
        let (k, line) = check_handed(&[], &db, "test key");
        assert!(k.is_none() && line.is_none());
        // The other two, worded.
        assert_eq!(
            not_used_line(&NotUsed::NotRead("bad".into()), &db, "test key"),
            "kludge server: the handed key was not read (bad); the key comes from the test key"
        );
        assert_eq!(
            not_used_line(
                &NotUsed::Unchecked("sqlite open: x".into()),
                &db,
                "test key"
            ),
            format!(
                "kludge server: the handed key could not be checked against {} \
                 (sqlite open: x); the key comes from the test key",
                db.display()
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    trait IntoRaw {
        fn into_raw_fd_for_test(self) -> i32;
    }

    impl IntoRaw for OwnedFd {
        fn into_raw_fd_for_test(self) -> i32 {
            std::os::fd::IntoRawFd::into_raw_fd(self)
        }
    }
}
