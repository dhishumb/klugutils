//! Saved logins (`:password-*`, `ermine://passwords`), the parts without I/O. A login is
//! keyed by the origin of the document its form was in (scheme, host and port, as
//! Chromium's password manager keys them) and the username; the password itself lives
//! only in the OS secret store (`crates/ermine-app/src/passwords.rs`), never here.
//!
//! What is here: origins from URLs and back from a store's attributes ([`origin`],
//! [`Parts`]), which origins may be saved at all ([`may_save`]), the logins of one origin
//! ([`for_origin`]), the sites never asked about ([`Never`]), the form values a page script
//! hands over ([`Captured`]), `secret-tool search`'s output ([`parse_secret_tool`]), the
//! test store's file ([`TestStore`]) and how a login is named on a command line
//! ([`quote_arg`], [`delete_command`]).

use std::fmt;

/// A saved login as Ermine lists it: no password.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Login {
    /// `https://example.com`, `http://localhost:8080` (no default port, no path).
    pub origin: String,
    pub user: String,
}

impl Login {
    pub fn new(origin: impl Into<String>, user: impl Into<String>) -> Self {
        Self {
            origin: origin.into(),
            user: user.into(),
        }
    }
}

/// The origin of `url` for logins: `scheme://host[:port]` for http and https URLs with a
/// host, None for anything else (`file:`, `data:`, `about:`, `ermine:` and opaque origins
/// have no logins). The host is lowercased and IDN-encoded, the default port left out.
pub fn origin(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    u.host_str()?;
    let o = u.origin();
    o.is_tuple().then(|| o.ascii_serialization())
}

/// An origin's scheme, host and port (the port given or the scheme's default): what a
/// Keychain internet-password item stores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parts {
    pub https: bool,
    pub host: String,
    pub port: u16,
}

impl Parts {
    pub fn of(origin: &str) -> Option<Self> {
        let u = url::Url::parse(origin).ok()?;
        let https = match u.scheme() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        Some(Self {
            https,
            host: u.host_str()?.to_string(),
            port: u.port_or_known_default()?,
        })
    }

    /// The origin these parts name (None for a host that does not parse).
    pub fn origin(&self) -> Option<String> {
        let scheme = if self.https { "https" } else { "http" };
        let host = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        origin(&format!("{scheme}://{host}:{}/", self.port))
    }
}

/// The host of an origin, for messages ("on example.com").
pub fn host(origin: &str) -> &str {
    let rest = origin.split_once("://").map_or(origin, |(_, r)| r);
    if let Some(v6) = rest.strip_prefix('[') {
        return v6.split(']').next().unwrap_or(v6);
    }
    rest.split(':').next().unwrap_or(rest)
}

/// Whether `host` is this machine: `localhost`, `*.localhost`, `127.0.0.0/8`, `::1`.
pub fn is_loopback(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

/// Why a login of an origin is not offered for saving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not an http(s) origin.
    NoOrigin,
    /// Plain http to another machine: the password went over the network unencrypted.
    Insecure,
}

/// Whether logins of `origin` may be saved: https, or http on this machine.
pub fn may_save(origin: &str) -> Result<(), Refusal> {
    let parts = Parts::of(origin).ok_or(Refusal::NoOrigin)?;
    if parts.https || is_loopback(&parts.host) {
        Ok(())
    } else {
        Err(Refusal::Insecure)
    }
}

/// The logins of `origin`, by username.
pub fn for_origin<'a>(logins: &'a [Login], origin: &str) -> Vec<&'a Login> {
    let mut out: Vec<&Login> = logins.iter().filter(|l| l.origin == origin).collect();
    out.sort_by(|a, b| a.user.cmp(&b.user));
    out
}

/// Sort and deduplicate a store's listing: by origin, then username.
pub fn sorted(mut logins: Vec<Login>) -> Vec<Login> {
    logins.sort();
    logins.dedup();
    logins
}

/// Longest username and password a page may hand over; longer values are not a login.
pub const MAX_USER: usize = 256;
pub const MAX_PASSWORD: usize = 1024;

/// What `passwords.js` read from a submitted (or focused) login form: a username (may be
/// empty: a password-only step) and a password (empty: a username-only step).
#[derive(Clone, PartialEq, Eq)]
pub struct Captured {
    pub user: String,
    pub pass: String,
    /// `location.origin` of the document: the page's word, only compared with the
    /// origin CEF reports for the frame.
    pub origin: String,
}

impl fmt::Debug for Captured {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Captured")
            .field("user", &self.user)
            .field("pass", &if self.pass.is_empty() { "" } else { "<set>" })
            .field("origin", &self.origin)
            .finish()
    }
}

impl Captured {
    /// From the script's `{user, pass, origin}`; None when it is not one (no username and
    /// no password, a value too long or with control characters).
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
        let user = s("user").trim().to_string();
        let pass = s("pass").to_string();
        let origin = s("origin").to_string();
        let clean =
            |t: &str, max: usize| t.chars().count() <= max && !t.chars().any(char::is_control);
        if (user.is_empty() && pass.is_empty())
            || !clean(&user, MAX_USER)
            || !clean(&pass, MAX_PASSWORD)
        {
            return None;
        }
        Some(Self { user, pass, origin })
    }
}

/// The sites never asked about (`N` at the save prompt, `:password-never`): one origin per
/// line, in the order they were added; kept in the encrypted store under `passwords-never`
/// (a file of that name in the home directory before 2.0).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Never(Vec<String>);

impl Never {
    /// Read the file's text: one origin per line; blank lines, `#` comments and lines that
    /// are not an origin are skipped.
    pub fn parse(text: &str) -> Self {
        let mut out: Vec<String> = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(o) = origin(line)
                && !out.contains(&o)
            {
                out.push(o);
            }
        }
        Self(out)
    }

    pub fn to_text(&self) -> String {
        self.0.iter().map(|o| format!("{o}\n")).collect()
    }

    pub fn contains(&self, origin: &str) -> bool {
        self.0.iter().any(|o| o == origin)
    }

    /// Add `origin`; false when it was there already.
    pub fn add(&mut self, origin: &str) -> bool {
        if self.contains(origin) {
            return false;
        }
        self.0.push(origin.to_string());
        true
    }

    /// Remove `origin`; false when it was not there.
    pub fn remove(&mut self, origin: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|o| o != origin);
        self.0.len() != before
    }

    pub fn origins(&self) -> &[String] {
        &self.0
    }
}

/// The attribute names Ermine gives its Secret Service items (`secret-tool store`).
pub const ATTR_APP: &str = "application";
pub const APP: &str = "ermine";
pub const ATTR_ORIGIN: &str = "ermine-origin";
pub const ATTR_USER: &str = "ermine-user";

/// The logins in `secret-tool search --all application ermine`'s output: blocks of
/// `key = value` lines, one per item, each starting with `[/path]`; Ermine's are those
/// with both `attribute.ermine-origin` and `attribute.ermine-user`. Its `secret = ...`
/// lines are skipped here (and the caller drops the text at once).
pub fn parse_secret_tool(out: &str) -> Vec<Login> {
    let mut logins = Vec::new();
    let mut cur: (Option<String>, Option<String>) = (None, None);
    let mut flush = |cur: &mut (Option<String>, Option<String>)| {
        if let (Some(o), Some(u)) = std::mem::take(cur) {
            logins.push(Login::new(o, u));
        }
    };
    for line in out.lines() {
        if line.starts_with('[') {
            flush(&mut cur);
            continue;
        }
        let Some((k, v)) = line.split_once(" = ") else {
            continue;
        };
        match k.trim() {
            "attribute.ermine-origin" => cur.0 = origin(v.trim()),
            "attribute.ermine-user" => cur.1 = Some(v.to_string()),
            _ => {}
        }
    }
    flush(&mut cur);
    sorted(logins)
}

/// The test store (`ERMINE_TEST_PASSWORD_STORE`, tests only): a JSON array of
/// `{origin, user, password}` in one file, in plain text.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TestStore {
    pub entries: Vec<(Login, String)>,
}

impl fmt::Debug for TestStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let logins: Vec<&Login> = self.entries.iter().map(|(l, _)| l).collect();
        f.debug_struct("TestStore")
            .field("logins", &logins)
            .finish()
    }
}

impl TestStore {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let items = v.as_array().ok_or("not a JSON array")?;
        let mut entries = Vec::new();
        for item in items {
            let s = |k: &str| item.get(k).and_then(|x| x.as_str()).map(str::to_string);
            let (Some(o), Some(u), Some(p)) = (s("origin"), s("user"), s("password")) else {
                return Err("an entry without origin, user or password".into());
            };
            entries.push((Login::new(o, u), p));
        }
        Ok(Self { entries })
    }

    pub fn to_text(&self) -> String {
        let items: Vec<serde_json::Value> = self
            .entries
            .iter()
            .map(|(l, p)| serde_json::json!({"origin": l.origin, "user": l.user, "password": p}))
            .collect();
        serde_json::to_string_pretty(&items).unwrap_or_default()
    }

    pub fn logins(&self) -> Vec<Login> {
        sorted(self.entries.iter().map(|(l, _)| l.clone()).collect())
    }

    pub fn get(&self, login: &Login) -> Option<&str> {
        self.entries
            .iter()
            .find(|(l, _)| l == login)
            .map(|(_, p)| p.as_str())
    }

    /// Add or replace `login`'s password.
    pub fn set(&mut self, login: &Login, password: &str) {
        match self.entries.iter_mut().find(|(l, _)| l == login) {
            Some(e) => e.1 = password.to_string(),
            None => self.entries.push((login.clone(), password.to_string())),
        }
    }

    pub fn delete(&mut self, login: &Login) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(l, _)| l != login);
        self.entries.len() != before
    }
}

/// An argument as the command line reads it back (`split`): as it is, or in double quotes
/// when it has whitespace, quotes or backslashes.
pub fn quote_arg(s: &str) -> String {
    if !s.is_empty()
        && !s.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '\\')
    {
        return s.to_string();
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// The command line that deletes `login` (`ermine://passwords`' links, completion).
pub fn delete_command(login: &Login) -> String {
    format!(
        "password-delete {} {}",
        quote_arg(&login.origin),
        quote_arg(&login.user)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert_eq!(
            origin("https://Example.COM/login?x=1#y").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            origin("https://example.com:443/").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            origin("http://localhost:8080/a").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            origin("https://user:pw@bücher.de/").as_deref(),
            Some("https://xn--bcher-kva.de")
        );
        assert_eq!(origin("http://[::1]:9/").as_deref(), Some("http://[::1]:9"));
        for none in [
            "file:///etc/passwd",
            "about:blank",
            "data:text/html,x",
            "ermine://passwords",
            "blob:https://a/1",
            "nonsense",
        ] {
            assert_eq!(origin(none), None, "{none}");
        }
    }

    #[test]
    fn parts_round_trip() {
        let p = Parts::of("https://example.com").unwrap();
        assert_eq!(
            p,
            Parts {
                https: true,
                host: "example.com".into(),
                port: 443
            }
        );
        assert_eq!(p.origin().as_deref(), Some("https://example.com"));
        let p = Parts::of("http://127.0.0.1:8790").unwrap();
        assert_eq!((p.https, p.port), (false, 8790));
        assert_eq!(p.origin().as_deref(), Some("http://127.0.0.1:8790"));
        let p = Parts {
            https: false,
            host: "::1".into(),
            port: 80,
        };
        assert_eq!(p.origin().as_deref(), Some("http://[::1]"));
        assert_eq!(Parts::of("ftp://x"), None);
        assert_eq!(host("https://example.com"), "example.com");
        assert_eq!(host("http://localhost:8080"), "localhost");
        assert_eq!(host("http://[::1]:9"), "::1");
    }

    #[test]
    fn save_rules() {
        assert_eq!(may_save("https://example.com"), Ok(()));
        assert_eq!(may_save("http://localhost:1"), Ok(()));
        assert_eq!(may_save("http://127.0.0.1:1"), Ok(()));
        assert_eq!(may_save("http://127.1.2.3"), Ok(()));
        assert_eq!(may_save("http://app.localhost"), Ok(()));
        assert_eq!(may_save("http://[::1]:5"), Ok(()));
        assert_eq!(may_save("http://example.com"), Err(Refusal::Insecure));
        assert_eq!(may_save("http://10.0.0.1"), Err(Refusal::Insecure));
        assert_eq!(
            may_save("http://localhost.example.com"),
            Err(Refusal::Insecure)
        );
        assert_eq!(may_save("file:///x"), Err(Refusal::NoOrigin));
    }

    #[test]
    fn logins_of_an_origin() {
        let all = sorted(vec![
            Login::new("https://b.example", "zed"),
            Login::new("https://a.example", "bob"),
            Login::new("https://b.example", "amy"),
            Login::new("https://a.example", "bob"),
            Login::new("https://b.example:8443", "amy"),
        ]);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0], Login::new("https://a.example", "bob"));
        let b: Vec<&str> = for_origin(&all, "https://b.example")
            .iter()
            .map(|l| l.user.as_str())
            .collect();
        assert_eq!(b, ["amy", "zed"]);
        // Exact origin: another port, scheme or subdomain is another site.
        assert_eq!(for_origin(&all, "http://b.example").len(), 0);
        assert_eq!(for_origin(&all, "https://x.b.example").len(), 0);
        assert_eq!(for_origin(&all, "https://b.example:8443").len(), 1);
    }

    #[test]
    fn captured_values() {
        let v = serde_json::json!({"user": " bob@example.com ", "pass": "hunter2 ", "origin": "https://a"});
        let c = Captured::from_json(&v).unwrap();
        assert_eq!(c.user, "bob@example.com");
        assert_eq!(c.pass, "hunter2 ", "a password keeps its spaces");
        assert_eq!(c.origin, "https://a");
        assert!(
            !format!("{c:?}").contains("hunter2"),
            "Debug hides the password"
        );
        // A username-only step and a password-only step are both captures.
        assert!(Captured::from_json(&serde_json::json!({"user": "bob"})).is_some());
        assert!(Captured::from_json(&serde_json::json!({"pass": "x"})).is_some());
        assert!(Captured::from_json(&serde_json::json!({"user": " ", "pass": ""})).is_none());
        assert!(Captured::from_json(&serde_json::Value::Null).is_none());
        let long = "x".repeat(MAX_PASSWORD + 1);
        assert!(Captured::from_json(&serde_json::json!({"user": "a", "pass": long})).is_none());
        assert!(Captured::from_json(&serde_json::json!({"user": "a\nb", "pass": "x"})).is_none());
    }

    #[test]
    fn never_list() {
        let mut n = Never::parse(
            "# sites\nhttps://a.example/\n\nhttps://a.example\nnot a url\nhttp://localhost:9/x\n",
        );
        assert_eq!(n.origins(), ["https://a.example", "http://localhost:9"]);
        assert!(n.contains("https://a.example"));
        assert!(!n.contains("https://b.example"));
        assert!(n.add("https://b.example"));
        assert!(!n.add("https://b.example"));
        assert!(n.remove("https://a.example"));
        assert!(!n.remove("https://a.example"));
        assert_eq!(n.to_text(), "http://localhost:9\nhttps://b.example\n");
        assert_eq!(Never::parse(&n.to_text()), n);
    }

    #[test]
    fn secret_tool_output() {
        let out = "[/org/freedesktop/secrets/collection/login/12]\n\
                   label = Ermine: example.com\n\
                   secret = hunter2\n\
                   created = 2026-11-04 10:00:00\n\
                   modified = 2026-11-04 10:00:00\n\
                   schema = org.freedesktop.Secret.Generic\n\
                   attribute.ermine-user = bob smith\n\
                   attribute.application = ermine\n\
                   attribute.ermine-origin = https://example.com\n\
                   [/org/freedesktop/secrets/collection/login/13]\n\
                   label = something else\n\
                   secret = x\n\
                   attribute.application = ermine\n\
                   [/org/freedesktop/secrets/collection/login/14]\n\
                   attribute.ermine-origin = http://localhost:8790\n\
                   attribute.ermine-user = amy\n";
        assert_eq!(
            parse_secret_tool(out),
            [
                Login::new("http://localhost:8790", "amy"),
                Login::new("https://example.com", "bob smith"),
            ]
        );
        assert!(parse_secret_tool("").is_empty());
    }

    #[test]
    fn test_store_file() {
        let mut s = TestStore::parse("").unwrap();
        let a = Login::new("http://localhost:1", "amy");
        s.set(&a, "pw1");
        s.set(&a, "pw2");
        s.set(&Login::new("http://localhost:1", "bob"), "pw3");
        assert_eq!(s.get(&a), Some("pw2"));
        let again = TestStore::parse(&s.to_text()).unwrap();
        assert_eq!(again, s);
        assert_eq!(again.logins().len(), 2);
        assert!(!format!("{again:?}").contains("pw2"));
        assert!(s.delete(&a));
        assert!(!s.delete(&a));
        assert_eq!(s.get(&a), None);
        assert!(TestStore::parse("{}").is_err());
        assert!(TestStore::parse("[{\"origin\": \"x\"}]").is_err());
    }

    #[test]
    fn command_lines() {
        assert_eq!(quote_arg("bob@example.com"), "bob@example.com");
        assert_eq!(quote_arg("bob smith"), "\"bob smith\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("a\"b\\c"), "\"a\\\"b\\\\c\"");
        for user in ["bob", "bob smith", "a\"b\\c", "it's", ""] {
            let line = delete_command(&Login::new("https://a.example", user));
            let words = crate::split::split(&line, false);
            assert_eq!(
                words,
                ["password-delete", "https://a.example", user],
                "{line}"
            );
        }
    }
}
