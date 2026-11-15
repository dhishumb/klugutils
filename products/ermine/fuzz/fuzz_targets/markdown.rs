//! The Markdown renderer behind `ermine://help/<topic>` (a privileged origin), with the
//! link mapping the help pages use, and the `javascript:` check of the `ermine://` pages.
//!
//! Invariants, checked with an HTML scanner and URL-scheme reader of its own rather than
//! the renderer's helpers:
//! - nothing panics;
//! - the output has only the tags the renderer writes (no `<script`, no event handlers),
//!   with only `id` on headings and `href` on links, and no `<`/`>` outside a tag;
//! - every `href`, decoded as a browser decodes the attribute, is relative, a fragment, or
//!   http(s), mailto, `ermine://`, `qute://`;
//! - a URL whose scheme a browser reads as `javascript:`, `vbscript:` or `data:` is one
//!   `markdown::is_script_url` refuses (what keeps such bookmarks from being links).

#![no_main]

use ermine_core::docs::help_link;
use ermine_core::markdown;
use libfuzzer_sys::fuzz_target;

const TAGS: &[&str] = &[
    "p",
    "pre",
    "code",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "blockquote",
    "table",
    "thead",
    "tbody",
    "tr",
    "th",
    "td",
    "ul",
    "ol",
    "li",
    "a",
    "strong",
    "em",
];

/// An attribute value as the HTML tokenizer decodes it (the references that matter for
/// a scheme, plus the five `markdown::escape` writes).
fn decode_attr(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let semi = rest.find(';');
        let decoded = semi.and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "colon" => Some(':'),
                "Tab" => Some('\t'),
                "NewLine" => Some('\n'),
                n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16)
                    .ok()
                    .and_then(char::from_u32),
                n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            }?;
            Some((c, end + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The scheme a WHATWG URL parser finds: C0 controls and spaces trimmed, tabs and
/// newlines removed, then `alpha *(alnum / "+" / "-" / ".") ":"`.
fn scheme(url: &str) -> Option<String> {
    let s: String = url
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let end = s.find(':')?;
    let sch = &s[..end];
    let mut cs = sch.chars();
    (cs.next()?.is_ascii_alphabetic()
        && cs.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
    .then(|| sch.to_ascii_lowercase())
}

fn check_html(html: &str, input: &str) {
    assert!(
        !html.to_ascii_lowercase().contains("<script"),
        "<script in {html:?} from {input:?}"
    );
    let mut rest = html;
    while let Some(lt) = rest.find(['<', '>']) {
        assert_eq!(&rest[lt..lt + 1], "<", "stray > in {html:?} from {input:?}");
        let gt = rest[lt..].find('>').expect("unclosed tag") + lt;
        let tag = &rest[lt + 1..gt];
        assert!(!tag.contains('<'), "nested < in {tag:?} from {input:?}");
        let body = tag.strip_prefix('/').unwrap_or(tag);
        let (name, attrs) = body.split_once(' ').unwrap_or((body, ""));
        assert!(
            TAGS.contains(&name),
            "tag {name:?} in {html:?} from {input:?}"
        );
        if !attrs.is_empty() {
            assert!(
                !tag.starts_with('/'),
                "attributes on a closing tag: {tag:?}"
            );
            let (attr, value) = attrs
                .strip_suffix('"')
                .and_then(|a| a.split_once("=\""))
                .unwrap_or_else(|| panic!("odd attributes {attrs:?} from {input:?}"));
            assert!(
                !value.contains('"'),
                "quote inside {attrs:?} from {input:?}"
            );
            match (name, attr) {
                ("a", "href") => {
                    let href = decode_attr(value);
                    let s = scheme(&href);
                    assert!(
                        matches!(
                            s.as_deref(),
                            None | Some("http" | "https" | "mailto" | "ermine" | "qute")
                        ),
                        "live href {href:?} (scheme {s:?}) from {input:?}"
                    );
                }
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", "id") => {}
                _ => panic!("attribute {attr:?} on {name:?} from {input:?}"),
            }
        }
        rest = &rest[gt + 1..];
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    check_html(&markdown::to_html(text), text);
    check_html(&markdown::to_html_with(text, &help_link), text);
    for line in text.lines().take(16) {
        if matches!(
            scheme(line).as_deref(),
            Some("javascript" | "vbscript" | "data")
        ) {
            assert!(
                markdown::is_script_url(line),
                "{line:?} passes as a plain URL"
            );
        }
        let esc = markdown::escape(line);
        assert!(!esc.contains(['<', '>', '"', '\'']));
        assert_eq!(decode_attr(&esc), line);
    }
});
