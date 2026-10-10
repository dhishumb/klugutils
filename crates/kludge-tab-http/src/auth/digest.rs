//! HTTP Digest authentication (RFC 7616): `qop=auth` (and RFC 2069's no
//! qop), algorithms `MD5`, `MD5-sess`, `SHA-256`, `SHA-256-sess`.
//!
//! The send goes out without credentials; a `401` carrying a
//! `WWW-Authenticate: Digest ...` challenge is answered once
//! ([`authorization`]) and the request sent again. With several
//! challenges (a server offering both) SHA-256 is preferred.

use md5::Md5;
use sha2::{Digest as _, Sha256};

/// One `WWW-Authenticate: Digest` challenge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Challenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    /// `MD5` (the default), `MD5-sess`, `SHA-256`, `SHA-256-sess`.
    pub algorithm: String,
    /// The `qop` options offered (`auth`, `auth-int`); empty = RFC 2069.
    pub qop: Vec<String>,
}

impl Challenge {
    fn sha256(&self) -> bool {
        self.algorithm.to_ascii_uppercase().starts_with("SHA-256")
    }
    fn sess(&self) -> bool {
        self.algorithm.to_ascii_lowercase().ends_with("-sess")
    }
    /// An algorithm this module computes.
    fn supported(&self) -> bool {
        matches!(
            self.algorithm.to_ascii_uppercase().as_str(),
            "MD5" | "MD5-SESS" | "SHA-256" | "SHA-256-SESS"
        )
    }
}

/// Split `k=v, k="v, w"` into pairs (quotes and `\` escapes honoured).
fn params(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i] == b' ' || b[i] == b',' || b[i] == b'\t') {
            i += 1;
        }
        let ks = i;
        while i < b.len() && b[i] != b'=' && b[i] != b',' {
            i += 1;
        }
        let key = s[ks..i].trim().to_ascii_lowercase();
        if i >= b.len() || b[i] != b'=' {
            if !key.is_empty() {
                out.push((key, String::new()));
            }
            continue;
        }
        i += 1;
        while i < b.len() && b[i] == b' ' {
            i += 1;
        }
        let mut val = String::new();
        if i < b.len() && b[i] == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                }
                let ch = s[i..].chars().next().unwrap_or(' ');
                val.push(ch);
                i += ch.len_utf8();
            }
            i += 1;
        } else {
            let vs = i;
            while i < b.len() && b[i] != b',' {
                i += 1;
            }
            val = s[vs..i].trim().to_string();
        }
        out.push((key, val));
    }
    out
}

/// The Digest challenges in `WWW-Authenticate` header values, the one to
/// answer first (SHA-256 before MD5; unknown algorithms dropped).
pub(crate) fn challenges(values: &[&str]) -> Vec<Challenge> {
    let mut out: Vec<Challenge> = Vec::new();
    for v in values {
        // One header may hold several schemes; split at each `Digest `.
        let lower = v.to_ascii_lowercase();
        let mut starts: Vec<usize> = lower.match_indices("digest ").map(|(i, _)| i).collect();
        starts.push(v.len());
        for w in starts.windows(2) {
            let body = &v[w[0] + "digest ".len()..w[1]];
            let mut c = Challenge {
                algorithm: "MD5".into(),
                ..Challenge::default()
            };
            for (k, val) in params(body) {
                match k.as_str() {
                    "realm" => c.realm = val,
                    "nonce" => c.nonce = val,
                    "opaque" => c.opaque = Some(val),
                    "algorithm" => c.algorithm = val,
                    "qop" => {
                        c.qop = val
                            .split(',')
                            .map(|q| q.trim().to_ascii_lowercase())
                            .filter(|q| !q.is_empty())
                            .collect()
                    }
                    _ => {}
                }
            }
            if !c.nonce.is_empty() && c.supported() {
                out.push(c);
            }
        }
    }
    out.sort_by_key(|c| !c.sha256());
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn h(sha256: bool, data: &str) -> String {
    if sha256 {
        hex(&Sha256::digest(data.as_bytes()))
    } else {
        hex(&Md5::digest(data.as_bytes()))
    }
}

/// The `response` value and the `Authorization` header answering `c` for
/// `method uri` with `cnonce` (nonce count 1).
pub(crate) fn authorization(
    c: &Challenge,
    user: &str,
    password: &str,
    method: &str,
    uri: &str,
    cnonce: &str,
) -> (String, String) {
    let sha = c.sha256();
    let nc = "00000001";
    let mut ha1 = h(sha, &format!("{user}:{}:{password}", c.realm));
    if c.sess() {
        ha1 = h(sha, &format!("{ha1}:{}:{cnonce}", c.nonce));
    }
    let ha2 = h(sha, &format!("{method}:{uri}"));
    let qop = c.qop.iter().any(|q| q == "auth").then_some("auth");
    let response = match qop {
        Some(q) => h(sha, &format!("{ha1}:{}:{nc}:{cnonce}:{q}:{ha2}", c.nonce)),
        None => h(sha, &format!("{ha1}:{}:{ha2}", c.nonce)),
    };
    let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut header = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm={}, response=\"{response}\"",
        q(user),
        q(&c.realm),
        q(&c.nonce),
        q(uri),
        c.algorithm
    );
    if let Some(qv) = qop {
        header.push_str(&format!(", qop={qv}, nc={nc}, cnonce=\"{}\"", q(cnonce)));
    }
    if let Some(o) = &c.opaque {
        header.push_str(&format!(", opaque=\"{}\"", q(o)));
    }
    (response, header)
}

/// A fresh client nonce (16 random bytes, hex).
pub(crate) fn cnonce() -> String {
    hex(crate::auth::random_bytes::<16>().as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7616 section 3.9.1: the same request answered with MD5 and
    /// with SHA-256.
    #[test]
    fn rfc_7616_vectors() {
        let header = r#"Digest realm="http-auth@example.org", qop="auth, auth-int", algorithm=SHA-256, nonce="7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v", opaque="FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS""#;
        let md5 = r#"Digest realm="http-auth@example.org", qop="auth, auth-int", algorithm=MD5, nonce="7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v", opaque="FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS""#;
        let cs = challenges(&[md5, header]);
        assert_eq!(cs.len(), 2);
        assert_eq!(cs[0].algorithm, "SHA-256", "SHA-256 answered first");
        assert_eq!(cs[0].qop, vec!["auth", "auth-int"]);
        let cn = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
        let (r, h) = authorization(
            &cs[0],
            "Mufasa",
            "Circle of Life",
            "GET",
            "/dir/index.html",
            cn,
        );
        assert_eq!(
            r,
            "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1"
        );
        assert!(h.starts_with("Digest username=\"Mufasa\", realm=\"http-auth@example.org\""));
        assert!(h.contains("qop=auth, nc=00000001, cnonce=\""));
        assert!(h.contains("opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\""));
        let (r, _) = authorization(
            &cs[1],
            "Mufasa",
            "Circle of Life",
            "GET",
            "/dir/index.html",
            cn,
        );
        assert_eq!(r, "8ca523f5e9506fed4657c9700eebdbec");
    }

    #[test]
    fn challenges_parse_quotes_schemes_and_skip_unknown() {
        let cs = challenges(&[
            r#"Basic realm="x", Digest realm="a, b", nonce="n\"1", qop=auth"#,
            r#"Digest realm="r", nonce="z", algorithm=SHA-512-256"#,
        ]);
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].realm, "a, b");
        assert_eq!(cs[0].nonce, "n\"1");
        assert_eq!(cs[0].algorithm, "MD5");
        // No qop: RFC 2069's response, no nc / cnonce in the header.
        let c = Challenge {
            realm: "r".into(),
            nonce: "n".into(),
            algorithm: "MD5".into(),
            ..Challenge::default()
        };
        let (_, h) = authorization(&c, "u", "p", "GET", "/", "c");
        assert!(!h.contains("nc="));
        // -sess hashes HA1 with the nonces.
        let s = Challenge {
            algorithm: "MD5-sess".into(),
            qop: vec!["auth".into()],
            ..c.clone()
        };
        assert_ne!(
            authorization(&s, "u", "p", "GET", "/", "c").0,
            authorization(
                &Challenge {
                    algorithm: "MD5".into(),
                    ..s.clone()
                },
                "u",
                "p",
                "GET",
                "/",
                "c"
            )
            .0
        );
    }
}
