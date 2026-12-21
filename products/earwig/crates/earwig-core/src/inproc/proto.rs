//! The interposer's wire format: one unix datagram per message, a fixed
//! 40-byte little-endian header and a payload. Written by
//! `interpose/earwig_interpose.c`, read here. Additive: a newer
//! interposer may add message kinds (skipped) or header flags (ignored).
//!
//! ```text
//! u32 magic "EWI1"   u8 version   u8 kind   u8 dir   u8 flags
//! u32 pid            u32 conn     i32 fd    u32 len
//! u64 offset         u64 ts_us
//! ```
//!
//! - `hello`: `u32 ppid, u32 flags, u32 protocol`, then the executable's
//!   path. Sent when the library loads, and by a forked child.
//! - `open`: `u8 role` (1 accepted, 2 connected, 3 found already open),
//!   then the local and the remote address, each `u8 family (4|6), u8 0,
//!   u16 port, 16 bytes address`.
//! - `data`: `dir` 0 = read by the program, 1 = written; `offset` is the
//!   number of bytes before these in that direction; the payload is the
//!   bytes, or none with the `skipped` flag (`len` bytes were sent from a
//!   file with `sendfile`).
//! - `close`: `u64 bytes read, u64 bytes written` over the connection.
//! - `drops`: `u64 messages, u64 bytes` the program dropped so far
//!   because earwig's buffer was full.
//! - `thread` (since earwig 0.11): `u64` the OS's id of the thread that
//!   writes on the connection from now on (`pthread_threadid_np`); sent
//!   before a write whenever that thread changes. An older earwig skips
//!   it; from an older interposer there is none, and calls are matched to
//!   incoming calls by time.
//!
//! A connection is `(pid, conn)`; `conn` counts from 1 per process.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// `"EWI1"`, little-endian.
pub const MAGIC: u32 = 0x3149_5745;
/// Protocol version this crate writes into the library and reads.
pub const VERSION: u8 = 1;
/// Header size.
pub const HEADER_LEN: usize = 40;
/// `data` flag: the bytes were not readable (sent from a file).
pub const FLAG_SKIPPED: u8 = 1;

/// How a connection became known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// The program accepted it (it is the server).
    Accepted,
    /// The program connected (it is the client).
    Connected,
    /// Already open when first used (inherited, or opened before the
    /// library loaded): who is the client is worked out from the bytes.
    Found,
}

/// Which way bytes went, from the program's side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    /// Read by the program.
    In,
    /// Written by the program.
    Out,
}

/// One decoded message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Hello {
        pid: u32,
        ppid: u32,
        exe: String,
        ts_us: u64,
    },
    Open {
        pid: u32,
        conn: u32,
        fd: i32,
        role: Role,
        local: SocketAddr,
        remote: SocketAddr,
        ts_us: u64,
    },
    Data {
        pid: u32,
        conn: u32,
        dir: Dir,
        offset: u64,
        /// Bytes, or empty with `skipped` set to how many were not seen.
        bytes: Vec<u8>,
        skipped: u64,
        ts_us: u64,
    },
    Close {
        pid: u32,
        conn: u32,
        bytes_in: u64,
        bytes_out: u64,
        ts_us: u64,
    },
    Drops {
        pid: u32,
        messages: u64,
        bytes: u64,
    },
    /// The thread that writes on a connection from now on.
    Thread {
        pid: u32,
        conn: u32,
        thread: u64,
        ts_us: u64,
    },
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn addr_at(b: &[u8], at: usize) -> Option<SocketAddr> {
    let family = *b.get(at)?;
    let port = u16_at(b, at + 2)?;
    let raw: [u8; 16] = b.get(at + 4..at + 20)?.try_into().ok()?;
    let ip = match family {
        4 => IpAddr::V4(Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3])),
        6 => {
            let v6 = Ipv6Addr::from(raw);
            // An IPv4 peer on a dual-stack socket: show it as IPv4.
            match v6.to_ipv4_mapped() {
                Some(v4) => IpAddr::V4(v4),
                None => IpAddr::V6(v6),
            }
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// Parse one datagram. `None` for anything malformed or unknown; never
/// panics.
pub fn parse(d: &[u8]) -> Option<Message> {
    if d.len() < HEADER_LEN || u32_at(d, 0)? != MAGIC {
        return None;
    }
    let kind = d[5];
    let dir = d[6];
    let flags = d[7];
    let pid = u32_at(d, 8)?;
    let conn = u32_at(d, 12)?;
    let fd = u32_at(d, 16)? as i32;
    let len = u32_at(d, 20)? as usize;
    let offset = u64_at(d, 24)?;
    let ts_us = u64_at(d, 32)?;
    let payload = &d[HEADER_LEN..];
    match kind {
        1 => {
            let ppid = u32_at(payload, 0)?;
            let exe = String::from_utf8_lossy(payload.get(12..)?).into_owned();
            Some(Message::Hello {
                pid,
                ppid,
                exe,
                ts_us,
            })
        }
        2 => {
            let role = match *payload.first()? {
                1 => Role::Accepted,
                2 => Role::Connected,
                _ => Role::Found,
            };
            Some(Message::Open {
                pid,
                conn,
                fd,
                role,
                local: addr_at(payload, 1)?,
                remote: addr_at(payload, 21)?,
                ts_us,
            })
        }
        3 => {
            let dir = if dir == 0 { Dir::In } else { Dir::Out };
            if flags & FLAG_SKIPPED != 0 {
                return Some(Message::Data {
                    pid,
                    conn,
                    dir,
                    offset,
                    bytes: Vec::new(),
                    skipped: len as u64,
                    ts_us,
                });
            }
            if payload.len() != len {
                return None;
            }
            Some(Message::Data {
                pid,
                conn,
                dir,
                offset,
                bytes: payload.to_vec(),
                skipped: 0,
                ts_us,
            })
        }
        4 => Some(Message::Close {
            pid,
            conn,
            bytes_in: u64_at(payload, 0)?,
            bytes_out: u64_at(payload, 8)?,
            ts_us,
        }),
        5 => Some(Message::Drops {
            pid,
            messages: u64_at(payload, 0)?,
            bytes: u64_at(payload, 8)?,
        }),
        6 => Some(Message::Thread {
            pid,
            conn,
            thread: u64_at(payload, 0).filter(|t| *t != 0)?,
            ts_us,
        }),
        _ => None,
    }
}

/// Build a datagram as the library does (tests and tools).
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn encode(
    kind: u8,
    pid: u32,
    conn: u32,
    dir: u8,
    flags: u8,
    offset: u64,
    len: u32,
    payload: &[u8],
) -> Vec<u8> {
    let mut v = Vec::with_capacity(HEADER_LEN + payload.len());
    v.extend_from_slice(&MAGIC.to_le_bytes());
    v.extend_from_slice(&[VERSION, kind, dir, flags]);
    v.extend_from_slice(&pid.to_le_bytes());
    v.extend_from_slice(&conn.to_le_bytes());
    v.extend_from_slice(&3i32.to_le_bytes());
    v.extend_from_slice(&len.to_le_bytes());
    v.extend_from_slice(&offset.to_le_bytes());
    v.extend_from_slice(&0u64.to_le_bytes());
    v.extend_from_slice(payload);
    v
}

/// An `open` payload (tests and tools).
#[doc(hidden)]
pub fn encode_open(role: u8, local: SocketAddr, remote: SocketAddr) -> Vec<u8> {
    let mut v = vec![role];
    for a in [local, remote] {
        let (family, raw) = match a.ip() {
            IpAddr::V4(ip) => {
                let mut r = [0u8; 16];
                r[..4].copy_from_slice(&ip.octets());
                (4u8, r)
            }
            IpAddr::V6(ip) => (6u8, ip.octets()),
        };
        v.push(family);
        v.push(0);
        v.extend_from_slice(&a.port().to_le_bytes());
        v.extend_from_slice(&raw);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_rejects_garbage() {
        let l: SocketAddr = "127.0.0.1:8000".parse().unwrap();
        let r: SocketAddr = "[::ffff:127.0.0.1]:51000".parse().unwrap();
        let open = encode(2, 42, 7, 0, 0, 0, 41, &encode_open(1, l, r));
        match parse(&open).unwrap() {
            Message::Open {
                pid,
                conn,
                role,
                local,
                remote,
                ..
            } => {
                assert_eq!((pid, conn, role), (42, 7, Role::Accepted));
                assert_eq!(local, l);
                assert_eq!(remote, "127.0.0.1:51000".parse::<SocketAddr>().unwrap());
            }
            m => panic!("{m:?}"),
        }
        let data = encode(3, 42, 7, 1, 0, 5, 3, b"abc");
        assert_eq!(
            parse(&data),
            Some(Message::Data {
                pid: 42,
                conn: 7,
                dir: Dir::Out,
                offset: 5,
                bytes: b"abc".to_vec(),
                skipped: 0,
                ts_us: 0
            })
        );
        // Length mismatch, short header, wrong magic, unknown kind.
        assert!(parse(&encode(3, 1, 1, 0, 0, 0, 9, b"abc")).is_none());
        assert!(parse(&data[..20]).is_none());
        let mut bad = data.clone();
        bad[0] ^= 1;
        assert!(parse(&bad).is_none());
        assert!(parse(&encode(99, 1, 1, 0, 0, 0, 0, b"")).is_none());
        let skipped = encode(3, 1, 1, 1, FLAG_SKIPPED, 10, 4096, b"");
        assert!(matches!(
            parse(&skipped),
            Some(Message::Data { skipped: 4096, .. })
        ));
        let mut hello = Vec::new();
        hello.extend_from_slice(&9u32.to_le_bytes());
        hello.extend_from_slice(&0u32.to_le_bytes());
        hello.extend_from_slice(&1u32.to_le_bytes());
        hello.extend_from_slice(b"/usr/local/bin/x");
        assert!(matches!(
            parse(&encode(1, 5, 0, 0, 0, 0, hello.len() as u32, &hello)),
            Some(Message::Hello { pid: 5, ppid: 9, ref exe, .. }) if exe == "/usr/local/bin/x"
        ));
        // The writing thread; a zero or short one is garbage.
        assert_eq!(
            parse(&encode(6, 42, 7, 1, 0, 0, 8, &77u64.to_le_bytes())),
            Some(Message::Thread {
                pid: 42,
                conn: 7,
                thread: 77,
                ts_us: 0
            })
        );
        assert!(parse(&encode(6, 42, 7, 1, 0, 0, 8, &0u64.to_le_bytes())).is_none());
        assert!(parse(&encode(6, 42, 7, 1, 0, 0, 4, &[1, 2, 3, 4])).is_none());
        // Random bytes never panic.
        let mut x: u32 = 12345;
        for n in 0..2000 {
            let mut v = Vec::new();
            for _ in 0..(n % 90) {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                v.push((x >> 16) as u8);
            }
            if v.len() >= 4 {
                v[..4].copy_from_slice(&MAGIC.to_le_bytes());
            }
            let _ = parse(&v);
        }
    }
}
