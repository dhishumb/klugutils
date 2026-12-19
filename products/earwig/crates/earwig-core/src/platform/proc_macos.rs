//! macOS: process details for the Overview tab, `earwig info` and
//! restart: the launch (`KERN_PROCARGS2`: arguments and environment),
//! working directory, standard streams, ancestors and children, and
//! resource figures. libproc and sysctl only; no root, and only the
//! user's own processes give their arguments and environment.

use std::sync::OnceLock;

use libproc::file_info::{ListFDs, PIDFDInfo, PIDFDInfoFlavor, ProcFDType, pidfdinfo};
use libproc::net_info::{ProcFileInfo, VInfoStat};
use libproc::proc_pid::{listpidinfo, pidpath};
use libproc::processes::{ProcFilter, pids_by_type};

use super::macos::{VnodeFdInfoWithPath, bsd_info, c_name};
use super::{ProcStatus, RawResources};
use crate::overview::{ProcArgs, ProcBrief, StdStream, StreamKind, parse_procargs2};

/// The raw `KERN_PROCARGS2` buffer of a process.
fn procargs_buf(pid: u32) -> Result<Vec<u8>, String> {
    let mut argmax: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: mib and the out-buffer are valid for the sizes passed.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&mut argmax as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || argmax <= 0 {
        return Err("cannot read the argument size limit".into());
    }
    let mut buf = vec![0u8; argmax as usize];
    let mut size = buf.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    // SAFETY: buf is `size` bytes long; the kernel writes at most that.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        let e = std::io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::EINVAL) | Some(libc::EPERM) => {
                "not readable: another user's or a protected process".into()
            }
            _ => format!("not readable: {e}"),
        });
    }
    buf.truncate(size);
    Ok(buf)
}

/// Arguments and environment of a process (the environment it was
/// started with; later `setenv` calls inside it are not seen). Only for
/// the user's own processes.
pub fn proc_args_full(pid: u32) -> Result<ProcArgs, String> {
    let buf = procargs_buf(pid)?;
    parse_procargs2(&buf).ok_or_else(|| "the kernel returned no arguments".into())
}

fn state_name(status: u32) -> &'static str {
    match status {
        1 => "idle",
        2 => "running",
        3 => "sleeping",
        4 => "stopped",
        5 => "zombie",
        _ => "unknown",
    }
}

/// Owner, parent, job, terminal, state and start time.
pub fn proc_status(pid: u32) -> Option<ProcStatus> {
    let b = bsd_info(pid)?;
    let mut name = c_name(&b.pbi_name);
    if name.is_empty() {
        name = c_name(&b.pbi_comm);
    }
    Some(ProcStatus {
        uid: b.pbi_uid,
        ppid: b.pbi_ppid,
        pgid: b.pbi_pgid,
        tty_dev: b.e_tdev,
        state: state_name(b.pbi_status).to_string(),
        started_ms: b.pbi_start_tvsec * 1000 + b.pbi_start_tvusec / 1000,
        name,
    })
}

/// A short description of a process.
pub fn proc_brief(pid: u32) -> Option<ProcBrief> {
    let st = proc_status(pid)?;
    let exe = pidpath(pid as i32).ok().filter(|p| !p.is_empty());
    let command = proc_args_full(pid)
        .map(|a| a.argv.join(" "))
        .unwrap_or_default();
    Some(ProcBrief {
        pid,
        ppid: st.ppid,
        name: st.name,
        command,
        executable: exe,
        uid: Some(st.uid),
        pgid: Some(st.pgid),
        // NODEV (all ones) means no controlling terminal.
        tty_dev: Some(if st.tty_dev == u32::MAX {
            0
        } else {
            st.tty_dev
        }),
        started_ms: Some(st.started_ms),
    })
}

/// Ancestors, parent first, up to (not including) launchd (pid 1).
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
    pids_by_type(ProcFilter::ByParentProcess { ppid: pid })
        .unwrap_or_default()
        .into_iter()
        .filter(|c| *c != 0 && *c != pid)
        .filter_map(proc_brief)
        .collect()
}

/// `struct proc_vnodepathinfo` (PROC_PIDVNODEPATHINFO): current and root
/// directory.
pub fn cwd(pid: u32) -> Result<String, String> {
    // SAFETY: a plain-data struct the kernel fills; zeroed is valid.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: the buffer is `size` bytes of the struct the flavor fills.
    let rc = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    if rc <= 0 {
        let e = std::io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::EPERM) => "not readable: another user's or a protected process".into(),
            _ => format!("not readable: {e}"),
        });
    }
    let flat: Vec<std::os::raw::c_char> = info
        .pvi_cdir
        .vip_path
        .iter()
        .flat_map(|chunk| chunk.iter().copied())
        .collect();
    let path = c_name(&flat);
    if path.is_empty() {
        Err("the kernel gave no working directory".into())
    } else {
        Ok(path)
    }
}

/// `struct pipe_info` and `struct pipe_fdinfo` (PROC_PIDFDPIPEINFO).
#[repr(C)]
#[derive(Default)]
struct PipeInfo {
    stat: VInfoStat,
    handle: u64,
    peer: u64,
    status: i32,
    rfu: i32,
}

#[repr(C)]
#[derive(Default)]
struct PipeFdInfo {
    pfi: ProcFileInfo,
    pipe: PipeInfo,
}

impl PIDFDInfo for PipeFdInfo {
    fn flavor() -> PIDFDInfoFlavor {
        PIDFDInfoFlavor::PipeInfo
    }
}

const S_IFMT: u16 = 0o170000;
const S_IFREG: u16 = 0o100000;
const S_IFCHR: u16 = 0o020000;

fn fds(pid: u32) -> Option<Vec<libproc::file_info::ProcFDInfo>> {
    let info = bsd_info(pid)?;
    listpidinfo::<ListFDs>(pid as i32, info.pbi_nfiles as usize).ok()
}

/// The process at the other end of a pipe: searched among the process's
/// job (same process group), parent and children, which is where `| tee`
/// and supervisors are.
fn pipe_peer(pid: u32, mine: &PipeInfo) -> Option<ProcBrief> {
    let st = proc_status(pid)?;
    let mut cands: Vec<u32> =
        pids_by_type(ProcFilter::ByProgramGroup { pgrpid: st.pgid }).unwrap_or_default();
    cands.push(st.ppid);
    cands.extend(pids_by_type(ProcFilter::ByParentProcess { ppid: pid }).unwrap_or_default());
    cands.sort_unstable();
    cands.dedup();
    for c in cands.into_iter().filter(|c| *c != pid && *c > 1) {
        let Some(list) = fds(c) else { continue };
        for fd in list {
            if !matches!(ProcFDType::from(fd.proc_fdtype), ProcFDType::Pipe) {
                continue;
            }
            let Ok(p) = pidfdinfo::<PipeFdInfo>(c as i32, fd.proc_fd) else {
                continue;
            };
            if (p.pipe.handle == mine.peer && mine.peer != 0)
                || (p.pipe.peer == mine.handle && mine.handle != 0)
            {
                return proc_brief(c);
            }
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
    let Some(list) = fds(pid) else {
        let why = "descriptors not readable (another user's or a protected process)";
        return [unknown(why), unknown(why), unknown(why)];
    };
    let one = |n: i32| -> StdStream {
        let Some(fd) = list.iter().find(|f| f.proc_fd == n) else {
            return StdStream::new(StreamKind::Closed, None);
        };
        match ProcFDType::from(fd.proc_fdtype) {
            ProcFDType::VNode => match pidfdinfo::<VnodeFdInfoWithPath>(pid as i32, n) {
                Ok(v) => {
                    let path = c_name(&v.pvip.vip_path);
                    let mode = v.pvip.vip_vi.vi_stat.vst_mode & S_IFMT;
                    let kind = if path == "/dev/null" {
                        StreamKind::Null
                    } else if mode == S_IFREG {
                        StreamKind::File
                    } else if mode == S_IFCHR
                        && (path.starts_with("/dev/tty") || path.starts_with("/dev/pts/"))
                        || path == "/dev/console"
                    {
                        StreamKind::Terminal
                    } else {
                        StreamKind::Device
                    };
                    StdStream::new(kind, (!path.is_empty()).then_some(path))
                }
                Err(e) => unknown(&e),
            },
            ProcFDType::Pipe => {
                let mut s = StdStream::new(StreamKind::Pipe, None);
                if let Ok(p) = pidfdinfo::<PipeFdInfo>(pid as i32, n) {
                    s.peer = pipe_peer(pid, &p.pipe);
                }
                s
            }
            ProcFDType::Socket => StdStream::new(StreamKind::Socket, None),
            _ => unknown("an unusual descriptor type"),
        }
    };
    [one(0), one(1), one(2)]
}

/// `mach_timebase_info_data_t`.
#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    /// From libSystem (`<mach/mach_time.h>`).
    fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
}

/// Mach time units per nanosecond, as numer/denom.
fn timebase() -> (u64, u64) {
    static TB: OnceLock<(u64, u64)> = OnceLock::new();
    *TB.get_or_init(|| {
        let mut tb = Timebase { numer: 0, denom: 0 };
        // SAFETY: fills the struct; no other preconditions.
        let rc = unsafe { mach_timebase_info(&mut tb) };
        if rc != 0 || tb.denom == 0 {
            (1, 1)
        } else {
            (u64::from(tb.numer), u64::from(tb.denom))
        }
    })
}

/// CPU time, memory, threads and descriptors.
pub fn resources(pid: u32) -> Option<RawResources> {
    // SAFETY: plain-data structs the kernel fills; zeroed is valid.
    let mut ru: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: the buffer holds a rusage_info_v2, as the flavor asks.
    let rc = unsafe {
        libc::proc_pid_rusage(
            pid as libc::c_int,
            libc::RUSAGE_INFO_V2,
            (&mut ru as *mut libc::rusage_info_v2).cast(),
        )
    };
    let mut task: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: the buffer is `size` bytes of the struct the flavor fills.
    let trc = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut task as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    if rc != 0 && trc <= 0 {
        return None;
    }
    let (numer, denom) = timebase();
    let mut r = RawResources::default();
    if rc == 0 {
        let ticks = ru.ri_user_time + ru.ri_system_time;
        r.cpu_ns = (u128::from(ticks) * u128::from(numer) / u128::from(denom)) as u64;
        r.resident_bytes = Some(ru.ri_resident_size);
        r.footprint_bytes = Some(ru.ri_phys_footprint);
    }
    if trc > 0 {
        r.threads = u32::try_from(task.pti_threadnum).ok();
        if rc != 0 {
            let ticks = task.pti_total_user + task.pti_total_system;
            r.cpu_ns = (u128::from(ticks) * u128::from(numer) / u128::from(denom)) as u64;
            r.resident_bytes = Some(task.pti_resident_size);
        }
    }
    if let Some(list) = fds(pid) {
        r.open_files = u32::try_from(list.len()).ok();
        r.sockets = Some(
            list.iter()
                .filter(|f| matches!(ProcFDType::from(f.proc_fdtype), ProcFDType::Socket))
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
        assert!(st.started_ms > 1_600_000_000_000);
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(std::path::Path::new(&cwd(me).unwrap()), here);
        let r = resources(me).unwrap();
        assert!(r.threads.unwrap() >= 1 && r.open_files.unwrap() >= 3);
        assert!(r.resident_bytes.unwrap() > 0 && r.cpu_ns > 0);
        let up = lineage(me);
        assert!(!up.is_empty() && up[0].pid == st.ppid);
        assert!(user_name(my_uid()).is_some_and(|n| !n.is_empty()));
        // Streams of the test process are some known kind each.
        let s = std_streams(me);
        assert!(s.iter().all(|x| x.kind != StreamKind::Unknown), "{s:?}");
    }

    /// Wait until `f` gives something (a child just started).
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
    fn stream_targets_null_pipe_file_and_terminal() {
        use std::process::{Command, Stdio};
        let dir = std::env::temp_dir().join(format!("earwig-fd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("err.log");
        let mut child = Command::new("/bin/sleep")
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
        // The other end is this test process.
        assert_eq!(o.peer.as_ref().map(|p| p.pid), Some(std::process::id()));
        assert_eq!(
            std::path::Path::new(e.path.as_deref().unwrap()),
            log.canonicalize().unwrap()
        );
        let _ = child.kill();
        let _ = child.wait();

        // In a pseudo-terminal (`script` gives the command one).
        let mut script = Command::new("/usr/bin/script")
            .args(["-q", "/dev/null", "/bin/sleep", "30"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let sleeper = until(|| {
            children(script.id())
                .into_iter()
                .find(|c| c.name == "sleep")
                .map(|c| c.pid)
        });
        let s = until(|| {
            let s = std_streams(sleeper);
            (s[1].kind == StreamKind::Terminal).then_some(s)
        });
        assert!(
            s[1].path.as_deref().unwrap().starts_with("/dev/ttys"),
            "{s:?}"
        );
        assert_eq!(s[0].kind, StreamKind::Terminal);
        let st = proc_status(sleeper).unwrap();
        assert!(st.tty_dev != 0 && st.tty_dev != u32::MAX);
        let _ = signal(sleeper, 9);
        let _ = script.kill();
        let _ = script.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pid_one_is_not_readable() {
        assert!(proc_args_full(1).is_err());
    }
}
