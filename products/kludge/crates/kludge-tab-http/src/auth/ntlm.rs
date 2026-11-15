//! NTLM over HTTP (MS-NLMP), NTLMv2 responses: type 1 (negotiate), type 2
//! (the server's challenge), type 3 (authenticate).
//!
//! The send goes out with `Authorization: NTLM <type 1>`; a `401` with
//! `WWW-Authenticate: NTLM <type 2>` is answered once with the type 3 and
//! the request sent again (the first response's body is read so the
//! keep-alive connection, which NTLM is bound to, goes back to the pool).
//!
//! The NT hash is MD4 (RFC 1320) of the UTF-16LE password. MD4 is not in
//! the tree, so it is here (~60 lines, checked against RFC 1320's test
//! suite); HMAC-MD5 is RFC 2104 over the `md-5` crate already in the tree.

use md5::{Digest as _, Md5};

const SIGNATURE: &[u8; 8] = b"NTLMSSP\0";
/// UNICODE | OEM | REQUEST_TARGET | NTLM | ALWAYS_SIGN |
/// EXTENDED_SESSIONSECURITY | 128 | 56.
pub(crate) const NEGOTIATE_FLAGS: u32 = 0xA008_8207;
const UNICODE: u32 = 0x0000_0001;

/// MD4 (RFC 1320).
pub(crate) fn md4(input: &[u8]) -> [u8; 16] {
    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    let mut s: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let f = |x: u32, y: u32, z: u32| (x & y) | (!x & z);
    let g = |x: u32, y: u32, z: u32| (x & y) | (x & z) | (y & z);
    let h = |x: u32, y: u32, z: u32| x ^ y ^ z;
    for block in msg.chunks(64) {
        let mut x = [0u32; 16];
        for (i, w) in x.iter_mut().enumerate() {
            *w = u32::from_le_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        let [mut a, mut b, mut c, mut d] = s;
        // Round 1.
        for &i in &[0usize, 4, 8, 12] {
            a = a.wrapping_add(f(b, c, d)).wrapping_add(x[i]).rotate_left(3);
            d = d
                .wrapping_add(f(a, b, c))
                .wrapping_add(x[i + 1])
                .rotate_left(7);
            c = c
                .wrapping_add(f(d, a, b))
                .wrapping_add(x[i + 2])
                .rotate_left(11);
            b = b
                .wrapping_add(f(c, d, a))
                .wrapping_add(x[i + 3])
                .rotate_left(19);
        }
        // Round 2.
        const K2: u32 = 0x5a82_7999;
        for &i in &[0usize, 1, 2, 3] {
            a = a
                .wrapping_add(g(b, c, d))
                .wrapping_add(x[i])
                .wrapping_add(K2)
                .rotate_left(3);
            d = d
                .wrapping_add(g(a, b, c))
                .wrapping_add(x[i + 4])
                .wrapping_add(K2)
                .rotate_left(5);
            c = c
                .wrapping_add(g(d, a, b))
                .wrapping_add(x[i + 8])
                .wrapping_add(K2)
                .rotate_left(9);
            b = b
                .wrapping_add(g(c, d, a))
                .wrapping_add(x[i + 12])
                .wrapping_add(K2)
                .rotate_left(13);
        }
        // Round 3.
        const K3: u32 = 0x6ed9_eba1;
        for &i in &[0usize, 2, 1, 3] {
            a = a
                .wrapping_add(h(b, c, d))
                .wrapping_add(x[i])
                .wrapping_add(K3)
                .rotate_left(3);
            d = d
                .wrapping_add(h(a, b, c))
                .wrapping_add(x[i + 8])
                .wrapping_add(K3)
                .rotate_left(9);
            c = c
                .wrapping_add(h(d, a, b))
                .wrapping_add(x[i + 4])
                .wrapping_add(K3)
                .rotate_left(11);
            b = b
                .wrapping_add(h(c, d, a))
                .wrapping_add(x[i + 12])
                .wrapping_add(K3)
                .rotate_left(15);
        }
        s[0] = s[0].wrapping_add(a);
        s[1] = s[1].wrapping_add(b);
        s[2] = s[2].wrapping_add(c);
        s[3] = s[3].wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (i, w) in s.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// HMAC-MD5 (RFC 2104).
pub(crate) fn hmac_md5(key: &[u8], msg: &[u8]) -> [u8; 16] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..16].copy_from_slice(&Md5::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let inner = Md5::new().chain_update(ipad).chain_update(msg).finalize();
    Md5::new()
        .chain_update(opad)
        .chain_update(inner)
        .finalize()
        .into()
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// The NT hash: MD4 of the UTF-16LE password.
pub(crate) fn nt_hash(password: &str) -> [u8; 16] {
    md4(&utf16le(password))
}

/// NTOWFv2: HMAC-MD5 over the NT hash of `USER` (uppercased) + `domain`.
pub(crate) fn ntowf_v2(user: &str, password: &str, domain: &str) -> [u8; 16] {
    let who = format!("{}{domain}", user.to_uppercase());
    hmac_md5(&nt_hash(password), &utf16le(&who))
}

/// The type 1 (negotiate) message: no domain or workstation sent.
pub(crate) fn negotiate() -> Vec<u8> {
    let mut m = Vec::with_capacity(32);
    m.extend_from_slice(SIGNATURE);
    m.extend_from_slice(&1u32.to_le_bytes());
    m.extend_from_slice(&NEGOTIATE_FLAGS.to_le_bytes());
    m.extend_from_slice(&[0u8; 16]);
    m
}

/// What a type 2 (challenge) message carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChallengeMsg {
    pub flags: u32,
    pub server_challenge: [u8; 8],
    pub target_info: Vec<u8>,
}

fn secbuf(m: &[u8], at: usize) -> Option<&[u8]> {
    let len = u16::from_le_bytes([*m.get(at)?, *m.get(at + 1)?]) as usize;
    let off = u32::from_le_bytes(m.get(at + 4..at + 8)?.try_into().ok()?) as usize;
    if len == 0 {
        return Some(&[]);
    }
    m.get(off..off.checked_add(len)?)
}

/// Parse a type 2 message.
pub(crate) fn parse_challenge(m: &[u8]) -> Result<ChallengeMsg, String> {
    if m.len() < 32 || &m[..8] != SIGNATURE {
        return Err("not an NTLM message".into());
    }
    if u32::from_le_bytes(m[8..12].try_into().unwrap_or_default()) != 2 {
        return Err("not an NTLM challenge (type 2)".into());
    }
    let flags = u32::from_le_bytes(m[20..24].try_into().unwrap_or_default());
    let mut server_challenge = [0u8; 8];
    server_challenge.copy_from_slice(&m[24..32]);
    let target_info = if m.len() >= 48 {
        secbuf(m, 40)
            .ok_or("the challenge's target info is out of bounds")?
            .to_vec()
    } else {
        Vec::new()
    };
    Ok(ChallengeMsg {
        flags,
        server_challenge,
        target_info,
    })
}

/// The NTLMv2 responses: `(LMv2, NTv2)` for `ch` with the client
/// challenge `cc` and the time `filetime` (100 ns since 1601).
pub(crate) fn responses(
    ch: &ChallengeMsg,
    user: &str,
    password: &str,
    domain: &str,
    cc: [u8; 8],
    filetime: u64,
) -> (Vec<u8>, Vec<u8>) {
    let key = ntowf_v2(user, password, domain);
    let mut temp = vec![1u8, 1, 0, 0, 0, 0, 0, 0];
    temp.extend_from_slice(&filetime.to_le_bytes());
    temp.extend_from_slice(&cc);
    temp.extend_from_slice(&[0u8; 4]);
    temp.extend_from_slice(&ch.target_info);
    temp.extend_from_slice(&[0u8; 4]);
    let mut msg = ch.server_challenge.to_vec();
    msg.extend_from_slice(&temp);
    let proof = hmac_md5(&key, &msg);
    let mut nt = proof.to_vec();
    nt.extend_from_slice(&temp);
    let mut lm_msg = ch.server_challenge.to_vec();
    lm_msg.extend_from_slice(&cc);
    let mut lm = hmac_md5(&key, &lm_msg).to_vec();
    lm.extend_from_slice(&cc);
    (lm, nt)
}

/// The type 3 (authenticate) message. `user` may be `DOMAIN\user`; an
/// explicit `domain` wins over that.
pub(crate) fn authenticate(
    ch: &ChallengeMsg,
    user: &str,
    password: &str,
    domain: &str,
    cc: [u8; 8],
    filetime: u64,
) -> Vec<u8> {
    let (dom, user) = match (domain.is_empty(), user.split_once('\\')) {
        (true, Some((d, u))) => (d.to_string(), u.to_string()),
        _ => (domain.to_string(), user.to_string()),
    };
    let (lm, nt) = responses(ch, &user, password, &dom, cc, filetime);
    let fields: [Vec<u8>; 5] = [lm, nt, utf16le(&dom), utf16le(&user), utf16le("KLUDGE")];
    const HEADER: usize = 64;
    let mut m = Vec::with_capacity(HEADER + fields.iter().map(Vec::len).sum::<usize>());
    m.extend_from_slice(SIGNATURE);
    m.extend_from_slice(&3u32.to_le_bytes());
    // Payload order: domain, user, workstation, LM, NT.
    let order = [2usize, 3, 4, 0, 1];
    let mut offsets = [0usize; 5];
    let mut at = HEADER;
    for &i in &order {
        offsets[i] = at;
        at += fields[i].len();
    }
    for i in 0..5 {
        let len = fields[i].len() as u16;
        m.extend_from_slice(&len.to_le_bytes());
        m.extend_from_slice(&len.to_le_bytes());
        m.extend_from_slice(&(offsets[i] as u32).to_le_bytes());
    }
    // The session key: none.
    m.extend_from_slice(&[0, 0, 0, 0]);
    m.extend_from_slice(&(at as u32).to_le_bytes());
    let flags = (ch.flags & NEGOTIATE_FLAGS) | UNICODE;
    m.extend_from_slice(&flags.to_le_bytes());
    for &i in &order {
        m.extend_from_slice(&fields[i]);
    }
    m
}

/// Now as a Windows FILETIME (100 ns ticks since 1601-01-01).
pub(crate) fn filetime_now() -> u64 {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (unix.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(unix.subsec_nanos() / 100)
}

/// The `NTLM <base64>` token in `WWW-Authenticate` values, decoded.
pub(crate) fn challenge_in(values: &[&str]) -> Option<Vec<u8>> {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    values.iter().find_map(|v| {
        let rest = v.trim();
        let tok = rest
            .strip_prefix("NTLM ")
            .or_else(|| rest.strip_prefix("ntlm "))?;
        B64.decode(tok.trim()).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hx(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn md4_rfc_1320_suite() {
        let cases = [
            ("", "31d6cfe0d16ae931b73c59d7e0c089c0"),
            ("a", "bde52cb31de33e46245e05fbdbd6fb24"),
            ("abc", "a448017aaf21d8525fc10ae87aa6729d"),
            ("message digest", "d9130a8164549fe818874806e1c7014b"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "d79e1c308aa5bbcdeea8ed63df412da9",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "e33b4ddc9c38f2199c3e7b164fcc0536",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(hx(&md4(input.as_bytes())), want, "md4({input:?})");
        }
    }

    #[test]
    fn hmac_md5_rfc_2104_vector() {
        assert_eq!(
            hx(&hmac_md5(b"Jefe", b"what do ya want for nothing?")),
            "750c783e6ab0b503eaa86e310a5db738"
        );
    }

    /// MS-NLMP 4.2.2 / 4.2.4: User / Domain / Password, server challenge
    /// 0123456789abcdef, client challenge aa..aa, time 0, target info
    /// `Domain` / `Server`.
    #[test]
    fn ms_nlmp_ntlmv2_vectors() {
        assert_eq!(hx(&nt_hash("Password")), "a4f49c406510bdcab6824ee7c30fd852");
        assert_eq!(
            hx(&ntowf_v2("User", "Password", "Domain")),
            "0c868a403bfd7a93a3001ef22ef02e3f"
        );
        let mut info = Vec::new();
        for (id, v) in [(2u16, "Domain"), (1u16, "Server")] {
            let b = utf16le(v);
            info.extend_from_slice(&id.to_le_bytes());
            info.extend_from_slice(&(b.len() as u16).to_le_bytes());
            info.extend_from_slice(&b);
        }
        info.extend_from_slice(&[0, 0, 0, 0]);
        let ch = ChallengeMsg {
            flags: 0xe28a_8233,
            server_challenge: [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef],
            target_info: info,
        };
        let (lm, nt) = responses(&ch, "User", "Password", "Domain", [0xaa; 8], 0);
        assert_eq!(hx(&lm), "86c35097ac9cec102554764a57cccc19aaaaaaaaaaaaaaaa");
        assert_eq!(hx(&nt[..16]), "68cd0ab851e51c96aabc927bebef6a1c");
    }

    #[test]
    fn type_1_2_3_messages() {
        let t1 = negotiate();
        assert_eq!(t1.len(), 32);
        assert_eq!(&t1[..8], b"NTLMSSP\0");
        assert_eq!(hx(&t1[8..16]), "01000000078208a0");
        // A type 2 as a server builds it: target name "SRV", target info.
        let info = [2u8, 0, 4, 0, b'D', 0, b'M', 0, 0, 0, 0, 0];
        let name = utf16le("SRV");
        let mut t2 = Vec::new();
        t2.extend_from_slice(b"NTLMSSP\0");
        t2.extend_from_slice(&2u32.to_le_bytes());
        t2.extend_from_slice(&(name.len() as u16).to_le_bytes());
        t2.extend_from_slice(&(name.len() as u16).to_le_bytes());
        t2.extend_from_slice(&56u32.to_le_bytes());
        t2.extend_from_slice(&0xa289_8205u32.to_le_bytes());
        t2.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        t2.extend_from_slice(&[0u8; 8]);
        t2.extend_from_slice(&(info.len() as u16).to_le_bytes());
        t2.extend_from_slice(&(info.len() as u16).to_le_bytes());
        t2.extend_from_slice(&((56 + name.len()) as u32).to_le_bytes());
        t2.extend_from_slice(&[6, 1, 0, 0, 0, 0, 0, 15]);
        t2.extend_from_slice(&name);
        t2.extend_from_slice(&info);
        let ch = parse_challenge(&t2).unwrap();
        assert_eq!(ch.server_challenge, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(ch.target_info, info);
        assert!(parse_challenge(&t1).is_err());
        assert!(parse_challenge(b"junk").is_err());
        // The type 3: its buffers point at what they name.
        let t3 = authenticate(&ch, "CORP\\ada", "pw", "", [9; 8], 42);
        assert_eq!(&t3[..12], b"NTLMSSP\0\x03\0\0\0");
        let field = |at: usize| secbuf(&t3, at).unwrap().to_vec();
        assert_eq!(field(28), utf16le("CORP"), "domain from DOMAIN\\user");
        assert_eq!(field(36), utf16le("ada"));
        assert_eq!(field(44), utf16le("KLUDGE"));
        let (lm, nt) = responses(&ch, "ada", "pw", "CORP", [9; 8], 42);
        assert_eq!(field(12), lm);
        assert_eq!(field(20), nt);
        let flags = u32::from_le_bytes(t3[60..64].try_into().unwrap());
        assert_eq!(flags & UNICODE, UNICODE);
        // An explicit domain wins.
        let t3 = authenticate(&ch, "CORP\\ada", "pw", "OTHER", [9; 8], 42);
        assert_eq!(secbuf(&t3, 28).unwrap(), utf16le("OTHER").as_slice());
    }

    #[test]
    fn the_challenge_header_decodes() {
        use base64::{Engine, engine::general_purpose::STANDARD as B64};
        let tok = B64.encode(b"NTLMSSP\0abc");
        let v = format!("NTLM {tok}");
        assert_eq!(
            challenge_in(&["Negotiate", &v]).unwrap(),
            b"NTLMSSP\0abc".to_vec()
        );
        assert!(challenge_in(&["NTLM"]).is_none());
    }
}
