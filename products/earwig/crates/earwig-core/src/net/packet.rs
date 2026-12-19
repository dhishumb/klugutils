//! Link layer, IPv4/IPv6 and TCP/UDP headers, parsed from a captured frame.
//!
//! Everything is bounds-checked: a truncated or malformed frame yields
//! `None`, never a panic. Checksums are not verified (macOS offloads them,
//! so outgoing packets are captured with checksums not yet filled in).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::model::Protocol;

/// libpcap link types earwig understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkType {
    /// BSD loopback (`lo0`, `utun*`): 4-byte address family in host order.
    Null,
    /// OpenBSD loopback: 4-byte address family in network order.
    Loop,
    /// Ethernet, optionally with 802.1Q / 802.1ad tags.
    Ethernet,
    /// A bare IP packet.
    Raw,
}

impl LinkType {
    /// From a libpcap DLT / LINKTYPE number.
    pub fn from_dlt(dlt: i32) -> Option<LinkType> {
        match dlt {
            0 => Some(LinkType::Null),
            108 => Some(LinkType::Loop),
            1 => Some(LinkType::Ethernet),
            // DLT_RAW is 12 on BSDs (14 on OpenBSD); LINKTYPE_RAW is 101.
            12 | 14 | 101 => Some(LinkType::Raw),
            _ => None,
        }
    }
}

/// TCP flags this crate cares about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TcpFlags {
    pub syn: bool,
    pub ack: bool,
    pub fin: bool,
    pub rst: bool,
}

/// One TCP or UDP segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment<'a> {
    pub protocol: Protocol,
    pub src: SocketAddr,
    pub dst: SocketAddr,
    /// TCP only.
    pub seq: u32,
    pub flags: TcpFlags,
    /// The captured payload (may be shorter than `wire_len` when the
    /// capture was truncated by the snap length).
    pub payload: &'a [u8],
    /// Payload length on the wire, from the IP header.
    pub wire_len: usize,
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Strip the link header; returns the IP packet.
pub fn strip_link(link: LinkType, frame: &[u8]) -> Option<&[u8]> {
    match link {
        LinkType::Raw => Some(frame),
        LinkType::Null | LinkType::Loop => {
            let fam = frame.get(..4)?;
            let fam: [u8; 4] = fam.try_into().ok()?;
            let af = match link {
                LinkType::Loop => u32::from_be_bytes(fam),
                // Host byte order: written by whatever machine captured
                // it. Accept either order.
                _ => {
                    let le = u32::from_le_bytes(fam);
                    if le < 256 {
                        le
                    } else {
                        u32::from_be_bytes(fam)
                    }
                }
            };
            // AF_INET is 2 everywhere; AF_INET6 is 30 (macOS), 28
            // (FreeBSD), 24 (NetBSD/OpenBSD), 10 (Linux).
            match af {
                2 | 10 | 24 | 28 | 30 => frame.get(4..),
                _ => None,
            }
        }
        LinkType::Ethernet => {
            let mut at = 12;
            let mut ethertype = be16(frame, at)?;
            // Up to two VLAN tags.
            for _ in 0..2 {
                if ethertype == 0x8100 || ethertype == 0x88a8 {
                    at += 4;
                    ethertype = be16(frame, at)?;
                }
            }
            match ethertype {
                0x0800 | 0x86dd => frame.get(at + 2..),
                _ => None,
            }
        }
    }
}

/// Parse an IP packet down to its TCP or UDP segment. Fragments other
/// than a complete datagram are skipped (`None`).
pub fn parse_ip(ip: &[u8]) -> Option<Segment<'_>> {
    let version = ip.first()? >> 4;
    let (src, dst, proto, l4) = match version {
        4 => {
            let ihl = usize::from(ip[0] & 0x0f) * 4;
            if ihl < 20 {
                return None;
            }
            let total = usize::from(be16(ip, 2)?);
            if total < ihl {
                return None;
            }
            let frag = be16(ip, 6)?;
            // More-fragments set, or a non-zero offset: part of a
            // fragmented datagram.
            if frag & 0x2000 != 0 || frag & 0x1fff != 0 {
                return None;
            }
            let proto = *ip.get(9)?;
            let src = Ipv4Addr::from(be32(ip, 12)?);
            let dst = Ipv4Addr::from(be32(ip, 16)?);
            // Captured bytes may be fewer (snap length) or more (Ethernet
            // padding) than the IP total length.
            let end = total.min(ip.len());
            let l4 = ip.get(ihl..end)?;
            (IpAddr::V4(src), IpAddr::V4(dst), proto, (l4, total - ihl))
        }
        6 => {
            let payload_len = usize::from(be16(ip, 4)?);
            let mut next = *ip.get(6)?;
            let src: [u8; 16] = ip.get(8..24)?.try_into().ok()?;
            let dst: [u8; 16] = ip.get(24..40)?.try_into().ok()?;
            let mut at = 40;
            let end = (40 + payload_len).min(ip.len());
            // Walk a bounded number of extension headers.
            for _ in 0..8 {
                match next {
                    // hop-by-hop, routing, destination options
                    0 | 43 | 60 => {
                        let n = *ip.get(at)?;
                        let len = (usize::from(*ip.get(at + 1)?) + 1) * 8;
                        next = n;
                        at += len;
                    }
                    // fragment header: skip fragmented datagrams
                    44 => return None,
                    _ => break,
                }
            }
            if at > end {
                return None;
            }
            let wire = (40 + payload_len).checked_sub(at)?;
            (
                IpAddr::V6(Ipv6Addr::from(src)),
                IpAddr::V6(Ipv6Addr::from(dst)),
                next,
                (ip.get(at..end)?, wire),
            )
        }
        _ => return None,
    };
    let (l4, l4_wire) = l4;
    match proto {
        6 => {
            let sport = be16(l4, 0)?;
            let dport = be16(l4, 2)?;
            let seq = be32(l4, 4)?;
            let off = usize::from(*l4.get(12)? >> 4) * 4;
            if off < 20 || off > l4.len() {
                return None;
            }
            let f = *l4.get(13)?;
            let flags = TcpFlags {
                fin: f & 0x01 != 0,
                syn: f & 0x02 != 0,
                rst: f & 0x04 != 0,
                ack: f & 0x10 != 0,
            };
            Some(Segment {
                protocol: Protocol::Tcp,
                src: SocketAddr::new(src, sport),
                dst: SocketAddr::new(dst, dport),
                seq,
                flags,
                payload: &l4[off..],
                wire_len: l4_wire.saturating_sub(off),
            })
        }
        17 => {
            let sport = be16(l4, 0)?;
            let dport = be16(l4, 2)?;
            let len = usize::from(be16(l4, 4)?);
            if len < 8 {
                return None;
            }
            let end = len.min(l4.len());
            Some(Segment {
                protocol: Protocol::Udp,
                src: SocketAddr::new(src, sport),
                dst: SocketAddr::new(dst, dport),
                seq: 0,
                flags: TcpFlags::default(),
                payload: l4.get(8..end)?,
                wire_len: len - 8,
            })
        }
        _ => None,
    }
}

/// Link layer down to the segment.
pub fn parse_frame(link: LinkType, frame: &[u8]) -> Option<Segment<'_>> {
    parse_ip(strip_link(link, frame)?)
}

/// Builders for test fixtures: well-formed frames from parts.
#[cfg(test)]
pub(crate) mod build {
    use super::*;

    pub(crate) fn tcp(
        src: SocketAddr,
        dst: SocketAddr,
        seq: u32,
        flags: TcpFlags,
        payload: &[u8],
    ) -> Vec<u8> {
        let mut t = Vec::with_capacity(20 + payload.len());
        t.extend_from_slice(&src.port().to_be_bytes());
        t.extend_from_slice(&dst.port().to_be_bytes());
        t.extend_from_slice(&seq.to_be_bytes());
        t.extend_from_slice(&0u32.to_be_bytes()); // ack number
        t.push(5 << 4);
        let mut f = 0u8;
        if flags.fin {
            f |= 0x01;
        }
        if flags.syn {
            f |= 0x02;
        }
        if flags.rst {
            f |= 0x04;
        }
        if flags.ack {
            f |= 0x10;
        }
        t.push(f);
        t.extend_from_slice(&[0xff, 0xff, 0, 0, 0, 0]); // window, csum, urg
        t.extend_from_slice(payload);
        ip(src.ip(), dst.ip(), 6, &t)
    }

    pub(crate) fn udp(src: SocketAddr, dst: SocketAddr, payload: &[u8]) -> Vec<u8> {
        let mut u = Vec::with_capacity(8 + payload.len());
        u.extend_from_slice(&src.port().to_be_bytes());
        u.extend_from_slice(&dst.port().to_be_bytes());
        u.extend_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
        u.extend_from_slice(&[0, 0]);
        u.extend_from_slice(payload);
        ip(src.ip(), dst.ip(), 17, &u)
    }

    pub(crate) fn ip(src: IpAddr, dst: IpAddr, proto: u8, l4: &[u8]) -> Vec<u8> {
        let mut p = Vec::new();
        match (src, dst) {
            (IpAddr::V4(s), IpAddr::V4(d)) => {
                p.push(0x45);
                p.push(0);
                p.extend_from_slice(&((20 + l4.len()) as u16).to_be_bytes());
                p.extend_from_slice(&[0, 0, 0x40, 0]); // id, DF
                p.push(64);
                p.push(proto);
                p.extend_from_slice(&[0, 0]);
                p.extend_from_slice(&s.octets());
                p.extend_from_slice(&d.octets());
            }
            (IpAddr::V6(s), IpAddr::V6(d)) => {
                p.extend_from_slice(&[0x60, 0, 0, 0]);
                p.extend_from_slice(&(l4.len() as u16).to_be_bytes());
                p.push(proto);
                p.push(64);
                p.extend_from_slice(&s.octets());
                p.extend_from_slice(&d.octets());
            }
            _ => panic!("mixed address families"),
        }
        p.extend_from_slice(l4);
        p
    }

    /// `lo0` framing: AF in host (little-endian) order.
    pub(crate) fn null(ip: &[u8]) -> Vec<u8> {
        let af: u32 = if ip[0] >> 4 == 6 { 30 } else { 2 };
        let mut f = af.to_le_bytes().to_vec();
        f.extend_from_slice(ip);
        f
    }

    pub(crate) fn ether(ip: &[u8]) -> Vec<u8> {
        let mut f = vec![0x02, 0, 0, 0, 0, 1, 0x02, 0, 0, 0, 0, 2];
        f.extend_from_slice(if ip[0] >> 4 == 6 {
            &[0x86, 0xdd]
        } else {
            &[0x08, 0x00]
        });
        f.extend_from_slice(ip);
        f
    }

    pub(crate) const ACK: TcpFlags = TcpFlags {
        syn: false,
        ack: true,
        fin: false,
        rst: false,
    };
    pub(crate) const SYN: TcpFlags = TcpFlags {
        syn: true,
        ack: false,
        fin: false,
        rst: false,
    };
    pub(crate) const SYN_ACK: TcpFlags = TcpFlags {
        syn: true,
        ack: true,
        fin: false,
        rst: false,
    };
    pub(crate) const FIN: TcpFlags = TcpFlags {
        syn: false,
        ack: true,
        fin: true,
        rst: false,
    };
    pub(crate) const RST: TcpFlags = TcpFlags {
        syn: false,
        ack: false,
        fin: false,
        rst: true,
    };
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;

    fn sa(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn loopback_ipv4_tcp() {
        let f = null(&tcp(
            sa("127.0.0.1:61000"),
            sa("127.0.0.1:8000"),
            1000,
            ACK,
            b"GET / HTTP/1.1\r\n\r\n",
        ));
        let s = parse_frame(LinkType::Null, &f).unwrap();
        assert_eq!(s.protocol, Protocol::Tcp);
        assert_eq!(s.src, sa("127.0.0.1:61000"));
        assert_eq!(s.dst, sa("127.0.0.1:8000"));
        assert_eq!(s.seq, 1000);
        assert!(s.flags.ack && !s.flags.syn);
        assert_eq!(s.payload, b"GET / HTTP/1.1\r\n\r\n");
        assert_eq!(s.wire_len, s.payload.len());
    }

    #[test]
    fn ethernet_ipv6_udp_and_vlan() {
        let ip = udp(sa("[2001:db8::1]:53"), sa("[2001:db8::2]:5353"), b"abc");
        let frame = ether(&ip);
        let s = parse_frame(LinkType::Ethernet, &frame).unwrap();
        assert_eq!(s.protocol, Protocol::Udp);
        assert_eq!(s.src.port(), 53);
        assert_eq!(s.payload, b"abc");

        // 802.1Q tag in front of IPv4
        let ip = udp(sa("10.0.0.1:53"), sa("10.0.0.2:5000"), b"xy");
        let mut f = vec![0u8; 12];
        f.extend_from_slice(&[0x81, 0x00, 0x00, 0x05, 0x08, 0x00]);
        f.extend_from_slice(&ip);
        let s = parse_frame(LinkType::Ethernet, &f).unwrap();
        assert_eq!(s.payload, b"xy");
    }

    #[test]
    fn ethernet_padding_is_trimmed_and_snaplen_is_reported() {
        let ip = tcp(sa("10.0.0.1:1"), sa("10.0.0.2:2"), 5, ACK, b"hi");
        let mut f = ether(&ip);
        f.extend_from_slice(&[0; 10]); // padding to the 60-byte minimum
        let s = parse_frame(LinkType::Ethernet, &f).unwrap();
        assert_eq!(s.payload, b"hi");

        let ip = tcp(sa("10.0.0.1:1"), sa("10.0.0.2:2"), 5, ACK, &[b'a'; 100]);
        let cut = &ip[..ip.len() - 60];
        let s = parse_ip(cut).unwrap();
        assert_eq!(s.payload.len(), 40);
        assert_eq!(s.wire_len, 100);
    }

    #[test]
    fn ipv6_extension_headers_are_walked() {
        let src: Ipv6Addr = "::1".parse().unwrap();
        let mut l4 = vec![6u8, 0, 0, 0, 0, 0, 0, 0]; // hop-by-hop → TCP
        let t = tcp(sa("[::1]:5000"), sa("[::1]:80"), 1, ACK, b"z");
        l4.extend_from_slice(&t[40..]);
        let p = ip(IpAddr::V6(src), IpAddr::V6(src), 0, &l4);
        let s = parse_ip(&p).unwrap();
        assert_eq!(s.dst.port(), 80);
        assert_eq!(s.payload, b"z");
    }

    #[test]
    fn fragments_and_other_protocols_are_skipped() {
        let mut p = udp(sa("10.0.0.1:53"), sa("10.0.0.2:5000"), b"frag");
        p[6] = 0x20; // more fragments
        assert!(parse_ip(&p).is_none());
        let mut p = udp(sa("10.0.0.1:53"), sa("10.0.0.2:5000"), b"frag");
        p[9] = 1; // ICMP
        assert!(parse_ip(&p).is_none());
        assert_eq!(LinkType::from_dlt(147), None);
    }

    #[test]
    fn malformed_and_truncated_frames_never_panic() {
        let good = null(&tcp(
            sa("127.0.0.1:1"),
            sa("127.0.0.1:2"),
            7,
            SYN,
            b"payload",
        ));
        for n in 0..good.len() {
            let _ = parse_frame(LinkType::Null, &good[..n]);
        }
        let eth = ether(&udp(sa("[::1]:1"), sa("[::1]:2"), b"p"));
        for n in 0..eth.len() {
            let _ = parse_frame(LinkType::Ethernet, &eth[..n]);
        }
        // Every single-byte corruption of the headers.
        for i in 0..good.len().min(64) {
            for v in [0u8, 0x0f, 0x45, 0xff] {
                let mut f = good.clone();
                f[i] = v;
                let _ = parse_frame(LinkType::Null, &f);
                let _ = parse_frame(LinkType::Loop, &f);
                let _ = parse_frame(LinkType::Raw, &f[4..]);
            }
        }
        // Bad IHL, bad TCP data offset, bad UDP length.
        let mut p = tcp(sa("10.0.0.1:1"), sa("10.0.0.2:2"), 0, ACK, b"");
        p[0] = 0x44;
        assert!(parse_ip(&p).is_none());
        let mut p = tcp(sa("10.0.0.1:1"), sa("10.0.0.2:2"), 0, ACK, b"");
        p[20 + 12] = 0xf0;
        assert!(parse_ip(&p).is_none());
        let mut p = udp(sa("10.0.0.1:1"), sa("10.0.0.2:2"), b"");
        p[20 + 5] = 3;
        assert!(parse_ip(&p).is_none());
        assert!(parse_ip(&[]).is_none());
    }
}
