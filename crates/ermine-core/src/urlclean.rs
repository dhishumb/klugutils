//! Tracking parameters taken out of a navigation's URL before the request goes out
//! (`content.tracking_params`). Pure string work on the URL Chromium hands the request
//! handler (already canonical); the shell decides when to apply it.

/// Whether query parameter `name` is one of `params`: equal, or a `prefix*` entry
/// (`utm_*`). Names are compared as they appear in the URL, not percent-decoded (Brave's
/// rule: `%20fbclid=1` stays).
fn listed(name: &str, params: &[String]) -> bool {
    params.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => p == name,
    })
}

/// `url` without the query parameters named in `params`, and the names taken out; `None`
/// when there is nothing to take out. Only `http(s)` URLs. Everything else stays exactly
/// as it was: the other parameters, their order and encoding, the fragment. As in Brave's
/// query filter, a parameter is taken out only as `name=value` with both non-empty
/// (`fbclid=` and a bare `fbclid` stay); an emptied query loses its `?`.
pub fn strip_params(url: &str, params: &[String]) -> Option<(String, Vec<String>)> {
    if params.is_empty() || !is_http(url) {
        return None;
    }
    let (before_frag, frag) = match url.find('#') {
        Some(i) => url.split_at(i),
        None => (url, ""),
    };
    let (base, query) = before_frag.split_once('?')?;
    let mut kept: Vec<&str> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    for token in query.split('&') {
        match token.split_once('=') {
            Some((name, value))
                if !name.is_empty() && !value.is_empty() && listed(name, params) =>
            {
                if !removed.iter().any(|r| r == name) {
                    removed.push(name.to_string());
                }
            }
            _ => kept.push(token),
        }
    }
    if removed.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(url.len());
    out.push_str(base);
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    out.push_str(frag);
    Some((out, removed))
}

fn is_http(url: &str) -> bool {
    starts_with_ci(url, "http://") || starts_with_ci(url, "https://")
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn strip(url: &str, params: &[&str]) -> Option<String> {
        strip_params(url, &list(params)).map(|(u, _)| u)
    }

    #[test]
    fn strips_listed_params_and_keeps_the_rest_exactly() {
        let p = ["fbclid", "gclid"];
        assert_eq!(
            strip("https://example.com/a?x=1&fbclid=abc&y=%20b+c#frag", &p).as_deref(),
            Some("https://example.com/a?x=1&y=%20b+c#frag")
        );
        assert_eq!(
            strip("https://example.com/?fbclid=abc", &p).as_deref(),
            Some("https://example.com/")
        );
        assert_eq!(
            strip("https://example.com/?fbclid=abc#top", &p).as_deref(),
            Some("https://example.com/#top")
        );
        assert_eq!(
            strip("http://example.com/p?gclid=1&b=2&fbclid=3&a=1", &p).as_deref(),
            Some("http://example.com/p?b=2&a=1")
        );
        // Order, duplicates, empty tokens and odd encodings of other parameters stay.
        assert_eq!(
            strip("https://e.com/?z=1&&a=%2F&fbclid=x&a=2&q", &p).as_deref(),
            Some("https://e.com/?z=1&&a=%2F&a=2&q")
        );
        let (_, removed) =
            strip_params("https://e.com/?fbclid=1&gclid=2&fbclid=3", &list(&p)).unwrap();
        assert_eq!(removed, ["fbclid", "gclid"]);
    }

    #[test]
    fn leaves_what_brave_leaves() {
        let p = ["fbclid", "gclid", "mc_eid"];
        for url in [
            "https://example.com/",
            "https://example.com/?a=1",
            "https://example.com/?fbclid=&foo=1",
            "https://example.com/?fbclid",
            "https://example.com/?=abc",
            "https://example.com/?%20fbclid=1",
            "https://example.com/?+fbclid=1",
            "https://example.com/?FBCLID=1",
            "https://example.com/?value=fbclid=1&not-gclid=2&foo+mc_eid=3",
            // In the fragment, not the query.
            "https://example.com/#?fbclid=1",
            "ermine://start?fbclid=1",
            "file:///tmp/x.html?fbclid=1",
            "data:text/html,?fbclid=1",
        ] {
            assert_eq!(strip(url, &p), None, "{url}");
        }
        assert_eq!(strip("https://example.com/?fbclid=1", &[]), None);
        // A `?` inside the fragment does not start a query.
        assert_eq!(
            strip("https://e.com/p?fbclid=1#x?gclid=2", &p).as_deref(),
            Some("https://e.com/p#x?gclid=2")
        );
    }

    #[test]
    fn prefix_entries() {
        let p = ["utm_*"];
        assert_eq!(
            strip("https://e.com/?utm_source=a&id=7&utm_medium=b", &p).as_deref(),
            Some("https://e.com/?id=7")
        );
        assert_eq!(strip("https://e.com/?utmx=1", &p), None);
    }

    #[test]
    fn hostile_input_does_not_panic() {
        let p = list(&["fbclid", "*", "é*", ""]);
        for url in [
            "",
            "h",
            "http://",
            "http://?",
            "http://#",
            "https://?&&==&=#",
            "HTTP://É/?é=1",
            "http://[::1/?fbclid=1",
            "https://e.com/?\u{0}=\u{0}",
            "http://e.com?a=b?c=d",
        ] {
            let _ = strip_params(url, &p);
        }
    }
}
