//! `kludge http import <url>` (7.7): find an OpenAPI 3 definition from a
//! link, in the CLI process, over the profile's connection settings.
//!
//! 1. GET the URL. A body that parses (JSON, else YAML) with a top-level
//!    `openapi` starting `3.` is the definition; a top-level `swagger`
//!    (2.0) is refused.
//! 2. An HTML page: the definition's address from it - Swagger UI's
//!    inline `SwaggerUIBundle({...})` config (`url: '...'`, or the first
//!    `urls: [{url: ...}]` entry; FastAPI writes `url: '/openapi.json'`),
//!    ReDoc's `<redoc spec-url="...">` / `Redoc.init("...")` - resolved
//!    against the page URL, fetched and checked as in 1.
//! 3. Else the same origin's [`FALLBACK_PATHS`], in order; the first that
//!    is OpenAPI 3 wins.
//! 4. Nothing: an error naming every URL tried.
//!
//! A 401 / 403 at any step is [`FetchError::NeedsAuth`] (the CLI's exit
//! 3). A token (`--token -`, or a preset's) goes out as `Authorization:
//! Bearer` on every fetch to the given URL's origin only; it is never
//! stored, logged or in a `Debug` ([`Fetched`] holds no token).

use reqwest::Url;

use super::openapi::{DocKind, kind_of};

/// Tried, in order, on the given URL's origin when neither it nor its
/// page names a definition.
pub const FALLBACK_PATHS: &[&str] = &["/openapi.json", "/v3/api-docs", "/swagger.json"];

/// A fetched body larger than this is refused.
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// Whether `arg` is a link (`http://` / `https://`, any case) rather than
/// a path.
pub fn is_url(arg: &str) -> bool {
    let a = arg.trim().to_ascii_lowercase();
    a.starts_with("http://") || a.starts_with("https://")
}

/// The definition found.
#[derive(Clone, PartialEq, Eq)]
pub struct Fetched {
    /// The definition's text (OpenAPI 3, JSON or YAML).
    pub text: String,
    /// The URL it was fetched from (what `Collection::source_url` keeps).
    pub definition: String,
    /// Every URL fetched, in order.
    pub tried: Vec<String>,
}

impl std::fmt::Debug for Fetched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fetched")
            .field("text", &format_args!("<{} bytes>", self.text.len()))
            .field("definition", &self.definition)
            .field("tried", &self.tried)
            .finish()
    }
}

/// Why no definition came back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// `url` answered 401 / 403: the CLI exits 3.
    NeedsAuth { url: String, status: u16 },
    /// Anything else (exit 1): the line, without `kludge: http import: `.
    Failed(String),
}

impl FetchError {
    /// The one stderr line, without the `kludge: http import: ` prefix.
    pub fn line(&self) -> String {
        match self {
            Self::NeedsAuth { url, status } => {
                format!("{url} answered {status} - retry with --preset <PREFIX> or --token -")
            }
            Self::Failed(m) => m.clone(),
        }
    }
}

/// `url is Swagger 2.0 ...`.
fn swagger(url: &str) -> FetchError {
    FetchError::Failed(format!("{url} is Swagger 2.0 (only OpenAPI 3 is imported)"))
}

/// One GET's answer.
struct Got {
    status: u16,
    text: String,
}

impl Got {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// GET `url`, the bearer `token` only when its origin is `origin`.
async fn get(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    origin: &str,
) -> Result<Got, FetchError> {
    let mut b = client.get(url).header(
        "accept",
        "application/json, application/yaml, text/html;q=0.9, */*;q=0.5",
    );
    if let Some(t) = token
        && origin_of(url).as_deref() == Some(origin)
    {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let resp = b
        .send()
        .await
        .map_err(|e| FetchError::Failed(format!("{url}: {}", plain_error(&e))))?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Err(FetchError::NeedsAuth {
            url: url.to_string(),
            status,
        });
    }
    if resp
        .content_length()
        .is_some_and(|n| n as usize > MAX_BYTES)
    {
        return Err(FetchError::Failed(format!(
            "{url}: over the {} MB limit",
            MAX_BYTES / (1024 * 1024)
        )));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| FetchError::Failed(format!("{url}: {}", plain_error(&e))))?;
    if bytes.len() > MAX_BYTES {
        return Err(FetchError::Failed(format!(
            "{url}: over the {} MB limit",
            MAX_BYTES / (1024 * 1024)
        )));
    }
    Ok(Got {
        status,
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// reqwest's error with its causes, never a header.
fn plain_error(e: &reqwest::Error) -> String {
    let mut out = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        out.push_str(": ");
        out.push_str(&s.to_string());
        src = s.source();
    }
    out
}

/// `scheme://host[:port]` of `url`.
pub(crate) fn origin_of(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    Some(u.origin().ascii_serialization())
}

/// Find the OpenAPI 3 definition `url` leads to (module docs), with
/// `client` (the profile's connection) and `token` as `Bearer` on the
/// given URL's origin.
pub async fn discover(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> Result<Fetched, FetchError> {
    let start = Url::parse(url.trim())
        .map_err(|e| FetchError::Failed(format!("`{url}` is not a URL ({e})")))?;
    let url = start.to_string();
    let origin = start.origin().ascii_serialization();
    let mut tried: Vec<String> = vec![url.clone()];
    let found = |text: String, definition: String, tried: &[String]| Fetched {
        text,
        definition,
        tried: tried.to_vec(),
    };
    // 1: the URL itself (a network error ends it here).
    let got = get(client, &url, token, &origin).await?;
    if got.ok() {
        match kind_of(&got.text) {
            DocKind::OpenApi3 => return Ok(found(got.text, url, &tried)),
            DocKind::Swagger2 => return Err(swagger(&url)),
            DocKind::Other => {}
        }
        // 2: a docs page naming its definition.
        if let Some(addr) = spec_address(&got.text)
            && let Ok(link) = start.join(&addr)
        {
            let link = link.to_string();
            if !tried.contains(&link) {
                tried.push(link.clone());
                match get(client, &link, token, &origin).await {
                    Ok(g) if g.ok() => match kind_of(&g.text) {
                        DocKind::OpenApi3 => return Ok(found(g.text, link, &tried)),
                        DocKind::Swagger2 => return Err(swagger(&link)),
                        DocKind::Other => {}
                    },
                    Err(e @ FetchError::NeedsAuth { .. }) => return Err(e),
                    Ok(_) | Err(FetchError::Failed(_)) => {}
                }
            }
        }
    }
    // 3: the usual places on the same origin.
    let mut swagger_at: Option<String> = None;
    for p in FALLBACK_PATHS {
        let u = format!("{origin}{p}");
        if tried.contains(&u) {
            continue;
        }
        tried.push(u.clone());
        match get(client, &u, token, &origin).await {
            Ok(g) if g.ok() => match kind_of(&g.text) {
                DocKind::OpenApi3 => return Ok(found(g.text, u, &tried)),
                DocKind::Swagger2 => {
                    swagger_at.get_or_insert(u);
                }
                DocKind::Other => {}
            },
            Err(e @ FetchError::NeedsAuth { .. }) => return Err(e),
            Ok(_) | Err(FetchError::Failed(_)) => {}
        }
    }
    if let Some(u) = swagger_at {
        return Err(swagger(&u));
    }
    Err(FetchError::Failed(format!(
        "no OpenAPI 3 definition found (tried {})",
        tried.join(", ")
    )))
}

/// The definition's address an HTML docs page names (as written, not yet
/// resolved): Swagger UI's `SwaggerUIBundle({ url: ... })` (or the first
/// of its `urls`), else ReDoc's `spec-url="..."` / `Redoc.init("...")`.
pub fn spec_address(html: &str) -> Option<String> {
    if let Some(i) = html.find("SwaggerUIBundle(")
        && let Some(v) = js_string_key(&html[i..], "url")
    {
        return Some(v);
    }
    if let Some(v) = attr_value(html, "spec-url") {
        return Some(v);
    }
    for call in ["Redoc.init(", "RedocStandalone.init("] {
        if let Some(i) = html.find(call)
            && let Some((v, _)) = string_at(html[i + call.len()..].trim_start())
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// A quoted string literal at the start of `s` (`'..'`, `".."` or a
/// backtick one): its text and the rest after it.
fn string_at(s: &str) -> Option<(String, &str)> {
    let q = s.chars().next().filter(|c| matches!(c, '\'' | '"' | '`'))?;
    let body = &s[1..];
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            if let Some((_, n)) = chars.next() {
                out.push(n);
            }
            continue;
        }
        if c == q {
            return Some((out, &body[i + 1..]));
        }
        out.push(c);
    }
    None
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

/// The first string value of key `key` in a JS object literal in `s`
/// (`key: '..'`, `"key": ".."`, `'key': '..'`); a key whose value is not
/// a string literal is passed over.
fn js_string_key(s: &str, key: &str) -> Option<String> {
    let mut from = 0;
    while let Some(off) = s[from..].find(key) {
        let i = from + off;
        from = i + key.len();
        let before = s[..i].chars().next_back();
        let quoted = matches!(before, Some('"') | Some('\''));
        if before.is_some_and(|c| ident_char(c)) {
            continue;
        }
        let mut rest = &s[i + key.len()..];
        if rest.chars().next().is_some_and(ident_char) {
            continue;
        }
        if quoted {
            match rest.chars().next() {
                Some(c) if Some(c) == before => rest = &rest[1..],
                _ => continue,
            }
        }
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix(':') else {
            continue;
        };
        if let Some((v, _)) = string_at(rest.trim_start())
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// The value of HTML attribute `name` (`name="..."` / `name='...'`).
fn attr_value(html: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(off) = html[from..].find(name) {
        let i = from + off;
        from = i + name.len();
        if html[..i]
            .chars()
            .next_back()
            .is_some_and(|c| ident_char(c) || c == '-')
        {
            continue;
        }
        let rest = html[i + name.len()..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        if let Some((v, _)) = string_at(rest.trim_start())
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_comes_from_swagger_ui_or_redoc() {
        let fastapi = r##"<!DOCTYPE html><html><head><title>API - Swagger UI</title></head><body>
<div id="swagger-ui"></div>
<script>
    const ui = SwaggerUIBundle({
        url: '/openapi.json',
    "dom_id": "#swagger-ui",
"layout": "BaseLayout",
    oauth2RedirectUrl: window.location.origin + '/docs/oauth2-redirect',
    })
</script></body></html>"##;
        assert_eq!(spec_address(fastapi).as_deref(), Some("/openapi.json"));
        let urls = r#"<script>SwaggerUIBundle({ dom_id: '#x', urls: [{"url": "v1/spec.yaml", name: "v1"}, {url: "v2.json"}] })</script>"#;
        assert_eq!(spec_address(urls).as_deref(), Some("v1/spec.yaml"));
        let not_a_string =
            r#"SwaggerUIBundle({ url: window.spec, configUrl: "x", "url": "a.json" })"#;
        assert_eq!(spec_address(not_a_string).as_deref(), Some("a.json"));
        let redoc = r#"<redoc spec-url="/openapi.json"></redoc>"#;
        assert_eq!(spec_address(redoc).as_deref(), Some("/openapi.json"));
        let init = r#"<script>Redoc.init('spec/api.yaml', {}, el)</script>"#;
        assert_eq!(spec_address(init).as_deref(), Some("spec/api.yaml"));
        assert_eq!(spec_address("<html>nothing</html>"), None);
    }

    #[test]
    fn urls_and_origins() {
        assert!(is_url("http://h/docs") && is_url(" HTTPS://h") && !is_url("./api.yaml"));
        assert_eq!(
            origin_of("http://127.0.0.1:8000/docs").as_deref(),
            Some("http://127.0.0.1:8000")
        );
        let e = FetchError::NeedsAuth {
            url: "http://h/docs".into(),
            status: 401,
        };
        assert_eq!(
            e.line(),
            "http://h/docs answered 401 - retry with --preset <PREFIX> or --token -"
        );
    }
}
