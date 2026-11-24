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
/// otherwise a log line and `None` (the Keychain read with the UI off).
pub(crate) fn daemon_key(args: &[String], db: &Path) -> Option<(String, DbKey)> {
    let fd = key_fd_arg(args)?;
    let key = match read_key_fd(fd) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("kludge server: the handed key was not read: {e}");
            return None;
        }
    };
    match kludge_storage::encrypt_migration::key_opens(db, &key) {
        Ok(true) => Some((kludge_storage::key::account_for(db), key)),
        _ => {
            eprintln!(
                "kludge server: the handed key does not open the store; reading the Keychain"
            );
            None
        }
    }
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

    trait IntoRaw {
        fn into_raw_fd_for_test(self) -> i32;
    }

    impl IntoRaw for OwnedFd {
        fn into_raw_fd_for_test(self) -> i32 {
            std::os::fd::IntoRawFd::into_raw_fd(self)
        }
    }
}
