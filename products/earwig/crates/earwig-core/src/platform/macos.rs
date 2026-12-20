//! macOS: libproc for processes and open files, netstat2 for listening
//! sockets, `nettop` for per-socket byte counts, `lsof` as the fallback.
//! None of it needs root for the user's own processes.

use std::net::{IpAddr, SocketAddr};
use std::process::{Command, Stdio};
use std::time::Duration;

use libproc::bsd_info::BSDInfo;
use libproc::file_info::{ListFDs, PIDFDInfo, PIDFDInfoFlavor, ProcFDType, pidfdinfo};
use libproc::net_info::{ProcFileInfo, SocketFDInfo, SocketInfoKind, VInfoStat};
use libproc::proc_pid::{listpidinfo, pidinfo, pidpath};
use libproc::processes::{ProcFilter, pids_by_type};
use netstat2::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, get_sockets_info};

use super::{
    BpfProbe, HEAP, LEAKS, LSOF, ListenSocket, MALLOC_HISTORY, NETTOP, OpenFile, SAMPLE, Sockets,
    ToolGuard, ToolOutput, VMMAP, run_tool,
};
use crate::model::{ConnState, ProcessInfo, Protocol};
use crate::parse::{self, NettopSocket};

pub(super) fn bsd_info(pid: u32) -> Option<BSDInfo> {
    pidinfo::<BSDInfo>(pid as i32, 0).ok()
}

pub(super) fn c_name(raw: &[std::os::raw::c_char]) -> String {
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

/// The process that owns the TCP socket from `local` to `remote`, e.g.
/// the program on the other end of a loopback connection a local server
/// accepted (server side: `local` is the peer address, `remote` the
/// server's). Walks every visible process's sockets (libproc via
/// netstat2), so call it once per connection, not per packet. `None`
/// when no visible process has it (gone already, or another user's).
pub fn tcp_socket_owner(local: SocketAddr, remote: SocketAddr) -> Option<u32> {
    let infos = get_sockets_info(
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
        ProtocolFlags::TCP,
    )
    .ok()?;
    infos.into_iter().find_map(|si| {
        let ProtocolSocketInfo::Tcp(tcp) = &si.protocol_socket_info else {
            return None;
        };
        let matches = tcp.local_port == local.port()
            && tcp.remote_port == remote.port()
            && unmap(tcp.local_addr) == unmap(local.ip())
            && unmap(tcp.remote_addr) == unmap(remote.ip());
        if matches {
            si.associated_pids.first().copied()
        } else {
            None
        }
    })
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
pub(super) struct VnodeInfo {
    pub(super) vi_stat: VInfoStat,
    vi_type: libc::c_int,
    vi_pad: libc::c_int,
    vi_fsid: [i32; 2],
}

#[repr(C)]
pub(super) struct VnodeInfoPath {
    pub(super) vip_vi: VnodeInfo,
    pub(super) vip_path: [std::os::raw::c_char; libc::PATH_MAX as usize],
}

/// `struct vnode_fdinfowithpath` (PROC_PIDFDVNODEPATHINFO), which
/// libproc-rs does not wrap.
#[repr(C)]
pub(super) struct VnodeFdInfoWithPath {
    pub(super) pfi: ProcFileInfo,
    pub(super) pvip: VnodeInfoPath,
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

/// The TCP and UDP sockets of some processes, read directly with libproc
/// (fast: only these processes' descriptors are walked). Used when
/// packet capture sees a new connection and needs its owner now, not at
/// the next poll. No byte counts.
pub fn pid_sockets(pids: &[u32]) -> Result<Sockets, String> {
    let mut out = Vec::new();
    for &pid in pids {
        let Some(info) = bsd_info(pid) else { continue };
        let Ok(fds) = listpidinfo::<ListFDs>(pid as i32, info.pbi_nfiles as usize) else {
            continue;
        };
        for fd in fds {
            if !matches!(ProcFDType::from(fd.proc_fdtype), ProcFDType::Socket) {
                continue;
            }
            let Ok(si) = pidfdinfo::<SocketFDInfo>(pid as i32, fd.proc_fd) else {
                continue;
            };
            if let Some(s) = socket_of(pid, &si) {
                out.push(s);
            }
        }
    }
    Ok(out)
}

fn port_of(raw: libc::c_int) -> u16 {
    // The kernel stores the port in network order in the low 16 bits.
    let b = raw.to_le_bytes();
    u16::from_be_bytes([b[0], b[1]])
}

fn socket_of(pid: u32, si: &SocketFDInfo) -> Option<NettopSocket> {
    let psi = &si.psi;
    let v6 = match psi.soi_family {
        libc::AF_INET => false,
        libc::AF_INET6 => true,
        _ => return None,
    };
    let (ini, protocol, state) = match SocketInfoKind::from(psi.soi_kind) {
        SocketInfoKind::Tcp => {
            // SAFETY: soi_kind says the union holds TCP info.
            let tcp = unsafe { psi.soi_proto.pri_tcp };
            let state = match tcp.tcpsi_state {
                1 => ConnState::Listen,
                2 => ConnState::SynSent,
                3 => ConnState::SynReceived,
                4 => ConnState::Established,
                5 => ConnState::CloseWait,
                6 => ConnState::FinWait1,
                7 => ConnState::Closing,
                8 => ConnState::LastAck,
                9 => ConnState::FinWait2,
                10 => ConnState::TimeWait,
                0 => ConnState::Closed,
                _ => ConnState::Unknown,
            };
            (tcp.tcpsi_ini, Protocol::Tcp, state)
        }
        SocketInfoKind::In if psi.soi_protocol == libc::IPPROTO_UDP => {
            // SAFETY: soi_kind says the union holds IP socket info.
            let ini = unsafe { psi.soi_proto.pri_in };
            (ini, Protocol::Udp, ConnState::Open)
        }
        _ => return None,
    };
    let addr = |a: &libproc::net_info::InSIAddr| -> IpAddr {
        if v6 {
            // SAFETY: the family is AF_INET6, so the v6 member is valid.
            let o = unsafe { a.ina_6.s6_addr };
            unmap(IpAddr::V6(std::net::Ipv6Addr::from(o)))
        } else {
            // SAFETY: the family is AF_INET, so the v4 member is valid.
            let s = unsafe { a.ina_46.i46a_addr4.s_addr };
            IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(s)))
        }
    };
    Some(NettopSocket {
        pid,
        protocol,
        local: SocketAddr::new(addr(&ini.insi_laddr), port_of(ini.insi_lport)),
        remote: SocketAddr::new(addr(&ini.insi_faddr), port_of(ini.insi_fport)),
        state,
        bytes_in: None,
        bytes_out: None,
    })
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

/// The interface the default route uses (`en0`), from `route -n get
/// default`.
pub fn default_interface() -> Option<String> {
    let out = run(Command::new("/sbin/route").args(["-n", "get", "default"])).ok()?;
    out.lines().find_map(|l| {
        l.trim()
            .strip_prefix("interface:")
            .map(|i| i.trim().to_string())
            .filter(|i| !i.is_empty())
    })
}

/// Can this user open a BPF device for capture?
pub fn bpf_probe() -> BpfProbe {
    let mut any = false;
    let mut busy = false;
    for i in 0..256 {
        let path = format!("/dev/bpf{i}");
        match std::fs::File::open(&path) {
            Ok(_) => return BpfProbe::Readable(path),
            Err(e) => match e.raw_os_error() {
                Some(libc::ENOENT) => break,
                Some(libc::EBUSY) => {
                    any = true;
                    busy = true;
                }
                _ => any = true,
            },
        }
    }
    match (any, busy) {
        (false, _) => BpfProbe::NoDevices,
        (true, true) => BpfProbe::Busy,
        (true, false) => BpfProbe::Denied,
    }
}

/// The current user's login name.
pub fn current_user() -> Option<String> {
    std::env::var("USER")
        .ok()
        .filter(|u| !u.is_empty())
        .or_else(|| {
            run(Command::new("/usr/bin/id").arg("-un"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

fn quiet_ok(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// What `earwig install --status` reports, gathered without privileges.
pub fn install_facts(user: Option<&str>) -> crate::install::InstallFacts {
    use crate::install::{BOOT_SCRIPT, GROUP, InstallFacts, LABEL, PLIST, WIRESHARK_PLIST};
    use std::os::unix::fs::MetadataExt;

    let user = user
        .map(str::to_string)
        .or_else(current_user)
        .unwrap_or_default();
    let group_gid = run(Command::new("/usr/bin/dscl").args([
        ".",
        "-read",
        &format!("/Groups/{GROUP}"),
        "PrimaryGroupID",
    ]))
    .ok()
    .and_then(|out| {
        out.split_whitespace()
            .last()
            .and_then(|g| g.parse::<u32>().ok())
    });
    let user_in_group = group_gid.is_some()
        && crate::install::valid_user(&user)
        && quiet_ok(Command::new("/usr/sbin/dseditgroup").args([
            "-o",
            "checkmember",
            "-m",
            &user,
            GROUP,
        ]));
    let process_in_group = group_gid.is_some_and(|gid| {
        // SAFETY: getgroups with a correctly sized buffer.
        let n = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
        if n <= 0 {
            return false;
        }
        let mut groups = vec![0 as libc::gid_t; n as usize];
        let n = unsafe { libc::getgroups(n, groups.as_mut_ptr()) };
        n > 0 && groups[..n as usize].contains(&gid)
    });
    let devices_group_readable = group_gid.is_some_and(|gid| {
        std::fs::metadata("/dev/bpf0").is_ok_and(|m| m.gid() == gid && m.mode() & 0o040 != 0)
    });
    InstallFacts {
        group_gid,
        user_in_group,
        process_in_group,
        boot_script_installed: std::path::Path::new(BOOT_SCRIPT).exists(),
        boot_script_current: crate::install::boot_script_current_at(std::path::Path::new(
            BOOT_SCRIPT,
        )),
        plist_installed: std::path::Path::new(PLIST).exists(),
        daemon_loaded: quiet_ok(
            Command::new("/bin/launchctl").args(["print", &format!("system/{LABEL}")]),
        ),
        wireshark_chmodbpf: std::path::Path::new(WIRESHARK_PLIST).exists(),
        devices_group_readable,
        bpf_readable: crate::install::probe_ok(&bpf_probe()),
        user,
        os: "macos".into(),
        ..Default::default()
    }
}

fn unmap(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

// ---- Profiling tools ----------------------------------------------------
//
// All of these work without root on processes this user owns (and not on
// hardened or system processes). `sample`, `heap`, `vmmap` and `leaks`
// suspend the target briefly while they read its memory.

/// A tool's complaint, else its exit status.
fn tool_error(name: &str, out: &ToolOutput) -> String {
    let msg = out
        .stderr
        .lines()
        .chain(out.stdout.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    // "sample[123]: sample cannot examine process ..." → drop the prefix.
    let msg = match msg.split_once("]: ") {
        Some((head, rest)) if head.starts_with(name) => rest,
        _ => msg,
    };
    match out.code {
        Some(c) if msg.is_empty() => format!("{name} exited with {c}"),
        _ if msg.is_empty() => format!("{name} was killed"),
        _ => msg.to_string(),
    }
}

/// Run `sample` for `secs` seconds every `interval_ms` and return its
/// report (the call graph text).
pub fn sample_report(
    pid: u32,
    secs: u32,
    interval_ms: u32,
    guard: &ToolGuard,
) -> Result<String, String> {
    let path = std::env::temp_dir().join(format!(
        "earwig-sample-{pid}-{}-{}.txt",
        std::process::id(),
        crate::model::now_ms()
    ));
    let secs = secs.max(1);
    let out = run_tool(
        Command::new(SAMPLE)
            .args([
                pid.to_string().as_str(),
                secs.to_string().as_str(),
                interval_ms.max(1).to_string().as_str(),
                "-mayDie",
                "-file",
            ])
            .arg(&path),
        // Symbolication of a large app can take a while after sampling.
        Duration::from_secs(u64::from(secs) + 120),
        guard,
    );
    let text = std::fs::read_to_string(&path);
    let _ = std::fs::remove_file(&path);
    let out = out?;
    match text {
        Ok(t) if !t.trim().is_empty() => Ok(t),
        _ => Err(tool_error("sample", &out)),
    }
}

fn tool_text(
    name: &str,
    cmd: &mut Command,
    ok_codes: &[i32],
    guard: &ToolGuard,
) -> Result<String, String> {
    let out = run_tool(cmd, Duration::from_secs(120), guard)?;
    let ok = out.code.is_some_and(|c| ok_codes.contains(&c));
    if ok && !out.stdout.trim().is_empty() {
        let mut text = out.stdout;
        // Keep the tool's caveats ("not debuggable", "no stack logs") with
        // the report; the parsers turn them into notes.
        if !out.stderr.trim().is_empty() {
            text.push_str("\n[stderr]\n");
            text.push_str(&out.stderr);
        }
        Ok(text)
    } else {
        Err(tool_error(name, &out))
    }
}

/// `vmmap --summary <pid>`.
pub fn vmmap_summary(pid: u32, guard: &ToolGuard) -> Result<String, String> {
    tool_text(
        "vmmap",
        Command::new(VMMAP).args(["--summary", &pid.to_string()]),
        &[0],
        guard,
    )
}

/// `heap <pid>`: live malloc blocks by type and size class.
pub fn heap_report(pid: u32, guard: &ToolGuard) -> Result<String, String> {
    tool_text("heap", Command::new(HEAP).arg(pid.to_string()), &[0], guard)
}

/// `leaks <pid>` (exit code 1 means "leaks found").
pub fn leaks_report(pid: u32, guard: &ToolGuard) -> Result<String, String> {
    tool_text(
        "leaks",
        Command::new(LEAKS).arg(pid.to_string()),
        &[0, 1],
        guard,
    )
}

/// `malloc_history <pid> -callTree`: allocation stacks of live blocks.
/// Fails unless the process runs with MallocStackLogging.
pub fn malloc_history_tree(pid: u32, guard: &ToolGuard) -> Result<String, String> {
    tool_text(
        "malloc_history",
        Command::new(MALLOC_HISTORY).args([&pid.to_string(), "-callTree"]),
        &[0],
        guard,
    )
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
    fn the_client_of_a_loopback_connection_is_found_from_the_server_side() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = l.local_addr().unwrap();
        let child = Command::new("/usr/bin/nc")
            .args(["127.0.0.1", &server.port().to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            return; // no nc: nothing to check against
        };
        let (_sock, peer) = l.accept().unwrap();
        let t = std::time::Instant::now();
        let owner = tcp_socket_owner(peer, server);
        let took = t.elapsed();
        let _ = child.kill();
        let _ = child.wait();
        println!("tcp_socket_owner took {took:?}");
        assert_eq!(owner, Some(child.id()));
        // Not the server's own end.
        assert_ne!(owner, Some(std::process::id()));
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
