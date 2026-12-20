//! Linux: process details for the Overview tab, `earwig info` and
//! restart, from `/proc`: the launch (`cmdline`, `environ`, `exe`),
//! working directory, standard streams, ancestors and children, and
//! resource figures. No root; only the user's own processes give their
//! environment and descriptors, as on macOS.

use std::sync::OnceLock;

use super::linux::{all_pids, children_in, cmdline, exe, fds, parents, stat};
use super::procfs::{self, FdTarget};
use super::{ProcStatus, RawResources};
use crate::overview::{ProcArgs, ProcBrief, StdStream, StreamKind};

fn not_readable(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::EACCES) | Some(libc::EPERM) => {
            "not readable: another user's or a protected process".into()
        }
        Some(libc::ENOENT) | Some(libc::ESRCH) => "not readable: the process is gone".into(),
        _ => format!("not readable: {e}"),
    }
}

/// Arguments and environment of a process (the environment it was
/// started with). Only for the user's own processes.
pub fn proc_args_full(pid: u32) -> Result<ProcArgs, String> {
    let env = std::fs::read(format!("/proc/{pid}/environ")).map_err(|e| not_readable(&e))?;
    let argv = std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|b| procfs::nul_list(&b))
        .map_err(|e| not_readable(&e))?;
    if argv.is_empty() && env.is_empty() {
        // A kernel thread, or a zombie.
        return Err("the kernel returned no arguments".into());
    }
    Ok(ProcArgs {
        exec_path: exe(pid)
            .or_else(|| argv.first().cloned())
            .unwrap_or_default(),
        argv,
        env: procfs::environ(&env),
    })
}

fn clock_ticks() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        // SAFETY: no preconditions.
        let t = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if t > 0 { t as u64 } else { 100 }
    })
}

fn page_size() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| {
        // SAFETY: no preconditions.
        let p = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if p > 0 { p as u64 } else { 4096 }
    })
}

/// Boot time in ms since the epoch (`/proc/stat` `btime`).
fn boot_ms() -> Option<u64> {
    std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|t| procfs::boot_time(&t))
        .map(|s| s * 1000)
}

/// Owner, parent, job, terminal, state and start time.
pub fn proc_status(pid: u32) -> Option<ProcStatus> {
    let st = stat(pid)?;
    let uid = std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|t| procfs::status_uid(&t))?;
    let started_ms = boot_ms().map_or(0, |b| b + st.starttime * 1000 / clock_ticks());
    Some(ProcStatus {
        uid,
        ppid: st.ppid,
        pgid: st.pgrp,
        tty_dev: st.tty_nr,
        state: procfs::state_name(st.state).to_string(),
        started_ms,
        name: st.comm,
    })
}

/// A short description of a process.
pub fn proc_brief(pid: u32) -> Option<ProcBrief> {
    let st = proc_status(pid)?;
    Some(ProcBrief {
        pid,
        ppid: st.ppid,
        name: super::process_info(pid).map_or(st.name, |i| i.name),
        command: cmdline(pid).map(|a| a.join(" ")).unwrap_or_default(),
        executable: exe(pid),
        uid: Some(st.uid),
        pgid: Some(st.pgid),
        tty_dev: Some(st.tty_dev),
        started_ms: Some(st.started_ms),
    })
}

/// Ancestors, parent first, up to (not including) init (pid 1).
pub fn lineage(pid: u32) -> Vec<ProcBrief> {
    let mut out: Vec<ProcBrief> = Vec::new();
    let mut cur = proc_status(pid).map(|s| s.ppid).unwrap_or(0);
    while cur > 1 && out.len() < 32 && !out.iter().any(|p| p.pid == cur) {
        let Some(b) = proc_brief(cur) else { break };
        cur = b.ppid;
        out.push(b);
    }
    out
}

/// Direct children.
pub fn children(pid: u32) -> Vec<ProcBrief> {
    children_in(&parents(), pid)
        .into_iter()
        .filter_map(proc_brief)
        .collect()
}

/// The working directory.
pub fn cwd(pid: u32) -> Result<String, String> {
    let p = std::fs::read_link(format!("/proc/{pid}/cwd")).map_err(|e| not_readable(&e))?;
    let p = p.to_string_lossy().into_owned();
    if p.is_empty() {
        Err("the kernel gave no working directory".into())
    } else {
        Ok(p)
    }
}

/// The process at the other end of a pipe: searched among the process's
/// job (same process group), parent and children, which is where `| tee`
/// and supervisors are.
fn pipe_peer(pid: u32, inode: u64) -> Option<ProcBrief> {
    let st = stat(pid)?;
    let mut cands: Vec<u32> = all_pids()
        .into_iter()
        .filter(|p| stat(*p).is_some_and(|s| s.pgrp == st.pgrp || s.ppid == pid))
        .collect();
    cands.push(st.ppid);
    cands.sort_unstable();
    cands.dedup();
    for c in cands.into_iter().filter(|c| *c != pid && *c > 1) {
        let Ok(list) = fds(c) else { continue };
        if list.iter().any(|(_, t)| *t == FdTarget::Pipe(inode)) {
            return proc_brief(c);
        }
    }
    None
}

/// Where stdin, stdout and stderr go.
pub fn std_streams(pid: u32) -> [StdStream; 3] {
    let unknown = |why: &str| StdStream {
        note: Some(why.to_string()),
        ..StdStream::default()
    };
    let list = match fds(pid) {
        Ok(l) => l,
        Err(e) => {
            let why = format!("descriptors {}", not_readable(&e));
            return [unknown(&why), unknown(&why), unknown(&why)];
        }
    };
    let one = |n: i32| -> StdStream {
        let Some((_, t)) = list.iter().find(|(fd, _)| *fd == n) else {
            return StdStream::new(StreamKind::Closed, None);
        };
        match t {
            FdTarget::Path(path) | FdTarget::Deleted(path) => {
                let meta = std::fs::metadata(format!("/proc/{pid}/fd/{n}"));
                let kind = if path == "/dev/null" {
                    StreamKind::Null
                } else if meta.as_ref().is_ok_and(|m| m.is_file()) {
                    StreamKind::File
                } else if path.starts_with("/dev/pts/")
                    || path.starts_with("/dev/tty")
                    || path == "/dev/console"
                {
                    StreamKind::Terminal
                } else {
                    StreamKind::Device
                };
                StdStream::new(kind, Some(path.clone()))
            }
            FdTarget::Pipe(inode) => {
                let mut s = StdStream::new(StreamKind::Pipe, None);
                s.peer = pipe_peer(pid, *inode);
                s
            }
            FdTarget::Socket(_) => StdStream::new(StreamKind::Socket, None),
            FdTarget::Other(_) => unknown("an unusual descriptor type"),
        }
    };
    [one(0), one(1), one(2)]
}

/// CPU time, memory, threads and descriptors. Linux has no "footprint"
/// figure: that stays empty.
pub fn resources(pid: u32) -> Option<RawResources> {
    let st = stat(pid)?;
    let mut r = RawResources {
        cpu_ns: (st.utime + st.stime) * (1_000_000_000 / clock_ticks()),
        resident_bytes: Some(st.rss * page_size()),
        threads: Some(st.num_threads),
        ..RawResources::default()
    };
    if let Ok(list) = fds(pid) {
        r.open_files = u32::try_from(list.len()).ok();
        r.sockets = Some(
            list.iter()
                .filter(|(_, t)| matches!(t, FdTarget::Socket(_)))
                .count() as u32,
        );
    }
    Some(r)
}

/// Login name for a uid.
pub fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: zeroed passwd is a valid out-parameter.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: buffers are valid for the sizes given.
    let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if rc != 0 || out.is_null() || pw.pw_name.is_null() {
        return None;
    }
    // SAFETY: getpwuid_r succeeded, so pw_name points into `buf`.
    let name = unsafe { std::ffi::CStr::from_ptr(pw.pw_name) };
    Some(name.to_string_lossy().into_owned())
}

/// This process's user id.
pub fn my_uid() -> u32 {
    // SAFETY: no preconditions.
    unsafe { libc::getuid() }
}

/// Send a signal. `Err` when the process is gone or not ours.
pub fn signal(pid: u32, sig: i32) -> Result<(), String> {
    // SAFETY: plain syscall.
    let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_process_details() {
        let me = std::process::id();
        let a = proc_args_full(me).unwrap();
        assert!(!a.argv.is_empty());
        assert!(a.env.iter().any(|(k, _)| k == "PATH" || k == "HOME"));
        let st = proc_status(me).unwrap();
        assert_eq!(st.uid, my_uid());
        assert!(st.started_ms > 1_600_000_000_000, "{}", st.started_ms);
        let now = crate::model::now_ms();
        assert!(st.started_ms <= now + 1000, "{} > {now}", st.started_ms);
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(std::path::Path::new(&cwd(me).unwrap()), here);
        let r = resources(me).unwrap();
        assert!(r.threads.unwrap() >= 1 && r.open_files.unwrap() >= 3);
        assert!(r.resident_bytes.unwrap() > 0);
        let up = lineage(me);
        assert!(up.is_empty() || up[0].pid == st.ppid);
        assert!(user_name(my_uid()).is_some_and(|n| !n.is_empty()));
        let s = std_streams(me);
        assert!(s.iter().all(|x| x.kind != StreamKind::Unknown), "{s:?}");
    }

    fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
        for _ in 0..100 {
            if let Some(v) = f() {
                return v;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("timed out");
    }

    #[test]
    fn stream_targets_null_pipe_and_file() {
        use std::process::{Command, Stdio};
        let dir = std::env::temp_dir().join(format!("earwig-fd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("err.log");
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let pid = child.id();
        let [i, o, e] = until(|| {
            let s = std_streams(pid);
            (s[2].kind == StreamKind::File).then_some(s)
        });
        assert_eq!(i.kind, StreamKind::Null);
        assert_eq!(i.path.as_deref(), Some("/dev/null"));
        assert_eq!(o.kind, StreamKind::Pipe);
        assert_eq!(o.peer.as_ref().map(|p| p.pid), Some(std::process::id()));
        assert_eq!(
            std::path::Path::new(e.path.as_deref().unwrap()),
            log.canonicalize().unwrap()
        );
        assert!(children(std::process::id()).iter().any(|c| c.pid == pid));
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_processes_degrade() {
        let gone = u32::MAX - 1;
        assert!(proc_args_full(gone).is_err());
        assert!(proc_status(gone).is_none());
        assert!(resources(gone).is_none());
        assert!(cwd(gone).is_err());
        assert!(std_streams(gone).iter().all(|s| s.note.is_some()));
        assert!(signal(gone, 0).is_err());
    }
}
