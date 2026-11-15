//! Valkey Cluster: the pure half of the routing [`super::RealValkey`]
//! does - key slots (CRC16/XMODEM over the key or its `{hash tag}`),
//! which argument of a browser command is its key, `MOVED` / `ASK`
//! redirects, and the topology `CLUSTER SLOTS` describes (primaries
//! only). No I/O here; the pool in `valkey.rs` owns the connections.

use std::collections::HashMap;
use std::fmt;
use std::time::Instant;

use super::Resp;
use crate::aws::CloudResult;

/// The number of hash slots in a cluster.
pub const SLOTS: u16 = 16384;

/// How long a discovered topology is trusted before `CLUSTER SLOTS` is
/// asked again (a redirect or an I/O error refreshes it sooner).
pub const TOPOLOGY_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// At most this many redirects are followed for one command.
pub const MAX_REDIRECTS: usize = 3;

/// CRC16/XMODEM (polynomial 0x1021, initial 0): Redis Cluster's key hash.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// The hash slot of `key`: the first non-empty `{...}` hash tag when
/// there is one, else the whole key.
pub fn key_slot(key: &[u8]) -> u16 {
    let hashed = match key.iter().position(|&b| b == b'{') {
        Some(open) => match key[open + 1..].iter().position(|&b| b == b'}') {
            Some(len) if len > 0 => &key[open + 1..open + 1 + len],
            _ => key,
        },
        None => key,
    };
    crc16(hashed) % SLOTS
}

/// The key a browser command acts on, by one table for every command
/// [`super::KvBrowser`] sends: `TYPE key`, `OBJECT ENCODING key`, ...
/// `None` for a command with no routed key (`PING`, `INFO`, `SCAN`,
/// `CLUSTER SLOTS`, `AUTH`, `SELECT`, `ASKING`) and for any command not
/// in the table - an argument is never guessed to be a key.
pub fn key_of<'c>(args: &[&'c [u8]]) -> Option<&'c [u8]> {
    let name = args.first()?;
    let is = |w: &str| name.eq_ignore_ascii_case(w.as_bytes());
    const AT_ONE: [&str; 16] = [
        "TYPE",
        "TTL",
        "GET",
        "HGETALL",
        "HGET",
        "HLEN",
        "LRANGE",
        "LLEN",
        "SMEMBERS",
        "SCARD",
        "SSCAN",
        "ZRANGE",
        "ZCARD",
        "XREVRANGE",
        "XLEN",
        "STRLEN",
    ];
    if AT_ONE.iter().any(|w| is(w)) {
        return args.get(1).copied();
    }
    let sub = args.get(1)?;
    if (is("OBJECT") && sub.eq_ignore_ascii_case(b"ENCODING"))
        || (is("MEMORY") && sub.eq_ignore_ascii_case(b"USAGE"))
    {
        return args.get(2).copied();
    }
    None
}

/// One cluster node's address.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Node {
    /// A DNS name or an IP (an IPv6 one without brackets).
    pub host: String,
    pub port: u16,
}

impl Node {
    /// `host:port`, an IPv6 host bracketed (what a socket connects to,
    /// the pool's key, the primaries' sort key).
    pub fn addr(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.addr())
    }
}

/// A host a redirect or `CLUSTER SLOTS` may name: an IP, or a DNS name
/// of letters, digits, `-`, `_` and `.` (no credentials, no path).
fn valid_host(h: &str) -> bool {
    if h.is_empty() || h.len() > 253 {
        return false;
    }
    if h.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    h.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !h.starts_with('.')
        && !h.starts_with('-')
}

/// `host:port`, `[v6]:port` or a bare `v6:port` (as a server prints
/// it); `None` for anything else, a port of 0 or an invalid host.
pub fn parse_endpoint(s: &str) -> Option<Node> {
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (h, p) = rest.split_once("]:")?;
        h.parse::<std::net::Ipv6Addr>().ok()?;
        (h, p)
    } else {
        let (h, p) = s.rsplit_once(':')?;
        if h.contains(':') {
            h.parse::<std::net::Ipv6Addr>().ok()?;
        }
        (h, p)
    };
    if !valid_host(host) || !p_is_digits(port) {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|p| *p != 0)?;
    Some(Node {
        host: host.to_string(),
        port,
    })
}

fn p_is_digits(p: &str) -> bool {
    !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())
}

/// A cluster redirect a server answered instead of a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Redirect {
    /// The slot lives on `node` now: retry there, update the map.
    Moved { slot: u16, node: Node },
    /// The slot is migrating: retry this one command on `node` after
    /// `ASKING`; the owner stays.
    Ask { slot: u16, node: Node },
}

impl Redirect {
    /// The slot and the node it names.
    pub fn parts(&self) -> (u16, &Node) {
        match self {
            Redirect::Moved { slot, node } | Redirect::Ask { slot, node } => (*slot, node),
        }
    }
}

/// An exact `MOVED <slot> <endpoint>` / `ASK <slot> <endpoint>` server
/// error (the text of a `Resp::Error`); anything else - a bad slot, a bad
/// host or port, extra words - is no redirect and is never followed.
pub fn parse_redirect(err: &str) -> Option<Redirect> {
    let mut words = err.split(' ');
    let (kind, slot, endpoint) = (words.next()?, words.next()?, words.next()?);
    if words.next().is_some() || !p_is_digits(slot) {
        return None;
    }
    let slot = slot.parse::<u16>().ok().filter(|s| *s < SLOTS)?;
    let node = parse_endpoint(endpoint)?;
    match kind {
        "MOVED" => Some(Redirect::Moved { slot, node }),
        "ASK" => Some(Redirect::Ask { slot, node }),
        _ => None,
    }
}

/// What `CLUSTER SLOTS` described: each slot's primary, the primaries
/// sorted by `host:port` (the cluster-wide SCAN's order) and when.
#[derive(Clone, Debug)]
pub struct Topology {
    /// Every node a slot points at (the primaries, then nodes a `MOVED`
    /// named since).
    nodes: Vec<Node>,
    /// Slot -> index into `nodes`.
    owners: Vec<u16>,
    /// The primaries, sorted by `host:port`, deduplicated.
    pub primaries: Vec<Node>,
    /// When it was read.
    pub at: Instant,
    /// A fingerprint of `primaries` (never 0): a SCAN cursor carries it
    /// to notice the primary list changing under a listing.
    pub epoch: u64,
}

impl Topology {
    /// The primary that owns `slot`.
    pub fn owner(&self, slot: u16) -> &Node {
        &self.nodes[self.owners[slot as usize % SLOTS as usize] as usize]
    }

    /// The node `key` is routed to.
    pub fn route(&self, key: &[u8]) -> &Node {
        self.owner(key_slot(key))
    }

    /// A `MOVED` said `slot` lives on `node` now.
    pub fn moved(&mut self, slot: u16, node: &Node) {
        let i = match self.nodes.iter().position(|n| n == node) {
            Some(i) => i,
            None => {
                self.nodes.push(node.clone());
                self.nodes.len() - 1
            }
        };
        if let Some(o) = self.owners.get_mut(slot as usize) {
            *o = i as u16;
        }
    }
}

fn epoch_of(primaries: &[Node]) -> u64 {
    // FNV-1a over the sorted addresses; 0 is reserved for "no epoch".
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for n in primaries {
        for b in n.addr().bytes().chain(*b"\n") {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h.max(1)
}

/// Parse a `CLUSTER SLOTS` reply that `answered` (the seed's host) gave:
/// `[[start, end, [host, port, ..], replicas..], ..]`. An empty host is
/// the node that answered. Malformed entries, overlapping ranges and
/// uncovered slots are one-line errors (no credentials in them).
pub fn parse_slots(reply: Resp, answered: &str, now: Instant) -> CloudResult<Topology> {
    let bad = |why: String| format!("valkey: CLUSTER SLOTS: {why}");
    let Resp::Array(entries) = reply else {
        return Err(bad("not an array".into()));
    };
    let mut nodes: Vec<Node> = Vec::new();
    let mut index: HashMap<Node, u16> = HashMap::new();
    let mut owners: Vec<Option<u16>> = vec![None; SLOTS as usize];
    for e in entries {
        let Resp::Array(parts) = e else {
            return Err(bad("an entry is not an array".into()));
        };
        let int = |r: Option<&Resp>| match r {
            Some(Resp::Int(i)) => Some(*i),
            _ => None,
        };
        let (Some(start), Some(end)) = (int(parts.first()), int(parts.get(1))) else {
            return Err(bad("an entry without a slot range".into()));
        };
        if !(0..SLOTS as i64).contains(&start) || !(start..SLOTS as i64).contains(&end) {
            return Err(bad(format!("bad slot range {start}-{end}")));
        }
        let Some(Resp::Array(primary)) = parts.get(2) else {
            return Err(bad(format!("slots {start}-{end} have no primary")));
        };
        let host = match primary.first() {
            Some(Resp::Bulk(b)) => String::from_utf8_lossy(b).into_owned(),
            Some(Resp::Simple(s)) => s.clone(),
            Some(Resp::Null) => String::new(),
            _ => return Err(bad(format!("slots {start}-{end}: no primary host"))),
        };
        let host = if host.is_empty() {
            answered.to_string()
        } else {
            host
        };
        if !valid_host(&host) {
            return Err(bad(format!("slots {start}-{end}: bad primary host")));
        }
        let port = match int(primary.get(1)) {
            Some(p) if (1..=65535).contains(&p) => p as u16,
            Some(p) => return Err(bad(format!("slots {start}-{end}: bad port {p}"))),
            None => return Err(bad(format!("slots {start}-{end}: no primary port"))),
        };
        let node = Node { host, port };
        let i = *index.entry(node.clone()).or_insert_with(|| {
            nodes.push(node.clone());
            (nodes.len() - 1) as u16
        });
        for s in start..=end {
            let o = &mut owners[s as usize];
            if o.is_some() {
                return Err(bad(format!("overlapping ranges at slot {s}")));
            }
            *o = Some(i);
        }
    }
    if let Some(s) = owners.iter().position(Option::is_none) {
        return Err(bad(format!("slot {s} is not covered")));
    }
    let owners: Vec<u16> = owners.into_iter().map(|o| o.unwrap_or(0)).collect();
    let mut primaries = nodes.clone();
    primaries.sort_by_key(Node::addr);
    primaries.dedup();
    let epoch = epoch_of(&primaries);
    Ok(Topology {
        nodes,
        owners,
        primaries,
        at: now,
        epoch,
    })
}

/// A `CLUSTER SLOTS` reply for `ranges` of `(start, end, host, port)`
/// (the fakes').
#[cfg(test)]
pub(crate) fn slots_reply(ranges: &[(u16, u16, &str, u16)]) -> Resp {
    Resp::Array(
        ranges
            .iter()
            .map(|(s, e, h, p)| {
                Resp::Array(vec![
                    Resp::Int(*s as i64),
                    Resp::Int(*e as i64),
                    Resp::Array(vec![
                        Resp::Bulk(h.as_bytes().to_vec()),
                        Resp::Int(*p as i64),
                        Resp::Bulk(b"0123456789abcdef".to_vec()),
                    ]),
                ])
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plan test 1: Redis Cluster's published vectors.
    #[test]
    fn slots_match_the_redis_vectors() {
        // The CRC16 check value in the cluster spec.
        assert_eq!(crc16(b"123456789"), 0x31C3);
        // `CLUSTER KEYSLOT` answers.
        assert_eq!(key_slot(b"foo"), 12182);
        assert_eq!(key_slot(b"bar"), 5061);
        assert_eq!(key_slot(b"hello"), 866);
        assert_eq!(key_slot(b"somekey"), 11058);
        assert_eq!(key_slot(b""), 0);
        // Hash tags: the same tag, the same slot - the tag's.
        assert_eq!(
            key_slot(b"{user1000}.following"),
            key_slot(b"{user1000}.followers")
        );
        assert_eq!(key_slot(b"{user1000}.following"), key_slot(b"user1000"));
        // The first `{`, then the first `}` after it.
        assert_eq!(key_slot(b"foo{bar}{zap}"), key_slot(b"bar"));
        assert_eq!(key_slot(b"foo{{bar}}zap"), key_slot(b"{bar"));
        // Empty braces: the whole key is hashed.
        assert_eq!(key_slot(b"foo{}{bar}"), crc16(b"foo{}{bar}") % SLOTS);
        // Malformed braces: no closing one, a closing one first.
        assert_eq!(key_slot(b"foo{bar"), crc16(b"foo{bar") % SLOTS);
        assert_eq!(key_slot(b"foo}bar{"), crc16(b"foo}bar{") % SLOTS);
        assert_eq!(key_slot(b"}{x}"), key_slot(b"x"));
    }

    #[test]
    fn the_key_table_covers_every_browser_command() {
        for c in [
            "TYPE",
            "TTL",
            "GET",
            "HGETALL",
            "HGET",
            "HLEN",
            "LRANGE",
            "LLEN",
            "SMEMBERS",
            "SCARD",
            "SSCAN",
            "ZRANGE",
            "ZCARD",
            "XREVRANGE",
            "XLEN",
            "STRLEN",
            "type",
        ] {
            assert_eq!(key_of(&[c.as_bytes(), b"k", b"0"]), Some(&b"k"[..]), "{c}");
        }
        assert_eq!(key_of(&[b"OBJECT", b"ENCODING", b"k"]), Some(&b"k"[..]));
        assert_eq!(key_of(&[b"MEMORY", b"USAGE", b"k"]), Some(&b"k"[..]));
        for c in [
            &[&b"PING"[..]][..],
            &[b"INFO", b"server"],
            &[b"CLUSTER", b"SLOTS"],
            &[b"SCAN", b"0", b"MATCH", b"*"],
            &[b"AUTH", b"u", b"p"],
            &[b"SELECT", b"1"],
            &[b"ASKING"],
            &[b"DEL", b"k"],
            &[b"OBJECT", b"FREQ", b"k"],
            &[b"TYPE"],
        ] {
            assert_eq!(key_of(c), None, "{c:?}");
        }
    }

    /// Plan test 2.
    #[test]
    fn redirects_parse_and_bad_ones_are_refused() {
        let n = |h: &str, p| Node {
            host: h.into(),
            port: p,
        };
        assert_eq!(
            parse_redirect("MOVED 9684 10.0.0.7:6379"),
            Some(Redirect::Moved {
                slot: 9684,
                node: n("10.0.0.7", 6379)
            })
        );
        assert_eq!(
            parse_redirect(
                "MOVED 9684 adaptv2-valkey-replication-group-0002-001.x.use1.cache.amazonaws.com:6379"
            ),
            Some(Redirect::Moved {
                slot: 9684,
                node: n(
                    "adaptv2-valkey-replication-group-0002-001.x.use1.cache.amazonaws.com",
                    6379
                )
            })
        );
        assert_eq!(
            parse_redirect("ASK 3999 [2001:db8::1]:6380"),
            Some(Redirect::Ask {
                slot: 3999,
                node: n("2001:db8::1", 6380)
            })
        );
        assert_eq!(
            parse_redirect("ASK 1 ::1:7000"),
            Some(Redirect::Ask {
                slot: 1,
                node: n("::1", 7000)
            })
        );
        assert_eq!(n("::1", 7000).addr(), "[::1]:7000");
        for bad in [
            "MOVED 16384 10.0.0.7:6379",
            "MOVED -1 10.0.0.7:6379",
            "MOVED +5 10.0.0.7:6379",
            "MOVED x 10.0.0.7:6379",
            "MOVED 5 10.0.0.7",
            "MOVED 5 10.0.0.7:0",
            "MOVED 5 10.0.0.7:65536",
            "MOVED 5 10.0.0.7:63a",
            "MOVED 5 :6379",
            "MOVED 5 user:pw@host:6379",
            "MOVED 5 host/x:6379",
            "MOVED 5 [zz::1]:6379",
            "MOVED 5 [::1]6379",
            "MOVED 5 h:1 extra",
            "MOVED  5 h:1",
            "moved 5 h:1",
            "TRYAGAIN 5 h:1",
            "ERR wrong number of arguments",
            "",
        ] {
            assert_eq!(parse_redirect(bad), None, "{bad}");
        }
    }

    #[test]
    fn cluster_slots_parse_and_validate() {
        let now = Instant::now();
        let t = parse_slots(
            slots_reply(&[(0, 8191, "b.example", 7001), (8192, 16383, "", 7000)]),
            "seed.example",
            now,
        )
        .unwrap();
        assert_eq!(t.owner(0).addr(), "b.example:7001");
        assert_eq!(t.owner(16383).addr(), "seed.example:7000");
        let addrs: Vec<String> = t.primaries.iter().map(Node::addr).collect();
        assert_eq!(addrs, ["b.example:7001", "seed.example:7000"]);
        assert_ne!(t.epoch, 0);
        // The same primaries in another order: the same epoch.
        let u = parse_slots(
            slots_reply(&[
                (0, 100, "seed.example", 7000),
                (101, 16383, "b.example", 7001),
            ]),
            "x",
            now,
        )
        .unwrap();
        assert_eq!(t.epoch, u.epoch);
        // A MOVED moves one slot.
        let mut m = t.clone();
        let c = Node {
            host: "c.example".into(),
            port: 7002,
        };
        m.moved(5, &c);
        assert_eq!(m.owner(5), &c);
        assert_eq!(m.owner(6).addr(), "b.example:7001");
        assert_eq!(m.epoch, t.epoch, "the primary list is CLUSTER SLOTS'");

        let err = |r: Resp| parse_slots(r, "seed", now).unwrap_err();
        assert!(err(slots_reply(&[(0, 100, "a", 1)])).contains("slot 101 is not covered"));
        assert!(
            err(slots_reply(&[(0, 16383, "a", 1), (5, 6, "b", 2)]))
                .contains("overlapping ranges at slot 5")
        );
        assert!(err(slots_reply(&[(0, 16383, "a", 0)])).contains("bad port 0"));
        assert!(err(slots_reply(&[(0, 16383, "a b", 1)])).contains("bad primary host"));
        assert!(err(slots_reply(&[(9, 3, "a", 1)])).contains("bad slot range"));
        assert!(err(Resp::Simple("OK".into())).contains("not an array"));
        let bad_port = Resp::Array(vec![Resp::Array(vec![
            Resp::Int(0),
            Resp::Int(16383),
            Resp::Array(vec![Resp::Bulk(b"a".to_vec()), Resp::Bulk(b"x".to_vec())]),
        ])]);
        assert!(err(bad_port).contains("no primary port"));
        assert!(err(bad_port_big()).contains("bad port 70000"));
    }

    fn bad_port_big() -> Resp {
        Resp::Array(vec![Resp::Array(vec![
            Resp::Int(0),
            Resp::Int(16383),
            Resp::Array(vec![Resp::Bulk(b"a".to_vec()), Resp::Int(70000)]),
        ])])
    }
}
