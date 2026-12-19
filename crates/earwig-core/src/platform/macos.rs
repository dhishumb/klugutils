//! macOS: libproc for processes and open files, netstat2 for listening
//! sockets, `nettop` for per-socket byte counts, `lsof` as the fallback.
//! None of it needs root for the user's own processes.

use std::net::{IpAddr, SocketAddr};
use std::process::{Command, Stdio};

use libproc::bsd_info::BSDInfo;
use libproc::file_info::{ListFDs, PIDFDInfo, PIDFDInfoFlavor, ProcFDType, pidfdinfo};
use libproc::net_info::{ProcFileInfo, VInfoStat};
use libproc::proc_pid::{listpidinfo, pidinfo, pidpath};
use libproc::processes::{ProcFilter, pids_by_type};
use netstat2::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, get_sockets_info};

use super::{LSOF, ListenSocket, NETTOP, OpenFile, Sockets};
use crate::model::{ConnState, ProcessInfo, Protocol};
use crate::parse::{self, NettopSocket};

fn bsd_info(pid: u32) -> Option<BSDInfo> {
    pidinfo::<BSDInfo>(pid as i32, 0).ok()
}

fn c_name(raw: &[std::os::raw::c_char]) -> String {
    let bytes: Vec<u8> = raw
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Arguments of a process via `sysctl(KERN_PROCARGS2)`. Only readable
/// for the user's own processes.
fn proc_args(pid: u32) -> Option<Vec<String>> {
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
        return None;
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
    if rc != 0 || size < 4 {
        return None;
    }
    buf.truncate(size);
    let argc = i32::from_ne_bytes(buf[..4].try_into().ok()?) as usize;
    let mut pos = 4;
    // executable path, then NUL padding
    while pos < buf.len() && buf[pos] != 0 {
        pos += 1;
    }
    while pos < buf.len() && buf[pos] == 0 {
        pos += 1;
    }
    let mut args = Vec::with_capacity(argc);
    while args.len() < argc && pos < buf.len() {
        let end = buf[pos..]
            .iter()
            .position(|b| *b == 0)
            .map_or(buf.len(), |e| pos + e);
        args.push(String::from_utf8_lossy(&buf[pos..end]).into_owned());
        pos = end + 1;
    }
    Some(args)
}

/// Name, command line and executable path of a process.
pub fn process_info(pid: u32) -> Option<ProcessInfo> {
    let info = bsd_info(pid);
    let path = pidpath(pid as i32).ok().filter(|p| !p.is_empty());
    if info.is_none() && path.is_none() {
        return None;
    }
    let mut name = info
        .as_ref()
        .map(|i| c_name(&i.pbi_name))
        .filter(|n| !n.is_empty())
        .or_else(|| info.as_ref().map(|i| c_name(&i.pbi_comm)))
        .unwrap_or_default();
    if name.is_empty()
        && let Some(p) = &path
    {
        name = p.rsplit('/').next().unwrap_or(p).to_string();
    }
    let command = proc_args(pid)
        .filter(|a| !a.is_empty())
        .map(|a| a.join(" "))
        .or_else(|| path.clone())
        .unwrap_or_default();
    Some(ProcessInfo {
        pid,
        name,
        command,
        path,
    })
}

/// Whether a process with this pid exists (ours or not).
pub fn is_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks for existence and permission.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// All descendants of `pid` (children, grandchildren, ...).
pub fn descendants(pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut frontier = vec![pid];
    // Bounded: a process tree deeper than this is not worth walking.
    for _ in 0..8 {
        let mut next = Vec::new();
        for p in frontier {
            if let Ok(children) = pids_by_type(ProcFilter::ByParentProcess { ppid: p }) {
                for c in children {
                    if c != 0 && c != pid && !out.contains(&c) {
                        out.push(c);
                        next.push(c);
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    out
}

/// Listening TCP sockets of every process we can inspect (netstat2, which
/// walks libproc).
pub fn listen_sockets() -> Result<Vec<ListenSocket>, String> {
    let infos = get_sockets_info(
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
        ProtocolFlags::TCP,
    )
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for si in infos {
        let ProtocolSocketInfo::Tcp(tcp) = &si.protocol_socket_info else {
            continue;
        };
        if tcp.state != netstat2::TcpState::Listen {
            continue;
        }
        for pid in &si.associated_pids {
            out.push(ListenSocket {
                pid: *pid,
                addr: tcp.local_addr,
                port: tcp.local_port,
            });
        }
    }
    Ok(out)
}

fn run(cmd: &mut Command) -> Result<String, String> {
    let out = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    // lsof exits 1 when some requested item was not found but still prints
    // what it did find.
    if out.stdout.is_empty() && !out.status.success() {
        return Err(format!("exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Listening TCP sockets via `lsof` (fallback).
pub fn lsof_listen_sockets() -> Result<Vec<ListenSocket>, String> {
    let out = run(Command::new(LSOF).args(["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcnPTt"]))?;
    Ok(parse::lsof_listeners(&parse::parse_lsof(&out))
        .into_iter()
        .map(|l| ListenSocket {
            pid: l.pid,
            addr: l.addr,
            port: l.port,
        })
        .collect())
}

#[repr(C)]
#[derive(Default)]
struct VnodeInfo {
    vi_stat: VInfoStat,
    vi_type: libc::c_int,
    vi_pad: libc::c_int,
    vi_fsid: [i32; 2],
}

#[repr(C)]
struct VnodeInfoPath {
    vip_vi: VnodeInfo,
    vip_path: [std::os::raw::c_char; libc::PATH_MAX as usize],
}

/// `struct vnode_fdinfowithpath` (PROC_PIDFDVNODEPATHINFO), which
/// libproc-rs does not wrap.
#[repr(C)]
struct VnodeFdInfoWithPath {
    pfi: ProcFileInfo,
    pvip: VnodeInfoPath,
}

impl Default for VnodeFdInfoWithPath {
    fn default() -> Self {
        VnodeFdInfoWithPath {
            pfi: ProcFileInfo::default(),
            pvip: VnodeInfoPath {
                vip_vi: VnodeInfo::default(),
                vip_path: [0; libc::PATH_MAX as usize],
            },
        }
    }
}

impl PIDFDInfo for VnodeFdInfoWithPath {
    fn flavor() -> PIDFDInfoFlavor {
        PIDFDInfoFlavor::VNodePathInfo
    }
}

const FWRITE: u32 = 0x2;
const S_IFMT: u16 = 0o170000;
const S_IFREG: u16 = 0o100000;

/// Regular files the processes have open (libproc).
pub fn open_files(pids: &[u32]) -> Result<Vec<OpenFile>, String> {
    let mut out = Vec::new();
    let mut last_err = None;
    for &pid in pids {
        let Some(info) = bsd_info(pid) else {
            last_err = Some(format!("cannot inspect pid {pid}"));
            continue;
        };
        let fds = match listpidinfo::<ListFDs>(pid as i32, info.pbi_nfiles as usize) {
            Ok(f) => f,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        for fd in fds {
            if !matches!(ProcFDType::from(fd.proc_fdtype), ProcFDType::VNode) {
                continue;
            }
            let Ok(v) = pidfdinfo::<VnodeFdInfoWithPath>(pid as i32, fd.proc_fd) else {
                continue;
            };
            if v.pvip.vip_vi.vi_stat.vst_mode & S_IFMT != S_IFREG {
                continue;
            }
            let path = c_name(&v.pvip.vip_path);
            if path.is_empty() {
                continue;
            }
            out.push(OpenFile {
                pid,
                path,
                writable: v.pfi.fi_openflags & FWRITE != 0,
            });
        }
    }
    match (out.is_empty(), last_err) {
        (true, Some(e)) => Err(e),
        _ => Ok(out),
    }
}

/// Regular files the processes have open, via `lsof` (fallback).
pub fn lsof_open_files(pids: &[u32]) -> Result<Vec<OpenFile>, String> {
    if pids.is_empty() {
        return Ok(Vec::new());
    }
    let list = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let out = run(Command::new(LSOF).args(["-nP", "-p", &list, "-F", "pfatn"]))?;
    let mut files = Vec::new();
    for p in parse::parse_lsof(&out) {
        for f in p.files {
            if f.file_type == "REG" && f.fd.chars().all(|c| c.is_ascii_digit()) {
                files.push(OpenFile {
                    pid: p.pid,
                    writable: f.access == "w" || f.access == "u",
                    path: f.name,
                });
            }
        }
    }
    Ok(files)
}

/// Sockets of the processes with byte counts, from one `nettop` sample.
pub fn nettop_sockets(pids: &[u32]) -> Result<Sockets, String> {
    if pids.is_empty() {
        return Ok(Vec::new());
    }
    let mut cmd = Command::new(NETTOP);
    cmd.args(["-n", "-x", "-L", "1", "-J", "state,bytes_in,bytes_out"]);
    for p in pids {
        cmd.arg("-p").arg(p.to_string());
    }
    let out = run(&mut cmd)?;
    Ok(parse::parse_nettop(&out))
}

/// Sockets of the processes without byte counts (libproc via netstat2),
/// for when `nettop` is unavailable.
pub fn netstat_sockets(pids: &[u32]) -> Result<Sockets, String> {
    let infos = get_sockets_info(
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
        ProtocolFlags::TCP,
    )
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for si in infos {
        let ProtocolSocketInfo::Tcp(tcp) = &si.protocol_socket_info else {
            continue;
        };
        let Some(pid) = si.associated_pids.iter().find(|p| pids.contains(p)) else {
            continue;
        };
        out.push(NettopSocket {
            pid: *pid,
            protocol: Protocol::Tcp,
            local: SocketAddr::new(unmap(tcp.local_addr), tcp.local_port),
            remote: SocketAddr::new(unmap(tcp.remote_addr), tcp.remote_port),
            state: ConnState::parse(&format!("{:?}", tcp.state)),
            bytes_in: None,
            bytes_out: None,
        });
    }
    Ok(out)
}

fn unmap(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn vnode_struct_matches_kernel_size() {
        // sizeof(struct vnode_fdinfowithpath) on Darwin
        assert_eq!(std::mem::size_of::<VnodeFdInfoWithPath>(), 1200);
    }

    #[test]
    fn own_process_is_described() {
        let me = std::process::id();
        let info = process_info(me).unwrap();
        assert_eq!(info.pid, me);
        assert!(!info.name.is_empty());
        assert!(!info.command.is_empty());
        assert!(is_alive(me));
    }

    #[test]
    fn finds_own_open_file_and_listener() {
        let dir = std::env::temp_dir().join(format!("earwig-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("probe.log");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "hello").unwrap();
        let me = std::process::id();
        let files = open_files(&[me]).unwrap();
        let canon = std::fs::canonicalize(&path).unwrap();
        assert!(
            files
                .iter()
                .any(|o| std::path::Path::new(&o.path) == canon && o.writable),
            "{files:?}"
        );

        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let socks = listen_sockets().unwrap();
        assert!(socks.iter().any(|s| s.pid == me && s.port == port));
        drop(f);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
