//! Chromium-style URL match patterns (`*://*.example.com/*`), as qutebrowser uses them for
//! per-site settings. Also accepts the shorthand forms qutebrowser allows: no scheme
//! (`example.com`, any scheme), no path (`*` path), `<all_urls>`.

use std::fmt;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Host {
    Any,
    /// `*.example.com`: the domain itself or any subdomain.
    Subdomains(String),
    Exact(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlPattern {
    text: String,
    /// None: any scheme (`*` matches http/https/file/ftp... in qutebrowser's reading).
    scheme: Option<String>,
    host: Host,
    port: Option<u16>,
    /// Path with `*` wildcards; None means any path.
    path: Option<String>,
}

impl UrlPattern {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Pattern can't be empty".into());
        }
        if text == "<all_urls>" {
            return Ok(Self {
                text: text.into(),
                scheme: None,
                host: Host::Any,
                port: None,
                path: None,
            });
        }
        let (scheme, rest) = match text.split_once("://") {
            Some((s, r)) => (
                if s == "*" {
                    None
                } else {
                    Some(s.to_lowercase())
                },
                r,
            ),
            None => match text.split_once(':') {
                // `about:blank`, `qute://` without slashes are not patterns we support.
                Some((s, _)) if !s.contains('.') && !s.contains('*') => {
                    return Err(format!("Unsupported scheme pattern: {text}"));
                }
                _ => (None, text),
            },
        };
        let (hostport, path) = match rest.find('/') {
            Some(i) => (&rest[..i], Some(rest[i..].to_string())),
            None => (rest, None),
        };
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p != "*" => (
                h,
                Some(p.parse::<u16>().map_err(|_| format!("Invalid port: {p}"))?),
            ),
            Some((h, _)) => (h, None),
            None => (hostport, None),
        };
        let host = host.trim_end_matches('.').to_lowercase();
        if host
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@'))
        {
            return Err(format!("Invalid host in pattern: {text}"));
        }
        let host = if host.is_empty() || host == "*" {
            if scheme.as_deref() != Some("file") && host.is_empty() {
                return Err(format!("Pattern without host: {text}"));
            }
            Host::Any
        } else if let Some(rest) = host.strip_prefix("*.") {
            if rest.is_empty() || rest.contains('*') {
                return Err(format!("Invalid host pattern: {text}"));
            }
            Host::Subdomains(rest.to_string())
        } else if host.contains('*') {
            return Err(format!(
                "Invalid host pattern (wildcard must be `*.`): {text}"
            ));
        } else {
            Host::Exact(host)
        };
        let path = match path.as_deref() {
            None | Some("/*") | Some("*") => None,
            Some(p) => Some(p.to_string()),
        };
        Ok(Self {
            text: text.into(),
            scheme,
            host,
            port,
            path,
        })
    }

    pub fn matches(&self, url: &Url) -> bool {
        if let Some(s) = &self.scheme
            && url.scheme() != s
        {
            return false;
        }
        let host = url
            .host_str()
            .unwrap_or("")
            .trim_end_matches('.')
            .to_lowercase();
        let host_ok = match &self.host {
            Host::Any => true,
            Host::Exact(h) => &host == h,
            Host::Subdomains(d) => &host == d || host.ends_with(&format!(".{d}")),
        };
        if !host_ok {
            return false;
        }
        if let Some(p) = self.port
            && url.port_or_known_default() != Some(p)
        {
            return false;
        }
        match &self.path {
            None => true,
            Some(pat) => {
                let path = match url.query() {
                    Some(q) => format!("{}?{}", url.path(), q),
                    None => url.path().to_string(),
                };
                glob_match(pat, &path)
            }
        }
    }

    pub fn matches_str(&self, url: &str) -> bool {
        Url::parse(url).map(|u| self.matches(&u)).unwrap_or(false)
    }

    /// The origin part of the pattern: its scheme (None: any), its host (None: any;
    /// `(true, d)`: `d` and its subdomains; `(false, h)`: exactly `h`) and its port.
    pub fn origin_parts(&self) -> (Option<&str>, Option<(bool, &str)>, Option<u16>) {
        let host = match &self.host {
            Host::Any => None,
            Host::Subdomains(d) => Some((true, d.as_str())),
            Host::Exact(h) => Some((false, h.as_str())),
        };
        (self.scheme.as_deref(), host, self.port)
    }

    /// The pattern as a Chromium content settings pattern (`[scheme://][[*.]]host[:port]`,
    /// what `profile.content_settings.exceptions.*` keys are made of), for the web sites it
    /// names: `None` for a scheme other than http(s) and for any host (which would not be
    /// a site exception). Content settings patterns have no paths, so a path is dropped:
    /// `*://*.example.com/app/*` names all of `example.com`.
    pub fn content_settings_pattern(&self) -> Option<String> {
        let host = match &self.host {
            Host::Any => return None,
            Host::Subdomains(d) => format!("[*.]{d}"),
            Host::Exact(h) => h.clone(),
        };
        let mut out = match self.scheme.as_deref() {
            None => String::new(),
            Some(s @ ("http" | "https")) => format!("{s}://"),
            Some(_) => return None,
        };
        out.push_str(&host);
        if let Some(p) = self.port {
            out.push_str(&format!(":{p}"));
        }
        Some(out)
    }
}

impl fmt::Display for UrlPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// `*` matches any run of characters (including none); everything else is literal.
fn glob_match(pat: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pat: &str, url: &str) -> bool {
        UrlPattern::parse(pat).unwrap().matches_str(url)
    }

    #[test]
    fn hosts_and_subdomains() {
        assert!(m("*://*.example.com/*", "https://example.com/"));
        assert!(m("*://*.example.com/*", "http://a.b.example.com/x?y=1"));
        assert!(!m("*://*.example.com/*", "https://notexample.com/"));
        assert!(m("*://example.com/*", "https://example.com/path"));
        assert!(!m("*://example.com/*", "https://www.example.com/"));
        assert!(m("example.com", "https://example.com/anything"));
        assert!(m("<all_urls>", "ftp://x.y/"));
    }

    #[test]
    fn scheme_port_path() {
        assert!(m("https://example.com/*", "https://example.com/"));
        assert!(!m("https://example.com/*", "http://example.com/"));
        assert!(m("*://example.com:8080/*", "http://example.com:8080/"));
        assert!(!m("*://example.com:8080/*", "http://example.com/"));
        assert!(m("*://example.com/foo*", "https://example.com/foo/bar"));
        assert!(!m("*://example.com/foo*", "https://example.com/bar/foo"));
        assert!(m("*://*/*.png", "https://example.com/img/a.png"));
        assert!(m("file:///*", "file:///home/x/a.html"));
    }

    #[test]
    fn content_settings_patterns() {
        let c = |p: &str| UrlPattern::parse(p).unwrap().content_settings_pattern();
        assert_eq!(
            c("*://teams.microsoft.com/*").as_deref(),
            Some("teams.microsoft.com")
        );
        assert_eq!(
            c("*://*.sharepoint.com/*").as_deref(),
            Some("[*.]sharepoint.com")
        );
        assert_eq!(c("*.office.com").as_deref(), Some("[*.]office.com"));
        assert_eq!(
            c("https://outlook.office.com/mail/*").as_deref(),
            Some("https://outlook.office.com")
        );
        assert_eq!(
            c("http://localhost:8790/*").as_deref(),
            Some("http://localhost:8790")
        );
        assert_eq!(c("*://*/*"), None);
        assert_eq!(c("<all_urls>"), None);
        assert_eq!(c("file:///*"), None);
    }

    #[test]
    fn invalid() {
        assert!(UrlPattern::parse("").is_err());
        assert!(UrlPattern::parse("*://ex*ample.com/").is_err());
        assert!(UrlPattern::parse("*://example.com:abc/").is_err());
    }

    #[test]
    fn glob() {
        assert!(glob_match("/a*b", "/axxb"));
        assert!(glob_match("*", ""));
        assert!(!glob_match("/a*b", "/axxbc"));
        assert!(glob_match("/*/*", "/a/b/c"));
    }
}
