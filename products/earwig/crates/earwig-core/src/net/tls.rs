//! TLS ClientHello: the server name (SNI) and ALPN protocols a client
//! asks for, read from the first bytes it sends. Nothing is decrypted.

/// Bytes of a client's stream earwig looks at for a ClientHello.
pub const MAX_HELLO: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hello {
    /// Not enough bytes yet.
    NeedMore,
    /// This is not a TLS ClientHello (or it is malformed).
    NotTls,
    Found {
        sni: Option<String>,
        alpn: Vec<String>,
    },
}

/// Does the start of a client's stream look like a TLS handshake record?
pub fn looks_like_tls(b: &[u8]) -> bool {
    b.len() >= 3 && b[0] == 0x16 && b[1] == 0x03 && b[2] <= 0x04
}

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

/// Parse the ClientHello at the start of a client's stream. Handles a
/// hello split over several TLS records.
pub fn client_hello(stream: &[u8]) -> Hello {
    let stream = &stream[..stream.len().min(MAX_HELLO)];
    // Gather handshake bytes from consecutive handshake records.
    let mut hs = Vec::new();
    let mut at = 0;
    let need: Option<usize> = loop {
        if stream.len() < at + 5 {
            break None;
        }
        if !looks_like_tls(&stream[at..]) {
            return Hello::NotTls;
        }
        let Some(len) = be16(stream, at + 3) else {
            return Hello::NotTls;
        };
        if len == 0 {
            return Hello::NotTls;
        }
        let Some(body) = stream.get(at + 5..at + 5 + len) else {
            break None;
        };
        hs.extend_from_slice(body);
        at += 5 + len;
        if hs.len() >= 4 {
            if hs[0] != 0x01 {
                return Hello::NotTls;
            }
            let total =
                4 + ((usize::from(hs[1]) << 16) | (usize::from(hs[2]) << 8) | usize::from(hs[3]));
            if total > MAX_HELLO {
                return Hello::NotTls;
            }
            if hs.len() >= total {
                break Some(total);
            }
        }
    };
    let Some(total) = need else {
        return if stream.len() >= MAX_HELLO {
            Hello::NotTls
        } else {
            Hello::NeedMore
        };
    };
    parse_hello_body(&hs[4..total]).unwrap_or(Hello::NotTls)
}

fn parse_hello_body(b: &[u8]) -> Option<Hello> {
    // version(2) random(32)
    let mut at = 34;
    let sid = usize::from(*b.get(at)?);
    at += 1 + sid;
    let suites = be16(b, at)?;
    at += 2 + suites;
    let comp = usize::from(*b.get(at)?);
    at += 1 + comp;
    if at == b.len() {
        // No extensions at all (very old clients).
        return Some(Hello::Found {
            sni: None,
            alpn: Vec::new(),
        });
    }
    let ext_len = be16(b, at)?;
    at += 2;
    let exts = b.get(at..at + ext_len)?;
    let mut sni = None;
    let mut alpn = Vec::new();
    let mut i = 0;
    while i + 4 <= exts.len() {
        let typ = be16(exts, i)?;
        let len = be16(exts, i + 2)?;
        let data = exts.get(i + 4..i + 4 + len)?;
        i += 4 + len;
        match typ {
            0 => {
                // server_name list: len(2), then (type(1), len(2), name)
                let list = data.get(2..2 + be16(data, 0)?)?;
                let mut j = 0;
                while j + 3 <= list.len() {
                    let nlen = be16(list, j + 1)?;
                    let name = list.get(j + 3..j + 3 + nlen)?;
                    if list[j] == 0 && sni.is_none() {
                        sni = hostname(name);
                    }
                    j += 3 + nlen;
                }
            }
            16 => {
                let list = data.get(2..2 + be16(data, 0)?)?;
                let mut j = 0;
                while j < list.len() {
                    let plen = usize::from(list[j]);
                    let p = list.get(j + 1..j + 1 + plen)?;
                    if alpn.len() < 8 {
                        alpn.push(String::from_utf8_lossy(p).into_owned());
                    }
                    j += 1 + plen;
                }
            }
            _ => {}
        }
    }
    Some(Hello::Found { sni, alpn })
}

/// A plausible DNS hostname, lowercased; `None` otherwise.
fn hostname(b: &[u8]) -> Option<String> {
    if b.is_empty() || b.len() > 253 {
        return None;
    }
    if !b
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'-' || *c == b'_')
    {
        return None;
    }
    Some(String::from_utf8_lossy(b).to_ascii_lowercase())
}

#[cfg(test)]
pub(crate) mod fixtures {
    /// A minimal well-formed ClientHello for `sni`.
    pub(crate) fn hello(sni: &str) -> Vec<u8> {
        let mut body = vec![0x03, 0x03];
        body.extend_from_slice(&[7u8; 32]);
        body.push(0); // session id
        body.extend_from_slice(&[0, 2, 0x13, 0x01]); // one suite
        body.extend_from_slice(&[1, 0]); // null compression
        let mut ext = Vec::new();
        let name = sni.as_bytes();
        ext.extend_from_slice(&[0, 0]);
        ext.extend_from_slice(&((name.len() + 5) as u16).to_be_bytes());
        ext.extend_from_slice(&((name.len() + 3) as u16).to_be_bytes());
        ext.push(0);
        ext.extend_from_slice(&(name.len() as u16).to_be_bytes());
        ext.extend_from_slice(name);
        body.extend_from_slice(&(ext.len() as u16).to_be_bytes());
        body.extend_from_slice(&ext);
        let mut hs = vec![1, 0, (body.len() >> 8) as u8, body.len() as u8];
        hs.extend_from_slice(&body);
        let mut rec = vec![0x16, 0x03, 0x01];
        rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
        rec.extend_from_slice(&hs);
        rec
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURL: &[u8] = include_bytes!("../../tests/fixtures/tls_clienthello.bin");

    #[test]
    fn real_curl_client_hello() {
        // curl 8.7.1 (LibreSSL) connecting to s3.us-west-2.amazonaws.com.
        assert!(looks_like_tls(CURL));
        assert_eq!(
            client_hello(CURL),
            Hello::Found {
                sni: Some("s3.us-west-2.amazonaws.com".into()),
                alpn: vec!["h2".into(), "http/1.1".into()],
            }
        );
    }

    #[test]
    fn split_across_segments_and_records() {
        for n in 0..CURL.len() {
            assert_eq!(client_hello(&CURL[..n]), Hello::NeedMore, "prefix {n}");
        }
        // The same handshake split into two TLS records.
        let hs = &CURL[5..];
        let (a, b) = hs.split_at(100);
        let mut two = vec![0x16, 0x03, 0x01];
        two.extend_from_slice(&(a.len() as u16).to_be_bytes());
        two.extend_from_slice(a);
        two.extend_from_slice(&[0x16, 0x03, 0x01]);
        two.extend_from_slice(&(b.len() as u16).to_be_bytes());
        two.extend_from_slice(b);
        assert!(
            matches!(client_hello(&two), Hello::Found { sni: Some(s), .. } if s == "s3.us-west-2.amazonaws.com")
        );
    }

    #[test]
    fn built_hello_and_non_tls() {
        assert!(
            matches!(client_hello(&fixtures::hello("API.Example.com")), Hello::Found { sni: Some(s), .. } if s == "api.example.com")
        );
        assert_eq!(client_hello(b"GET / HTTP/1.1\r\n"), Hello::NotTls);
        assert_eq!(client_hello(&[0x16, 0x03, 0x01, 0, 0]), Hello::NotTls);
        // A server hello (type 2) is not a client hello.
        let mut h = fixtures::hello("x.y");
        h[5] = 2;
        assert_eq!(client_hello(&h), Hello::NotTls);
    }

    #[test]
    fn corrupted_hellos_never_panic() {
        for i in 0..CURL.len() {
            for v in [0u8, 0x01, 0x7f, 0xff] {
                let mut m = CURL.to_vec();
                m[i] = v;
                let _ = client_hello(&m);
            }
        }
        // A record claiming a huge handshake is rejected, not awaited.
        let mut m = CURL.to_vec();
        m[6] = 0xff;
        assert_eq!(client_hello(&m), Hello::NotTls);
        // Garbage SNI bytes give no name.
        let mut h = fixtures::hello("bad\u{1}name");
        let _ = client_hello(&h);
        h.truncate(h.len() - 3);
        let _ = client_hello(&h);
    }
}
