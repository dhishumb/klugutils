//! Starting plyd when no daemon answers.
//!
//! macOS asks for a privacy grant (Screen Recording, Automation, …) on
//! behalf of the process *responsible* for the one asking, and every
//! program in a pane is plyd's child. A process inherits the one
//! responsible for its parent, so a plyd a window started belonged to
//! that window, or to the terminal that ran `ply`, for as long as it
//! lived (weeks), long after either was gone: a grant made for Plyterm
//! never reached what ran in its panes. So on macOS plyd is started
//! responsible for itself (`responsibility_spawnattrs_setdisclaim`, the
//! attribute Chromium and Qt Creator use for the same reason); plyd is
//! Plyterm.app's (scripts/macapp.sh), so its panes ask as Plyterm. The
//! call is looked up at run time and skipped when the system has none.
//!
//! An `exec` keeps whoever is responsible, so a plyd that hot-swaps keeps
//! what it was started with; [`MARKER`] beside the socket records it, for
//! `klug` to say whether the running plyd already asks as Plyterm.
//! Elsewhere this is `Command::spawn`, as before.

use std::path::Path;

/// Written beside plyd's socket on macOS after a start: `pid N` and
/// `responsible self` (started responsible for itself) or `responsible
/// inherited` (the system had no way to).
pub const MARKER: &str = "plyd.started";

/// A plyd just started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spawned {
    pub pid: u32,
    /// Started responsible for itself (macOS).
    pub own: bool,
}

/// Start `path` with `args`, its stdio on /dev/null, not waited for.
#[cfg(target_os = "macos")]
pub fn spawn(path: &Path, args: &[&str]) -> std::io::Result<Spawned> {
    mac::spawn(path, args)
}

/// Start `path` with `args`, its stdio on /dev/null, not waited for.
#[cfg(not(target_os = "macos"))]
pub fn spawn(path: &Path, args: &[&str]) -> std::io::Result<Spawned> {
    let child = std::process::Command::new(path)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(Spawned {
        pid: child.id(),
        own: false,
    })
}

/// The marker's text.
pub fn marker_text(s: Spawned) -> String {
    format!(
        "pid {}\nresponsible {}\n",
        s.pid,
        if s.own { "self" } else { "inherited" }
    )
}

/// Record how plyd was started beside `socket` (macOS). Best effort: a
/// marker that can't be written only leaves klug unable to tell.
pub fn note(socket: &Path, s: Spawned) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let Some(dir) = socket.parent() else {
        return;
    };
    let tmp = dir.join(format!(".{MARKER}.{}", std::process::id()));
    let done =
        std::fs::write(&tmp, marker_text(s)).and_then(|_| std::fs::rename(&tmp, dir.join(MARKER)));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        tracing::warn!(%e, "could not record how plyd was started");
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use super::Spawned;

    type Disclaim = unsafe extern "C" fn(*mut libc::posix_spawnattr_t, c_int) -> c_int;

    /// The system's `responsibility_spawnattrs_setdisclaim`, when it has one.
    fn disclaim_fn() -> Option<Disclaim> {
        // SAFETY: dlsym with RTLD_DEFAULT and a NUL-terminated name only
        // looks the symbol up.
        let p = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_spawnattrs_setdisclaim".as_ptr(),
            )
        };
        if p.is_null() {
            return None;
        }
        // SAFETY: the symbol is the SPI's function, whose C signature is
        // `int (posix_spawnattr_t *, int)` (Chromium and LLDB declare it so).
        Some(unsafe { std::mem::transmute::<*mut c_void, Disclaim>(p) })
    }

    fn check(rc: c_int) -> io::Result<()> {
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(rc))
        }
    }

    /// posix_spawn's two attribute objects, destroyed on every way out.
    struct Attrs {
        fa: libc::posix_spawn_file_actions_t,
        attr: libc::posix_spawnattr_t,
    }

    impl Drop for Attrs {
        fn drop(&mut self) {
            // SAFETY: both were initialised in `spawn` before an Attrs
            // existed, and are destroyed once, here.
            unsafe {
                libc::posix_spawn_file_actions_destroy(&mut self.fa);
                libc::posix_spawnattr_destroy(&mut self.attr);
            }
        }
    }

    pub fn spawn(path: &Path, args: &[&str]) -> io::Result<Spawned> {
        let prog = CString::new(path.as_os_str().as_bytes())?;
        let mut argv_owned = vec![prog.clone()];
        for a in args {
            argv_owned.push(CString::new(*a)?);
        }
        let mut argv: Vec<*mut c_char> = argv_owned
            .iter()
            .map(|a| a.as_ptr() as *mut c_char)
            .collect();
        argv.push(std::ptr::null_mut());
        // The environment as std sees it (vars_os takes std's lock, so a
        // set_var on another thread can't tear it), as Command passes it.
        let env_owned: Vec<CString> = std::env::vars_os()
            .filter_map(|(k, v)| {
                let mut kv = k.as_bytes().to_vec();
                kv.push(b'=');
                kv.extend_from_slice(v.as_bytes());
                CString::new(kv).ok()
            })
            .collect();
        let mut envp: Vec<*mut c_char> = env_owned
            .iter()
            .map(|e| e.as_ptr() as *mut c_char)
            .collect();
        envp.push(std::ptr::null_mut());

        // SAFETY: plain libc calls on objects owned by `a` (destroyed by its
        // Drop once both exist), with NUL-terminated strings that outlive
        // the spawn, argv and envp NULL-terminated.
        unsafe {
            let mut fa: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
            check(libc::posix_spawn_file_actions_init(&mut fa))?;
            let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
            if let Err(e) = check(libc::posix_spawnattr_init(&mut attr)) {
                libc::posix_spawn_file_actions_destroy(&mut fa);
                return Err(e);
            }
            let mut a = Attrs { fa, attr };
            for (fd, flags) in [
                (0, libc::O_RDONLY),
                (1, libc::O_WRONLY),
                (2, libc::O_WRONLY),
            ] {
                check(libc::posix_spawn_file_actions_addopen(
                    &mut a.fa,
                    fd,
                    c"/dev/null".as_ptr(),
                    flags,
                    0,
                ))?;
            }
            // What Command does: no blocked signals, SIGPIPE back to its
            // default. And no descriptor of the window's but the three
            // above (CLOEXEC_DEFAULT): plyd holds every pane for weeks.
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            check(libc::posix_spawnattr_setsigmask(&mut a.attr, &none))?;
            let mut pipe: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut pipe);
            libc::sigaddset(&mut pipe, libc::SIGPIPE);
            check(libc::posix_spawnattr_setsigdefault(&mut a.attr, &pipe))?;
            let flags = libc::POSIX_SPAWN_SETSIGMASK
                | libc::POSIX_SPAWN_SETSIGDEF
                | libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
            check(libc::posix_spawnattr_setflags(
                &mut a.attr,
                flags as libc::c_short,
            ))?;
            let own = disclaim_fn().is_some_and(|f| f(&mut a.attr, 1) == 0);
            let mut pid: libc::pid_t = 0;
            check(libc::posix_spawn(
                &mut pid,
                prog.as_ptr(),
                &a.fa,
                &a.attr,
                argv.as_mut_ptr(),
                envp.as_mut_ptr(),
            ))?;
            Ok(Spawned {
                pid: pid as u32,
                own,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_says_how() {
        assert_eq!(
            marker_text(Spawned { pid: 42, own: true }),
            "pid 42\nresponsible self\n"
        );
        assert_eq!(
            marker_text(Spawned { pid: 7, own: false }),
            "pid 7\nresponsible inherited\n"
        );
    }

    /// The child runs the program with the arguments and the environment
    /// it was given, its stdio on /dev/null, and none of the parent's
    /// other descriptors; on macOS it was started responsible for itself
    /// when the system has the call (it has, from 10.14).
    #[test]
    fn spawns_a_detached_child() {
        let dir = std::env::temp_dir().join(format!("ply-spawn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out");
        // A descriptor of ours without CLOEXEC: the child must not get it.
        let held = std::fs::File::create(dir.join("held")).unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&held);
        // SAFETY: clearing FD_CLOEXEC on a descriptor this test owns.
        unsafe { libc::fcntl(fd, libc::F_SETFD, 0) };
        let script = format!(
            "printf '%s ' \"$PATH\" \"$1\" > {out}; [ -e /dev/fd/{fd} ] && echo leaked >> {out}; [ -t 0 ] && echo tty >> {out}; echo end >> {out}",
            out = out.display()
        );
        let s = spawn(Path::new("/bin/sh"), &["-c", &script, "sh", "arg1"]).unwrap();
        assert!(s.pid > 0);
        if cfg!(target_os = "macos") {
            assert!(s.own, "the disclaim attribute was not taken");
        }
        let mut text = String::new();
        for _ in 0..100 {
            text = std::fs::read_to_string(&out).unwrap_or_default();
            if text.ends_with("end\n") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // SAFETY: reaping the child this test started.
        unsafe { libc::waitpid(s.pid as libc::pid_t, std::ptr::null_mut(), 0) };
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
        let path = std::env::var("PATH").unwrap_or_default();
        if cfg!(target_os = "macos") {
            assert_eq!(text, format!("{path} arg1 end\n"));
        } else {
            // Linux keeps Command's behaviour, descriptors included.
            assert!(text.starts_with(&format!("{path} arg1 ")), "{text}");
        }
    }
}
