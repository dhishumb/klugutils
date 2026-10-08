//! PTY handles for panes that crossed a daemon hot-swap.
//!
//! portable-pty builds a master only from a fresh `openpty` and a `Child`
//! only from a process it spawned. After `execv` the new image has
//! neither — just the master's fd number and the shell's pid from the
//! handoff manifest — so these wrap the raw fd and pid in portable-pty's
//! own traits. `Pane` keeps holding `Box<dyn MasterPty>` and `Box<dyn
//! Child>`, and the reader thread, `resize`, `cwd`, `kill` and
//! `write_input` work on an adopted pane without knowing it is one.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;

use portable_pty::{Child, ChildKiller, ExitStatus, MasterPty, PtySize};

/// A PTY master inherited across `execv`. Owns the fd: dropping it closes
/// the master, which hangs up the pane like any other pane closing.
#[derive(Debug)]
pub struct AdoptedMaster {
    fd: OwnedFd,
}

impl AdoptedMaster {
    /// Take ownership of `fd` and mark it close-on-exec again, so it does
    /// not leak into a shell spawned later or a second swap that leaves
    /// this pane out.
    ///
    /// # Safety
    /// `fd` must be an open PTY master that nothing else in this process
    /// owns.
    pub unsafe fn from_raw_fd(fd: RawFd) -> io::Result<Self> {
        // An fd that isn't open must not become an `OwnedFd`: closing a
        // number we don't own would close whatever reuses it.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        set_cloexec(fd.as_raw_fd())?;
        Ok(Self { fd })
    }

    /// A close-on-exec duplicate, as portable-pty's own master hands out
    /// (`F_DUPFD_CLOEXEC`): a plain `dup` would clear the flag, and the
    /// copy would ride along into every shell spawned afterwards.
    fn dup(&self) -> io::Result<File> {
        let fd = unsafe { libc::fcntl(self.fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if fd == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

impl MasterPty for AdoptedMaster {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        let ws = libc::winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: size.pixel_width,
            ws_ypixel: size.pixel_height,
        };
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    fn get_size(&self) -> anyhow::Result<PtySize> {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::TIOCGWINSZ as _, &mut ws) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(PtySize {
            rows: ws.ws_row,
            cols: ws.ws_col,
            pixel_width: ws.ws_xpixel,
            pixel_height: ws.ws_ypixel,
        })
    }

    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn io::Read + Send>> {
        Ok(Box::new(self.dup()?))
    }

    fn take_writer(&self) -> anyhow::Result<Box<dyn io::Write + Send>> {
        Ok(Box::new(self.dup()?))
    }

    fn process_group_leader(&self) -> Option<libc::pid_t> {
        match unsafe { libc::tcgetpgrp(self.fd.as_raw_fd()) } {
            pid if pid > 0 => Some(pid),
            _ => None,
        }
    }

    fn as_raw_fd(&self) -> Option<RawFd> {
        Some(self.fd.as_raw_fd())
    }

    /// Nothing in plyd asks for it, and the slave's name didn't cross the
    /// exec; recovering it (`ptsname`) isn't worth a non-reentrant call.
    fn tty_name(&self) -> Option<PathBuf> {
        None
    }
}

/// A pane's process inherited across `execv`. It is still this pid's
/// child — exec keeps the pid — so `waitpid` reaps it as usual.
#[derive(Debug)]
pub struct AdoptedChild {
    pid: libc::pid_t,
    /// Set once the child is reaped. After that the pid may belong to
    /// someone else, so nothing signals or waits on it again.
    status: Option<ExitStatus>,
}

impl AdoptedChild {
    /// `pid` must be a child of this process. Zero and negative pids are
    /// refused: `waitpid` and `kill` read them as "every process in a
    /// group", which is never what a pane means.
    pub fn new(pid: libc::pid_t) -> io::Result<Self> {
        if pid <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a child pid: {pid}"),
            ));
        }
        Ok(Self { pid, status: None })
    }

    fn reap(&mut self, flags: libc::c_int) -> io::Result<Option<ExitStatus>> {
        if let Some(s) = &self.status {
            return Ok(Some(s.clone()));
        }
        let mut raw: libc::c_int = 0;
        loop {
            let r = unsafe { libc::waitpid(self.pid, &mut raw, flags) };
            if r == 0 {
                return Ok(None);
            }
            if r == self.pid {
                use std::os::unix::process::ExitStatusExt;
                let s: ExitStatus = std::process::ExitStatus::from_raw(raw).into();
                self.status = Some(s.clone());
                return Ok(Some(s));
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
}

impl Child for AdoptedChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.reap(libc::WNOHANG)
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        match self.reap(0)? {
            Some(s) => Ok(s),
            None => Err(io::Error::other("waitpid returned without a status")),
        }
    }

    fn process_id(&self) -> Option<u32> {
        Some(self.pid as u32)
    }
}

impl ChildKiller for AdoptedChild {
    /// What portable-pty does for a child it spawned: SIGHUP, a short
    /// grace period to exit on its own, then SIGKILL.
    fn kill(&mut self) -> io::Result<()> {
        if self.status.is_some() {
            return Ok(());
        }
        signal(self.pid, libc::SIGHUP)?;
        for attempt in 0..5 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if let Ok(Some(_)) = self.try_wait() {
                return Ok(());
            }
        }
        signal(self.pid, libc::SIGKILL)
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(AdoptedKiller { pid: self.pid })
    }
}

/// Signals only; the reaping stays with `AdoptedChild`.
#[derive(Debug)]
struct AdoptedKiller {
    pid: libc::pid_t,
}

impl ChildKiller for AdoptedKiller {
    fn kill(&mut self) -> io::Result<()> {
        signal(self.pid, libc::SIGHUP)
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(AdoptedKiller { pid: self.pid })
    }
}

fn signal(pid: libc::pid_t, sig: libc::c_int) -> io::Result<()> {
    if pid <= 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no pid"));
    }
    if unsafe { libc::kill(pid, sig) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Let `fd` survive `execv`. Only PTY masters and the listening socket
/// are ever passed here — every other fd in plyd is close-on-exec and
/// must stay that way, or the new image inherits descriptors nothing in
/// it knows to close.
pub fn clear_cloexec(fd: RawFd) -> io::Result<()> {
    set_fd_flags(fd, |f| f & !libc::FD_CLOEXEC)
}

/// Undo `clear_cloexec` (the exec failed, or the new image now owns it).
pub fn set_cloexec(fd: RawFd) -> io::Result<()> {
    set_fd_flags(fd, |f| f | libc::FD_CLOEXEC)
}

fn set_fd_flags(fd: RawFd, f: impl FnOnce(libc::c_int) -> libc::c_int) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, f(flags)) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    #[test]
    fn adopted_handles_resize_read_and_reap_a_real_pty() {
        let (mut master, mut slave) = (0, 0);
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0, "openpty: {}", io::Error::last_os_error());
        let master = unsafe { AdoptedMaster::from_raw_fd(master) }.unwrap();
        master
            .resize(PtySize {
                rows: 30,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        assert_eq!(master.get_size().unwrap().rows, 30);

        let slave = unsafe { OwnedFd::from_raw_fd(slave) };
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "stty size; exit 3"])
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave.try_clone().unwrap()));
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let spawned = cmd.spawn().unwrap();
        // From here the pid is the adopted handle's alone: std never
        // reaps on drop, so `AdoptedChild` is what collects it.
        let mut child = AdoptedChild::new(spawned.id() as libc::pid_t).unwrap();
        drop(spawned);
        drop(slave);
        drop(cmd);

        let mut reader = master.try_clone_reader().unwrap();
        let mut out = Vec::new();
        let mut buf = [0u8; 256];
        // macOS reports the slave hanging up as EIO rather than EOF.
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("30 100"), "stty saw: {text:?}");

        let status = child.wait().unwrap();
        assert_eq!(status.exit_code(), 3);
        // Reaped once; asking again returns the same answer rather than
        // waiting on a pid that may now be someone else's.
        assert_eq!(child.try_wait().unwrap().unwrap().exit_code(), 3);
        assert_eq!(child.process_id(), Some(child.pid as u32));
    }

    #[test]
    fn group_pids_are_refused() {
        assert!(AdoptedChild::new(0).is_err());
        assert!(AdoptedChild::new(-1).is_err());
        assert!(signal(0, 0).is_err());
    }

    #[test]
    fn cloexec_round_trips() {
        let f = File::open("/dev/null").unwrap();
        let fd = f.as_raw_fd();
        let get = || unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC;
        assert_ne!(get(), 0, "std opens close-on-exec");
        clear_cloexec(fd).unwrap();
        assert_eq!(get(), 0);
        set_cloexec(fd).unwrap();
        assert_ne!(get(), 0);
    }
}
