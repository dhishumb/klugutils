//! DNS answers, sniffed so connections can be named by the hostname the
//! app actually asked for (not whatever reverse DNS says).
//!
//! Only responses are used: every A/AAAA record is mapped to the
//! question's name (so `s3.amazonaws.com` → CNAME `s3-1-w...` → A
//! `52.x` names `52.x` as `s3.amazonaws.com`). Name compression is
//! followed with a hop limit; malformed messages yield `None`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// One address learned from a response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsAnswer {
    /// The name that was asked for.
    pub name: String,
    pub ip: IpAddr,
    pub ttl: u32,
}

const MAX_NAME: usize = 255;
const MAX_HOPS: usize = 16;
const MAX_RECORDS: usize = 64;

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Read a (possibly compressed) name at `at`. Returns the name and the
/// offset just past it in the original position.
fn read_name(msg: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut end = None;
    let mut hops = 0;
    loop {
        let len = *msg.get(at)?;
        match len & 0xc0 {
            0xc0 => {
                let ptr = usize::from(be16(msg, at)? & 0x3fff);
                if end.is_none() {
                    end = Some(at + 2);
                }
                hops += 1;
                // Pointers must go backwards; this plus the hop limit stops
                // loops.
                if hops > MAX_HOPS || ptr >= at {
                    return None;
                }
                at = ptr;
            }
            0x00 => {
                if len == 0 {
                    let end = end.unwrap_or(at + 1);
                    return Some((name, end));
                }
                let label = msg.get(at + 1..at + 1 + usize::from(len))?;
                if !name.is_empty() {
                    name.push('.');
                }
                for &c in label {
                    // Hostnames only; anything else is not worth showing.
                    if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' {
                        name.push(c.to_ascii_lowercase() as char);
                    } else {
                        return None;
                    }
                }
                if name.len() > MAX_NAME {
                    return None;
                }
                at += 1 + usize::from(len);
            }
            _ => return None, // reserved label types
        }
    }
}

/// Addresses in a DNS response, each named by the question. `None` for
/// queries, errors, truncated or malformed messages.
pub fn parse_response(msg: &[u8]) -> Option<Vec<DnsAnswer>> {
    let flags = be16(msg, 2)?;
    let is_response = flags & 0x8000 != 0;
    let opcode = (flags >> 11) & 0x0f;
    let rcode = flags & 0x000f;
    if !is_response || opcode != 0 || rcode != 0 {
        return None;
    }
    let qd = usize::from(be16(msg, 4)?);
    let an = usize::from(be16(msg, 6)?);
    if qd == 0 || qd > 4 || an > MAX_RECORDS {
        return None;
    }
    let mut at = 12;
    let mut question = None;
    for _ in 0..qd {
        let (name, next) = read_name(msg, at)?;
        at = next + 4; // type, class
        if msg.len() < at {
            return None;
        }
        question.get_or_insert(name);
    }
    let question = question?;
    let mut out = Vec::new();
    for _ in 0..an {
        let (owner, next) = read_name(msg, at)?;
        let rtype = be16(msg, next)?;
        let class = be16(msg, next + 2)? & 0x7fff; // mDNS cache-flush bit
        let ttl = be32(msg, next + 4)?;
        let rdlen = usize::from(be16(msg, next + 8)?);
        let rdata = msg.get(next + 10..next + 10 + rdlen)?;
        at = next + 10 + rdlen;
        if class != 1 {
            continue;
        }
        let ip = match (rtype, rdlen) {
            (1, 4) => IpAddr::V4(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3])),
            (28, 16) => {
                let o: [u8; 16] = rdata.try_into().ok()?;
                IpAddr::V6(Ipv6Addr::from(o))
            }
            _ => continue,
        };
        // Normally the question name; if a record is for an unrelated
        // name (rare), use its own.
        let name = if owner == question || qd == 1 {
            question.clone()
        } else {
            owner
        };
        if name.is_empty() {
            continue;
        }
        out.push(DnsAnswer { name, ip, ttl });
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod fixtures {
    /// Build a response: question `qname`, a CNAME to `cname`, then A
    /// records (compressed names, like real servers send).
    pub(crate) fn response(id: u16, qname: &str, cname: &str, ips: &[[u8; 4]]) -> Vec<u8> {
        let mut m = Vec::new();
        m.extend_from_slice(&id.to_be_bytes());
        m.extend_from_slice(&0x8180u16.to_be_bytes()); // response, RD, RA
        m.extend_from_slice(&1u16.to_be_bytes());
        m.extend_from_slice(&(1 + ips.len() as u16).to_be_bytes());
        m.extend_from_slice(&[0, 0, 0, 0]);
        let qname_at = m.len();
        for l in qname.split('.') {
            m.push(l.len() as u8);
            m.extend_from_slice(l.as_bytes());
        }
        m.push(0);
        m.extend_from_slice(&[0, 1, 0, 1]);
        // CNAME record, owner = pointer to the question
        m.extend_from_slice(&(0xc000 | qname_at as u16).to_be_bytes());
        m.extend_from_slice(&[0, 5, 0, 1, 0, 0, 0, 60]);
        let mut target = Vec::new();
        for l in cname.split('.') {
            target.push(l.len() as u8);
            target.extend_from_slice(l.as_bytes());
        }
        target.push(0);
        m.extend_from_slice(&(target.len() as u16).to_be_bytes());
        let cname_at = m.len();
        m.extend_from_slice(&target);
        for ip in ips {
            m.extend_from_slice(&(0xc000 | cname_at as u16).to_be_bytes());
            m.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 30, 0, 4]);
            m.extend_from_slice(ip);
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cname_chain_names_addresses_by_the_question() {
        let m = fixtures::response(
            7,
            "s3.us-west-2.amazonaws.com",
            "s3-r-w.us-west-2.amazonaws.com",
            &[[52, 218, 1, 2], [52, 218, 1, 3]],
        );
        let a = parse_response(&m).unwrap();
        assert_eq!(a.len(), 2);
        assert!(a.iter().all(|x| x.name == "s3.us-west-2.amazonaws.com"));
        assert_eq!(a[0].ip, "52.218.1.2".parse::<IpAddr>().unwrap());
        assert_eq!(a[1].ttl, 30);
    }

    #[test]
    fn real_response_from_a_resolver() {
        // A query for sts.us-east-1.amazonaws.com A, answered by the
        // system resolver (raw UDP payload as received).
        let m = include_bytes!("../../tests/fixtures/dns_sts_a.bin");
        let a = parse_response(m).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "sts.us-east-1.amazonaws.com");
        assert_eq!(a[0].ip, "44.216.186.230".parse::<IpAddr>().unwrap());
        assert_eq!(a[0].ttl, 17);
    }

    #[test]
    fn queries_errors_and_garbage_are_ignored() {
        let mut m = fixtures::response(1, "a.b", "c.d", &[[1, 2, 3, 4]]);
        m[2] = 0x01; // QR=0: a query
        assert!(parse_response(&m).is_none());
        let mut m = fixtures::response(1, "a.b", "c.d", &[[1, 2, 3, 4]]);
        m[3] = 0x83; // NXDOMAIN
        assert!(parse_response(&m).is_none());
        assert!(parse_response(b"").is_none());
        assert!(parse_response(&[0xff; 512]).is_none());
    }

    #[test]
    fn compression_loops_and_truncation_never_panic() {
        // A pointer to itself.
        let mut m = vec![0, 1, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
        m.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1]);
        assert!(parse_response(&m).is_none());
        // A forward pointer.
        let mut m = vec![0, 1, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0];
        m.extend_from_slice(&[0xc0, 0x20, 0, 1, 0, 1]);
        assert!(parse_response(&m).is_none());
        let good = fixtures::response(9, "api.example.com", "edge.example.net", &[[10, 0, 0, 1]]);
        for n in 0..good.len() {
            let _ = parse_response(&good[..n]);
        }
        for i in 0..good.len() {
            for v in [0u8, 0x3f, 0xc0, 0xff] {
                let mut m = good.clone();
                m[i] = v;
                let _ = parse_response(&m);
            }
        }
    }
}
