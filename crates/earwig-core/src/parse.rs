//! Parsers for the text output of system tools (`lsof -F`, `nettop -L`).
//! Pure functions, tested with captured fixtures; the code that runs the
//! tools lives in [`crate::platform`].

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::model::{ConnState, Protocol};

/// One open file of a process, from `lsof -F`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LsofFile {
    /// `3`, `cwd`, `txt`, ...
    pub fd: String,
    /// `r`, `w`, `u` (read/write), or empty.
    pub access: String,
    /// `REG`, `IPv4`, `IPv6`, `DIR`, ...
    pub file_type: String,
    /// `TCP`, `UDP` for sockets.
    pub protocol: String,
    /// Path, or `addr:port[->addr:port]` for sockets.
    pub name: String,
    /// TCP state (`LISTEN`, `ESTABLISHED`) from the `TST=` field.
    pub tcp_state: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LsofProcess {
    pub pid: u32,
    pub command: String,
    pub files: Vec<LsofFile>,
}

/// Parse `lsof -F` output (any field set that includes `p`; `f` starts
/// each file).
pub fn parse_lsof(out: &str) -> Vec<LsofProcess> {
    let mut procs: Vec<LsofProcess> = Vec::new();
    for line in out.lines() {
        let mut chars = line.chars();
        let Some(tag) = chars.next() else { continue };
        let val = chars.as_str();
        match tag {
            'p' => {
                if let Ok(pid) = val.parse() {
                    procs.push(LsofProcess {
                        pid,
                        ..Default::default()
                    });
                }
            }
            'c' => {
                if let Some(p) = procs.last_mut() {
                    p.command = val.to_string();
                }
            }
            'f' => {
                if let Some(p) = procs.last_mut() {
                    p.files.push(LsofFile {
                        fd: val.to_string(),
                        ..Default::default()
                    });
                }
            }
            _ => {
                let Some(f) = procs.last_mut().and_then(|p| p.files.last_mut()) else {
                    continue;
                };
                match tag {
                    'a' => f.access = val.trim().to_string(),
                    't' => f.file_type = val.to_string(),
                    'P' => f.protocol = val.to_string(),
                    'n' => f.name = val.to_string(),
                    'T' => {
                        if let Some(st) = val.strip_prefix("ST=") {
                            f.tcp_state = Some(st.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    procs
}

/// Parse an lsof socket endpoint: `*:8080`, `127.0.0.1:5000`, `[::1]:3000`.
pub fn parse_lsof_endpoint(s: &str, v6: bool) -> Option<(IpAddr, u16)> {
    let (host, port) = s.rsplit_once(':')?;
    let port = if port == "*" { 0 } else { port.parse().ok()? };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let ip = if host == "*" {
        if v6 {
            IpAddr::V6(Ipv6Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        }
    } else {
        let host = host.split('%').next().unwrap_or(host);
        host.parse().ok()?
    };
    Some((ip, port))
}

/// A TCP listening socket from `lsof -iTCP -sTCP:LISTEN -F pcnPT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LsofListen {
    pub pid: u32,
    pub command: String,
    pub addr: IpAddr,
    pub port: u16,
}

pub fn lsof_listeners(procs: &[LsofProcess]) -> Vec<LsofListen> {
    let mut out = Vec::new();
    for p in procs {
        for f in &p.files {
            let listening = f.tcp_state.as_deref() == Some("LISTEN")
                || (f.tcp_state.is_none() && f.name.contains(':') && !f.name.contains("->"));
            if f.protocol != "TCP" || !listening {
                continue;
            }
            if let Some((addr, port)) = parse_lsof_endpoint(&f.name, f.file_type == "IPv6") {
                out.push(LsofListen {
                    pid: p.pid,
                    command: p.command.clone(),
                    addr,
                    port,
                });
            }
        }
    }
    out
}

/// One socket row of `nettop -L 1 -x -n`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NettopSocket {
    pub pid: u32,
    pub protocol: Protocol,
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub state: ConnState,
    pub bytes_in: Option<u64>,
    pub bytes_out: Option<u64>,
}

/// Parse `addr:port` (v4) or `addr.port` (v6) as nettop prints them, with
/// `*` for any.
fn nettop_endpoint(s: &str, v6: bool) -> Option<SocketAddr> {
    let sep = if v6 { '.' } else { ':' };
    let (host, port) = s.rsplit_once(sep)?;
    let port: u16 = if port == "*" { 0 } else { port.parse().ok()? };
    let ip: IpAddr = if host == "*" {
        if v6 {
            Ipv6Addr::UNSPECIFIED.into()
        } else {
            Ipv4Addr::UNSPECIFIED.into()
        }
    } else {
        let host = host.split('%').next().unwrap_or(host);
        let ip: IpAddr = host.parse().ok()?;
        match ip {
            IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .map(IpAddr::V4)
                .unwrap_or(IpAddr::V6(v6)),
            v4 => v4,
        }
    };
    Some(SocketAddr::new(ip, port))
}

/// Parse `nettop -L 1 -x -n -J state,bytes_in,bytes_out` CSV output.
///
/// Process rows (`name.pid,`) are followed by their socket rows
/// (`tcp4 10.0.0.2:50000<->1.2.3.4:443,Established,1200,800,`). Column
/// positions are taken from the header row.
pub fn parse_nettop(out: &str) -> Vec<NettopSocket> {
    let mut cols: BTreeMap<String, usize> = BTreeMap::new();
    let mut pid: Option<u32> = None;
    let mut sockets = Vec::new();
    for line in out.lines() {
        let fields: Vec<&str> = line.split(',').collect();
        if fields.first() == Some(&"") {
            // header: ",state,bytes_in,bytes_out,"
            cols = fields
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.is_empty())
                .map(|(i, f)| (f.to_string(), i))
                .collect();
            continue;
        }
        let first = fields[0];
        let kind = first.split(' ').next().unwrap_or("");
        let (protocol, v6) = match kind {
            "tcp4" => (Protocol::Tcp, false),
            "tcp6" => (Protocol::Tcp, true),
            "udp4" => (Protocol::Udp, false),
            "udp6" => (Protocol::Udp, true),
            _ => {
                // process row: "Google Chrome H.1205"
                pid = first.rsplit_once('.').and_then(|(_, p)| p.parse().ok());
                continue;
            }
        };
        let Some(pid) = pid else { continue };
        let Some((_, addrs)) = first.split_once(' ') else {
            continue;
        };
        let Some((l, r)) = addrs.split_once("<->") else {
            continue;
        };
        let (Some(local), Some(remote)) = (nettop_endpoint(l, v6), nettop_endpoint(r, v6)) else {
            continue;
        };
        let get = |name: &str| cols.get(name).and_then(|&i| fields.get(i)).copied();
        let num = |name: &str| get(name).and_then(|v| v.trim().parse::<u64>().ok());
        let state = match (protocol, get("state").unwrap_or("")) {
            (Protocol::Udp, _) => ConnState::Open,
            (_, s) => ConnState::parse(s),
        };
        sockets.push(NettopSocket {
            pid,
            protocol,
            local,
            remote,
            state,
            bytes_in: num("bytes_in"),
            bytes_out: num("bytes_out"),
        });
    }
    sockets
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSOF_LISTEN: &str = include_str!("../tests/fixtures/lsof_listen.txt");
    const LSOF_FILES: &str = include_str!("../tests/fixtures/lsof_files.txt");
    const NETTOP: &str = include_str!("../tests/fixtures/nettop.csv");

    #[test]
    fn lsof_listen_fixture() {
        let procs = parse_lsof(LSOF_LISTEN);
        assert_eq!(procs.len(), 3);
        assert_eq!(procs[0].command, "python3.12");
        let l = lsof_listeners(&procs);
        let got: Vec<(u32, &str, String, u16)> = l
            .iter()
            .map(|x| (x.pid, x.command.as_str(), x.addr.to_string(), x.port))
            .collect();
        assert_eq!(
            got,
            vec![
                (4242, "python3.12", "0.0.0.0".to_string(), 8000),
                (4242, "python3.12", "::".to_string(), 8000),
                (5151, "node", "127.0.0.1".to_string(), 3000),
                (5151, "node", "::1".to_string(), 3000),
                (6262, "postgres", "fe80::1".to_string(), 5432),
            ]
        );
    }

    #[test]
    fn lsof_files_fixture() {
        let procs = parse_lsof(LSOF_FILES);
        assert_eq!(procs.len(), 1);
        let p = &procs[0];
        assert_eq!(p.pid, 777);
        let reg: Vec<(&str, &str, &str)> = p
            .files
            .iter()
            .filter(|f| f.file_type == "REG")
            .map(|f| (f.fd.as_str(), f.access.as_str(), f.name.as_str()))
            .collect();
        assert_eq!(
            reg,
            vec![
                ("txt", "", "/usr/local/bin/app"),
                ("3", "w", "/var/log/app/app.log"),
                ("4", "r", "/etc/app.toml"),
                ("5", "u", "/Users/me/app/data.sqlite"),
            ]
        );
        let sock = p.files.iter().find(|f| f.protocol == "TCP").unwrap();
        assert_eq!(sock.tcp_state.as_deref(), Some("ESTABLISHED"));
        assert_eq!(sock.name, "10.0.0.2:50001->52.216.1.2:443");
    }

    #[test]
    fn lsof_endpoints() {
        assert_eq!(
            parse_lsof_endpoint("*:8080", false),
            Some(("0.0.0.0".parse().unwrap(), 8080))
        );
        assert_eq!(
            parse_lsof_endpoint("[::1]:3000", true),
            Some(("::1".parse().unwrap(), 3000))
        );
        assert_eq!(parse_lsof_endpoint("garbage", false), None);
    }

    #[test]
    fn nettop_fixture() {
        let s = parse_nettop(NETTOP);
        assert_eq!(s.len(), 7, "{s:#?}");
        // first process
        assert_eq!(s[0].pid, 4242);
        assert_eq!(s[0].state, ConnState::Listen);
        assert_eq!(s[0].local, "0.0.0.0:8000".parse().unwrap());
        assert_eq!(s[0].bytes_in, None);
        let est = &s[1];
        assert_eq!(est.state, ConnState::Established);
        assert_eq!(est.remote, "52.216.1.2:443".parse().unwrap());
        assert_eq!((est.bytes_in, est.bytes_out), (Some(31034), Some(1493)));
        // tcp6 uses '.' before the port; v4-mapped addresses become v4
        assert_eq!(s[2].local, "[::1]:8000".parse().unwrap());
        assert_eq!(s[2].remote, "[::1]:61000".parse().unwrap());
        assert_eq!(s[3].remote, "10.1.2.3:5432".parse().unwrap());
        assert_eq!(s[3].state, ConnState::CloseWait);
        // udp
        assert_eq!(s[4].protocol, Protocol::Udp);
        assert_eq!(s[4].state, ConnState::Open);
        assert_eq!(s[4].remote, "142.251.150.120:443".parse().unwrap());
        // second process; a name containing dots
        assert_eq!(s[5].pid, 5151);
        assert_eq!(s[6].pid, 5151);
        assert_eq!(s[6].local.ip().to_string(), "fe80::1");
    }
}
