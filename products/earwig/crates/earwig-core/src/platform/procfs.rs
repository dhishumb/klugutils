//! Readers of Linux's `/proc` text, as pure functions over the text (or
//! bytes) so they are tested on every platform. The Linux platform layer
//! (`platform/linux.rs`, `proc_linux.rs`) reads the files and calls these.
//!
//! Every reader returns `None` or skips a line it cannot read; none
//! panics on malformed input.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::model::{ConnState, Protocol};

/// One row of `/proc/net/{tcp,tcp6,udp,udp6}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetEntry {
    pub protocol: Protocol,
    pub local: SocketAddr,
    pub remote: SocketAddr,
    /// The kernel's state number (`0A` is LISTEN for TCP).
    pub state: u8,
    /// The socket's inode, which `/proc/<pid>/fd` links name
    /// (`socket:[inode]`). 0 for a socket no process holds (TIME_WAIT).
    pub inode: u64,
}

/// TCP's LISTEN state number in `/proc/net/tcp`.
pub const TCP_LISTEN: u8 = 0x0A;

impl NetEntry {
    /// The connection state earwig shows: TCP's from the kernel's
    /// number; a UDP socket is `Open`.
    pub fn conn_state(&self) -> ConnState {
        if self.protocol == Protocol::Udp {
            return ConnState::Open;
        }
        match self.state {
            0x01 => ConnState::Established,
            0x02 => ConnState::SynSent,
            0x03 => ConnState::SynReceived,
            0x04 => ConnState::FinWait1,
            0x05 => ConnState::FinWait2,
            0x06 => ConnState::TimeWait,
            0x07 => ConnState::Closed,
            0x08 => ConnState::CloseWait,
            0x09 => ConnState::LastAck,
            TCP_LISTEN => ConnState::Listen,
            0x0B => ConnState::Closing,
            _ => ConnState::Unknown,
        }
    }
}

/// An address as `/proc/net/tcp` prints it: the 32-bit words of the
/// address in network order, each printed as a host-order hex number
/// (`0100007F` is 127.0.0.1 on a little-endian machine).
fn hex_addr(s: &str, v6: bool) -> Option<IpAddr> {
    let word = |i: usize| -> Option<[u8; 4]> {
        let w = u32::from_str_radix(s.get(i * 8..i * 8 + 8)?, 16).ok()?;
        Some(w.to_ne_bytes())
    };
    if v6 {
        if s.len() != 32 {
            return None;
        }
        let mut b = [0u8; 16];
        for i in 0..4 {
            b[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
        }
        let a = Ipv6Addr::from(b);
        Some(a.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(a)))
    } else {
        if s.len() != 8 {
            return None;
        }
        Some(IpAddr::V4(Ipv4Addr::from(word(0)?)))
    }
}

fn hex_endpoint(s: &str, v6: bool) -> Option<SocketAddr> {
    let (a, p) = s.split_once(':')?;
    Some(SocketAddr::new(
        hex_addr(a, v6)?,
        u16::from_str_radix(p, 16).ok()?,
    ))
}

/// Parse one of `/proc/net/{tcp,tcp6,udp,udp6}` (`v6` for the `6` ones).
pub fn parse_net(text: &str, protocol: Protocol, v6: bool) -> Vec<NetEntry> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            // sl local rem st tx:rx tr:when retrnsmt uid timeout inode
            if f.len() < 10 {
                return None;
            }
            Some(NetEntry {
                protocol,
                local: hex_endpoint(f[1], v6)?,
                remote: hex_endpoint(f[2], v6)?,
                state: u8::from_str_radix(f[3], 16).ok()?,
                inode: f[9].parse().ok()?,
            })
        })
        .collect()
}

/// What a `/proc/<pid>/fd/<n>` link points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FdTarget {
    /// `socket:[inode]`.
    Socket(u64),
    /// `pipe:[inode]`.
    Pipe(u64),
    /// An absolute path (a file, a device, a directory).
    Path(String),
    /// A file that was deleted while open (`/tmp/x (deleted)`).
    Deleted(String),
    /// Anything else (`anon_inode:[eventfd]`, ...).
    Other(String),
}

/// Read an fd link's target.
pub fn fd_target(link: &str) -> FdTarget {
    let inode = |rest: &str| {
        rest.strip_prefix('[')
            .and_then(|r| r.strip_suffix(']'))
            .and_then(|n| n.parse::<u64>().ok())
    };
    if let Some(n) = link.strip_prefix("socket:").and_then(inode) {
        return FdTarget::Socket(n);
    }
    if let Some(n) = link.strip_prefix("pipe:").and_then(inode) {
        return FdTarget::Pipe(n);
    }
    if link.starts_with('/') {
        return match link.strip_suffix(" (deleted)") {
            Some(p) => FdTarget::Deleted(p.to_string()),
            None => FdTarget::Path(link.to_string()),
        };
    }
    FdTarget::Other(link.to_string())
}

/// Whether a descriptor is open for writing, from `/proc/<pid>/fdinfo/<n>`
/// (its `flags:` line is octal; the low two bits are the access mode).
pub fn fdinfo_writable(text: &str) -> Option<bool> {
    let flags = text
        .lines()
        .find_map(|l| l.strip_prefix("flags:"))
        .and_then(|v| u32::from_str_radix(v.trim(), 8).ok())?;
    Some(matches!(flags & 0o3, 1 | 2))
}

/// The fields of `/proc/<pid>/stat` earwig uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stat {
    /// `comm`: the name, at most 15 bytes.
    pub comm: String,
    /// `R`, `S`, `D`, `T`, `t`, `Z`, `I`, `X`.
    pub state: char,
    pub ppid: u32,
    pub pgrp: u32,
    pub tty_nr: u32,
    /// Clock ticks.
    pub utime: u64,
    pub stime: u64,
    pub num_threads: u32,
    /// Clock ticks after boot.
    pub starttime: u64,
    /// Pages.
    pub rss: u64,
}

/// Parse `/proc/<pid>/stat`. The name is in parentheses and may itself
/// hold spaces and parentheses, so the fields are counted after the last
/// `)`.
pub fn parse_stat(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let comm = text[open + 1..close].to_string();
    // Fields from 3 (state) on.
    let f: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let n =
        |i: usize| -> Option<u64> { f.get(i - 3)?.parse::<i64>().ok().map(|v| v.max(0) as u64) };
    Some(Stat {
        comm,
        state: f.first()?.chars().next()?,
        ppid: n(4)? as u32,
        pgrp: n(5)? as u32,
        tty_nr: n(7)? as u32,
        utime: n(14)?,
        stime: n(15)?,
        num_threads: n(20)? as u32,
        starttime: n(22)?,
        rss: n(24)?,
    })
}

/// A process state letter in the words earwig uses elsewhere.
pub fn state_name(c: char) -> &'static str {
    match c {
        'R' => "running",
        'S' | 'D' => "sleeping",
        'T' | 't' => "stopped",
        'Z' => "zombie",
        'I' => "idle",
        _ => "unknown",
    }
}

/// The real uid from `/proc/<pid>/status` (`Uid:\treal\teffective...`).
pub fn status_uid(text: &str) -> Option<u32> {
    text.lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
}

/// The boot time (seconds since the epoch) from `/proc/stat`'s `btime`.
pub fn boot_time(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("btime "))
        .and_then(|v| v.trim().parse().ok())
}

/// NUL-separated strings (`/proc/<pid>/cmdline`, `environ`).
pub fn nul_list(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

/// `/proc/<pid>/environ`: `NAME=value` pairs, split at the first `=`.
pub fn environ(bytes: &[u8]) -> Vec<(String, String)> {
    nul_list(bytes)
        .into_iter()
        .filter_map(|e| {
            let (k, v) = e.split_once('=')?;
            (!k.is_empty()).then(|| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// The interface of the default IPv4 route in `/proc/net/route` (the
/// lowest metric when there are several).
pub fn default_route(text: &str) -> Option<String> {
    const RTF_UP: u32 = 0x1;
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            // Iface Destination Gateway Flags RefCnt Use Metric Mask ...
            if f.len() < 8 || f[1] != "00000000" || f[7] != "00000000" {
                return None;
            }
            let flags = u32::from_str_radix(f[3], 16).ok()?;
            if flags & RTF_UP == 0 {
                return None;
            }
            let metric: u32 = f[6].parse().ok()?;
            Some((metric, f[0].to_string()))
        })
        .min()
        .map(|(_, iface)| iface)
}

/// The capability bit for raw sockets (`CAP_NET_RAW`).
pub const CAP_NET_RAW: u32 = 13;

/// File capabilities, from a `security.capability` extended attribute
/// (`struct vfs_cap_data`, revision 2 or 3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileCaps {
    pub permitted: u64,
    /// The effective flag: permitted capabilities are on at exec.
    pub effective: bool,
}

impl FileCaps {
    /// Whether the file grants capability `cap`, effective at exec.
    pub fn grants(&self, cap: u32) -> bool {
        self.effective && cap < 64 && self.permitted & (1u64 << cap) != 0
    }
}

/// Parse a `security.capability` value.
pub fn parse_file_caps(b: &[u8]) -> Option<FileCaps> {
    let u =
        |i: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
    let magic = u(0)?;
    let revision = magic & 0xFF00_0000;
    let lo = u64::from(u(4)?);
    let hi = match revision {
        // VFS_CAP_REVISION_1: one 32-bit set.
        0x0100_0000 => 0,
        // REVISION_2 and 3: two.
        0x0200_0000 | 0x0300_0000 => u64::from(u(12)?),
        _ => return None,
    };
    Some(FileCaps {
        permitted: lo | (hi << 32),
        effective: magic & 0x1 != 0,
    })
}

/// Whether the effective capability set in `/proc/self/status`
/// (`CapEff:` in hex) holds `cap`.
pub fn status_has_cap(text: &str, cap: u32) -> bool {
    text.lines()
        .find_map(|l| l.strip_prefix("CapEff:"))
        .and_then(|v| u64::from_str_radix(v.trim(), 16).ok())
        .is_some_and(|set| cap < 64 && set & (1u64 << cap) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real lines from a Linux machine (inodes and queues trimmed).
    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 31337 1 0000000000000000 100 0 0 10 0
   1: 0F02000A:B4C2 8EFAD9AC:01BB 01 00000000:00000000 02:000A2E7B 00000000  1000        0 42424 2 0000000000000000 20 4 30 10 -1
   2: 0100007F:0016 0100007F:9C40 06 00000000:00000000 03:00001773 00000000     0        0 0 3 0000000000000000
";
    const TCP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:0050 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555 1 0000000000000000 100 0 0 10 0
   1: 0000000000000000FFFF00000100007F:1F90 0000000000000000FFFF00000100007F:A000 01 00000000:00000000 00:00000000 00000000  1000        0 556 1 0000000000000000 100 0 0 10 0
";

    #[test]
    fn tcp_tables_read_addresses_states_and_inodes() {
        // The fixtures are little-endian text, as every Linux PC prints.
        if cfg!(target_endian = "big") {
            return;
        }
        let v4 = parse_net(TCP, Protocol::Tcp, false);
        assert_eq!(v4.len(), 3);
        assert_eq!(v4[0].local, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(v4[0].conn_state(), ConnState::Listen);
        assert_eq!(v4[0].inode, 31337);
        assert_eq!(v4[1].local, "10.0.2.15:46274".parse().unwrap());
        assert_eq!(v4[1].remote, "172.217.250.142:443".parse().unwrap());
        assert_eq!(v4[1].conn_state(), ConnState::Established);
        assert_eq!(v4[2].conn_state(), ConnState::TimeWait);
        assert_eq!(v4[2].inode, 0);
        let v6 = parse_net(TCP6, Protocol::Tcp, true);
        assert_eq!(v6[0].local, "[::1]:80".parse().unwrap());
        // A v4-mapped address reads as v4.
        assert_eq!(v6[1].local, "127.0.0.1:8080".parse().unwrap());
        let udp = parse_net(TCP, Protocol::Udp, false);
        assert_eq!(udp[0].conn_state(), ConnState::Open);
        // Garbage is skipped, not a panic.
        assert!(parse_net("header\n0: zz:zz 1 2\n\n", Protocol::Tcp, false).is_empty());
        assert!(
            parse_net(
                "h\n 0: 0100007F:1F90 00000000:0000 0A a b c d e\n",
                Protocol::Tcp,
                false
            )
            .is_empty()
        );
    }

    #[test]
    fn fd_links_and_access_modes() {
        assert_eq!(fd_target("socket:[123]"), FdTarget::Socket(123));
        assert_eq!(fd_target("pipe:[77]"), FdTarget::Pipe(77));
        assert_eq!(fd_target("/dev/pts/3"), FdTarget::Path("/dev/pts/3".into()));
        assert_eq!(
            fd_target("/tmp/a b.log (deleted)"),
            FdTarget::Deleted("/tmp/a b.log".into())
        );
        assert_eq!(
            fd_target("anon_inode:[eventfd]"),
            FdTarget::Other("anon_inode:[eventfd]".into())
        );
        assert_eq!(
            fd_target("socket:[x]"),
            FdTarget::Other("socket:[x]".into())
        );
        let info = |f: &str| format!("pos:\t0\nflags:\t{f}\nmnt_id:\t29\nino:\t1\n");
        assert_eq!(fdinfo_writable(&info("0100002")), Some(true)); // O_RDWR|O_LARGEFILE
        assert_eq!(fdinfo_writable(&info("02102001")), Some(true)); // O_WRONLY|O_APPEND
        assert_eq!(fdinfo_writable(&info("0100000")), Some(false)); // O_RDONLY
        assert_eq!(fdinfo_writable("pos: 0\n"), None);
    }

    #[test]
    fn stat_with_a_hostile_name() {
        let line = "4242 (my (odd) prog) S 1 4242 4242 34816 4242 4194560 100 0 0 0 250 50 0 0 20 0 3 0 123456 1000000 2048 18446744073709551615 1 1 0 0 0 0 0 4096 0 0 0 0 17 2 0 0 0 0 0";
        let s = parse_stat(line).unwrap();
        assert_eq!(s.comm, "my (odd) prog");
        assert_eq!(s.state, 'S');
        assert_eq!((s.ppid, s.pgrp, s.tty_nr), (1, 4242, 34816));
        assert_eq!((s.utime, s.stime), (250, 50));
        assert_eq!(s.num_threads, 3);
        assert_eq!(s.starttime, 123456);
        assert_eq!(s.rss, 2048);
        assert_eq!(state_name(s.state), "sleeping");
        assert_eq!(state_name('Z'), "zombie");
        assert!(parse_stat("4242 (x) S 1").is_none());
        assert!(parse_stat("garbage").is_none());
        assert!(parse_stat(")(").is_none());
    }

    #[test]
    fn status_stat_and_lists() {
        assert_eq!(
            status_uid("Name:\tx\nUid:\t1000\t1000\t1000\t1000\n"),
            Some(1000)
        );
        assert_eq!(status_uid("Name:\tx\n"), None);
        assert_eq!(
            boot_time("cpu 1 2\nbtime 1765000000\nprocesses 9\n"),
            Some(1_765_000_000)
        );
        assert_eq!(
            nul_list(b"python3\0-m\0http.server\0"),
            ["python3", "-m", "http.server"]
        );
        assert!(nul_list(b"").is_empty());
        assert_eq!(
            environ(b"PATH=/usr/bin\0A=b=c\0junk\0=x\0"),
            [
                ("PATH".to_string(), "/usr/bin".to_string()),
                ("A".into(), "b=c".into())
            ]
        );
        let caps = "Name:\tx\nCapInh:\t0000000000000000\nCapEff:\t0000000000002000\n";
        assert!(status_has_cap(caps, CAP_NET_RAW));
        assert!(!status_has_cap("CapEff:\t0000000000000000\n", CAP_NET_RAW));
        assert!(!status_has_cap("", CAP_NET_RAW));
    }

    #[test]
    fn the_default_route_is_the_lowest_metric_up_one() {
        let route =
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
wlan0\t00000000\t0102A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0
eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0
eth1\t00000000\t0101A8C0\t0002\t0\t0\t1\t00000000\t0\t0\t0
eth0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0
";
        assert_eq!(default_route(route).as_deref(), Some("eth0"));
        assert_eq!(default_route("Iface\tDestination\n"), None);
    }

    #[test]
    fn file_capabilities_from_the_xattr() {
        // `setcap cap_net_raw+ep` (revision 2): magic 0x02000001, permitted
        // bit 13, inheritable 0, high words 0.
        let mut v2 = Vec::new();
        for w in [0x0200_0001u32, 1 << 13, 0, 0, 0] {
            v2.extend_from_slice(&w.to_le_bytes());
        }
        let c = parse_file_caps(&v2).unwrap();
        assert!(c.grants(CAP_NET_RAW));
        // Revision 3 adds a root uid.
        let mut v3 = v2.clone();
        v3[3] = 0x03;
        v3.extend_from_slice(&0u32.to_le_bytes());
        assert!(parse_file_caps(&v3).unwrap().grants(CAP_NET_RAW));
        // `+p` only: not effective at exec.
        let mut p = v2.clone();
        p[0] = 0;
        assert!(!parse_file_caps(&p).unwrap().grants(CAP_NET_RAW));
        // Another capability only.
        let mut other = v2.clone();
        other[4..8].copy_from_slice(&(1u32 << 12).to_le_bytes());
        assert!(!parse_file_caps(&other).unwrap().grants(CAP_NET_RAW));
        assert!(parse_file_caps(&[1, 2]).is_none());
        assert!(parse_file_caps(&[0; 20]).is_none());
    }
}
