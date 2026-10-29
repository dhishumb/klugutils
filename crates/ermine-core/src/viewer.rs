//! The built-in JSON and Markdown viewers (`content.viewer.json`, `content.viewer.markdown`):
//! which documents qualify, and the HTML that is shown in front of their text.
//!
//! Pure. The shell reads a document's text, renders it here and puts the result into the
//! same document, in its own origin (never an `ermine://` page). The original `<pre>`
//! stays in the page behind the Raw toggle, which is CSS only ([`page_html`], [`CSS`]), so
//! it works where a page's CSP or sandbox stops scripts.
//!
//! JSON is validated with `serde_json` and then rendered from the text itself, so key
//! order and numbers stay exactly as written. Strings are shown in their JSON form;
//! http(s) URLs in them become links. Objects and arrays are `<details>` (collapsible
//! without page JavaScript), at most [`MAX_DEPTH`] deep; below that a value is shown as
//! its raw text. Markdown goes through [`crate::markdown`] (raw HTML escaped, links only
//! to safe schemes).

use crate::markdown::{self, escape};
use std::fmt::Write;

/// JSON longer than this (bytes) stays raw: the page is shown as Chromium shows it.
pub const MAX_TEXT: usize = 5 * 1024 * 1024;

/// Markdown longer than this stays raw. Lower than [`MAX_TEXT`]: crafted inline markup
/// (thousands of unclosed `[`) makes [`crate::markdown`] scan up to 4,096 characters per
/// opener, about 4 s per MB on a worker thread; real READMEs take milliseconds.
pub const MAX_MARKDOWN: usize = 1024 * 1024;

/// How deep JSON objects and arrays render as collapsible blocks; deeper values are
/// shown as their raw text (serde_json stops parsing at 128 levels anyway).
pub const MAX_DEPTH: usize = 64;

/// Rendered HTML longer than this is not shown: a document of millions of tiny values
/// would make a DOM Chromium takes long to lay out.
pub const MAX_HTML: usize = 64 * 1024 * 1024;

/// JSON longer than this (bytes) opens with only its outermost object or array expanded:
/// Chromium lays out a fully expanded 5 MB document (about 1.5 million elements) in
/// seconds, collapsed blocks cost next to nothing until opened.
pub const EXPAND_ALL: usize = 1024 * 1024;

/// A viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Json,
    Markdown,
}

impl Kind {
    /// The setting that turns this viewer on or off (per site).
    pub fn setting(self) -> &'static str {
        match self {
            Kind::Json => "content.viewer.json",
            Kind::Markdown => "content.viewer.markdown",
        }
    }
}

/// The viewer for a document with MIME type `content_type` (`document.contentType`; a
/// `; charset=..` suffix is allowed) at `url`, if any: JSON for `application/json`,
/// `text/json` and `*/*+json`; Markdown for `text/markdown`, `text/x-markdown`, and
/// `text/plain` whose URL path ends in `.md` or `.markdown`. Only http(s) and `file:`
/// documents: never `ermine://`, `qute://` or `view-source:`.
pub fn classify(content_type: &str, url: &str) -> Option<Kind> {
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https" | "file") {
        return None;
    }
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let (top, sub) = mime.split_once('/')?;
    match (top, sub) {
        ("application" | "text", "json") => Some(Kind::Json),
        ("text", "markdown" | "x-markdown") => Some(Kind::Markdown),
        ("text", "plain") => {
            let path = parsed.path().to_ascii_lowercase();
            (path.ends_with(".md") || path.ends_with(".markdown")).then_some(Kind::Markdown)
        }
        _ if !top.is_empty() && sub.len() > "+json".len() && sub.ends_with("+json") => {
            Some(Kind::Json)
        }
        _ => None,
    }
}

/// The viewer's HTML for `text` (the bar with the Raw toggle, then the rendered view), or
/// None when the page stays raw: text past [`max_text`], JSON that does not parse, a
/// result past [`MAX_HTML`].
pub fn render(kind: Kind, text: &str) -> Option<String> {
    if text.len() > max_text(kind) {
        return None;
    }
    let view = match kind {
        Kind::Json => json_html(text)?,
        Kind::Markdown => markdown_html(text),
    };
    (view.len() <= MAX_HTML).then(|| page_html(&view))
}

/// The longest text (bytes) `kind` renders.
pub fn max_text(kind: Kind) -> usize {
    match kind {
        Kind::Json => MAX_TEXT,
        Kind::Markdown => MAX_MARKDOWN,
    }
}

/// The bar (a CSS-only Raw toggle) and `view`. [`CSS`] hides the original `<pre>` while
/// the toggle is off and the view while it is on. The word "Raw" is CSS content, so caret
/// mode starts in the view, and search and copied text do not include it.
pub fn page_html(view: &str) -> String {
    format!(
        "<div class=\"ermine-bar\"><label><input type=\"checkbox\" id=\"ermine-viewer-raw\" \
         title=\"Show the text as served\"></label></div><div class=\"ermine-view\">{view}</div>"
    )
}

/// Markdown as the viewer shows it.
pub fn markdown_html(text: &str) -> String {
    format!(
        "<article class=\"ermine-md\">{}</article>",
        markdown::to_html(text)
    )
}

/// The viewer's stylesheet, light and dark, scoped to `#ermine-viewer` (the box the shell
/// inserts). The shell sets it as a constructed stylesheet, which a page's CSP does not
/// block as it would a `<style>` element.
pub const CSS: &str = r#"
#ermine-viewer { --dim: #6a737d; --key: #881391; --str: #1a1aa6; --num: #098658; --lit: #0451a5; --line: #d0d7de; --code: rgba(127,127,127,.12); }
@media (prefers-color-scheme: dark) {
  #ermine-viewer { --dim: #8b949e; --key: #d2a8ff; --str: #a5d6ff; --num: #7ee787; --lit: #79c0ff; --line: #30363d; }
}
body:not(:has(#ermine-viewer-raw:checked)) > pre { display: none; }
body > .json-formatter-container { display: none; }
body:has(#ermine-viewer-raw:checked) #ermine-viewer .ermine-view { display: none; }
#ermine-viewer .ermine-bar { font: 12px system-ui, sans-serif; color: var(--dim); padding: 2px 0 6px; border-bottom: 1px solid var(--line); margin-bottom: 8px; }
#ermine-viewer .ermine-bar label::after { content: " Raw"; }
#ermine-viewer .ermine-json { font: 13px/1.45 ui-monospace, Menlo, Consolas, monospace; white-space: pre-wrap; overflow-wrap: anywhere; padding-left: 2ch; }
#ermine-viewer .ermine-json .i { padding-left: 2ch; }
#ermine-viewer .ermine-json summary { list-style: none; cursor: pointer; }
#ermine-viewer .ermine-json summary::-webkit-details-marker { display: none; }
#ermine-viewer .ermine-json summary::before { content: "\25BE"; display: inline-block; width: 2ch; margin-left: -2ch; color: var(--dim); }
#ermine-viewer .ermine-json details:not([open]) > summary::before { content: "\25B8"; }
#ermine-viewer .ermine-json details[open] > summary > .c { display: none; }
#ermine-viewer .ermine-json .c small { font-size: inherit; color: var(--dim); }
#ermine-viewer .ermine-json b { font-weight: inherit; color: var(--key); }
#ermine-viewer .ermine-json s { text-decoration: none; color: var(--str); }
#ermine-viewer .ermine-json s a { color: inherit; }
#ermine-viewer .ermine-json u { text-decoration: none; color: var(--num); }
#ermine-viewer .ermine-json i { font-style: normal; font-weight: 600; color: var(--lit); }
#ermine-viewer .ermine-json code { font: inherit; color: var(--dim); }
#ermine-viewer .ermine-md { font: 16px/1.6 system-ui, -apple-system, "Segoe UI", sans-serif; max-width: 48em; margin: 0 auto; padding: 0 1em 3em; overflow-wrap: break-word; }
#ermine-viewer .ermine-md h1, #ermine-viewer .ermine-md h2 { border-bottom: 1px solid var(--line); padding-bottom: .3em; }
#ermine-viewer .ermine-md code { font: .9em ui-monospace, Menlo, Consolas, monospace; background: var(--code); padding: .1em .3em; border-radius: 4px; }
#ermine-viewer .ermine-md pre { background: var(--code); padding: .8em 1em; border-radius: 6px; overflow-x: auto; }
#ermine-viewer .ermine-md pre code { background: none; padding: 0; }
#ermine-viewer .ermine-md blockquote { margin: 0; padding: 0 1em; color: var(--dim); border-left: 4px solid var(--line); }
#ermine-viewer .ermine-md table { border-collapse: collapse; }
#ermine-viewer .ermine-md th, #ermine-viewer .ermine-md td { border: 1px solid var(--line); padding: .3em .7em; }
"#;

/// Pretty-printed JSON as HTML (`<div class="ermine-json">`), or None if `text` is not
/// JSON. Every piece of the text is escaped; the only links are http(s) URLs. Past
/// [`EXPAND_ALL`] only the outermost block starts expanded.
pub fn json_html(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text).ok()?;
    let mut r = JsonRender {
        src: text,
        i: 0,
        expand: if text.len() > EXPAND_ALL {
            1
        } else {
            MAX_DEPTH
        },
        out: String::with_capacity(text.len().saturating_mul(3)),
    };
    r.out.push_str("<div class=\"ermine-json\">");
    r.ws();
    r.value(0, None)?;
    r.ws();
    if r.i != text.len() {
        return None;
    }
    r.out.push_str("</div>");
    Some(r.out)
}

/// The opening of the collapsed-summary note: `…}` and the member count (`<small>`).
const NOTE: &str = "<span class=\"c\">\u{2026}";

/// Walks JSON text, writing HTML: a line of text per value (the container is
/// `white-space: pre-wrap`), a `<details>` per non-empty object or array, and one short
/// tag per token: `<b>` keys, `<s>` strings, `<u>` numbers, `<i>` `true`/`false`/`null`,
/// `<code>` raw text past [`MAX_DEPTH`] (the stylesheet resets their meaning). Tags and
/// lines instead of a `<div>` and classes per line halve what a large document costs
/// Chromium to receive and parse. Every step returns None on input it does not expect, so
/// even unvalidated text cannot make it panic or loop.
struct JsonRender<'a> {
    src: &'a str,
    i: usize,
    /// Blocks less deep than this start expanded.
    expand: usize,
    out: String,
}

impl JsonRender<'_> {
    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.i).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    /// The value at `self.i`, `depth` blocks deep; `key` is its member name (HTML). No
    /// comma: the caller adds one once it knows another member follows ([`add_comma`]).
    fn value(&mut self, depth: usize, key: Option<&str>) -> Option<()> {
        let key = key.map(|k| format!("<b>{k}</b>: ")).unwrap_or_default();
        match self.peek()? {
            open @ (b'{' | b'[') if depth < MAX_DEPTH => {
                let (open, close) = if open == b'{' { ('{', '}') } else { ('[', ']') };
                self.i += 1;
                self.ws();
                if self.peek()? == close as u8 {
                    self.i += 1;
                    let _ = writeln!(self.out, "{key}{open}{close}");
                    return Some(());
                }
                let state = if depth < self.expand { " open" } else { "" };
                let _ = write!(self.out, "<details{state}><summary>{key}{open}");
                let note_at = self.out.len();
                self.out.push_str("</summary><div class=\"i\">");
                let mut count = 0usize;
                loop {
                    self.ws();
                    let name = if open == '{' {
                        let name = self.string_html(false)?;
                        self.ws();
                        if self.peek()? != b':' {
                            return None;
                        }
                        self.i += 1;
                        self.ws();
                        Some(name)
                    } else {
                        None
                    };
                    let start = self.out.len();
                    self.value(depth + 1, name.as_deref())?;
                    count += 1;
                    self.ws();
                    match self.peek()? {
                        b',' => {
                            self.i += 1;
                            add_comma(&mut self.out, start);
                        }
                        c if c == close as u8 => {
                            self.i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
                let unit = match (open, count) {
                    ('{', 1) => "key",
                    ('{', _) => "keys",
                    (_, 1) => "item",
                    _ => "items",
                };
                self.out.insert_str(
                    note_at,
                    &format!("{NOTE}{close}<small> {count} {unit}</small></span>"),
                );
                let _ = write!(self.out, "</div>{close}</details>");
            }
            b'{' | b'[' => {
                // Past MAX_DEPTH: the value's text as written.
                let start = self.i;
                self.skip_block()?;
                let raw = escape(self.src.get(start..self.i)?);
                let _ = writeln!(self.out, "{key}<code>{raw}</code>");
            }
            b'"' => {
                let s = self.string_html(true)?;
                let _ = writeln!(self.out, "{key}<s>{s}</s>");
            }
            _ => {
                let start = self.i;
                while matches!(
                    self.peek(),
                    Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'a'..=b'z' | b'E')
                ) {
                    self.i += 1;
                }
                let raw = self.src.get(start..self.i)?;
                let tag = match raw {
                    "" => return None,
                    "true" | "false" | "null" => "i",
                    _ => "u",
                };
                let _ = writeln!(self.out, "{key}<{tag}>{}</{tag}>", escape(raw));
            }
        }
        Some(())
    }

    /// The string at `self.i` in its JSON form, escaped for HTML; a link if `link` and it
    /// is an http(s) URL.
    fn string_html(&mut self, link: bool) -> Option<String> {
        if self.peek()? != b'"' {
            return None;
        }
        let bytes = self.src.as_bytes();
        let start = self.i;
        let mut j = start + 1;
        loop {
            match *bytes.get(j)? {
                b'\\' => j += 2,
                b'"' => break,
                _ => j += 1,
            }
        }
        self.i = j + 1;
        let decoded: String = serde_json::from_str(self.src.get(start..self.i)?).ok()?;
        let shown = serde_json::to_string(&decoded).ok()?;
        let inner = escape(&shown[1..shown.len() - 1]);
        match link.then(|| http_url(&decoded)).flatten() {
            Some(href) => Some(format!("\"<a href=\"{}\">{inner}</a>\"", escape(&href))),
            None => Some(format!("\"{inner}\"")),
        }
    }

    /// Move past the object or array at `self.i`, without recursion.
    fn skip_block(&mut self) -> Option<()> {
        let bytes = self.src.as_bytes();
        let mut depth = 0usize;
        loop {
            match *bytes.get(self.i)? {
                b'{' | b'[' => depth += 1,
                b'}' | b']' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        self.i += 1;
                        return Some(());
                    }
                }
                b'"' => {
                    self.i += 1;
                    while *bytes.get(self.i)? != b'"' {
                        self.i += if bytes[self.i] == b'\\' { 2 } else { 1 };
                    }
                }
                _ => {}
            }
            self.i += 1;
        }
    }
}

/// Add the comma after the value rendered into `out` from `start` on: before the newline
/// that ends a line, or for a block after its closing bracket and after the `…}` its
/// collapsed summary shows.
fn add_comma(out: &mut String, start: usize) {
    if out[start..].starts_with("<details") {
        if let Some(note) = out[start..].find(NOTE) {
            // `…` and the closing bracket, then the comma.
            out.insert(start + note + NOTE.len() + 1, ',');
        }
        out.insert(out.len() - "</details>".len(), ',');
    } else if out.ends_with('\n') {
        out.insert(out.len() - 1, ',');
    }
}

/// `s` as a link target if it is an http(s) URL with a host and no whitespace or control
/// characters: the URL parser's serialization.
fn http_url(s: &str) -> Option<String> {
    if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let url = url::Url::parse(s).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host().is_some()).then(|| url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_by_type_and_url() {
        let j = Some(Kind::Json);
        let m = Some(Kind::Markdown);
        assert_eq!(classify("application/json", "https://a.example/x"), j);
        assert_eq!(classify("application/json; charset=utf-8", "http://a/x"), j);
        assert_eq!(classify("Text/JSON", "https://a/x"), j);
        assert_eq!(classify("application/ld+json", "https://a/x"), j);
        assert_eq!(classify("application/vnd.api+json", "file:///tmp/a"), j);
        assert_eq!(classify("application/+json", "https://a/x"), None);
        assert_eq!(classify("text/markdown", "https://a/x"), m);
        assert_eq!(classify("text/x-markdown", "https://a/x"), m);
        assert_eq!(
            classify(
                "text/plain",
                "https://raw.githubusercontent.com/o/r/main/README.md"
            ),
            m
        );
        assert_eq!(classify("text/plain", "file:///Users/me/notes.MARKDOWN"), m);
        assert_eq!(classify("text/plain", "https://a/README.md?x=1#y"), m);
        assert_eq!(classify("text/plain", "https://a/notes.txt"), None);
        assert_eq!(classify("text/plain", "https://a/x?f=README.md"), None);
        assert_eq!(classify("text/html", "https://a/README.md"), None);
        assert_eq!(classify("application/xml", "https://a/x.json"), None);
        // Never Ermine's own pages, view-source or other schemes.
        assert_eq!(classify("application/json", "ermine://version"), None);
        assert_eq!(classify("text/markdown", "qute://help/GUIDE.md"), None);
        assert_eq!(
            classify("application/json", "view-source:https://a/x.json"),
            None
        );
        assert_eq!(
            classify("application/json", "data:application/json,{}"),
            None
        );
        assert_eq!(classify("application/json", "not a url"), None);
        assert_eq!(classify("", "https://a/x.md"), None);
    }

    #[test]
    fn json_pretty() {
        assert_eq!(
            json_html(r#"{"a":1,"b":[true,null],"c":{}}"#).unwrap(),
            "<div class=\"ermine-json\"><details open><summary>{\
             <span class=\"c\">\u{2026}}<small> 3 keys</small></span>\
             </summary><div class=\"i\">\
             <b>\"a\"</b>: <u>1</u>,\n\
             <details open><summary><b>\"b\"</b>: [\
             <span class=\"c\">\u{2026}],<small> 2 items</small></span>\
             </summary><div class=\"i\"><i>true</i>,\n<i>null</i>\n</div>],</details>\
             <b>\"c\"</b>: {}\n\
             </div>}</details></div>"
        );
        // Scalars at the top level; numbers exactly as written.
        assert_eq!(
            json_html(" 12345678901234567890123.0e-2 ").unwrap(),
            "<div class=\"ermine-json\"><u>12345678901234567890123.0e-2</u>\n</div>"
        );
        assert_eq!(
            json_html("[]").unwrap(),
            "<div class=\"ermine-json\">[]\n</div>"
        );
        // Key order kept (serde_json's map would sort it).
        let h = json_html(r#"{"z":1,"a":2}"#).unwrap();
        assert!(h.find("\"z\"").unwrap() < h.find("\"a\"").unwrap());
    }

    #[test]
    fn json_not_json() {
        for bad in [
            "", "{", "{\"a\":}", "[1,]", "{'a':1}", "NaN", ")]}'\n{}", "[1] [2]",
        ] {
            assert_eq!(json_html(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn json_strings_escaped_and_links_only_http() {
        let h = json_html(
            r#"["<script>alert(1)</script>", "javascript:alert(1)", "JaVaScRiPt:x",
                "https://example.com/a?b=<c>&d", "http:\/\/example.com\/x",
                "data:text/html,<b>", "https://example.com/ x", "line\nbreak <b>",
                "\u0000\"q\"", "file:///etc/passwd", "https://"]"#,
        )
        .unwrap();
        assert!(!h.contains("<script"), "{h}");
        assert!(!h.contains("<b>"), "{h}");
        assert!(h.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        // The only links: the two http(s) URLs.
        assert_eq!(h.matches("<a ").count(), 2, "{h}");
        assert!(h.contains(
            "<a href=\"https://example.com/a?b=%3Cc%3E&amp;d\">https://example.com/a?b=&lt;c&gt;&amp;d</a>"
        ));
        assert!(h.contains("<a href=\"http://example.com/x\">http://example.com/x</a>"));
        assert!(h.contains("\"javascript:alert(1)\""));
        // Shown in JSON form: escapes for control characters and quotes kept.
        assert!(h.contains("\"line\\nbreak &lt;b&gt;\""), "{h}");
        assert!(h.contains("\"\\u0000\\&quot;q\\&quot;\""), "{h}");
        // Keys are never links.
        let h = json_html(r#"{"https://a.example/": 1}"#).unwrap();
        assert!(!h.contains("<a "), "{h}");
        assert!(h.contains("<b>\"https://a.example/\"</b>"));
        // A key with markup.
        let h = json_html(r#"{"<img src=x onerror=alert(1)>": "x"}"#).unwrap();
        assert!(!h.contains("<img"), "{h}");
    }

    #[test]
    fn json_large_starts_collapsed() {
        let small = json_html(r#"[{"a":[1]},{"b":2}]"#).unwrap();
        assert_eq!(small.matches("<details open>").count(), 4);
        let item = format!("{{\"a\":[1],\"s\":\"{}\"}}", "x".repeat(1000));
        let big = format!("[{}]", vec![item; EXPAND_ALL / 1000].join(","));
        let h = json_html(&big).unwrap();
        assert_eq!(h.matches("<details open>").count(), 1);
        assert_eq!(h.matches("<details>").count(), 2 * (EXPAND_ALL / 1000));
    }

    #[test]
    fn json_deep_nesting_is_bounded() {
        // serde_json refuses past 128 levels: the page stays raw.
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert_eq!(json_html(&deep), None);
        // 100 levels parse; blocks stop at MAX_DEPTH and the rest is raw text.
        let n = 100;
        let doc = format!("{}1{}", "[".repeat(n), "]".repeat(n));
        let h = json_html(&doc).unwrap();
        assert_eq!(h.matches("<details").count(), MAX_DEPTH);
        let rest = format!(
            "{}1{}",
            "[".repeat(n - MAX_DEPTH),
            "]".repeat(n - MAX_DEPTH)
        );
        assert!(h.contains(&format!("<code>{rest}</code>")), "{h}");
        // Raw text past the limit is escaped too.
        let doc = format!(
            "{}[\"<script>\\\"]\"]{}",
            "[".repeat(MAX_DEPTH),
            "]".repeat(MAX_DEPTH)
        );
        let h = json_html(&doc).unwrap();
        assert!(!h.contains("<script"), "{h}");
        assert!(h.contains("[&quot;&lt;script&gt;\\&quot;]&quot;]"), "{h}");
    }

    #[test]
    fn json_walker_survives_unvalidated_text() {
        // `json_html` validates first; the walker on its own must still not panic.
        for s in [
            "{",
            "[",
            "\"",
            "\"\\",
            "{\"a\"",
            "{\"a\":",
            "[1,",
            "{]",
            "[}",
            "\"\\u12",
            "{\"a\" 1}",
            "[1 2]",
        ] {
            let mut r = JsonRender {
                src: s,
                i: 0,
                expand: MAX_DEPTH,
                out: String::new(),
            };
            let _ = r.value(0, None);
            let mut r = JsonRender {
                src: s,
                i: 0,
                expand: MAX_DEPTH,
                out: String::new(),
            };
            let _ = r.value(MAX_DEPTH, None);
        }
    }

    #[test]
    fn markdown_view() {
        let h = render(
            Kind::Markdown,
            "# Title\n\n[ok](https://a.example/) [bad](javascript:void0) \
             [rel](docs/GUIDE.md#x) <script>alert(1)</script>\n",
        )
        .unwrap();
        assert!(h.contains("<h1 id=\"title\">Title</h1>"), "{h}");
        assert!(h.contains("<a href=\"https://a.example/\">ok</a>"));
        assert!(h.contains("<a href=\"docs/GUIDE.md#x\">rel</a>"));
        assert!(!h.contains("javascript:"), "{h}");
        assert!(h.contains(" bad "), "{h}");
        assert!(!h.contains("<script"));
        assert!(h.starts_with("<div class=\"ermine-bar\">"));
        assert!(h.contains("id=\"ermine-viewer-raw\""));
    }

    #[test]
    fn render_limits() {
        assert!(render(Kind::Json, "{\"a\":1}").is_some());
        assert_eq!(render(Kind::Json, "{oops}"), None);
        let big = format!("\"{}\"", "x".repeat(MAX_TEXT));
        assert_eq!(render(Kind::Json, &big), None);
        assert!(render(Kind::Markdown, &"x".repeat(MAX_MARKDOWN)).is_some());
        assert_eq!(render(Kind::Markdown, &"x".repeat(MAX_MARKDOWN + 1)), None);
    }
}
