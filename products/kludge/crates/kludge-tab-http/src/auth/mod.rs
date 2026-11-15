//! The auth types that need more than a header: Digest (`digest.rs`,
//! a challenge round trip), NTLM (`ntlm.rs`, a three-message handshake)
//! and AWS SigV4 (here, over the shared `kludge-sigv4` crate: the built
//! request is signed in place, after every header and the body are set).
//!
//! | kind | on the wire |
//! | --- | --- |
//! | Digest | no credentials first; a `401` with `WWW-Authenticate: Digest realm, nonce, qop=auth, algorithm=MD5 / SHA-256` is answered once with `Authorization: Digest username, realm, nonce, uri, algorithm, response, qop=auth, nc=00000001, cnonce, opaque` |
//! | NTLM | `Authorization: NTLM <type 1>`; a `401` with `WWW-Authenticate: NTLM <type 2>` is answered with `NTLM <type 3>` (NTLMv2) |
//! | AWS SigV4 | `x-amz-date`, `x-amz-security-token` (a session token), `x-amz-content-sha256` (service `s3`), `Authorization: AWS4-HMAC-SHA256 Credential=<key>/<date>/<region>/<service>/aws4_request, SignedHeaders=..., Signature=...` |

pub(crate) mod digest;
pub(crate) mod ntlm;

use std::collections::BTreeMap;

use crate::{Auth, apply_vars};

/// `N` random bytes (the OS's `RandomState` seeds hashed with the time;
/// a nonce, never a key).
pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    use std::hash::{BuildHasher, Hasher};
    let mut out = [0u8; N];
    let mut filled = 0;
    let mut round = 0u64;
    while filled < N {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(round);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        for b in h.finish().to_le_bytes() {
            if filled < N {
                out[filled] = b;
                filled += 1;
            }
        }
        round += 1;
    }
    out
}

/// The SigV4 fields of `auth` with `vars` applied.
pub(crate) struct AwsKeys {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: String,
    pub region: String,
    pub service: String,
}

impl AwsKeys {
    /// `auth`'s AWS fields resolved; `Err` names what is missing.
    pub(crate) fn of(auth: &Auth, vars: &BTreeMap<String, String>) -> Result<Self, String> {
        let v = |s: &str| apply_vars(s, vars).trim().to_string();
        let k = AwsKeys {
            access_key_id: v(&auth.aws_access_key_id),
            secret_access_key: v(&auth.aws_secret_access_key),
            session_token: v(&auth.aws_session_token),
            region: v(&auth.aws_region),
            service: v(&auth.aws_service),
        };
        let missing: Vec<&str> = [
            ("access key id", &k.access_key_id),
            ("secret access key", &k.secret_access_key),
            ("region", &k.region),
            ("service", &k.service),
        ]
        .iter()
        .filter(|(_, v)| v.is_empty())
        .map(|(n, _)| *n)
        .collect();
        if missing.is_empty() {
            Ok(k)
        } else {
            Err(format!("AWS SigV4: set the {}", missing.join(", ")))
        }
    }
}

/// Sign `req` (built: URL, headers, body) with SigV4 at time `t`. A body
/// that is a stream (multipart) is signed as `UNSIGNED-PAYLOAD`.
pub(crate) fn sign_aws(
    req: &mut reqwest::Request,
    keys: &AwsKeys,
    t: &kludge_sigv4::AmzTime,
) -> Result<(), String> {
    use reqwest::header::{HeaderName, HeaderValue};
    let url = req.url().clone();
    let host = match (url.host_str(), url.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.to_string(),
        (None, _) => return Err("AWS SigV4: the URL has no host".into()),
    };
    let s3 = keys.service.eq_ignore_ascii_case("s3");
    // The URL's path is encoded once already; S3 signs it as is, every
    // other service encodes each segment a second time.
    let raw_path = if url.path().is_empty() {
        "/"
    } else {
        url.path()
    };
    let path = if s3 {
        raw_path.to_string()
    } else {
        kludge_sigv4::uri_encode(raw_path, true)
    };
    let query: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let payload_hash = match req.body().map(|b| b.as_bytes()) {
        None => kludge_sigv4::EMPTY_SHA256.to_string(),
        Some(Some(bytes)) => kludge_sigv4::sha256_hex(bytes),
        Some(None) => "UNSIGNED-PAYLOAD".to_string(),
    };
    let mut signed: Vec<(String, String)> = Vec::new();
    if let Some(ct) = req
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        signed.push(("content-type".into(), ct.to_string()));
    }
    if s3 {
        signed.push(("x-amz-content-sha256".into(), payload_hash.clone()));
    }
    let key = kludge_sigv4::Key {
        access_key_id: &keys.access_key_id,
        secret_access_key: &keys.secret_access_key,
        session_token: (!keys.session_token.is_empty()).then_some(keys.session_token.as_str()),
    };
    let r = kludge_sigv4::Request {
        method: req.method().as_str(),
        host: &host,
        path: &path,
        query,
        headers: signed.clone(),
        payload_hash: payload_hash.clone(),
    };
    let out = kludge_sigv4::sign(key, &keys.region, &keys.service, &r, t);
    let mut add: Vec<(String, String)> = out.headers;
    if s3 {
        add.push(("x-amz-content-sha256".into(), payload_hash));
    }
    for (k, v) in add {
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|e| format!("AWS SigV4: {e}"))?;
        let value = HeaderValue::from_str(&v).map_err(|e| format!("AWS SigV4: {e}"))?;
        req.headers_mut().insert(name, value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(service: &str, token: &str) -> AwsKeys {
        AwsKeys {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: token.into(),
            region: "us-east-1".into(),
            service: service.into(),
        }
    }

    /// The suite's `get-vanilla-query-order-key-case`, through a real
    /// reqwest request: the same signature as the vector.
    #[test]
    fn a_reqwest_request_signs_like_the_suite() {
        let client = reqwest::Client::new();
        let mut req = client
            .get("https://example.amazonaws.com/?Param2=value2&Param1=value1")
            .build()
            .unwrap();
        let t = kludge_sigv4::AmzTime::parse("20150830T123600Z").unwrap();
        sign_aws(&mut req, &keys("service", ""), &t).unwrap();
        let auth = req.headers()["authorization"].to_str().unwrap();
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500"
        );
        assert_eq!(req.headers()["x-amz-date"], "20150830T123600Z");
        assert!(req.headers().get("x-amz-security-token").is_none());
    }

    #[test]
    fn s3_signs_the_payload_hash_and_a_session_token() {
        let client = reqwest::Client::new();
        let mut req = client
            .put("https://bucket.s3.amazonaws.com/a%20b.txt")
            .header("content-type", "text/plain")
            .body("hello")
            .build()
            .unwrap();
        let t = kludge_sigv4::AmzTime::parse("20150830T123600Z").unwrap();
        sign_aws(&mut req, &keys("s3", "TOKEN"), &t).unwrap();
        let h = req.headers();
        assert_eq!(
            h["x-amz-content-sha256"],
            kludge_sigv4::sha256_hex(b"hello")
        );
        assert_eq!(h["x-amz-security-token"], "TOKEN");
        let auth = h["authorization"].to_str().unwrap();
        assert!(
            auth.contains(
                "SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date;x-amz-security-token"
            ),
            "{auth}"
        );
    }

    #[test]
    fn missing_fields_are_named() {
        let a = Auth::default();
        let e = AwsKeys::of(&a, &BTreeMap::new()).err().unwrap();
        assert!(e.contains("access key id") && e.contains("region"), "{e}");
    }

    #[test]
    fn random_bytes_differ() {
        assert_ne!(random_bytes::<16>(), random_bytes::<16>());
    }
}
