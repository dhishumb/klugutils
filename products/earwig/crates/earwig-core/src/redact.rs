//! Redaction of credentials in decoded HTTP traffic.
//!
//! Decoded headers often carry secrets: `Authorization`, cookies, AWS
//! session tokens, API keys. By default earwig replaces their values
//! before anything is emitted, shown or exported, keeping what helps
//! debugging (the auth scheme, cookie names, the length) and dropping
//! the secret itself:
//!
//! ```text
//! authorization: Bearer [redacted, 143 chars]
//! cookie: sid=[redacted, 32 chars]; theme=[redacted, 4 chars]
//! ```
//!
//! The same applies to credential-like query parameters
//! (`X-Amz-Signature`, `access_token`, ...) and, in body previews, to
//! values of credential-like JSON keys, XML elements and form fields
//! (`SecretAccessKey`, `SessionToken`, `password`, `client_secret`, ...).
//! A session started with `reveal_secrets` keeps everything as sent.
//! Redaction is best-effort for bodies (only the preview is scanned, and
//! only for these shapes); headers are always covered.

/// Header names always redacted (compared case-insensitively).
pub const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-amz-security-token",
    "x-api-key",
    "api-key",
    "apikey",
    "x-auth-token",
    "x-access-token",
    "x-goog-api-key",
    "x-vault-token",
    "private-token",
    "x-csrf-token",
    "x-xsrf-token",
    "ocp-apim-subscription-key",
    "x-functions-key",
];

/// Words that make any header, query parameter or body key sensitive.
const SENSITIVE_WORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "apikey",
    "api-key",
    "api_key",
    "credential",
    "signature",
];

/// Is a header with this name redacted by default? Any header naming a
/// session (`X-Session-Id`, `X-Custom-Session`) is: headers carrying a
/// session are its credential.
pub fn is_sensitive_header(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    SENSITIVE_HEADERS.contains(&n.as_str()) || is_sensitive_key(&n) || n.contains("session")
}

/// Is a query parameter, JSON key, XML element or form field with this
/// name redacted by default?
///
/// A key naming a session is only when it *is* the session (`session`,
/// `sessionId`, `session_key`, `PHPSESSID`, `sid`); keys that merely start
/// with the word (ACP's `sessionUpdate`, `sessionCount`) are data.
pub fn is_sensitive_key(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if SENSITIVE_WORDS.iter().any(|w| n.contains(w)) {
        return true;
    }
    let flat: String = n.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    flat == "sid"
        || flat.ends_with("sessid")
        || ["session", "sessionid", "sessionkey"]
            .iter()
            .any(|s| flat.ends_with(s))
}

fn placeholder(secret: &str) -> String {
    format!("[redacted, {} chars]", secret.chars().count())
}

/// The redacted form of one header value: the scheme of an
/// `Authorization`-style value and cookie names are kept.
pub fn redact_value(name: &str, value: &str) -> String {
    let n = name.to_ascii_lowercase();
    if n == "cookie" {
        return value
            .split(';')
            .map(|pair| {
                let pair = pair.trim();
                match pair.split_once('=') {
                    Some((k, v)) => format!("{k}={}", placeholder(v)),
                    None => placeholder(pair),
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
    }
    if n == "set-cookie" {
        let mut parts = value.split(';');
        let first = parts.next().unwrap_or("").trim();
        let mut out = match first.split_once('=') {
            Some((k, v)) => format!("{k}={}", placeholder(v)),
            None => placeholder(first),
        };
        for attr in parts {
            out.push_str("; ");
            out.push_str(attr.trim());
        }
        return out;
    }
    if let Some(v) = sigv4_value(value) {
        return v;
    }
    // `Bearer x`, `Basic x`.
    if let Some((scheme, rest)) = value.split_once(' ')
        && !scheme.is_empty()
        && scheme.len() <= 32
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return format!("{scheme} {}", placeholder(rest));
    }
    placeholder(value)
}

/// An AWS Signature Version 4 `Authorization` value with the access key
/// id and the signature hidden and the rest kept: the credential scope
/// (date, region, service: the classic cause of a `SignatureDoesNotMatch`)
/// and the signed header names are no secrets.
///
/// ```text
/// AWS4-HMAC-SHA256 Credential=[redacted, 20 chars]/20240101/us-east-1/sts/aws4_request, SignedHeaders=host;x-amz-date, Signature=[redacted, 64 chars]
/// ```
fn sigv4_value(value: &str) -> Option<String> {
    let (scheme, rest) = value.split_once(' ')?;
    if !scheme.starts_with("AWS4-") {
        return None;
    }
    let parts: Vec<String> = rest
        .split(',')
        .map(|part| {
            let p = part.trim();
            match p.split_once('=') {
                Some((k, v)) if k.eq_ignore_ascii_case("Credential") => match v.split_once('/') {
                    Some((key_id, scope)) => format!("{k}={}/{scope}", placeholder(key_id)),
                    None => format!("{k}={}", placeholder(v)),
                },
                Some((k, _)) if k.eq_ignore_ascii_case("SignedHeaders") => p.to_string(),
                Some((k, v)) => format!("{k}={}", placeholder(v)),
                None => placeholder(p),
            }
        })
        .collect();
    Some(format!("{scheme} {}", parts.join(", ")))
}

/// Redact sensitive headers in place. Returns whether any value changed.
pub fn redact_headers(headers: &mut [(String, String)]) -> bool {
    let mut any = false;
    for (k, v) in headers.iter_mut() {
        if is_sensitive_header(k) && !v.is_empty() {
            *v = redact_value(k, v);
            any = true;
        }
    }
    any
}

/// Redact sensitive query parameters of a request target (`/p?a=1&token=x`).
pub fn redact_target(target: &str) -> Option<String> {
    let (path, query) = target.split_once('?')?;
    let (query, fragment) = match query.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (query, None),
    };
    let mut changed = false;
    let parts: Vec<String> = query
        .split('&')
        .map(|p| match p.split_once('=') {
            // A presigned URL's `X-Amz-Credential`: hide the key id, keep
            // the scope (`AKIA.../20240101/us-east-1/s3/aws4_request`).
            Some((k, v)) if k.eq_ignore_ascii_case("x-amz-credential") && !v.is_empty() => {
                changed = true;
                let cut = [v.find('/'), v.to_ascii_lowercase().find("%2f")]
                    .into_iter()
                    .flatten()
                    .min();
                match cut {
                    Some(i) => format!("{k}={}{}", placeholder(&v[..i]), &v[i..]),
                    None => format!("{k}={}", placeholder(v)),
                }
            }
            Some((k, v)) if is_sensitive_key(k) && !v.is_empty() => {
                changed = true;
                format!("{k}={}", placeholder(v))
            }
            _ => p.to_string(),
        })
        .collect();
    if !changed {
        return None;
    }
    let mut out = format!("{path}?{}", parts.join("&"));
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// Redact credential-like values in a body preview: JSON string values,
/// XML element text and form fields under sensitive keys. Returns `None`
/// when nothing changed.
pub fn redact_body(text: &str) -> Option<String> {
    let mut out = text.to_string();
    let mut changed = false;
    if let Some(s) = redact_json(&out) {
        out = s;
        changed = true;
    }
    if let Some(s) = redact_xml(&out) {
        out = s;
        changed = true;
    }
    if !out.contains(['{', '<'])
        && out.contains('=')
        && let Some(s) = redact_target(&format!("?{out}"))
    {
        out = s[1..].to_string();
        changed = true;
    }
    changed.then_some(out)
}

/// `"key": "value"` where key is sensitive.
fn redact_json(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    let mut changed = false;
    while i < b.len() {
        if b[i] != b'"' {
            i += 1;
            continue;
        }
        // A quoted string from i.
        let Some(end) = string_end(b, i) else { break };
        let key = &s[i + 1..end];
        let mut j = end + 1;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < b.len() && b[j] == b':' && is_sensitive_key(key) {
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && b[j] == b'"' {
                let vend = string_end(b, j).unwrap_or(b.len());
                let value = &s[j + 1..vend.max(j + 1)];
                out.push_str(&s[last..j + 1]);
                out.push_str(&placeholder(value));
                last = vend.min(b.len());
                changed = true;
                i = vend + 1;
                continue;
            }
        }
        i = end + 1;
    }
    if !changed {
        return None;
    }
    out.push_str(&s[last.min(s.len())..]);
    Some(out)
}

/// Index of the closing quote of the JSON string starting at `start`.
fn string_end(b: &[u8], start: usize) -> Option<usize> {
    let mut k = start + 1;
    while k < b.len() {
        match b[k] {
            b'\\' => k += 2,
            b'"' => return Some(k),
            _ => k += 1,
        }
    }
    None
}

/// `<Key>value</Key>` where Key is sensitive.
fn redact_xml(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut changed = false;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else { break };
        let tag = &after[..close];
        let name = tag.split_whitespace().next().unwrap_or("");
        let simple = !name.is_empty()
            && !name.starts_with(['/', '?', '!'])
            && !tag.ends_with('/')
            && is_sensitive_key(name.rsplit(':').next().unwrap_or(name));
        let body_start = open + 1 + close + 1;
        if simple && let Some(end) = rest[body_start..].find('<') {
            let value = &rest[body_start..body_start + end];
            if !value.trim().is_empty() {
                out.push_str(&rest[..body_start]);
                out.push_str(&placeholder(value));
                rest = &rest[body_start + end..];
                changed = true;
                continue;
            }
        }
        out.push_str(&rest[..body_start]);
        rest = &rest[body_start..];
    }
    if !changed {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_keep_scheme_and_names_but_not_secrets() {
        let mut h = vec![
            ("Authorization".to_string(), "Bearer abc.def.ghi".to_string()),
            (
                "authorization".to_string(),
                "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20240101/us-east-1/sts/aws4_request, Signature=deadbeef"
                    .to_string(),
            ),
            ("Cookie".to_string(), "sid=abcdef; theme=dark".to_string()),
            ("Set-Cookie".to_string(), "sid=abcdef; Path=/; HttpOnly".to_string()),
            ("X-Amz-Security-Token".to_string(), "FQoGZXIvYXdzE".to_string()),
            ("x-api-key".to_string(), "k-123".to_string()),
            ("x-custom-session-id".to_string(), "s1".to_string()),
            ("content-type".to_string(), "application/json".to_string()),
        ];
        assert!(redact_headers(&mut h));
        assert_eq!(h[0].1, "Bearer [redacted, 11 chars]");
        assert_eq!(
            h[1].1,
            "AWS4-HMAC-SHA256 Credential=[redacted, 11 chars]/20240101/us-east-1/sts/aws4_request, Signature=[redacted, 8 chars]"
        );
        assert!(!h[1].1.contains("AKIA") && !h[1].1.contains("deadbeef"));
        assert_eq!(h[2].1, "sid=[redacted, 6 chars]; theme=[redacted, 4 chars]");
        assert_eq!(h[3].1, "sid=[redacted, 6 chars]; Path=/; HttpOnly");
        assert_eq!(h[4].1, "[redacted, 13 chars]");
        assert_eq!(h[5].1, "[redacted, 5 chars]");
        assert_eq!(h[6].1, "[redacted, 2 chars]");
        assert_eq!(h[7].1, "application/json");
    }

    #[test]
    fn sigv4_keeps_scope_and_signed_headers_only() {
        let v = "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,SignedHeaders=host;range;x-amz-date,Signature=fe5f80f77d5fa3beca038a248ff027d0445342fe2855ddc963176630326f1024";
        let r = redact_value("Authorization", v);
        assert_eq!(
            r,
            "AWS4-HMAC-SHA256 Credential=[redacted, 20 chars]/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-date, Signature=[redacted, 64 chars]"
        );
        assert!(!r.contains("AKIA") && !r.contains("fe5f80f7"));
        // Odd shapes stay redacted.
        assert_eq!(
            redact_value("Authorization", "AWS4-HMAC-SHA256 garbage"),
            "AWS4-HMAC-SHA256 [redacted, 7 chars]"
        );
        let t = redact_target(
            "/k?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request&X-Amz-Signature=abc",
        )
        .unwrap();
        assert_eq!(
            t,
            "/k?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=[redacted, 20 chars]%2F20130524%2Fus-east-1%2Fs3%2Faws4_request&X-Amz-Signature=[redacted, 3 chars]"
        );
    }

    #[test]
    fn session_keys_only_when_they_hold_the_session() {
        // ACP's NDJSON: `sessionUpdate` names the kind of update, it is no
        // credential (seen hidden in a real agent's stream).
        let line =
            r#"{"content":{"text":"5","type":"text"},"sessionUpdate":"agent_message_chunk"}"#;
        assert_eq!(redact_body(line), None);
        for k in ["sessionUpdate", "sessionCount", "session_started_at"] {
            assert!(!is_sensitive_key(k), "{k}");
        }
        for k in [
            "session",
            "sessionId",
            "session_id",
            "session-key",
            "PHPSESSID",
            "sid",
            "SessionToken",
            "aws_session_token",
        ] {
            assert!(is_sensitive_key(k), "{k}");
        }
        let r = redact_body(r#"{"sessionId":"s-abc123","sessionUpdate":"plan"}"#).unwrap();
        assert!(
            !r.contains("s-abc123") && r.contains(r#""sessionUpdate":"plan""#),
            "{r}"
        );
        // Headers naming a session stay redacted whatever follows the word.
        assert!(is_sensitive_header("X-Session-Update"));
    }

    #[test]
    fn query_and_bodies() {
        assert_eq!(
            redact_target("/obj?X-Amz-Signature=abc&x=1&access_token=zz#f").as_deref(),
            Some("/obj?X-Amz-Signature=[redacted, 3 chars]&x=1&access_token=[redacted, 2 chars]#f")
        );
        assert_eq!(redact_target("/plain?x=1"), None);
        assert_eq!(redact_target("/plain"), None);
        let json = r#"{"user":"bob","password":"hunter2","nested":{"client_secret": "s\"x"}}"#;
        let r = redact_body(json).unwrap();
        assert!(!r.contains("hunter2") && !r.contains("s\\\"x"), "{r}");
        assert!(r.contains(r#""user":"bob""#));
        let xml = "<Credentials><AccessKeyId>ASIA1</AccessKeyId><SecretAccessKey>wJalr</SecretAccessKey><SessionToken>FwoG</SessionToken></Credentials>";
        let r = redact_body(xml).unwrap();
        assert!(!r.contains("wJalr") && !r.contains("FwoG"), "{r}");
        assert!(r.contains("<AccessKeyId>ASIA1</AccessKeyId>"));
        assert_eq!(
            redact_body("grant_type=password&password=pw&user=a").as_deref(),
            Some("grant_type=password&password=[redacted, 2 chars]&user=a")
        );
        assert_eq!(redact_body("hello world"), None);
        // Odd input never panics.
        for s in [
            "\"",
            "{\"token\":",
            "{\"token\": \"unterminated",
            "<a",
            "<Token>",
            "<Token>x",
            "é\"ü\":\"x\"",
        ] {
            let _ = redact_body(s);
        }
    }
}
