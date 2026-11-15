//! `CLOUD_LOGIN_URL`: the account login through **PingFederate**, in
//! crate (modelled on saml2aws's Ping provider). User + password go to
//! the Ping login form, the SAML assertion Ping answers with is exchanged
//! at STS (`AssumeRoleWithSAML`, [`super::saml`]) for temporary keys.
//!
//! 1. `GET CLOUD_LOGIN_URL` (`https://<ping>/idp/startSSO.ping?PartnerSpId=
//!    urn:amazon:webservices`), redirects followed by hand (at most
//!    [`MAX_REDIRECTS`]) with a small cookie [`Jar`]: the Ping session
//!    rides on cookies, and reqwest's automatic redirects carry none
//!    without its `cookies` feature.
//! 2. The page's forms are parsed ([`parse_forms`], no HTML crate). The
//!    form with a password input gets `CLOUD_USER` / `CLOUD_PASSWORD` in
//!    its user / password fields (`pf.username` / `pf.pass` when it has
//!    none by those names), every hidden input carried, `pf.ok=clicked`.
//! 3. Then, page by page (at most [`MAX_HOPS`] pass-through pages): an
//!    input named `SAMLResponse` ends the login; a password form again is
//!    a rejected login; a second-factor page is refused by name; a form
//!    with only hidden inputs (Ping's `pf.ok` / resume pages, a
//!    `SAMLRequest` relay) is submitted as a browser's script would;
//!    anything else is an "unexpected Ping page" error naming its title
//!    and form fields, so the flow can be adapted.
//!
//! No error carries the password, the assertion or a key; page text in
//! an error is ASCII-folded and cut short.

use std::sync::Arc;
use std::time::Duration;

use reqwest::Method;
use reqwest::header;

use super::account_login::TokenExchange;
use super::{AuthError, BoxFut, CloudEnv, CredKind, Creds, saml, sigv4};

/// The profile key holding the Ping SSO start URL.
pub const LOGIN_URL: &str = "CLOUD_LOGIN_URL";
/// A profile key that points the STS call elsewhere (a test fake, a VPC
/// endpoint): `http(s)://host[:port][/path]`.
pub const STS_ENDPOINT: &str = "STS_ENDPOINT";
/// Redirects followed per request.
pub const MAX_REDIRECTS: usize = 10;
/// Pass-through pages submitted after the login before giving up.
pub const MAX_HOPS: usize = 6;
/// The whole-request timeout of every Ping / STS call.
pub const PING_TIMEOUT: Duration = Duration::from_secs(30);

/// The error a re-shown login form gives.
pub const REJECTED: &str = "Ping rejected the login (user or password)";

const INPUTS: &[&str] = &[
    LOGIN_URL,
    "CLOUD_USER",
    "CLOUD_PASSWORD",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "CLOUD_ROLE",
    "CLOUD_ACCOUNT",
    "CLOUD_TOKEN_TTL_MIN",
    STS_ENDPOINT,
];

/// Ping's own field names, the fallback when the form has none by name.
const USER_FIELD: &str = "pf.username";
const PASS_FIELD: &str = "pf.pass";
/// Most of a page's visible text an error quotes.
const TEXT_CAP: usize = 120;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; kludge)";

// ---------------------------------------------------------------- HTML

/// One `<input>` (or `<select>` / `<textarea>`) of a form. `Debug` names
/// the field only: a value can be the assertion.
#[derive(Clone, PartialEq, Eq)]
pub struct Input {
    pub name: String,
    pub value: String,
    /// The lowercased `type` (`text` when absent; `select` / `textarea`).
    pub kind: String,
    /// A checkbox / radio's `checked`.
    pub checked: bool,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Input({} {})", self.kind, self.name)
    }
}

impl Input {
    /// A field a person would type into (not hidden, not a button, not a
    /// checkbox / radio).
    pub fn is_typed(&self) -> bool {
        !matches!(
            self.kind.as_str(),
            "hidden" | "submit" | "button" | "image" | "reset" | "checkbox" | "radio"
        )
    }
}

/// One `<form>`: its `action` (raw, entities decoded), lowercased
/// `method` (`get` when absent), `id` / `name` and its inputs in order.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Form {
    pub id: String,
    pub name: String,
    pub action: String,
    pub method: String,
    pub inputs: Vec<Input>,
}

impl Form {
    /// The input named `name` (ASCII case ignored).
    pub fn input(&self, name: &str) -> Option<&Input> {
        self.inputs
            .iter()
            .find(|i| i.name.eq_ignore_ascii_case(name))
    }

    /// The password field: `type="password"` or a `pf.pass`.
    pub fn password_input(&self) -> Option<&Input> {
        self.inputs
            .iter()
            .find(|i| i.kind == "password" || i.name.eq_ignore_ascii_case(PASS_FIELD))
    }

    /// The field names, in order (for errors).
    pub fn field_names(&self) -> Vec<&str> {
        self.inputs
            .iter()
            .filter(|i| !i.name.is_empty())
            .map(|i| i.name.as_str())
            .collect()
    }

    /// Nothing to type: what a page's script would submit on its own
    /// (Ping's `pf.ok` / resume pages, a SAML relay).
    pub fn is_pass_through(&self) -> bool {
        !self.inputs.iter().any(Input::is_typed)
    }

    /// The pairs a browser would submit: buttons left out, a checkbox /
    /// radio only when checked, `pf.ok` as `clicked` (what Ping's script
    /// sets on submit).
    pub fn fields(&self) -> Vec<(String, String)> {
        self.inputs
            .iter()
            .filter(|i| !i.name.is_empty())
            .filter(|i| !matches!(i.kind.as_str(), "submit" | "button" | "image" | "reset"))
            .filter(|i| !matches!(i.kind.as_str(), "checkbox" | "radio") || i.checked)
            .map(|i| {
                let v = if i.name.eq_ignore_ascii_case("pf.ok") {
                    "clicked".to_string()
                } else {
                    i.value.clone()
                };
                (i.name.clone(), v)
            })
            .collect()
    }

    /// [`Form::fields`] with the user and password filled in: the
    /// password input's name (else `pf.pass`), `pf.username` or the first
    /// typed text / email field (else `pf.username`).
    pub fn login_fields(&self, user: &str, password: &str) -> Vec<(String, String)> {
        let pass_name = self
            .password_input()
            .map(|i| i.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| PASS_FIELD.into());
        let user_name = self
            .input(USER_FIELD)
            .or_else(|| {
                self.inputs.iter().find(|i| {
                    i.is_typed()
                        && matches!(i.kind.as_str(), "text" | "email")
                        && !i.name.is_empty()
                })
            })
            .map(|i| i.name.clone())
            .unwrap_or_else(|| USER_FIELD.into());
        let mut out = self.fields();
        for (name, value) in [(user_name, user), (pass_name, password)] {
            match out.iter_mut().find(|(k, _)| *k == name) {
                Some(slot) => slot.1 = value.to_string(),
                None => out.push((name, value.to_string())),
            }
        }
        out
    }
}

/// `&amp;` `&lt;` `&gt;` `&quot;` `&apos;` `&nbsp;` and numeric entities
/// decoded; anything else left as written.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail[1..].find(';').map(|e| e + 1).filter(|e| *e <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => ent
                .strip_prefix("#x")
                .or_else(|| ent.strip_prefix("#X"))
                .map(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').map(|d| d.parse::<u32>().ok()))
                .flatten()
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `html` without comments, `<script>` and `<style>` bodies (a string in
/// a script must not read as a form). `<noscript>` stays: Ping's
/// pass-through pages put their submit button there.
fn strip_noise(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    const PAIRS: &[(&str, &str)] = &[
        ("<!--", "-->"),
        ("<script", "</script"),
        ("<style", "</style"),
    ];
    while i < html.len() {
        let next = PAIRS
            .iter()
            .filter_map(|(open, close)| lower[i..].find(open).map(|p| (i + p, *open, *close)))
            .min_by_key(|(p, _, _)| *p);
        let Some((at, open, close)) = next else {
            out.push_str(&html[i..]);
            break;
        };
        out.push_str(&html[i..at]);
        let after = at + open.len();
        i = match lower[after..].find(close) {
            None => html.len(),
            Some(c) => {
                let end = after + c + close.len();
                if close == "-->" {
                    end
                } else {
                    lower[end..].find('>').map_or(html.len(), |g| end + g + 1)
                }
            }
        };
        out.push(' ');
    }
    out
}

enum Tok {
    /// A start / void tag: lowercased name and attributes.
    Open(String, Vec<(String, String)>),
    /// `</name>`, lowercased.
    Close(String),
    Text(String),
}

/// The attributes inside a tag (`name="v"`, `name='v'`, `name=v`,
/// `name`), names lowercased, values entity-decoded.
fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'/') {
            i += 1;
        }
        if i == start {
            if i < b.len() {
                i += 1;
            }
            continue;
        }
        let name = s[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let vs = i + 1;
                let ve = s[vs..].find(q as char).map_or(s.len(), |e| vs + e);
                value = decode_entities(&s[vs..ve]);
                i = (ve + 1).min(b.len());
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = decode_entities(&s[vs..i]);
            }
        }
        out.push((name, value));
    }
    out
}

/// A flat tag / text stream over `html` (noise stripped first).
fn tokens(html: &str) -> Vec<Tok> {
    let html = strip_noise(html);
    let b = html.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut text_from = 0;
    let flush = |out: &mut Vec<Tok>, from: usize, to: usize| {
        if to > from {
            out.push(Tok::Text(html[from..to].to_string()));
        }
    };
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let (closing, name_at) = match b.get(i + 1) {
            Some(b'/') => (true, i + 2),
            Some(c) if c.is_ascii_alphabetic() => (false, i + 1),
            Some(b'!') | Some(b'?') => {
                // A doctype / processing instruction.
                flush(&mut out, text_from, i);
                i = html[i..].find('>').map_or(b.len(), |g| i + g + 1);
                text_from = i;
                continue;
            }
            _ => {
                i += 1;
                continue;
            }
        };
        let mut j = name_at;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'-' | b':')) {
            j += 1;
        }
        if j == name_at {
            i += 1;
            continue;
        }
        // The tag ends at the first `>` outside quotes.
        let mut k = j;
        let mut quote = None;
        while k < b.len() {
            match (quote, b[k]) {
                (None, b'"' | b'\'') => quote = Some(b[k]),
                (Some(q), c) if c == q => quote = None,
                (None, b'>') => break,
                _ => {}
            }
            k += 1;
        }
        flush(&mut out, text_from, i);
        let name = html[name_at..j].to_ascii_lowercase();
        out.push(if closing {
            Tok::Close(name)
        } else {
            Tok::Open(name, parse_attrs(&html[j..k.min(b.len())]))
        });
        i = (k + 1).min(b.len());
        text_from = i;
    }
    flush(&mut out, text_from, b.len());
    out
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Every `<form>` of `html` with its inputs (`<input>`, and the names of
/// `<select>` / `<textarea>` so a page needing them is not auto-submitted).
/// An unclosed form ends at the next one or the end of the page.
pub fn parse_forms(html: &str) -> Vec<Form> {
    let mut forms = Vec::new();
    let mut cur: Option<Form> = None;
    for t in tokens(html) {
        match t {
            Tok::Open(name, attrs) if name == "form" => {
                if let Some(f) = cur.take() {
                    forms.push(f);
                }
                cur = Some(Form {
                    id: attr(&attrs, "id").unwrap_or("").to_string(),
                    name: attr(&attrs, "name").unwrap_or("").to_string(),
                    action: attr(&attrs, "action").unwrap_or("").trim().to_string(),
                    method: attr(&attrs, "method")
                        .unwrap_or("get")
                        .trim()
                        .to_ascii_lowercase(),
                    inputs: Vec::new(),
                });
            }
            Tok::Close(name) if name == "form" => {
                if let Some(f) = cur.take() {
                    forms.push(f);
                }
            }
            Tok::Open(name, attrs) if matches!(name.as_str(), "input" | "select" | "textarea") => {
                if let Some(f) = cur.as_mut() {
                    let kind = if name == "input" {
                        attr(&attrs, "type")
                            .unwrap_or("text")
                            .trim()
                            .to_ascii_lowercase()
                    } else {
                        name.clone()
                    };
                    f.inputs.push(Input {
                        name: attr(&attrs, "name").unwrap_or("").trim().to_string(),
                        value: attr(&attrs, "value").unwrap_or("").to_string(),
                        kind,
                        checked: attr(&attrs, "checked").is_some(),
                    });
                }
            }
            _ => {}
        }
    }
    if let Some(f) = cur {
        forms.push(f);
    }
    forms
}

/// `<title>`'s text, whitespace collapsed (`None` when empty).
pub fn page_title(html: &str) -> Option<String> {
    let mut in_title = false;
    let mut text = String::new();
    for t in tokens(html) {
        match t {
            Tok::Open(n, _) if n == "title" => in_title = true,
            Tok::Close(n) if n == "title" => break,
            Tok::Text(s) if in_title => text.push_str(&s),
            _ => {}
        }
    }
    let t = collapse(&decode_entities(&text));
    (!t.is_empty()).then_some(t)
}

/// The page's text outside `<title>`, whitespace collapsed.
pub fn visible_text(html: &str) -> String {
    let mut in_title = false;
    let mut text = String::new();
    for t in tokens(html) {
        match t {
            Tok::Open(n, _) if n == "title" => in_title = true,
            Tok::Close(n) if n == "title" => in_title = false,
            Tok::Text(s) if !in_title => {
                text.push_str(&s);
                text.push(' ');
            }
            _ => {}
        }
    }
    collapse(&decode_entities(&text))
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `s` as printable ASCII (anything else `?`), cut to `max` chars with
/// `...`.
fn ascii_cut(s: &str, max: usize) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else {
                '?'
            }
        })
        .take(max)
        .collect();
    if s.chars().count() > max {
        out.push_str("...");
    }
    out
}

/// What an error calls the page: its title, else the start of its text.
fn page_summary(html: &str) -> String {
    match page_title(html) {
        Some(t) => ascii_cut(&t, TEXT_CAP),
        None => {
            let t = visible_text(html);
            if t.is_empty() {
                "(empty page)".into()
            } else {
                ascii_cut(&t, TEXT_CAP)
            }
        }
    }
}

// ---------------------------------------------------------------- URLs

/// `href` (a form action, a `Location`) resolved against the absolute
/// `base`; the fragment dropped. Absolute, scheme-relative, root-relative,
/// query-only and path-relative (with `.` / `..`) forms.
pub fn resolve(base: &str, href: &str) -> Result<String, String> {
    let href = href.trim();
    let href = href.split_once('#').map_or(href, |(h, _)| h);
    let base = base.split_once('#').map_or(base, |(b, _)| b);
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(href.to_string());
    }
    let (scheme, rest) = base
        .split_once("://")
        .ok_or_else(|| "a Ping page URL is not absolute".to_string())?;
    if href.is_empty() {
        return Ok(base.to_string());
    }
    if href.starts_with("//") {
        return Ok(format!("{scheme}:{href}"));
    }
    if let Some(colon) = href.find(':')
        && !href[..colon].contains(['/', '?'])
    {
        return Err(format!(
            "a Ping form points at a `{}:` URL",
            ascii_cut(&href[..colon], 20)
        ));
    }
    let cut = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path_q) = rest.split_at(cut);
    let base_path = path_q.split('?').next().unwrap_or("");
    let base_path = if base_path.is_empty() { "/" } else { base_path };
    let joined = if href.starts_with('/') {
        href.to_string()
    } else if href.starts_with('?') {
        format!("{base_path}{href}")
    } else {
        let dir = &base_path[..=base_path.rfind('/').unwrap_or(0)];
        format!("{dir}{href}")
    };
    Ok(format!("{scheme}://{authority}{}", normalize_path(&joined)))
}

/// `.` and `..` segments removed from a path (its query kept).
fn normalize_path(path_q: &str) -> String {
    let (path, query) = match path_q.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path_q, None),
    };
    let mut segs: Vec<&str> = Vec::new();
    let parts: Vec<&str> = path.split('/').collect();
    for (n, s) in parts.iter().enumerate() {
        let last = n + 1 == parts.len();
        match *s {
            "." => {
                if last {
                    segs.push("");
                }
            }
            ".." => {
                if segs.len() > 1 {
                    segs.pop();
                }
                if last {
                    segs.push("");
                }
            }
            s => segs.push(s),
        }
    }
    let mut out = segs.join("/");
    if !out.starts_with('/') {
        out.insert(0, '/');
    }
    match query {
        Some(q) => format!("{out}?{q}"),
        None => out,
    }
}

/// The host of `url`, lowercased, without the port (cookies don't
/// separate ports).
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = &rest[..rest.find(['/', '?']).unwrap_or(rest.len())];
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host.rfind(':') {
        Some(c) if !host.ends_with(']') => &host[..c],
        _ => host,
    };
    host.to_ascii_lowercase()
}

/// `scheme://host/path` of `url`: what an error may name (the query can
/// carry Ping's request tokens).
fn where_of(url: &str) -> String {
    ascii_cut(url.split(['?', '#']).next().unwrap_or(url), 160)
}

/// `pairs` as `application/x-www-form-urlencoded`.
pub fn form_encode(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                sigv4::uri_encode(k, false),
                sigv4::uri_encode(v, false)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

// ------------------------------------------------------------- cookies

struct Cookie {
    domain: String,
    /// No `Domain=`: only the host that set it.
    host_only: bool,
    name: String,
    value: String,
}

/// The cookies of one login, keyed by host (`Domain=` widens one to the
/// subdomains). Paths, `Secure` and dates beyond "deleted" are ignored:
/// the jar lives for one login against one IdP.
#[derive(Default)]
pub struct Jar {
    cookies: Vec<Cookie>,
}

impl Jar {
    /// Take one `Set-Cookie` header `host` answered with.
    pub fn store(&mut self, host: &str, header: &str) {
        let mut parts = header.split(';');
        let Some((name, value)) = parts.next().and_then(|nv| nv.split_once('=')) else {
            return;
        };
        let (name, value) = (name.trim().to_string(), value.trim().to_string());
        if name.is_empty() {
            return;
        }
        let mut domain = None;
        let mut deleted = false;
        for a in parts {
            let (k, v) = a.split_once('=').unwrap_or((a, ""));
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            match k.as_str() {
                "domain" if !v.is_empty() => {
                    domain = Some(v.trim_start_matches('.').to_ascii_lowercase())
                }
                "max-age" => deleted |= v.parse::<i64>().is_ok_and(|n| n <= 0),
                "expires" => deleted |= v.contains("1970"),
                _ => {}
            }
        }
        let host_only = domain.is_none();
        let domain = domain.unwrap_or_else(|| host.to_string());
        self.cookies
            .retain(|c| !(c.name == name && c.domain == domain));
        if !deleted {
            self.cookies.push(Cookie {
                domain,
                host_only,
                name,
                value,
            });
        }
    }

    /// The `Cookie` header for a request to `host`, if any.
    pub fn header(&self, host: &str) -> Option<String> {
        let v: Vec<String> = self
            .cookies
            .iter()
            .filter(|c| {
                c.domain == host || (!c.host_only && host.ends_with(&format!(".{}", c.domain)))
            })
            .map(|c| format!("{}={}", c.name, c.value))
            .collect();
        (!v.is_empty()).then(|| v.join("; "))
    }
}

// ---------------------------------------------------------------- flow

/// A page the login reached: its final URL and body.
pub struct Page {
    pub url: String,
    pub html: String,
}

/// `e` with its sources, the URL left out (its query can carry tokens).
fn net_error(e: reqwest::Error) -> String {
    let timeout = e.is_timeout();
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(s) = src {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        src = s.source();
    }
    if timeout {
        msg.push_str(" (timed out)");
    }
    msg
}

/// The HTTP client a login uses: no automatic redirects (the jar has to
/// see each hop), [`PING_TIMEOUT`].
pub fn client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10).min(timeout))
        .timeout(timeout)
        .build()
        .map_err(|e| format!("Ping: could not build the HTTP client: {e}"))
}

/// One login's HTTP state: the client and the cookie jar.
pub struct PingSession {
    http: reqwest::Client,
    jar: Jar,
}

/// Field names that mean a second factor, matched as substrings of a
/// typed field's name (lowercased).
const MFA_FIELDS: &[&str] = &[
    "otp",
    "passcode",
    "pingid",
    "totp",
    "mfa",
    "verification",
    "token",
];
/// Hidden fields that mean one (WebAuthn / device pages).
const MFA_HIDDEN: &[&str] = &["isWebAuthnSupportedByBrowser", "deviceId", "device"];
/// Page text that means one.
const MFA_TEXT: &[&str] = &[
    "verification code",
    "one-time",
    "approve",
    "pingid",
    "authenticator",
    "passcode",
];

/// The "second factor" error when the page asks for one.
fn second_factor(html: &str, forms: &[Form]) -> Option<String> {
    let mut hits: Vec<String> = Vec::new();
    for f in forms {
        for i in &f.inputs {
            let l = i.name.to_ascii_lowercase();
            let by_name = i.is_typed() && MFA_FIELDS.iter().any(|m| l.contains(m));
            let hidden = MFA_HIDDEN.iter().any(|m| i.name.eq_ignore_ascii_case(m));
            if (by_name || hidden) && !hits.contains(&i.name) {
                hits.push(i.name.clone());
            }
        }
        // An authentication adapter asking for something typed.
        if f.input("pf.adapterId").is_some() && f.password_input().is_none() {
            for i in f
                .inputs
                .iter()
                .filter(|i| i.is_typed() && !i.name.is_empty())
            {
                if !hits.contains(&i.name) {
                    hits.push(i.name.clone());
                }
            }
        }
    }
    let form_hit = forms.iter().find(|f| {
        let tag = format!("{} {}", f.id, f.name).to_ascii_lowercase();
        tag.contains("otp") || tag.contains("device")
    });
    let text = visible_text(html).to_ascii_lowercase();
    let text_hit = MFA_TEXT.iter().find(|m| text.contains(*m));
    if hits.is_empty() && form_hit.is_none() && text_hit.is_none() {
        return None;
    }
    let mut what = Vec::new();
    if !hits.is_empty() {
        what.push(format!(
            "form fields: {}",
            ascii_cut(&hits.join(", "), TEXT_CAP)
        ));
    } else if let Some(f) = form_hit {
        let id = if f.id.is_empty() { &f.name } else { &f.id };
        what.push(format!("form {}", ascii_cut(id, 40)));
    }
    if let Some(t) = page_title(html) {
        what.push(format!("page: {}", ascii_cut(&t, TEXT_CAP)));
    }
    if what.is_empty()
        && let Some(m) = text_hit
    {
        what.push(format!("page text mentions `{m}`"));
    }
    Some(format!(
        "Ping asks for a second factor ({}) - not supported yet",
        what.join("; ")
    ))
}

/// The "unexpected Ping page" error.
fn unexpected(html: &str, forms: &[Form]) -> String {
    let names: Vec<&str> = forms.iter().flat_map(Form::field_names).collect();
    let fields = if names.is_empty() {
        "none".to_string()
    } else {
        ascii_cut(&names.join(", "), 200)
    };
    format!(
        "unexpected Ping page: {}, form fields: {fields}",
        page_summary(html)
    )
}

impl PingSession {
    /// A session over `http` (built by [`client`]), empty jar.
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            jar: Jar::default(),
        }
    }

    /// `method url` (a form body when `body`), redirects followed by
    /// hand with the jar; the final 2xx page.
    pub async fn go(
        &mut self,
        method: Method,
        url: String,
        body: Option<String>,
    ) -> Result<Page, String> {
        let (mut method, mut url, mut body) = (method, url, body);
        for _ in 0..=MAX_REDIRECTS {
            let host = host_of(&url);
            let mut rb = self
                .http
                .request(method.clone(), &url)
                .header(header::USER_AGENT, USER_AGENT)
                .header(
                    header::ACCEPT,
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                );
            if let Some(c) = self.jar.header(&host) {
                rb = rb.header(header::COOKIE, c);
            }
            if let Some(b) = &body {
                rb = rb
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(b.clone());
            }
            let resp = rb.send().await.map_err(|e| {
                format!(
                    "Ping request to {} failed: {}",
                    where_of(&url),
                    net_error(e)
                )
            })?;
            for v in resp.headers().get_all(header::SET_COOKIE) {
                if let Ok(s) = v.to_str() {
                    self.jar.store(&host, s);
                }
            }
            let status = resp.status();
            if status.is_redirection() {
                let Some(loc) = resp
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                else {
                    return Err(format!(
                        "Ping answered HTTP {} without a Location at {}",
                        status.as_u16(),
                        where_of(&url)
                    ));
                };
                url = resolve(&url, loc)?;
                let code = status.as_u16();
                if code == 303 || (matches!(code, 301 | 302) && method == Method::POST) {
                    method = Method::GET;
                    body = None;
                }
                continue;
            }
            let html = resp
                .text()
                .await
                .map_err(|e| format!("Ping page at {}: {}", where_of(&url), net_error(e)))?;
            if !status.is_success() {
                return Err(format!(
                    "Ping answered HTTP {} at {} ({})",
                    status.as_u16(),
                    where_of(&url),
                    page_summary(&html)
                ));
            }
            return Ok(Page { url, html });
        }
        Err(format!(
            "Ping redirected more than {MAX_REDIRECTS} times (last: {})",
            where_of(&url)
        ))
    }

    /// Submit `form` of `page` with `fields`.
    async fn submit(
        &mut self,
        page: &Page,
        form: &Form,
        fields: &[(String, String)],
    ) -> Result<Page, String> {
        let target = resolve(&page.url, &form.action)?;
        let body = form_encode(fields);
        if form.method == "get" {
            let base = target.split('?').next().unwrap_or(&target).to_string();
            let url = if body.is_empty() {
                base
            } else {
                format!("{base}?{body}")
            };
            self.go(Method::GET, url, None).await
        } else {
            self.go(Method::POST, target, Some(body)).await
        }
    }

    /// From `start` to the base64 `SAMLResponse`: the login form filled
    /// with `user` / `password`, pass-through pages submitted (at most
    /// [`MAX_HOPS`]). The errors are the catalogue in the module docs;
    /// none carries the password (the caller scrubs it again).
    pub async fn saml_response(
        &mut self,
        start: &str,
        user: &str,
        password: &str,
    ) -> Result<String, String> {
        let mut page = self.go(Method::GET, start.to_string(), None).await?;
        let (mut sent_password, mut sent_user, mut hops) = (false, false, 0usize);
        loop {
            let forms = parse_forms(&page.html);
            if let Some(i) = forms
                .iter()
                .flat_map(|f| &f.inputs)
                .find(|i| i.name == "SAMLResponse")
            {
                let v: String = i.value.split_whitespace().collect();
                if v.is_empty() {
                    return Err("Ping sent an empty SAMLResponse".into());
                }
                return Ok(v);
            }
            if let Some(f) = forms.iter().find(|f| f.password_input().is_some()) {
                if sent_password {
                    return Err(REJECTED.into());
                }
                sent_password = true;
                let fields = f.login_fields(user, password);
                page = self.submit(&page, f, &fields).await?;
                continue;
            }
            // Identifier first: a `subject` page asks for the user alone.
            if !sent_user
                && !sent_password
                && let Some(f) = forms.iter().find(|f| {
                    f.input("subject").is_some()
                        && f.inputs
                            .iter()
                            .filter(|i| i.is_typed())
                            .all(|i| i.name.eq_ignore_ascii_case("subject"))
                })
            {
                sent_user = true;
                let mut fields = f.fields();
                for (k, v) in fields.iter_mut() {
                    if k.eq_ignore_ascii_case("subject") {
                        *v = user.to_string();
                    }
                }
                page = self.submit(&page, f, &fields).await?;
                continue;
            }
            if let Some(m) = second_factor(&page.html, &forms) {
                return Err(m);
            }
            if let Some(f) = forms.iter().find(|f| f.is_pass_through()) {
                hops += 1;
                if hops > MAX_HOPS {
                    return Err(format!(
                        "Ping login stopped after {MAX_HOPS} pass-through pages without a \
                         SAMLResponse (last: {})",
                        page_summary(&page.html)
                    ));
                }
                let fields = f.fields();
                page = self.submit(&page, f, &fields).await?;
                continue;
            }
            return Err(unexpected(&page.html, &forms));
        }
    }
}

/// `msg` with every secret masked and folded to ASCII.
fn scrub(msg: &str, secrets: &[&str]) -> String {
    let mut m = msg.to_string();
    for s in secrets.iter().filter(|s| s.len() >= 3) {
        m = m.replace(s, "***");
    }
    m.chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// The STS endpoint for `region`: `STS_ENDPOINT` when set, else the
/// regional `https://sts.<region>.amazonaws.com/` (`.com.cn` for China;
/// the global endpoint when the region is empty).
pub fn sts_endpoint(env: &CloudEnv, region: &str) -> Result<String, AuthError> {
    if let Some(e) = env.get(STS_ENDPOINT) {
        let (scheme, host, path) = crate::aws::split_endpoint(e)
            .map_err(|m| AuthError::NotConfigured(format!("{STS_ENDPOINT}: {m}")))?;
        return Ok(format!("{scheme}://{host}{path}/"));
    }
    Ok(match region.trim() {
        "" => "https://sts.amazonaws.com/".into(),
        r if r.starts_with("cn-") => format!("https://sts.{r}.amazonaws.com.cn/"),
        r => format!("https://sts.{r}.amazonaws.com/"),
    })
}

/// The account login through PingFederate + `AssumeRoleWithSAML`.
pub struct PingSamlExchange {
    timeout: Duration,
}

impl Default for PingSamlExchange {
    fn default() -> Self {
        Self::new()
    }
}

impl PingSamlExchange {
    /// [`PING_TIMEOUT`] per request.
    pub fn new() -> Self {
        Self::with_timeout(PING_TIMEOUT)
    }

    /// A custom per-request timeout (tests).
    pub fn with_timeout(timeout: Duration) -> Self {
        Self { timeout }
    }

    /// This exchange as a credential source.
    pub fn source() -> super::AccountLogin {
        super::AccountLogin::with_exchange(Arc::new(Self::new()))
    }
}

impl TokenExchange for PingSamlExchange {
    fn name(&self) -> &'static str {
        "ping"
    }

    fn label(&self) -> String {
        format!("ping ({LOGIN_URL})")
    }

    fn inputs(&self) -> &'static [&'static str] {
        INPUTS
    }

    fn origin(&self) -> &'static str {
        LOGIN_URL
    }

    fn exchange<'a>(
        &'a self,
        env: &'a CloudEnv,
        region: &'a str,
    ) -> BoxFut<'a, Result<Creds, AuthError>> {
        Box::pin(async move {
            let Some(url) = env.get(LOGIN_URL) else {
                return Err(AuthError::NotConfigured(format!(
                    "set {LOGIN_URL} in the profile"
                )));
            };
            let missing = env.missing(&["CLOUD_USER", "CLOUD_PASSWORD"]);
            if !missing.is_empty() {
                return Err(AuthError::NotConfigured(format!(
                    "set {} in the profile ({LOGIN_URL} uses it)",
                    missing.join(", ")
                )));
            }
            let lower = url.to_ascii_lowercase();
            if !lower.starts_with("https://") && !lower.starts_with("http://") {
                return Err(AuthError::NotConfigured(format!(
                    "{LOGIN_URL} must be an https:// URL (your Ping SSO start URL)"
                )));
            }
            let (user, password) = (
                env.get("CLOUD_USER").unwrap_or_default(),
                env.get("CLOUD_PASSWORD").unwrap_or_default(),
            );
            let ttl = match env.get("CLOUD_TOKEN_TTL_MIN") {
                Some(_) => Some(super::command::ttl(env)?.as_secs()),
                None => None,
            };
            let endpoint = sts_endpoint(env, region)?;
            let http = client(self.timeout).map_err(AuthError::Failed)?;

            let mut session = PingSession::new(http.clone());
            let assertion = session
                .saml_response(url, user, password)
                .await
                .map_err(|m| AuthError::Failed(scrub(&m, &[password])))?;
            let fail = |m: String| AuthError::Failed(scrub(&m, &[password, &assertion]));
            let xml = saml::decode_assertion(&assertion).map_err(fail)?;
            let parsed = saml::parse_assertion(&xml).map_err(fail)?;
            let role = saml::pick_role(
                &parsed.roles,
                env.get("CLOUD_ROLE"),
                env.get("CLOUD_ACCOUNT"),
            )
            .map_err(fail)?;
            let duration = saml::duration_seconds(ttl, parsed.session_duration);
            let sts = saml::assume_role_with_saml(&http, &endpoint, role, &assertion, duration)
                .await
                .map_err(fail)?;
            Ok(Creds {
                access_key_id: sts.access_key_id,
                secret_access_key: sts.secret_access_key,
                session_token: Some(sts.session_token),
                region: region.to_string(),
                expires_at: Some(sts.expiration),
                kind: CredKind::Token,
                stored: false,
            })
        })
    }
}

#[cfg(test)]
mod tests;
