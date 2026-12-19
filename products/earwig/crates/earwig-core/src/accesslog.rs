//! Web servers' access-log lines as requests ([`AccessLog`]): client,
//! method, path, status (and size and time when logged). Recognised:
//!
//! - uvicorn / hypercorn: `127.0.0.1:53012 - "GET /items HTTP/1.1" 200 OK`
//!   (after the `INFO:` prefix);
//! - gunicorn and the common/combined log format (Apache, nginx, morgan
//!   `combined`/`common`): `127.0.0.1 - - [18/Dec/2026:10:00:00 +0000]
//!   "GET /items HTTP/1.1" 200 13 "-" "curl/8.4.0"`;
//! - werkzeug (Flask's dev server): `127.0.0.1 - - [18/Dec/2026 10:00:00]
//!   "GET /items HTTP/1.1" 200 -`;
//! - morgan `dev`, `tiny` and `short`: `GET /items 200 3.456 ms - 13`,
//!   `GET /items 200 13 - 3.456 ms`, `::1 - GET /items HTTP/1.1 200 13 -
//!   3.456 ms`;
//! - Rust `tower_http::trace` (`finished processing request latency=3 ms
//!   status=200` inside a `request{method=GET uri=/items ...}` span);
//! - actix-web's `Logger`: `127.0.0.1 "GET /items HTTP/1.1" 200 13 "-"
//!   "curl/8.4.0" 0.000123`.
//!
//! Anything else is `None`; garbage never panics.

use crate::model::AccessLog;

const METHODS: &[&str] = &[
    "GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "CONNECT", "TRACE", "PROPFIND",
    "MKCOL", "COPY", "MOVE", "LOCK", "UNLOCK", "PRI",
];

fn is_method(s: &str) -> bool {
    METHODS.contains(&s)
}

fn status(s: &str) -> Option<u16> {
    let s = s.trim();
    (s.len() == 3 && s.chars().all(|c| c.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
        .filter(|n| (100..=599).contains(n))
}

fn bytes(s: &str) -> Option<u64> {
    s.trim().parse().ok()
}

/// `3.456 ms` / `3.456ms` / `0.000123` (seconds) as microseconds.
fn ms_to_us(s: &str) -> Option<u64> {
    let v: f64 = s.trim().trim_end_matches("ms").trim().parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some((v * 1000.0) as u64)
}

fn secs_to_us(s: &str) -> Option<u64> {
    let v: f64 = s.trim().parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some((v * 1_000_000.0) as u64)
}

/// `"GET /items HTTP/1.1"` → method, path, version. The quotes are not
/// part of `s`.
fn request_line(s: &str) -> Option<RequestLine> {
    let mut parts = s.split(' ');
    let method = parts.next()?;
    let path = parts.next()?;
    let version = parts.next();
    if !is_method(method) || path.is_empty() || parts.next().is_some() {
        return None;
    }
    if let Some(v) = version
        && !v.starts_with("HTTP/")
    {
        return None;
    }
    Some((method.into(), path.into(), version.map(str::to_string)))
}

/// Method, path and HTTP version (when given).
type RequestLine = (String, String, Option<String>);

/// The first `"METHOD path HTTP/x"` in `t`: the text before it, the
/// request, and the text after the closing quote.
fn quoted_request(t: &str) -> Option<(&str, RequestLine, &str)> {
    let mut from = 0;
    while let Some(open) = t[from..].find('"').map(|i| i + from) {
        let close = t[open + 1..].find('"')? + open + 1;
        if let Some(r) = request_line(&t[open + 1..close]) {
            return Some((&t[..open], r, &t[close + 1..]));
        }
        from = close + 1;
    }
    None
}

/// The client at the start of the text before the request: an IP, or an
/// `ip:port` (uvicorn), or `[v6]:port`.
fn client(before: &str) -> Option<String> {
    let first = before.split_whitespace().next()?;
    let looks = first
        .chars()
        .all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':' | '[' | ']'))
        && first.chars().any(|c| c.is_ascii_digit() || c == ':');
    looks.then(|| first.to_string())
}

fn uvicorn_or_clf(t: &str) -> Option<AccessLog> {
    let (before, (method, path, version), after) = quoted_request(t)?;
    let client = client(before);
    let mut words = after.split_whitespace();
    let st = status(words.next()?)?;
    let b = before.trim_end();
    let format = if b.ends_with(']') && b.contains('[') {
        // `[18/Dec/2026:10:00:00 +0000]` (CLF) or `[18/Dec/2026 10:00:00]`
        // (werkzeug).
        let date = &b[b.rfind('[')? + 1..b.len() - 1];
        if date.contains(':') && date.split(' ').count() == 2 && date.contains('+')
            || date.contains(" -")
        {
            "clf"
        } else if date.split(' ').count() == 2 {
            "werkzeug"
        } else {
            "clf"
        }
    } else if b.ends_with(" -") && client.as_deref().is_some_and(|c| c.contains(':')) {
        "uvicorn"
    } else if client.is_some() && b.split_whitespace().count() == 1 {
        "actix"
    } else {
        return None;
    };
    let mut a = AccessLog {
        client,
        method,
        path,
        version,
        status: Some(st),
        format: format.into(),
        ..AccessLog::default()
    };
    match format {
        "uvicorn" => {}
        "actix" => {
            a.bytes = words.next().and_then(bytes);
            // The last word is the time in seconds.
            a.duration_us = after.split_whitespace().last().and_then(secs_to_us);
        }
        _ => a.bytes = words.next().and_then(bytes),
    }
    Some(a)
}

/// morgan `dev` (`GET /x 200 3.456 ms - 13`), `tiny` (`GET /x 200 13 -
/// 3.456 ms`) and `short` (`::1 - GET /x HTTP/1.1 200 13 - 3.456 ms`).
fn morgan(t: &str) -> Option<AccessLog> {
    let w: Vec<&str> = t.split_whitespace().collect();
    let (client, rest) = match w.first() {
        Some(m) if is_method(m) => (None, &w[..]),
        _ if w.len() > 3 && w[1] == "-" && is_method(w[2]) => (Some(w[0].to_string()), &w[2..]),
        _ => return None,
    };
    let method = rest.first()?;
    let path = rest.get(1)?;
    let (version, rest) = match rest.get(2) {
        Some(v) if v.starts_with("HTTP/") => (Some(v.to_string()), &rest[3..]),
        _ => (None, &rest[2..]),
    };
    let st = status(rest.first()?)?;
    let mut a = AccessLog {
        client,
        method: method.to_string(),
        path: path.to_string(),
        version,
        status: Some(st),
        format: "morgan".into(),
        ..AccessLog::default()
    };
    match rest.get(1..) {
        // dev: `3.456 ms - 13`
        Some([t, "ms", "-", b]) => {
            a.duration_us = ms_to_us(t);
            a.bytes = bytes(b);
        }
        // tiny/short: `13 - 3.456 ms`
        Some([b, "-", t, "ms"]) => {
            a.bytes = bytes(b);
            a.duration_us = ms_to_us(t);
        }
        Some([]) => {}
        _ => return None,
    }
    Some(a)
}

/// `key=value` inside `t` (values end at a space, `}` or `,`).
fn kv<'a>(t: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("{key}=");
    let mut from = 0;
    while let Some(i) = t[from..].find(&pat).map(|i| i + from) {
        let boundary = i == 0 || matches!(t.as_bytes()[i - 1], b' ' | b'{' | b',');
        if boundary {
            let v = &t[i + pat.len()..];
            let end = v.find([' ', '}', ',']).unwrap_or(v.len());
            return Some(v[..end].trim_matches('"'));
        }
        from = i + pat.len();
    }
    None
}

/// tower-http's `TraceLayer` response event.
fn tower_http(t: &str) -> Option<AccessLog> {
    if !t.contains("finished processing request") {
        return None;
    }
    let method = kv(t, "method")?;
    if !is_method(method) {
        return None;
    }
    let path = kv(t, "uri").or_else(|| kv(t, "path"))?;
    let mut a = AccessLog {
        method: method.into(),
        path: path.into(),
        version: kv(t, "version").map(str::to_string),
        status: kv(t, "status").and_then(status),
        format: "tower_http".into(),
        ..AccessLog::default()
    };
    if let Some(i) = t.find("latency=") {
        let v = &t[i + 8..];
        let num: String = v
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let unit = v[num.len()..].trim_start();
        let n: f64 = num.parse().ok()?;
        a.duration_us = Some(if unit.starts_with("ms") {
            n * 1000.0
        } else if unit.starts_with("µs") || unit.starts_with("us") {
            n
        } else if unit.starts_with('s') {
            n * 1_000_000.0
        } else {
            n * 1000.0
        } as u64);
    }
    Some(a)
}

/// Parse one log line (or the message part of one) as an access-log
/// entry. See the module docs for the formats.
pub fn parse_access(line: &str) -> Option<AccessLog> {
    let t = line.trim();
    if t.len() < 8 || t.len() > 8192 {
        return None;
    }
    // Cheap rejections first: every format has a method word.
    if !METHODS.iter().any(|m| t.contains(m)) {
        return None;
    }
    if t.contains("finished processing request") {
        return tower_http(t);
    }
    if t.contains('"')
        && let Some(a) = uvicorn_or_clf(t)
    {
        return Some(a);
    }
    morgan(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(line: &str) -> AccessLog {
        parse_access(line).unwrap_or_else(|| panic!("not parsed: {line}"))
    }

    #[test]
    fn uvicorn() {
        let x = a(r#"127.0.0.1:53012 - "GET /items?id=3 HTTP/1.1" 200 OK"#);
        assert_eq!(x.client.as_deref(), Some("127.0.0.1:53012"));
        assert_eq!((x.method.as_str(), x.path.as_str()), ("GET", "/items?id=3"));
        assert_eq!(x.version.as_deref(), Some("HTTP/1.1"));
        assert_eq!((x.status, x.format.as_str()), (Some(200), "uvicorn"));
        // The full line, as the text parser's message or raw.
        let line = r#"INFO:     127.0.0.1:53012 - "POST /login HTTP/1.1" 401 Unauthorized"#;
        let p = crate::logparse::parse_line(line);
        let x = a(&p.message);
        assert_eq!((x.method.as_str(), x.status), ("POST", Some(401)));
        let x = a(r#"[::1]:61000 - "DELETE /items/7 HTTP/1.1" 500 Internal Server Error"#);
        assert_eq!(x.client.as_deref(), Some("[::1]:61000"));
        assert_eq!(x.status, Some(500));
    }

    #[test]
    fn gunicorn_and_combined() {
        let x = a(
            r#"127.0.0.1 - - [18/Dec/2026:10:00:00 +0000] "GET /items HTTP/1.1" 200 13 "-" "curl/8.4.0""#,
        );
        assert_eq!(x.client.as_deref(), Some("127.0.0.1"));
        assert_eq!((x.status, x.bytes), (Some(200), Some(13)));
        assert_eq!(x.format, "clf");
        let x = a(
            r#"::1 - alice [18/Dec/2026:10:00:01 -0500] "PUT /a/b HTTP/1.0" 304 - "http://x/" "Mozilla/5.0""#,
        );
        assert_eq!(
            (x.method.as_str(), x.status, x.bytes),
            ("PUT", Some(304), None)
        );
    }

    #[test]
    fn werkzeug() {
        let x = a(r#"127.0.0.1 - - [18/Dec/2026 10:00:00] "GET /hello HTTP/1.1" 404 -"#);
        assert_eq!((x.format.as_str(), x.status), ("werkzeug", Some(404)));
        // As Python logging prints it.
        let p = crate::logparse::parse_line(
            r#"INFO:werkzeug:127.0.0.1 - - [18/Dec/2026 10:00:00] "GET /hello HTTP/1.1" 200 -"#,
        );
        assert_eq!(a(&p.message).status, Some(200));
    }

    #[test]
    fn morgan_formats() {
        let x = a("GET /api/users 200 3.456 ms - 13");
        assert_eq!(x.format, "morgan");
        assert_eq!(
            (x.status, x.bytes, x.duration_us),
            (Some(200), Some(13), Some(3456))
        );
        let x = a("POST /api/users 201 52 - 10.5 ms");
        assert_eq!(
            (x.status, x.bytes, x.duration_us),
            (Some(201), Some(52), Some(10_500))
        );
        let x = a("::1 - GET /api HTTP/1.1 500 21 - 1.000 ms");
        assert_eq!(x.client.as_deref(), Some("::1"));
        assert_eq!(
            (x.version.as_deref(), x.status),
            (Some("HTTP/1.1"), Some(500))
        );
        assert_eq!(a("GET / 304").status, Some(304));
    }

    #[test]
    fn tower_http_trace() {
        let line = "2026-12-18T10:00:00.123456Z DEBUG request{method=GET uri=/orders/42 version=HTTP/1.1}: tower_http::trace::on_response: finished processing request latency=2 ms status=200";
        let x = a(line);
        assert_eq!((x.method.as_str(), x.path.as_str()), ("GET", "/orders/42"));
        assert_eq!((x.status, x.duration_us), (Some(200), Some(2000)));
        assert_eq!(x.format, "tower_http");
        assert!(parse_access(
            "DEBUG request{method=GET uri=/x}: tower_http::trace::on_request: started processing request"
        )
        .is_none());
    }

    #[test]
    fn actix_logger() {
        let x = a(r#"127.0.0.1 "GET /index.html HTTP/1.1" 200 1234 "-" "curl/8.4.0" 0.000123"#);
        assert_eq!(x.format, "actix");
        assert_eq!((x.bytes, x.duration_us), (Some(1234), Some(123)));
        // Through env_logger.
        let p = crate::logparse::parse_line(
            r#"[2026-12-18T10:00:00Z INFO  actix_web::middleware::logger] 10.0.0.2 "POST /x HTTP/1.1" 422 9 "-" "ua" 0.0021"#,
        );
        assert_eq!(a(&p.message).status, Some(422));
    }

    #[test]
    fn garbage_is_not_a_request() {
        for line in [
            "",
            "GET",
            "INFO: Application startup complete.",
            "Uvicorn running on http://127.0.0.1:8000 (Press CTRL+C to quit)",
            r#"he said "GET out" 200 times"#,
            r#"127.0.0.1 - "GET /x HTTP/1.1" 999 nope"#,
            "GET /x abc",
            "we GET things done 200 ms",
            r#"""""""#,
            "\"GET \u{1F600} HTTP/1.1\" 2",
            "finished processing request method=FOO",
        ] {
            assert!(parse_access(line).is_none(), "{line:?}");
        }
        // Any cut of a real line is either a request or nothing.
        let line = r#"127.0.0.1 - - [18/Dec/2026:10:00:00 +0000] "GET /items HTTP/1.1" 200 13 "-" "curl/8.4.0""#;
        for i in 0..line.len() {
            if line.is_char_boundary(i) {
                let _ = parse_access(&line[..i]);
                let _ = parse_access(&line[i..]);
            }
        }
    }
}
