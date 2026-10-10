//! AWS Signature Version 4, over `sha2`. Shared by the Cloud tab (S3,
//! DynamoDB, the ElastiCache IAM token) and the HTTP tab (its `AWS SigV4`
//! auth type); moved here from `kludge-tab-cloud/src/auth/sigv4.rs`,
//! which re-exports it, so tab crates still never depend on each other.
//!
//! No `hmac` crate (it is not in the tree): HMAC-SHA256 is the RFC 2104
//! construction below, ~15 lines. [`sign`] produces the `Authorization`
//! header form, [`presign`] the query-string form (the ElastiCache IAM
//! auth token is one, [`elasticache_token`]). Both are checked against
//! the AWS SigV4 test suite byte for byte (see the tests).
//!
//! What the caller hands in is already canonical where AWS leaves it to
//! the service: `path` is the encoded URI path (S3 encodes each key
//! segment once; other services the same, and nothing here re-encodes
//! it), `query` is raw pairs (encoded and sorted here), `headers` are
//! the extra headers to sign besides `host`, `x-amz-date` and
//! `x-amz-security-token` (added here).

use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// `sha256("")`, the payload hash of a request with no body.
pub const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

const ALGORITHM: &str = "AWS4-HMAC-SHA256";

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 15) as usize] as char);
    }
    s
}

/// Lowercase hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// HMAC-SHA256 (RFC 2104): a 64-byte block, keys longer than a block
/// hashed first.
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let inner = Sha256::new()
        .chain_update(ipad)
        .chain_update(msg)
        .finalize();
    Sha256::new()
        .chain_update(opad)
        .chain_update(inner)
        .finalize()
        .into()
}

/// SigV4 URI encoding: every byte but `A-Z a-z 0-9 - . _ ~` becomes
/// `%XX` (uppercase); `/` is kept when `keep_slash` (a path).
pub fn uri_encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
        if unreserved || (keep_slash && b == b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A signing time: `YYYYMMDD` and `YYYYMMDDTHHMMSSZ`, UTC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmzTime {
    pub date: String,
    pub stamp: String,
}

impl AmzTime {
    /// The time `t` (UTC, whole seconds).
    pub fn at(t: SystemTime) -> Self {
        let secs = t
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0) as i64;
        let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        let (y, m, d) = civil_from_days(days);
        let (hh, mm, ss) = (rem / 3600, rem % 3600 / 60, rem % 60);
        let date = format!("{y:04}{m:02}{d:02}");
        let stamp = format!("{date}T{hh:02}{mm:02}{ss:02}Z");
        Self { date, stamp }
    }

    /// Parse `YYYYMMDDTHHMMSSZ` (the test suite's times).
    pub fn parse(stamp: &str) -> Option<Self> {
        let ok = stamp.len() == 16
            && stamp.as_bytes()[8] == b'T'
            && stamp.ends_with('Z')
            && stamp[..8].bytes().all(|b| b.is_ascii_digit())
            && stamp[9..15].bytes().all(|b| b.is_ascii_digit());
        ok.then(|| Self {
            date: stamp[..8].to_string(),
            stamp: stamp.to_string(),
        })
    }
}

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's
/// `civil_from_days`.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// The keys a request is signed with. No `Debug`: the secret never
/// reaches a log line.
#[derive(Clone, Copy)]
pub struct Key<'a> {
    pub access_key_id: &'a str,
    pub secret_access_key: &'a str,
    pub session_token: Option<&'a str>,
}

/// One request to sign.
#[derive(Clone, Debug)]
pub struct Request<'a> {
    pub method: &'a str,
    /// `host[:port]`, as the `Host` header will say.
    pub host: &'a str,
    /// The encoded URI path (`/` for none).
    pub path: &'a str,
    /// Raw (unencoded) query pairs, any order.
    pub query: Vec<(String, String)>,
    /// Extra headers to sign (`content-type`, `x-amz-target`, ...).
    pub headers: Vec<(String, String)>,
    /// Hex SHA-256 of the body, or `UNSIGNED-PAYLOAD` (S3).
    pub payload_hash: String,
}

/// What [`sign`] produced.
#[derive(Clone, Debug)]
pub struct Signed {
    /// Headers to add to the request: `x-amz-date`, the session token
    /// when there is one, and `authorization`.
    pub headers: Vec<(String, String)>,
    pub canonical_request: String,
    pub string_to_sign: String,
    pub signature: String,
}

/// What [`presign`] produced.
#[derive(Clone, Debug)]
pub struct Presigned {
    /// The whole query string, canonical order, `X-Amz-Signature` last.
    pub query: String,
    pub canonical_request: String,
    pub string_to_sign: String,
    pub signature: String,
}

/// The canonical query string: each name and value encoded, sorted by
/// name then value, `&`-joined.
pub fn canonical_query(query: &[(String, String)]) -> String {
    let mut pairs: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (uri_encode(k, false), uri_encode(v, false)))
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Canonical headers (`name:value\n` each, sorted, names lowercased,
/// values trimmed with inner runs of spaces collapsed, duplicates
/// comma-joined) and the signed-headers list.
fn canonical_headers(headers: &[(String, String)]) -> (String, String) {
    let mut merged: Vec<(String, String)> = Vec::new();
    let mut sorted: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| {
            (
                k.trim().to_ascii_lowercase(),
                v.split_whitespace().collect::<Vec<_>>().join(" "),
            )
        })
        .collect();
    // Stable: duplicate names keep their order.
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (k, v) in sorted {
        match merged.last_mut() {
            Some((lk, lv)) if *lk == k => {
                lv.push(',');
                lv.push_str(&v);
            }
            _ => merged.push((k, v)),
        }
    }
    let text = merged.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let names = merged
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    (text, names)
}

fn scope(t: &AmzTime, region: &str, service: &str) -> String {
    format!("{}/{region}/{service}/aws4_request", t.date)
}

/// The signing key for `date` / `region` / `service`.
pub fn signing_key(secret: &str, date: &str, region: &str, service: &str) -> [u8; 32] {
    let k = hmac_sha256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let k = hmac_sha256(&k, region.as_bytes());
    let k = hmac_sha256(&k, service.as_bytes());
    hmac_sha256(&k, b"aws4_request")
}

fn string_to_sign(t: &AmzTime, scope: &str, canonical: &str) -> String {
    format!(
        "{ALGORITHM}\n{}\n{scope}\n{}",
        t.stamp,
        sha256_hex(canonical.as_bytes())
    )
}

/// Sign `req` in the `Authorization` header form.
pub fn sign(key: Key<'_>, region: &str, service: &str, req: &Request<'_>, t: &AmzTime) -> Signed {
    let mut headers = req.headers.clone();
    headers.push(("host".into(), req.host.into()));
    headers.push(("x-amz-date".into(), t.stamp.clone()));
    if let Some(tok) = key.session_token {
        headers.push(("x-amz-security-token".into(), tok.into()));
    }
    let (canon_headers, signed_names) = canonical_headers(&headers);
    let canonical_request = format!(
        "{}\n{}\n{}\n{canon_headers}\n{signed_names}\n{}",
        req.method,
        req.path,
        canonical_query(&req.query),
        req.payload_hash
    );
    let scope = scope(t, region, service);
    let sts = string_to_sign(t, &scope, &canonical_request);
    let signature = hex(&hmac_sha256(
        &signing_key(key.secret_access_key, &t.date, region, service),
        sts.as_bytes(),
    ));
    let mut out = vec![("x-amz-date".to_string(), t.stamp.clone())];
    if let Some(tok) = key.session_token {
        out.push(("x-amz-security-token".into(), tok.into()));
    }
    out.push((
        "authorization".into(),
        format!(
            "{ALGORITHM} Credential={}/{scope}, SignedHeaders={signed_names}, Signature={signature}",
            key.access_key_id
        ),
    ));
    Signed {
        headers: out,
        canonical_request,
        string_to_sign: sts,
        signature,
    }
}

/// Sign `req` in the query-string form, valid for `expires` seconds.
/// The session token (when there is one) is part of the signed query.
pub fn presign(
    key: Key<'_>,
    region: &str,
    service: &str,
    req: &Request<'_>,
    t: &AmzTime,
    expires: u64,
) -> Presigned {
    let mut headers = req.headers.clone();
    headers.push(("host".into(), req.host.into()));
    let (canon_headers, signed_names) = canonical_headers(&headers);
    let scope = scope(t, region, service);
    let mut query = req.query.clone();
    query.push(("X-Amz-Algorithm".into(), ALGORITHM.into()));
    query.push((
        "X-Amz-Credential".into(),
        format!("{}/{scope}", key.access_key_id),
    ));
    query.push(("X-Amz-Date".into(), t.stamp.clone()));
    query.push(("X-Amz-Expires".into(), expires.to_string()));
    query.push(("X-Amz-SignedHeaders".into(), signed_names.clone()));
    if let Some(tok) = key.session_token {
        query.push(("X-Amz-Security-Token".into(), tok.into()));
    }
    let cq = canonical_query(&query);
    let canonical_request = format!(
        "{}\n{}\n{cq}\n{canon_headers}\n{signed_names}\n{}",
        req.method, req.path, req.payload_hash
    );
    let sts = string_to_sign(t, &scope, &canonical_request);
    let signature = hex(&hmac_sha256(
        &signing_key(key.secret_access_key, &t.date, region, service),
        sts.as_bytes(),
    ));
    Presigned {
        query: format!("{cq}&X-Amz-Signature={signature}"),
        canonical_request,
        string_to_sign: sts,
        signature,
    }
}

/// How long an ElastiCache IAM auth token is valid (AWS's fixed 15 min).
pub const ELASTICACHE_TOKEN_SECS: u64 = 900;

/// The ElastiCache / MemoryDB IAM auth token for `user` on `cache` (the
/// replication group or serverless cache name): a presigned `connect`
/// URL without its scheme, used as the `AUTH` password.
pub fn elasticache_token(
    key: Key<'_>,
    region: &str,
    cache: &str,
    user: &str,
    serverless: bool,
    t: &AmzTime,
) -> String {
    let mut query = vec![
        ("Action".to_string(), "connect".to_string()),
        ("User".to_string(), user.to_string()),
    ];
    if serverless {
        query.push(("ResourceType".into(), "ServerlessCache".into()));
    }
    let req = Request {
        method: "GET",
        host: cache,
        path: "/",
        query,
        headers: Vec::new(),
        payload_hash: EMPTY_SHA256.into(),
    };
    let p = presign(key, region, "elasticache", &req, t, ELASTICACHE_TOKEN_SECS);
    format!("{cache}/?{}", p.query)
}

#[cfg(test)]
mod tests {
    //! The AWS SigV4 test suite (`aws-sig-v4-test-suite`, as shipped in
    //! awslabs/aws-c-auth `tests/aws-signing-test-suite/v4` and botocore
    //! `tests/unit/auth/aws4_testsuite`): credentials `AKIDEXAMPLE`,
    //! region `us-east-1`, service `service`, `20150830T123600Z`. Each
    //! test compares the canonical request, the string to sign and the
    //! signature byte for byte with the suite's files.
    use super::*;

    const SECRET: &str = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";

    fn key() -> Key<'static> {
        Key {
            access_key_id: "AKIDEXAMPLE",
            secret_access_key: SECRET,
            session_token: None,
        }
    }

    fn t() -> AmzTime {
        AmzTime::parse("20150830T123600Z").unwrap()
    }

    fn req<'a>(method: &'a str, query: &[(&str, &str)]) -> Request<'a> {
        Request {
            method,
            host: "example.amazonaws.com",
            path: "/",
            query: query
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            headers: Vec::new(),
            payload_hash: EMPTY_SHA256.into(),
        }
    }

    fn check(s: &Signed, creq: &str, sts: &str, sig: &str) {
        assert_eq!(s.canonical_request, creq);
        assert_eq!(s.string_to_sign, sts);
        assert_eq!(s.signature, sig);
    }

    #[test]
    fn hmac_matches_rfc_4231_case_2() {
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Case 6: a key longer than the block is hashed first.
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn get_vanilla() {
        let s = sign(key(), "us-east-1", "service", &req("GET", &[]), &t());
        check(
            &s,
            "GET\n/\n\nhost:example.amazonaws.com\nx-amz-date:20150830T123600Z\n\nhost;x-amz-date\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/service/aws4_request\nbb579772317eb040ac9ed261061d46c1f17a8133879d6129b6e1c25292927e63",
            "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31",
        );
        let auth = &s.headers.last().unwrap().1;
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    /// `get-vanilla-query`: the suite's request has no query at all, so
    /// its expected values equal get-vanilla's.
    #[test]
    fn get_vanilla_query() {
        let s = sign(key(), "us-east-1", "service", &req("GET", &[]), &t());
        assert_eq!(
            s.signature,
            "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    #[test]
    fn get_vanilla_query_order_key_case() {
        let s = sign(
            key(),
            "us-east-1",
            "service",
            &req("GET", &[("Param2", "value2"), ("Param1", "value1")]),
            &t(),
        );
        check(
            &s,
            "GET\n/\nParam1=value1&Param2=value2\nhost:example.amazonaws.com\nx-amz-date:20150830T123600Z\n\nhost;x-amz-date\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/service/aws4_request\n816cd5b414d056048ba4f7c5386d6e0533120fb1fcfa93762cf0fc39e2cf19e0",
            "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500",
        );
    }

    #[test]
    fn get_vanilla_query_unreserved() {
        let u = "-._~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let s = sign(key(), "us-east-1", "service", &req("GET", &[(u, u)]), &t());
        assert!(s.canonical_request.contains(&format!("\n{u}={u}\n")));
        assert_eq!(
            s.string_to_sign.lines().last().unwrap(),
            "c30d4703d9f799439be92736156d47ccfb2d879ddf56f5befa6d1d6aab979177"
        );
        assert_eq!(
            s.signature,
            "9c3e54bfcdf0b19771a7f523ee5669cdf59bc7cc0884027167c21bb143a40197"
        );
    }

    #[test]
    fn post_vanilla_query() {
        let s = sign(
            key(),
            "us-east-1",
            "service",
            &req("POST", &[("Param1", "value1")]),
            &t(),
        );
        check(
            &s,
            "POST\n/\nParam1=value1\nhost:example.amazonaws.com\nx-amz-date:20150830T123600Z\n\nhost;x-amz-date\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/service/aws4_request\n9d659678c1756bb3113e2ce898845a0a79dbbc57b740555917687f1b3340fbbd",
            "28038455d6de14eafc1f9222cf5aa6f1a96197d7deb8263271d420d138af7f11",
        );
    }

    /// botocore's variant: `content-type` signed, the body hash in the
    /// canonical request only.
    #[test]
    fn post_x_www_form_urlencoded() {
        let body_hash = sha256_hex(b"Param1=value1");
        assert_eq!(
            body_hash,
            "9095672bbd1f56dfc5b65f3e153adc8731a4a654192329106275f4c7b24d0b6e"
        );
        let mut r = req("POST", &[]);
        r.headers = vec![(
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        )];
        r.payload_hash = body_hash;
        let s = sign(key(), "us-east-1", "service", &r, &t());
        assert_eq!(
            s.canonical_request,
            "POST\n/\n\ncontent-type:application/x-www-form-urlencoded\nhost:example.amazonaws.com\nx-amz-date:20150830T123600Z\n\ncontent-type;host;x-amz-date\n9095672bbd1f56dfc5b65f3e153adc8731a4a654192329106275f4c7b24d0b6e"
        );
        assert_eq!(
            s.signature,
            "ff11897932ad3f4e8b18135d722051e5ac45fc38421b1da7b9d196a0fe09473a"
        );
    }

    /// aws-c-auth's variant (`sign_body`): `content-length` and
    /// `x-amz-content-sha256` signed too - the shape S3 requests take.
    #[test]
    fn post_x_www_form_urlencoded_signed_body() {
        let body_hash = sha256_hex(b"Param1=value1");
        let mut r = req("POST", &[]);
        r.headers = vec![
            (
                "Content-Type".into(),
                "application/x-www-form-urlencoded".into(),
            ),
            ("Content-Length".into(), "13".into()),
            ("x-amz-content-sha256".into(), body_hash.clone()),
        ];
        r.payload_hash = body_hash;
        let s = sign(key(), "us-east-1", "service", &r, &t());
        check(
            &s,
            "POST\n/\n\ncontent-length:13\ncontent-type:application/x-www-form-urlencoded\nhost:example.amazonaws.com\nx-amz-content-sha256:9095672bbd1f56dfc5b65f3e153adc8731a4a654192329106275f4c7b24d0b6e\nx-amz-date:20150830T123600Z\n\ncontent-length;content-type;host;x-amz-content-sha256;x-amz-date\n9095672bbd1f56dfc5b65f3e153adc8731a4a654192329106275f4c7b24d0b6e",
            "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/service/aws4_request\nb1edd1d03544c25390e32085d55b57acc9a3961bb59415ff86c45c3d89d16cfb",
            "d3875051da38690788ef43de4db0d8f280229d82040bfac253562e56c3f20e0b",
        );
    }

    #[test]
    fn get_vanilla_with_session_token() {
        let k = Key {
            session_token: Some("6e86291e8372ff2a2260956d9b8aae1d763fbf315fa00fa31553b73ebf194267"),
            ..key()
        };
        let s = sign(k, "us-east-1", "service", &req("GET", &[]), &t());
        assert_eq!(
            s.string_to_sign.lines().last().unwrap(),
            "067b36aa60031588cea4a4cde1f21215227a047690c72247f1d70b32fbbfad2b"
        );
        assert_eq!(
            s.signature,
            "07ec1639c89043aa0e3e2de82b96708f198cceab042d4a97044c66dd9f74e7f8"
        );
        assert!(s.headers.iter().any(|(k, _)| k == "x-amz-security-token"));
    }

    /// The query form (`query-*.txt` in aws-c-auth), expiry 3600 s.
    #[test]
    fn presign_get_vanilla() {
        let p = presign(key(), "us-east-1", "service", &req("GET", &[]), &t(), 3600);
        assert_eq!(
            p.canonical_request,
            "GET\n/\nX-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIDEXAMPLE%2F20150830%2Fus-east-1%2Fservice%2Faws4_request&X-Amz-Date=20150830T123600Z&X-Amz-Expires=3600&X-Amz-SignedHeaders=host\nhost:example.amazonaws.com\n\nhost\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            p.string_to_sign.lines().last().unwrap(),
            "bb7705b4aa3cb8e8f5e1e0b3d4c0b64030797a313c8ceee43e33117cc43eadc5"
        );
        assert_eq!(
            p.signature,
            "e93c787ed7f371d5c6b165c1b38ede9550f4dce4144713e844b25b7192d3865d"
        );
        assert!(
            p.query
                .ends_with(&format!("&X-Amz-Signature={}", p.signature))
        );
    }

    #[test]
    fn presign_post_signed_headers() {
        let mut r = req("POST", &[]);
        r.headers = vec![
            (
                "Content-Type".into(),
                "application/x-www-form-urlencoded".into(),
            ),
            ("Content-Length".into(), "13".into()),
        ];
        r.payload_hash = sha256_hex(b"Param1=value1");
        let p = presign(key(), "us-east-1", "service", &r, &t(), 3600);
        assert_eq!(
            p.string_to_sign.lines().last().unwrap(),
            "ee5059a7c437165a28d0e775e6498be428761255d657d8c04cb1baa41de6514c"
        );
        assert_eq!(
            p.signature,
            "89a40deed0f26f9461242825a082d2222717248abc7ab41f552ad84a94ad46e9"
        );
    }

    #[test]
    fn elasticache_token_shape() {
        let tok = elasticache_token(key(), "us-east-1", "my-cache", "app", false, &t());
        assert!(tok.starts_with("my-cache/?Action=connect&User=app&X-Amz-Algorithm="));
        assert!(tok.contains("X-Amz-Expires=900"));
        assert!(tok.contains("%2Felasticache%2Faws4_request"));
        assert!(!tok.contains("ResourceType"));
        let sl = elasticache_token(key(), "us-east-1", "my-cache", "app", true, &t());
        assert!(sl.contains("ResourceType=ServerlessCache"));
    }

    #[test]
    fn amz_time_from_system_time() {
        // 2015-08-30T12:36:00Z
        let t = UNIX_EPOCH + std::time::Duration::from_secs(1_440_938_160);
        assert_eq!(AmzTime::at(t), AmzTime::parse("20150830T123600Z").unwrap());
        let leap = UNIX_EPOCH + std::time::Duration::from_secs(951_782_400); // 2000-02-29
        assert_eq!(AmzTime::at(leap).date, "20000229");
    }

    #[test]
    fn header_values_trim_and_duplicates_merge() {
        let (text, names) = canonical_headers(&[
            ("My-Header1".into(), "  a   b   c ".into()),
            ("my-header1".into(), "d".into()),
            ("Host".into(), "h".into()),
        ]);
        assert_eq!(text, "host:h\nmy-header1:a b c,d\n");
        assert_eq!(names, "host;my-header1");
    }
}
