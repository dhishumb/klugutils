//! What the log may say about a URL: its scheme, host and path, never its query, fragment
//! or user name and password. A query is where sign-in codes, session ids, reset tokens
//! and search terms travel (`?code=…`, `?token=…`, `?q=…`); a fragment is where OAuth's
//! implicit flow puts its access token; `https://user:pass@host/` carries a password.
//!
//! [`text`] rewrites every URL it finds inside a line, so the log writer
//! (`ermine-app/src/logbuf.rs`) applies it to every line Ermine logs and to panic
//! messages: whatever a log call formats, a URL in it comes out as [`url`] gives it.
//! `data:` and `javascript:` URLs (page content and script) become `data:…` and
//! `javascript:…`.

use std::borrow::Cow;

/// What replaces a removed query or fragment (one character, so lines stay short).
const ELIDED: &str = "…";

/// `raw` with its user info, query and fragment taken out: `https://u:p@a.example/x?q=1#t`
/// is `https://a.example/x?…#…`. Text without `scheme://` is returned as it is, except
/// `data:` and `javascript:` URLs, which lose everything after the scheme.
pub fn url(raw: &str) -> String {
    if let Some(scheme) = opaque_scheme(raw) {
        return format!("{scheme}:{ELIDED}");
    }
    let Some(sep) = raw.find("://") else {
        return raw.to_string();
    };
    let (scheme, rest) = (&raw[..sep], &raw[sep + 3..]);
    // The authority ends at the first `/`, `?` or `#`.
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(auth_end);
    let host = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    let mut out = String::with_capacity(raw.len());
    out.push_str(scheme);
    out.push_str("://");
    out.push_str(host);
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    out.push_str(&tail[..path_end]);
    let rest = &tail[path_end..];
    if let Some(q) = rest.strip_prefix('?') {
        out.push('?');
        out.push_str(ELIDED);
        if q.contains('#') {
            out.push('#');
            out.push_str(ELIDED);
        }
    } else if rest.starts_with('#') {
        out.push('#');
        out.push_str(ELIDED);
    }
    out
}

/// `data:` or `javascript:` (any case) at the start of `s`: the scheme as written.
fn opaque_scheme(s: &str) -> Option<&str> {
    ["data:", "javascript:"].iter().find_map(|p| {
        (s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p))
            .then(|| &s[..p.len() - 1])
    })
}

/// Whether `c` surely ends a URL inside a line of text: white space and the characters a
/// serialized URL never holds unescaped (Chromium's GURL and the url crate percent-encode
/// `"`, `<`, `>` and `` ` ``). Not `,`, `)`, `]`, `}`, `'` or `|`: a query or a password
/// may hold them, and a URL cut there would leave the rest of its query in the line. The
/// cost is that punctuation right after a URL with a query goes with it
/// (`(see https://a.example/?q)` becomes `(see https://a.example/?…`).
fn ends_url(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '<' | '>' | '`')
}

fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// `line` with every URL in it passed through [`url`]: one that has a user name, query or
/// fragment (or is a `data:`/`javascript:` URL) is rewritten, everything else is left as
/// it is. Borrowed when nothing changed, which is most lines.
pub fn text(line: &str) -> Cow<'_, str> {
    if !line.contains("://") && !has_opaque(line) {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut changed = false;
    let mut i = 0;
    let bytes = line.as_bytes();
    while i < line.len() {
        // A URL starts where a scheme starts: at the line's start or after a character
        // that cannot be part of one.
        let at_start = i == 0 || !is_scheme_char(line[..i].chars().next_back().unwrap_or(' '));
        if at_start && bytes[i].is_ascii_alphabetic() {
            let token_end = line[i..].find(ends_url).map_or(line.len(), |n| i + n);
            let token = &line[i..token_end];
            if opaque_scheme(token).is_some() {
                // Page content: up to the closing quote, or the end of the line when the
                // value is not quoted (it may hold spaces).
                let end = line[i..].find(['"', '\'']).map_or(line.len(), |n| i + n);
                out.push_str(&url(&line[i..end]));
                changed = true;
                i = end;
                continue;
            }
            let scheme_len = token
                .find(|c: char| !is_scheme_char(c))
                .unwrap_or(token.len());
            if token[scheme_len..].starts_with("://") {
                let clean = url(token);
                if clean != token {
                    changed = true;
                }
                out.push_str(&clean);
                i = token_end;
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(line)
    }
}

fn has_opaque(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("data:") || lower.contains("javascript:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_keep_scheme_host_and_path() {
        assert_eq!(url("https://a.example/x/y"), "https://a.example/x/y");
        assert_eq!(url("https://a.example/x?code=abc"), "https://a.example/x?…");
        assert_eq!(
            url("https://a.example/#access_token=t"),
            "https://a.example/#…"
        );
        assert_eq!(url("https://a.example/x?q=1#f"), "https://a.example/x?…#…");
        assert_eq!(
            url("https://alice:s3cret@a.example:8443/p?x"),
            "https://a.example:8443/p?…"
        );
        assert_eq!(url("http://u@h"), "http://h");
        assert_eq!(
            url("ermine://bookmarks/do?token=12&cmd=x"),
            "ermine://bookmarks/do?…"
        );
        assert_eq!(url("data:text/html,<p>hi</p>"), "data:…");
        assert_eq!(url("JavaScript:alert(1)"), "JavaScript:…");
        assert_eq!(url("not a url"), "not a url");
    }

    #[test]
    fn text_rewrites_every_url_in_a_line() {
        let line = "navigation GET https://a.example/cb?code=SECRET&state=1 (page https://u:pw@b.example/)";
        assert_eq!(
            text(line),
            "navigation GET https://a.example/cb?… (page https://b.example/)"
        );
        // Debug-quoted values, as `url = ?x` prints them.
        assert_eq!(
            text(r#"hint fired url=Some("https://a.example/?t=1") rapid=false"#),
            r#"hint fired url=Some("https://a.example/?…") rapid=false"#
        );
        assert_eq!(
            text("pane opened url=data:text/html,<b>x y</b>"),
            "pane opened url=data:…"
        );
        assert_eq!(
            text(r#"url="data:text/html,a b" visible=true"#),
            r#"url="data:…" visible=true"#
        );
        assert_eq!(
            text("open event urls=[\"https://x.example/a?b\", \"https://y.example/\"]"),
            "open event urls=[\"https://x.example/a?…\", \"https://y.example/\"]"
        );
    }

    #[test]
    fn punctuation_inside_a_query_or_password_does_not_end_it() {
        // `,`, `)` and `'` are legal unescaped in a query and in a password.
        assert_eq!(
            text("open https://a.example/x?token=abc,SECRET) now"),
            "open https://a.example/x?… now"
        );
        assert_eq!(
            text("auth https://u:a,SECRET@a.example/ ok"),
            "auth https://a.example/ ok"
        );
        // Chromium quotes URLs with `'` in its own log lines.
        assert_eq!(
            text("Refused to load 'https://a.example/s.js?k=SECRET' because it violates"),
            "Refused to load 'https://a.example/s.js?… because it violates"
        );
        // A URL without query keeps the punctuation after it.
        assert_eq!(
            text("urls=[https://x.example/a, https://y.example/]"),
            "urls=[https://x.example/a, https://y.example/]"
        );
        assert_eq!(
            text("x https://a.example/#SECRET,more y"),
            "x https://a.example/#… y"
        );
    }

    #[test]
    fn text_without_secrets_is_borrowed() {
        assert!(matches!(text("plain line, nothing here"), Cow::Borrowed(_)));
        assert!(matches!(
            text("loaded https://a.example/x"),
            Cow::Borrowed(_)
        ));
        assert!(matches!(text("metadata: none"), Cow::Borrowed(_)));
        assert_eq!(
            text("a word like update:3 stays"),
            "a word like update:3 stays"
        );
        // Multi-byte text around a URL.
        assert_eq!(text("é https://a.example/?x é"), "é https://a.example/?… é");
    }
}
