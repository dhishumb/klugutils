//! Linux: everything from `/proc` (processes, their descriptors and
//! sockets, the routing table), `lsof` as a fallback when it is there.
//! None of it needs root for the user's own processes; another user's
//! processes are skipped quietly, as on macOS.
//!
//! What Linux has no counterpart for here says so in plain words:
//! per-socket byte counts (`nettop`), and the macOS profiling tools
//! (`sample`, `heap`, `vmmap`, `leaks`, `malloc_history`).
//!
//! Packet capture needs the raw-socket capability (`CAP_NET_RAW`). earwig
//! itself has it only when run as root; otherwise `earwig install` puts a
//! copy of earwig, the capture helper, at [`crate::install::HELPER`] with
//! that file capability, and capture runs through it
//! ([`crate::install`]).

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::process::{Command, Stdio};

use super::procfs::{self, FdTarget, NetEntry};
use super::{BpfProbe, ListenSocket, OpenFile, Sockets, ToolGuard};
use crate::model::{ProcessInfo, Protocol};
use crate::parse::{self, NettopSocket};

/// Where `lsof` usually is on Linux (the fallback for listeners and open
/// files; often not installed, which is fine).
const LSOF: &str = "/usr/bin/lsof";

/// The words for the macOS tools Linux has no counterpart for.
pub(super) const NOT_ON_LINUX: &str = "not available on Linux";

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Every pid in `/proc`.
pub(super) fn all_pids() -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .collect()
}

pub(super) fn stat(pid: u32) -> Option<procfs::Stat> {
    procfs::parse_stat(&read(&format!("/proc/{pid}/stat"))?)
}

pub(super) fn cmdline(pid: u32) -> Option<Vec<String>> {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .ok()
        .map(|b| procfs::nul_list(&b))
}

pub(super) fn exe(pid: u32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .map(|p| {
            p.strip_suffix(" (deleted)")
                .map(str::to_string)
                .unwrap_or(p)
        })
        .filter(|p| !p.is_empty())
}

/// Name, command line and executable path of a process.
pub fn process_info(pid: u32) -> Option<ProcessInfo> {
    let st = stat(pid)?;
    let args = cmdline(pid).unwrap_or_default();
    let path = exe(pid);
    // `comm` holds at most 15 bytes; the program's own name is longer.
    let mut name = st.comm.clone();
    if name.len() >= 15
        && let Some(base) = args
            .first()
            .and_then(|a| a.rsplit('/').next())
            .filter(|b| b.starts_with(&name))
    {
        name = base.to_string();
    }
    let command = if args.is_empty() {
        path.clone().unwrap_or_default()
    } else {
        args.join(" ")
    };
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

/// pid → parent pid for every process.
pub(super) fn parents() -> HashMap<u32, u32> {
    all_pids()
        .into_iter()
        .filter_map(|p| Some((p, stat(p)?.ppid)))
        .collect()
}

/// Direct children of `pid`, from a parent map.
pub(super) fn children_in(map: &HashMap<u32, u32>, pid: u32) -> Vec<u32> {
    let mut v: Vec<u32> = map
        .iter()
        .filter(|(c, pp)| **pp == pid && **c != pid && **c != 0)
        .map(|(c, _)| *c)
        .collect();
    v.sort_unstable();
    v
}

/// All descendants of `pid` (children, grandchildren, ...).
pub fn descendants(pid: u32) -> Vec<u32> {
    let map = parents();
    let mut out = Vec::new();
    let mut frontier = vec![pid];
    // Bounded: a process tree deeper than this is not worth walking.
    for _ in 0..8 {
        let mut next = Vec::new();
        for p in frontier {
            for c in children_in(&map, p) {
                if c != pid && !out.contains(&c) {
                    out.push(c);
                    next.push(c);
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

/// The `/proc/<pid>/fd` links of a process: (fd, target). `Err` when the
/// folder cannot be read (another user's process, or gone).
pub(super) fn fds(pid: u32) -> std::io::Result<Vec<(i32, FdTarget)>> {
    let dir = std::fs::read_dir(format!("/proc/{pid}/fd"))?;
    let mut out = Vec::new();
    for e in dir.flatten() {
        let Some(fd) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else {
            continue;
        };
        if let Ok(t) = std::fs::read_link(e.path()) {
            out.push((fd, procfs::fd_target(&t.to_string_lossy())));
        }
    }
    Ok(out)
}

fn socket_inodes(pid: u32) -> HashSet<u64> {
    fds(pid)
        .map(|v| {
            v.into_iter()
                .filter_map(|(_, t)| match t {
                    FdTarget::Socket(n) => Some(n),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The socket tables as process `pid` sees them (its network namespace),
/// or this process's when `None`.
fn net_tables(pid: Option<u32>, udp: bool) -> Vec<NetEntry> {
    let base = match pid {
        Some(p) => format!("/proc/{p}/net"),
        None => "/proc/net".to_string(),
    };
    let mut files = vec![("tcp", Protocol::Tcp, false), ("tcp6", Protocol::Tcp, true)];
    if udp {
        files.push(("udp", Protocol::Udp, false));
        files.push(("udp6", Protocol::Udp, true));
    }
    let mut out = Vec::new();
    for (name, proto, v6) in files {
        if let Some(text) = read(&format!("{base}/{name}")) {
            out.extend(procfs::parse_net(&text, proto, v6));
        }
    }
    out
}

/// The pids holding each of these socket inodes, by walking every
/// readable process's descriptors.
fn owners_of(inodes: &HashSet<u64>) -> HashMap<u64, Vec<u32>> {
    let mut out: HashMap<u64, Vec<u32>> = HashMap::new();
    if inodes.is_empty() {
        return out;
    }
    for pid in all_pids() {
        for n in socket_inodes(pid) {
            if inodes.contains(&n) {
                out.entry(n).or_default().push(pid);
            }
        }
    }
    out
}

/// Listening TCP sockets of every process we can inspect.
pub fn listen_sockets() -> Result<Vec<ListenSocket>, String> {
    let tables = net_tables(None, false);
    if tables.is_empty() && std::fs::metadata("/proc/net/tcp").is_err() {
        return Err("/proc/net/tcp is not readable".into());
    }
    let listening: Vec<&NetEntry> = tables
        .iter()
        .filter(|e| e.state == procfs::TCP_LISTEN && e.inode != 0)
        .collect();
    let owners = owners_of(&listening.iter().map(|e| e.inode).collect());
    let mut out = Vec::new();
    for e in listening {
        for pid in owners.get(&e.inode).into_iter().flatten() {
            out.push(ListenSocket {
                pid: *pid,
                addr: e.local.ip(),
                port: e.local.port(),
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
    if out.stdout.is_empty() && !out.status.success() {
        return Err(format!("exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The process that owns the TCP socket from `local` to `remote` (see
/// the macOS version). Walks every visible process's descriptors, so call
/// it once per connection, not per packet.
pub fn tcp_socket_owner(local: SocketAddr, remote: SocketAddr) -> Option<u32> {
    let entry = net_tables(None, false)
        .into_iter()
        .find(|e| e.local == unmap_addr(local) && e.remote == unmap_addr(remote) && e.inode != 0)?;
    let owners = owners_of(&HashSet::from([entry.inode]));
    owners.get(&entry.inode)?.first().copied()
}

fn unmap_addr(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(unmap(a.ip()), a.port())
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

/// Regular files the processes have open.
pub fn open_files(pids: &[u32]) -> Result<Vec<OpenFile>, String> {
    let mut out = Vec::new();
    let mut last_err = None;
    for &pid in pids {
        let list = match fds(pid) {
            Ok(l) => l,
            Err(e) => {
                last_err = Some(format!("cannot inspect pid {pid}: {e}"));
                continue;
            }
        };
        for (fd, t) in list {
            let FdTarget::Path(path) = t else { continue };
            // Follows the descriptor itself, so a renamed file still
            // reads as what it is.
            if !std::fs::metadata(format!("/proc/{pid}/fd/{fd}")).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let writable = read(&format!("/proc/{pid}/fdinfo/{fd}"))
                .and_then(|t| procfs::fdinfo_writable(&t))
                .unwrap_or(false);
            out.push(OpenFile {
                pid,
                path,
                writable,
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

/// Linux has no `nettop`: always an error, and the poll never asks
/// ([`super::HAS_NETTOP`] is false).
pub fn nettop_sockets(_pids: &[u32]) -> Result<Sockets, String> {
    Err(format!(
        "per-socket byte counts (nettop) are {NOT_ON_LINUX}"
    ))
}

/// Sockets of these processes from `/proc`: each process's socket inodes
/// matched against the tables of its own network namespace.
fn proc_sockets(pids: &[u32], udp: bool) -> Result<Sockets, String> {
    let mut out = Vec::new();
    let mut tables: HashMap<Option<u64>, Vec<NetEntry>> = HashMap::new();
    let mut readable = false;
    for &pid in pids {
        let Ok(list) = fds(pid) else { continue };
        readable = true;
        let inodes: HashSet<u64> = list
            .into_iter()
            .filter_map(|(_, t)| match t {
                FdTarget::Socket(n) => Some(n),
                _ => None,
            })
            .collect();
        if inodes.is_empty() {
            continue;
        }
        // Processes in one namespace share its tables: read them once.
        let ns = std::fs::metadata(format!("/proc/{pid}/ns/net"))
            .ok()
            .map(|m| std::os::unix::fs::MetadataExt::ino(&m));
        let table = tables
            .entry(ns)
            .or_insert_with(|| net_tables(Some(pid), udp));
        for e in table.iter().filter(|e| inodes.contains(&e.inode)) {
            out.push(NettopSocket {
                pid,
                protocol: e.protocol,
                local: e.local,
                remote: e.remote,
                state: e.conn_state(),
                bytes_in: None,
                bytes_out: None,
            });
        }
    }
    if !readable && !pids.is_empty() {
        return Err(format!(
            "the descriptors of pid {} are not readable (another user's process, or gone)",
            pids[0]
        ));
    }
    Ok(out)
}

/// TCP sockets of the processes, without byte counts (`/proc`).
pub fn netstat_sockets(pids: &[u32]) -> Result<Sockets, String> {
    proc_sockets(pids, false)
}

/// TCP and UDP sockets of some processes, read now (for packet capture's
/// on-demand lookup). No byte counts.
pub fn pid_sockets(pids: &[u32]) -> Result<Sockets, String> {
    proc_sockets(pids, true)
}

/// Addresses of this machine's interfaces.
pub fn local_addrs() -> Vec<IpAddr> {
    let mut out = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs allocates a list we walk read-only and free.
    unsafe {
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let sa = (*cur).ifa_addr;
            if !sa.is_null() {
                match i32::from((*sa).sa_family) {
                    libc::AF_INET => {
                        let sin = sa as *const libc::sockaddr_in;
                        out.push(IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(
                            (*sin).sin_addr.s_addr,
                        ))));
                    }
                    libc::AF_INET6 => {
                        let sin6 = sa as *const libc::sockaddr_in6;
                        out.push(IpAddr::V6(std::net::Ipv6Addr::from(
                            (*sin6).sin6_addr.s6_addr,
                        )));
                    }
                    _ => {}
                }
            }
            cur = (*cur).ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out
}

/// The interface the default route uses, from `/proc/net/route`.
pub fn default_interface() -> Option<String> {
    procfs::default_route(&read("/proc/net/route")?)
}

/// Whether this process may open a raw packet socket (root, or the
/// capability).
pub fn self_can_capture() -> bool {
    // SAFETY: plain syscalls; the descriptor is closed at once.
    unsafe {
        let fd = libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_CLOEXEC, 0);
        if fd >= 0 {
            libc::close(fd);
            return true;
        }
    }
    false
}

/// The capture helper's file capabilities, from its extended attribute.
pub(super) fn file_caps(path: &str) -> Option<procfs::FileCaps> {
    let c = std::ffi::CString::new(path).ok()?;
    let name = c"security.capability";
    let mut buf = [0u8; 64];
    // SAFETY: the buffers are valid for the sizes given.
    let n = unsafe {
        libc::getxattr(
            c.as_ptr(),
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if n <= 0 {
        return None;
    }
    procfs::parse_file_caps(&buf[..n as usize])
}

/// Whether this user may run `path` (`access(X_OK)`).
pub(super) fn can_execute(path: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(path) else {
        return false;
    };
    // SAFETY: a valid C string.
    unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
}

/// Whether the capture helper is installed, runnable by this user and
/// carries the raw-socket capability.
pub fn helper_usable() -> bool {
    let h = crate::install::HELPER;
    std::path::Path::new(h).is_file()
        && can_execute(h)
        && file_caps(h).is_some_and(|c| c.grants(procfs::CAP_NET_RAW))
}

/// Can packet capture run? `Readable` names how: this process itself, or
/// the capture helper.
pub fn bpf_probe() -> BpfProbe {
    if self_can_capture() {
        return BpfProbe::Readable("raw socket (this process may capture)".into());
    }
    if helper_usable() {
        return BpfProbe::Readable(crate::install::HELPER.into());
    }
    BpfProbe::Denied
}

/// The current user's login name.
pub fn current_user() -> Option<String> {
    std::env::var("USER")
        .ok()
        .filter(|u| !u.is_empty())
        .or_else(|| super::user_name(super::my_uid()))
}

/// What `earwig install --status` reports on Linux, gathered without
/// privileges.
pub fn install_facts(user: Option<&str>) -> crate::install::InstallFacts {
    use crate::install::{HELPER, HELPER_STAMP, InstallFacts, helper_stamp_current};
    let user = user
        .map(str::to_string)
        .or_else(current_user)
        .unwrap_or_default();
    let installed = std::path::Path::new(HELPER).is_file();
    let capable = installed && file_caps(HELPER).is_some_and(|c| c.grants(procfs::CAP_NET_RAW));
    let runnable = installed && can_execute(HELPER);
    let self_capable = self_can_capture();
    InstallFacts {
        os: "linux".into(),
        helper_installed: installed,
        helper_current: installed && helper_stamp_current(&read(HELPER_STAMP).unwrap_or_default()),
        helper_capable: capable,
        helper_runnable: runnable,
        self_capable,
        bpf_readable: self_capable || (capable && runnable),
        user,
        ..Default::default()
    }
}

fn unmap(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

// ---- Profiling tools: macOS only ----------------------------------------

fn no_tool(name: &str) -> String {
    format!("{name} is a macOS tool; native profiling is {NOT_ON_LINUX}")
}

pub fn sample_report(
    _pid: u32,
    _secs: u32,
    _interval_ms: u32,
    _guard: &ToolGuard,
) -> Result<String, String> {
    Err(no_tool("sample"))
}

pub fn vmmap_summary(_pid: u32, _guard: &ToolGuard) -> Result<String, String> {
    Err(no_tool("vmmap"))
}

pub fn heap_report(_pid: u32, _guard: &ToolGuard) -> Result<String, String> {
    Err(no_tool("heap"))
}

pub fn leaks_report(_pid: u32, _guard: &ToolGuard) -> Result<String, String> {
    Err(no_tool("leaks"))
}

pub fn malloc_history_tree(_pid: u32, _guard: &ToolGuard) -> Result<String, String> {
    Err(no_tool("malloc_history"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn the_client_of_a_loopback_connection_is_found_from_the_server_side() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = l.local_addr().unwrap();
        // A child of ours holds the client end: a python, else nc.
        let spawn = |prog: &str, args: &[&str]| {
            Command::new(prog)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        };
        let port = server.port().to_string();
        let script = format!(
            "import socket,sys; s=socket.create_connection(('127.0.0.1',{port})); sys.stdin.read()"
        );
        let Some(mut child) =
            spawn("python3", &["-c", &script]).or_else(|| spawn("nc", &["127.0.0.1", &port]))
        else {
            return; // nothing to connect with
        };
        let (_sock, peer) = l.accept().unwrap();
        let owner = tcp_socket_owner(peer, server);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(owner, Some(child.id()));
        assert_ne!(owner, Some(std::process::id()));
    }

    #[test]
    fn own_process_is_described() {
        let me = std::process::id();
        let info = process_info(me).unwrap();
        assert_eq!(info.pid, me);
        assert!(!info.name.is_empty());
        assert!(!info.command.is_empty());
        assert!(info.path.is_some());
        assert!(is_alive(me));
        assert!(process_info(u32::MAX - 1).is_none());
    }

    #[test]
    fn finds_own_open_file_listener_and_sockets() {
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
        assert!(
            socks.iter().any(|s| s.pid == me && s.port == port),
            "{socks:?}"
        );
        let c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mine = netstat_sockets(&[me]).unwrap();
        assert!(mine.iter().any(|s| s.local == c.local_addr().unwrap()
            && s.state == crate::model::ConnState::Established));
        let u = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let all = pid_sockets(&[me]).unwrap();
        assert!(
            all.iter()
                .any(|s| s.protocol == Protocol::Udp && s.local == u.local_addr().unwrap())
        );
        drop(f);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn children_are_found_and_unreadable_pids_degrade() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let me = std::process::id();
        let mut found = false;
        for _ in 0..50 {
            if descendants(me).contains(&child.id()) {
                found = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        assert!(found);
        // pid 1 is usually another user's: no panic, an error or nothing.
        let _ = open_files(&[1]);
        let _ = netstat_sockets(&[1]);
        assert!(netstat_sockets(&[u32::MAX - 1]).is_err());
        assert!(
            sample_report(me, 1, 1, &ToolGuard::new())
                .unwrap_err()
                .contains("not available on Linux")
        );
        let _ = default_interface();
        assert!(!local_addrs().is_empty());
    }
}
