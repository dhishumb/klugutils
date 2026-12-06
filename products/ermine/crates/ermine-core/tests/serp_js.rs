//! The search results extractor (`crates/ermine-app/src/js/serp.js`) on the fixtures in
//! `tools/testpages/serp/`, run by Node under a small DOM (`tools/testpages/serp/run.js`),
//! its answer read by `ermine_core::serp::read` as the shell reads it. Without `node` on
//! PATH each test says SKIP and passes: the extractor is plain JavaScript and the
//! repository has no JavaScript engine of its own.
//!
//! `google-2026-12*.html` are sanitised copies of a real Google results page (December
//! 2026; their comments say what was kept and removed): the structure is Google's, the
//! prose placeholder text. The small fixtures are hand-written: consent, CAPTCHA and
//! sign-in pages by their addresses and words, a blank and a half-parsed page, and an
//! overview still being written (never captured from a real page).

use ermine_core::serp::{self, Overview, Page, Status};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn ermine() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The extractor's raw answer for `fixture` with run.js `args`, or None (and SKIP said)
/// without `node`.
fn raw(fixture: &str, args: &[&str]) -> Option<Value> {
    let root = ermine();
    let mut cmd = Command::new("node");
    cmd.arg(root.join("tools/testpages/serp/run.js"))
        .arg(root.join("tools/testpages/serp").join(fixture))
        .args(args);
    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP serp.js on {fixture}: no node on PATH");
            return None;
        }
        Err(e) => panic!("node: {e}"),
    };
    assert!(
        out.status.success(),
        "run.js {fixture}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(serde_json::from_slice(&out.stdout).expect("run.js prints JSON"))
}

fn page(fixture: &str) -> Option<Page> {
    raw(fixture, &[]).map(|v| serp::read(&v))
}

const REAL: &str = "google-2026-12.html";
const GOTO: &str = "https://www.google.com/goto?url=fixture-opaque-token-";

#[test]
fn a_real_page_gives_its_results_in_order() {
    let Some(v) = raw(REAL, &[]) else {
        return;
    };
    let p = serp::read(&v);
    assert_eq!(p.status, Status::Ok);
    assert!(p.complete);
    let titles: Vec<&str> = p.results.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "What's so great about Rust? — Programming is Fun",
            "Why does Rust feel so well designed?",
            "What is Rust and why is it so popular?",
            "Rust Programming Language",
        ],
        "the four organic results, in page order; not People also ask, Videos or the overview's cards"
    );
    // Google's opaque `/goto` redirects are the links, as the page has them.
    for h in &p.results {
        assert!(h.url.starts_with(GOTO), "{}", h.url);
    }
    let urls: std::collections::HashSet<&str> = p.results.iter().map(|h| h.url.as_str()).collect();
    assert_eq!(urls.len(), 4);
    // The site: the host the cite shows, else the site name beside the title.
    let sites: Vec<&str> = p.results.iter().map(|h| h.site.as_str()).collect();
    assert_eq!(
        sites,
        [
            "bitfieldconsulting.com",
            "Reddit · r/rust",
            "stackoverflow.blog",
            "rust-lang.org",
        ]
    );
    // The snippet: the `data-sncf` text, without the title, the cite, or "Read more".
    for h in &p.results {
        assert!(h.snippet.len() > 100, "{:?}", h.snippet);
        assert!(!h.snippet.contains(&h.title) && !h.snippet.contains('›'));
    }
    for h in &p.results {
        assert!(
            !h.snippet.contains("Read more"),
            "the snippet's own link is left out: {}",
            h.snippet
        );
    }
    assert_eq!(v["results"].as_array().map(Vec::len), Some(4));
}

#[test]
fn a_real_overview_is_read_whole_while_collapsed() {
    let Some(p) = page(REAL) else {
        return;
    };
    let Overview::Ready(s) = p.overview else {
        panic!("an overview: {:?}", p.overview)
    };
    let lines: Vec<&str> = s.text.lines().collect();
    assert_eq!(lines.len(), 15, "{lines:#?}");
    assert!(lines[0].starts_with("Lorem ipsum dolor sit amet"));
    // Inline links keep their words; the source chip after them does not add its own.
    assert!(
        lines[1].contains(" Rust ") && lines[1].contains("Bitfield Consulting"),
        "{}",
        lines[1]
    );
    // The headings, in order; the second and third (and what follows them) are in the
    // part the collapsed overview hides (`aria-hidden` with `ahbak`).
    assert_eq!(lines[2], "Core Technical Strengths");
    assert_eq!(lines[5], "Developer Experience & Ecosystem");
    assert_eq!(lines[8], "Real-World Adoption & Trade-Offs");
    assert_eq!(lines.iter().filter(|l| l.starts_with("• ")).count(), 6);
    for chrome in [
        "Highlight",
        "AI Overview",
        "AI Mode",
        "You said",
        "bitfieldconsulting.com",
        "+2",
        "AI can make mistakes",
        "Copied",
        "Copy",
        "Share",
        "Good response",
        "About this response",
        "sites",
        "Feedback",
        "Privacy Policy",
        "Shared",
        "Show",
        "Ask anything",
    ] {
        assert!(
            !s.text.contains(chrome),
            "{chrome:?} is the page's, not the overview's"
        );
    }
}

#[test]
fn a_real_overviews_sources_are_its_cards() {
    let Some(p) = page(REAL) else {
        return;
    };
    let Overview::Ready(s) = p.overview else {
        panic!("an overview")
    };
    let titles: Vec<&str> = s.sources.iter().map(|l| l.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Why does Rust feel so well designed? - Reddit",
            "What's so great about Rust? — Programming is Fun",
            "What is Rust and why is it so popular? - Stack Overflow",
        ],
        "the sources panel's cards (the third one collapsed), not the chips in the text"
    );
    let sites: Vec<&str> = s.sources.iter().map(|l| l.site.as_str()).collect();
    assert_eq!(
        sites,
        [
            "Reddit · r/rust",
            "bitfieldconsulting.com",
            "The Stack Overflow Blog"
        ]
    );
    for l in &s.sources {
        assert!(l.url.starts_with(GOTO), "{}", l.url);
    }
}

#[test]
fn show_more_is_clicked_once_and_only_when_asked() {
    let Some(v) = raw(REAL, &["--expand"]) else {
        return;
    };
    assert_eq!(v["clicked"], serde_json::json!(["Show more AI Overview"]));
    assert_eq!(v["summary"]["expanded"], true);
    let asked = v["summary"]["text"].clone();
    let v = raw(REAL, &[]).expect("node ran above");
    assert_eq!(v["clicked"], serde_json::json!([]));
    assert_eq!(v["summary"]["expanded"], false);
    assert_eq!(
        v["summary"]["text"], asked,
        "the collapsed text is in the page already"
    );
}

#[test]
fn while_parsing_results_count_once_the_parser_is_past_them() {
    let Some(p) = raw(REAL, &["--ready=loading"]).map(|v| serp::read(&v)) else {
        return;
    };
    assert_eq!(p.status, Status::Ok, "#botstuff follows the results");
    assert_eq!(p.results.len(), 4);
    assert!(!p.complete);
    let p = page("loading.html").expect("node");
    assert_eq!(p.status, Status::Loading, "nothing follows them yet");
    assert!(p.results.is_empty());
}

#[test]
fn older_link_forms_ads_and_no_overview() {
    let Some(p) = page("google-2026-12-no-overview.html") else {
        return;
    };
    assert_eq!(p.status, Status::Ok);
    assert_eq!(p.overview, Overview::Absent);
    let urls: Vec<&str> = p.results.iter().map(|h| h.url.as_str()).collect();
    assert_eq!(
        urls.len(),
        4,
        "the advert in #tads and the People also ask answer's source are not results: {urls:?}"
    );
    assert_eq!(
        urls[0], "https://bitfieldconsulting.com/posts/why-rust",
        "the /url?q= redirect taken off"
    );
    assert_eq!(urls[3], "https://www.rust-lang.org/en-US/");
    assert!(urls[1].starts_with(GOTO));
    assert_eq!(p.results[0].site, "bitfieldconsulting.com");
    assert_eq!(p.results[3].site, "rust-lang.org");
}

#[test]
fn a_generating_overview_is_pending() {
    let Some(p) = page("overview-pending.html") else {
        return;
    };
    assert_eq!(p.status, Status::Ok);
    assert_eq!(p.results.len(), 2);
    assert_eq!(p.overview, Overview::Pending);
    assert_eq!(p.results[0].site, "science.example.edu");
    assert!(p.results[0].snippet.starts_with("Sunlight is scattered"));
}

#[test]
fn pages_that_are_not_results_say_what_they_are() {
    for (fixture, status) in [
        ("consent.html", Status::Consent),
        ("consent-inline.html", Status::Consent),
        ("captcha.html", Status::Captcha),
        ("captcha-text.html", Status::Captcha),
        ("signin.html", Status::Signin),
        // A real page's own "Sign in" link does not make it a sign-in page.
        ("google-2026-12-no-results.html", Status::Unrecognised),
        ("loading.html", Status::Loading),
        ("blank.html", Status::Loading),
    ] {
        let Some(p) = page(fixture) else {
            return;
        };
        assert_eq!(p.status, status, "{fixture}");
        assert!(p.results.is_empty(), "{fixture}");
    }
}
