//! The JSON viewer (`content.viewer.json`): web pages hand it any text served as JSON, and
//! its HTML goes into their documents.
//!
//! Invariants, checked with an HTML scanner of its own rather than the renderer's helpers:
//! - nothing panics;
//! - `json_html` renders exactly the texts serde_json parses (the walker never gives up on
//!   valid JSON);
//! - the output has only the tags the renderer writes (no `<script`, no event handlers),
//!   with only `class` on `div`/`span`, a bare `open` on `details` and `href` on links,
//!   and no `<`/`>` outside a tag;
//! - every `href`, decoded as a browser decodes the attribute, is an http(s) URL;
//! - `classify` takes any MIME type and URL.

#![no_main]

use ermine_core::viewer;
use libfuzzer_sys::fuzz_target;

const TAGS: &[&str] = &[
    "div", "details", "summary", "span", "small", "b", "s", "u", "i", "code", "a",
];

/// An attribute value as the HTML tokenizer decodes it (the references `escape` writes
/// and the ones that can spell a scheme).
fn decode_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&colon;", ":")
        .replace("&amp;", "&")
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
        assert!(TAGS.contains(&name), "tag {name:?} from {input:?}");
        if !attrs.is_empty() {
            assert!(
                !tag.starts_with('/'),
                "attributes on a closing tag: {tag:?}"
            );
            if (name, attrs) == ("details", "open") {
                rest = &rest[gt + 1..];
                continue;
            }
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
                    assert!(
                        href.starts_with("http://") || href.starts_with("https://"),
                        "live href {href:?} from {input:?}"
                    );
                    assert!(
                        !href.chars().any(|c| c.is_whitespace() || c.is_control()),
                        "href with spaces or controls {href:?} from {input:?}"
                    );
                }
                ("div" | "span", "class") => {}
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
    let parses = serde_json::from_str::<serde_json::Value>(text).is_ok();
    let html = viewer::json_html(text);
    assert_eq!(
        parses,
        html.is_some(),
        "serde_json and the viewer disagree on {text:?}"
    );
    if let Some(html) = html {
        check_html(&html, text);
    }
    let mut lines = text.lines();
    let _ = viewer::classify(lines.next().unwrap_or(""), lines.next().unwrap_or(""));
});
