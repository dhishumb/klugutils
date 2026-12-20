//! What `yy` and `yu` copy from a Traffic row: its URL, and an HTTP
//! request as a curl command. Header values are as earwig decoded them,
//! so a credential that was redacted stays redacted
//! (`Bearer [redacted, 41 chars]`): copying never reveals what the table
//! does not show.

use earwig_core::Flow;

/// The request's URL: `https://host/path` (https when the flow was TLS
/// or went to port 443), the host from the `Host` header, else the name
/// earwig gave the remote, else its address. `None` without a request.
pub fn flow_url(f: &Flow) -> Option<String> {
    let req = f.http.as_ref().filter(|m| m.is_request)?;
    let path = req.path.as_deref().unwrap_or("/");
    if path.starts_with("http://") || path.starts_with("https://") {
        // A request to a forward proxy carries the whole URL.
        return Some(path.to_string());
    }
    let tls = f.sni.is_some() || !f.alpn.is_empty() || f.remote.port() == 443;
    let scheme = if tls { "https" } else { "http" };
    let host = req
        .header("host")
        .map(str::to_string)
        .or_else(|| f.sni.clone())
        .or_else(|| {
            f.host.as_ref().map(|h| match f.remote.port() {
                80 | 443 => h.clone(),
                p => format!("{h}:{p}"),
            })
        })
        .unwrap_or_else(|| f.remote.to_string());
    Some(format!("{scheme}://{host}{path}"))
}

/// `'text'` for a POSIX shell.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The request as a curl command: method, URL, headers (not `Host` or
/// `Content-Length`, which curl writes) and the body earwig kept, with a
/// note when the body was cut at the capture size. `None` without a
/// request.
pub fn flow_curl(f: &Flow) -> Option<String> {
    let req = f.http.as_ref().filter(|m| m.is_request)?;
    let url = flow_url(f)?;
    let method = req.method.as_deref().unwrap_or("GET");
    let mut parts = vec!["curl".to_string()];
    if method != "GET" {
        parts.push(format!("-X {method}"));
    }
    parts.push(quote(&url));
    for (k, v) in &req.headers {
        if k.eq_ignore_ascii_case("host") || k.eq_ignore_ascii_case("content-length") {
            continue;
        }
        parts.push(format!("-H {}", quote(&format!("{k}: {v}"))));
    }
    if let Some(body) = req.body_preview.as_deref().filter(|b| !b.is_empty()) {
        parts.push(format!("--data-raw {}", quote(body)));
    }
    let mut out = parts.join(" \\\n  ");
    if req.body_truncated {
        out.push_str("\n# the body was cut at earwig's capture size: what is above is its start");
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use earwig_core::HttpMessage;

    fn flow(remote: &str, req: HttpMessage) -> Flow {
        Flow {
            remote: remote.parse().unwrap(),
            http: Some(req),
            ..Flow::default()
        }
    }

    fn req(method: &str, path: &str, headers: &[(&str, &str)]) -> HttpMessage {
        HttpMessage {
            is_request: true,
            method: Some(method.into()),
            path: Some(path.into()),
            version: "HTTP/1.1".into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..HttpMessage::default()
        }
    }

    #[test]
    fn urls_take_the_host_header_and_tls_gives_https() {
        let f = flow(
            "127.0.0.1:8080",
            req("GET", "/a?b=1", &[("Host", "localhost:8080")]),
        );
        assert_eq!(flow_url(&f).unwrap(), "http://localhost:8080/a?b=1");
        let mut f = flow("10.0.0.1:443", req("GET", "/x", &[]));
        f.host = Some("api.example.com".into());
        assert_eq!(flow_url(&f).unwrap(), "https://api.example.com/x");
        let f = flow("10.0.0.1:3000", req("GET", "/", &[]));
        assert_eq!(flow_url(&f).unwrap(), "http://10.0.0.1:3000/");
        // A forward-proxy request carries the whole URL.
        let f = flow("10.0.0.1:3128", req("GET", "http://example.com/p", &[]));
        assert_eq!(flow_url(&f).unwrap(), "http://example.com/p");
        // A response, or no HTTP at all: no URL.
        let mut resp = req("GET", "/", &[]);
        resp.is_request = false;
        assert_eq!(flow_url(&flow("10.0.0.1:80", resp)), None);
        assert_eq!(flow_url(&Flow::default()), None);
    }

    #[test]
    fn curl_keeps_redacted_values_redacted_and_says_when_the_body_was_cut() {
        let mut r = req(
            "POST",
            "/orders",
            &[
                ("Host", "localhost:8080"),
                ("Authorization", "Bearer [redacted, 41 chars]"),
                ("Content-Length", "20"),
                ("X-Note", "it's"),
            ],
        );
        r.body_preview = Some("{\"sku\":\"TEA\"}".into());
        let c = flow_curl(&flow("127.0.0.1:8080", r.clone())).unwrap();
        assert_eq!(
            c,
            "curl \\\n  -X POST \\\n  'http://localhost:8080/orders' \\\n  \
             -H 'Authorization: Bearer [redacted, 41 chars]' \\\n  \
             -H 'X-Note: it'\\''s' \\\n  --data-raw '{\"sku\":\"TEA\"}'"
        );
        r.body_truncated = true;
        let c = flow_curl(&flow("127.0.0.1:8080", r)).unwrap();
        assert!(c.ends_with(
            "\n# the body was cut at earwig's capture size: what is above is its start"
        ));
    }
}
