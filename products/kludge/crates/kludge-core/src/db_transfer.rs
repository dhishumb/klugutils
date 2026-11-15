//! `kludge db export <file> [--json]` and `kludge db import <file>
//! [--replace] [--json]` (7.0): move the store to a new Mac. The
//! Keychain key never leaves this one - an export is the store
//! re-encrypted under a passphrase, an import re-encrypts it under the
//! importing Mac's own key (`kludge_storage::transfer`).
//!
//! **The passphrase** is never taken from argv or the environment. A
//! terminal stdin: prompted on `/dev/tty` with echo off (termios,
//! restored on every path - an error, and SIGINT / SIGTERM / SIGHUP while
//! the prompt is up), twice for `export` (a mismatch is exit 1), once for
//! `import` - the one exception to "a terminal stdin is refused, never
//! prompted": passphrases are prompted with echo off, values never. A
//! piped stdin: one line, one trailing newline dropped, no confirmation
//! (Pluck's "Move to a new Mac" drives it so). At least 12 characters,
//! else exit 2. Held in a [`Passphrase`] (zeroed on drop, redacted
//! `Debug`), never printed or logged.
//!
//! The `cli_out` contract: 0 ok, 1 failure, 2 usage. `export` works
//! while a server runs (one read snapshot through its own connection);
//! `import` refuses ([`IMPORT_NEEDS_SERVER_STOPPED`]).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kludge_storage::key::KeyProvider;
use kludge_storage::transfer::{
    self, IMPORT_NEEDS_SERVER_STOPPED, PASSPHRASE_MISMATCH, PASSPHRASE_TOO_SHORT, Passphrase,
};

use crate::cli_out::{Args, Out, Usage};

/// `export`'s usage (the first line is what completions read).
pub(crate) const EXPORT_USAGE: &str = "kludge db export <file> [--json]\n\
     The store re-encrypted under a passphrase (asked twice on a terminal,\n\
     one line on piped stdin; 12+ characters) - for `db import` on a new Mac.\n\
     The Keychain key never leaves this Mac. Refuses an existing <file>.";

/// `import`'s usage.
pub(crate) const IMPORT_USAGE: &str = "kludge db import <file> [--replace] [--json]\n\
     Re-encrypt an export under this Mac's key and make it the store. Needs\n\
     the server stopped. A store holding data needs --replace, which keeps\n\
     it as kludge.db.before-import-<stamp>.";

/// A parsed verb.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cmd {
    Export {
        file: PathBuf,
        json: bool,
    },
    Import {
        file: PathBuf,
        replace: bool,
        json: bool,
    },
}

/// Parse `export` / `import`'s arguments (pure).
pub(crate) fn parse(verb: &str, args: &[String]) -> Result<Cmd, Usage> {
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    let replace = verb == "import" && a.flag(&["--replace"]);
    let pos = a.positionals(1, 1)?;
    let file = PathBuf::from(&pos[0]);
    Ok(match verb {
        "export" => Cmd::Export { file, json },
        _ => Cmd::Import {
            file,
            replace,
            json,
        },
    })
}

/// Where a passphrase is read from (tests script it).
pub(crate) trait PassInput {
    /// Whether stdin is a terminal.
    fn is_tty(&self) -> bool;
    /// One line typed at `/dev/tty` after `label`, echo off.
    fn prompt(&mut self, label: &str) -> io::Result<String>;
    /// One line of stdin.
    fn line(&mut self) -> io::Result<String>;
}

/// The passphrase: prompted (twice when `confirm`) on a terminal, else
/// one line. A short one is the exit-2 line.
pub(crate) fn read_passphrase(input: &mut dyn PassInput, confirm: bool) -> Result<Passphrase, Out> {
    let read_err = |e: io::Error| Out::failure(format!("kludge: read the passphrase: {e}"));
    let p = if input.is_tty() {
        let first = Passphrase::new(input.prompt("passphrase: ").map_err(read_err)?);
        if confirm {
            let again = Passphrase::new(input.prompt("passphrase again: ").map_err(read_err)?);
            if !first.same_as(&again) {
                return Err(Out::failure(PASSPHRASE_MISMATCH));
            }
        }
        first
    } else {
        let mut line = input.line().map_err(read_err)?;
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        Passphrase::new(line)
    };
    if !p.long_enough() {
        return Err(Out {
            notes: vec![PASSPHRASE_TOO_SHORT.into()],
            usage: true,
            ..Out::default()
        });
    }
    Ok(p)
}

/// What a verb runs against.
pub(crate) struct Env {
    /// The store (`default_db_path`).
    pub db: PathBuf,
    pub provider: Arc<dyn KeyProvider>,
    /// A server answers the socket.
    pub server_running: bool,
    /// `--replace`'s backup stamp (UTC).
    pub stamp: String,
    /// An older server's version, if one holds the store (a plaintext
    /// store is encrypted before an export).
    pub older_server: fn() -> Option<String>,
}

/// Run a parsed verb.
pub(crate) fn exec(env: &Env, cmd: Cmd, input: &mut dyn PassInput) -> Out {
    match cmd {
        Cmd::Export { file, json } => {
            if same_file(&file, &env.db) {
                return Out::failure(format!(
                    "kludge: db export: {} is the store itself",
                    file.display()
                ));
            }
            if std::fs::symlink_metadata(&file).is_ok() {
                return Out::failure(
                    transfer::EXPORT_EXISTS.replace("<file>", &file.display().to_string()),
                );
            }
            let pass = match read_passphrase(input, true) {
                Ok(p) => p,
                Err(out) => return out,
            };
            let key = match kludge_storage::encrypt_migration::prepare(
                &env.db,
                &*env.provider,
                &env.older_server,
            ) {
                Ok((k, report)) => {
                    if let Some(r) = report {
                        eprintln!("kludge: {}", r.line());
                    }
                    k
                }
                Err(r) => return Out::failure(r.text().to_string()),
            };
            match transfer::export(&env.db, &key, &file, &pass) {
                Ok(t) => {
                    let shown = file.display().to_string();
                    let value =
                        serde_json::json!({"file": shown, "tables": t.tables, "rows": t.rows});
                    Out::data(
                        json,
                        value,
                        format!("exported: {shown} ({} tables, {} rows)\n", t.tables, t.rows),
                    )
                }
                Err(line) => Out::failure(line),
            }
        }
        Cmd::Import {
            file,
            replace,
            json,
        } => {
            if env.server_running {
                return Out::failure(IMPORT_NEEDS_SERVER_STOPPED);
            }
            if !file.is_file() {
                return Out::failure(format!("kludge: db import: no file {}", file.display()));
            }
            let pass = match read_passphrase(input, false) {
                Ok(p) => p,
                Err(out) => return out,
            };
            match transfer::import(&file, &pass, &env.db, &*env.provider, replace, &env.stamp) {
                Ok(t) => {
                    let shown = file.display().to_string();
                    let backup = t.backup.as_ref().map(|b| b.display().to_string());
                    let value = serde_json::json!({
                        "file": shown, "tables": t.tables, "rows": t.rows, "backup": backup,
                    });
                    let mut text =
                        format!("imported: {shown} ({} tables, {} rows)\n", t.tables, t.rows);
                    if let Some(b) = &backup {
                        text.push_str(&format!("the store before it: {b}\n"));
                    }
                    Out::data(json, value, text)
                }
                Err(line) => Out::failure(line),
            }
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// `kludge db export | import <args>`: the exit code.
pub(crate) fn run(verb: &str, args: &[String]) -> i32 {
    let usage = if verb == "export" {
        EXPORT_USAGE
    } else {
        IMPORT_USAGE
    };
    let cmd = match parse(verb, args) {
        Ok(c) => c,
        Err(u) => return Out::usage_error(usage, u).emit(),
    };
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let env = Env {
        db: kludge_storage::default_db_path(),
        provider: kludge_storage::key::provider(),
        server_running: crate::server::server_running(),
        stamp: crate::slm_cmd::utc_stamp(secs),
        older_server: crate::server::older_server_version,
    };
    exec(&env, cmd, &mut TermInput).emit()
}

/// The real terminal / stdin (`db recover` reads its secret through it too).
pub(crate) struct TermInput;

impl PassInput for TermInput {
    fn is_tty(&self) -> bool {
        use std::io::IsTerminal;
        io::stdin().is_terminal()
    }

    fn prompt(&mut self, label: &str) -> io::Result<String> {
        tty::prompt(label)
    }

    fn line(&mut self) -> io::Result<String> {
        // Byte by byte from fd 0 (no std buffer keeps a copy).
        let mut buf = Vec::new();
        loop {
            let mut b = [0u8; 1];
            // SAFETY: reading one byte into a valid buffer from fd 0.
            let n = unsafe { libc::read(0, b.as_mut_ptr().cast(), 1) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if n == 0 {
                break;
            }
            buf.push(b[0]);
            if b[0] == b'\n' {
                break;
            }
        }
        String::from_utf8(buf).map_err(|e| {
            let mut v = e.into_bytes();
            v.iter_mut().for_each(|x| *x = 0);
            io::Error::new(io::ErrorKind::InvalidData, "the passphrase is not UTF-8")
        })
    }
}

#[cfg(unix)]
mod tty {
    //! A prompt on `/dev/tty` with echo off, restored on every path.
    use std::io::{self, Write};
    use std::os::fd::AsRawFd;
    use std::sync::atomic::{AtomicI32, Ordering};

    /// The fd and termios a signal handler restores (-1: none saved).
    static SAVED_FD: AtomicI32 = AtomicI32::new(-1);
    static mut SAVED: std::mem::MaybeUninit<libc::termios> = std::mem::MaybeUninit::uninit();

    extern "C" fn on_signal(sig: libc::c_int) {
        let fd = SAVED_FD.load(Ordering::SeqCst);
        if fd >= 0 {
            // SAFETY: SAVED was written before SAVED_FD was set; tcsetattr
            // and _exit are async-signal-safe.
            unsafe {
                let t = (&raw const SAVED).cast::<libc::termios>();
                libc::tcsetattr(fd, libc::TCSANOW, t);
            }
        }
        // SAFETY: ends the process at once, as the signal would have.
        unsafe { libc::_exit(128 + sig) };
    }

    struct Restore {
        fd: i32,
        old: libc::termios,
        handlers: Vec<(libc::c_int, libc::sighandler_t)>,
    }

    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: `old` is the termios read from this fd.
            unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.old) };
            SAVED_FD.store(-1, Ordering::SeqCst);
            for (sig, h) in &self.handlers {
                // SAFETY: putting back the handler that was installed.
                unsafe { libc::signal(*sig, *h) };
            }
        }
    }

    pub(super) fn prompt(label: &str) -> io::Result<String> {
        let mut tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")?;
        let fd = tty.as_raw_fd();
        // SAFETY: an all-zero termios is a valid value for tcgetattr to fill.
        let mut old: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is open; `old` is valid.
        if unsafe { libc::tcgetattr(fd, &mut old) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: written before SAVED_FD publishes it to the handler.
        unsafe { (&raw mut SAVED).cast::<libc::termios>().write(old) };
        SAVED_FD.store(fd, Ordering::SeqCst);
        let mut handlers = Vec::new();
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
            // SAFETY: a plain handler function of the right type.
            let prev = unsafe { libc::signal(sig, on_signal as *const () as libc::sighandler_t) };
            handlers.push((sig, prev));
        }
        let guard = Restore { fd, old, handlers };
        let mut quiet = old;
        quiet.c_lflag &= !(libc::ECHO | libc::ECHOE | libc::ECHOK | libc::ECHONL);
        // SAFETY: `fd` is open; `quiet` is a valid termios.
        if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &quiet) } != 0 {
            return Err(io::Error::last_os_error());
        }
        tty.write_all(label.as_bytes())?;
        tty.flush()?;
        let mut buf = Vec::new();
        let read = (|| -> io::Result<()> {
            loop {
                let mut b = [0u8; 1];
                match io::Read::read(&mut tty, &mut b) {
                    Ok(0) => return Ok(()),
                    Ok(_) if b[0] == b'\n' || b[0] == b'\r' => return Ok(()),
                    Ok(_) => buf.push(b[0]),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
        })();
        let _ = tty.write_all(b"\n");
        drop(guard);
        read?;
        String::from_utf8(buf).map_err(|e| {
            let mut v = e.into_bytes();
            v.iter_mut().for_each(|x| *x = 0);
            io::Error::new(io::ErrorKind::InvalidData, "the passphrase is not UTF-8")
        })
    }
}

#[cfg(not(unix))]
mod tty {
    pub(super) fn prompt(_label: &str) -> std::io::Result<String> {
        Err(std::io::Error::other("no terminal prompt on this platform"))
    }
}

#[cfg(test)]
#[path = "db_transfer_tests.rs"]
mod tests;
