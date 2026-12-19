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
    "session",
];

/// Is a header with this name redacted by default?
pub fn is_sensitive_header(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    SENSITIVE_HEADERS.contains(&n.as_str()) || is_sensitive_key(&n)
}

/// Is a query parameter, JSON key, XML element or form field with this
/// name redacted by default?
pub fn is_sensitive_key(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    SENSITIVE_WORDS.iter().any(|w| n.contains(w))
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
    // `Bearer x`, `Basic x`, `AWS4-HMAC-SHA256 Credential=...`.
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
        assert!(h[1].1.starts_with("AWS4-HMAC-SHA256 [redacted"));
        assert!(!h[1].1.contains("AKIA"));
        assert_eq!(h[2].1, "sid=[redacted, 6 chars]; theme=[redacted, 4 chars]");
        assert_eq!(h[3].1, "sid=[redacted, 6 chars]; Path=/; HttpOnly");
        assert_eq!(h[4].1, "[redacted, 13 chars]");
        assert_eq!(h[5].1, "[redacted, 5 chars]");
        assert_eq!(h[6].1, "[redacted, 2 chars]");
        assert_eq!(h[7].1, "application/json");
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
