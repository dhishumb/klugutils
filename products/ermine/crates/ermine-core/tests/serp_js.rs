//! The search results extractor (`crates/ermine-app/src/js/serp.js`) on the synthetic
//! fixtures in `tools/testpages/serp/`, run by Node under a small DOM
//! (`tools/testpages/serp/run.js`), its answer read by `ermine_core::serp::read` as the
//! shell reads it. Without `node` on PATH each test says SKIP and passes: the extractor
//! is plain JavaScript and the repository has no JavaScript engine of its own.
//!
//! The fixtures are hand-written, not saved Google pages: they pin down the structure
//! the extractor relies on, not what Google serves today.

use ermine_core::serp::{self, Overview, Page, Status};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn ermine() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The extractor's raw answer for `fixture`, or None (and SKIP said) without `node`.
fn raw(fixture: &str, expand: bool) -> Option<Value> {
    let root = ermine();
    let mut cmd = Command::new("node");
    cmd.arg(root.join("tools/testpages/serp/run.js"))
        .arg(root.join("tools/testpages/serp").join(fixture));
    if expand {
        cmd.arg("--expand");
    }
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
    raw(fixture, false).map(|v| serp::read(&v))
}

#[test]
fn results_skip_ads_features_google_links_and_duplicates() {
    let Some(v) = raw("results.html", false) else {
        return;
    };
    let p = serp::read(&v);
    assert_eq!(p.status, Status::Ok);
    assert!(p.complete);
    let sites: Vec<&str> = p.results.iter().map(|h| h.site.as_str()).collect();
    assert_eq!(
        sites,
        [
            "doc.rust-lang.org",
            "example.org",
            "stackoverflow.com",
            "rust-lang.github.io",
            "reddit.com",
            "practice.rs",
            "doc.rust-lang.org",
            "youtube.com",
            "medium.example.com",
            "users.rust-lang.org",
        ],
        "ten, in page order: no ads, People also ask, Videos, carousel, related search, duplicate or eleventh"
    );
    let first = &p.results[0];
    assert_eq!(
        first.title,
        "Validating References with Lifetimes - The Rust Programming Language"
    );
    assert!(
        first
            .snippet
            .starts_with("Lifetimes are another kind of generic")
    );
    // The `/url?q=` redirect is taken off; the snippet found without `data-sncf`.
    let second = &p.results[1];
    assert_eq!(second.url, "https://www.example.org/lifetimes-explained");
    assert_eq!(second.title, "Lifetimes explained & illustrated");
    assert!(
        second.snippet.contains("A gentle guide"),
        "{}",
        second.snippet
    );
    // A block whose only other text is its address: the longer sentence is the snippet.
    assert!(
        p.results[2]
            .snippet
            .starts_with("The compiler cannot always infer")
    );
    for h in &p.results {
        assert!(!h.url.contains("google"), "{}", h.url);
        assert!(!h.title.contains("advert") && !h.title.contains("carousel"));
    }
    // The raw answer has no more than the shell reads.
    assert_eq!(v["results"].as_array().map(Vec::len), Some(10));
}

#[test]
fn the_overview_is_its_text_line_by_line_with_its_sources() {
    let Some(p) = page("results.html") else {
        return;
    };
    let Overview::Ready(s) = p.overview else {
        panic!("an overview: {:?}", p.overview)
    };
    let lines: Vec<&str> = s.text.lines().collect();
    assert_eq!(
        lines,
        [
            "In Rust, a lifetime is the scope for which a reference is valid. The borrow checker compares lifetimes to make sure no reference outlives the data it points to.",
            "Key points:",
            "• Most lifetimes are inferred (lifetime elision).",
            "• Explicit annotations such as 'a describe relations, they do not change how long values live.",
            "• The 'static lifetime lasts for the whole program.",
        ],
        "no button words, no notes, no feedback, no link text"
    );
    let urls: Vec<&str> = s.sources.iter().map(|l| l.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://doc.rust-lang.org/book/ch10-03-lifetime-syntax.html",
            "https://blog.example.net/rust-lifetimes",
        ],
        "the redirect taken off, each once, Google's own help link left out"
    );
    assert_eq!(
        s.sources[0].title,
        "Validating References with Lifetimes - The Rust Book"
    );
}

#[test]
fn show_more_is_clicked_once_and_only_when_asked() {
    let Some(v) = raw("results.html", true) else {
        return;
    };
    assert_eq!(v["clicked"], serde_json::json!(["aio-more"]));
    assert_eq!(v["summary"]["expanded"], true);
    let v = raw("results.html", false).expect("node ran above");
    assert_eq!(v["clicked"], serde_json::json!([]));
    // An expanded overview's "Show less" is never clicked.
    let v = raw("labelled-overview.html", true).expect("node");
    assert_eq!(v["clicked"], serde_json::json!([]));
}

#[test]
fn an_overview_found_by_its_label_keeps_its_cards_out_of_the_results() {
    let Some(p) = page("labelled-overview.html") else {
        return;
    };
    assert_eq!(p.status, Status::Ok);
    let titles: Vec<&str> = p.results.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(titles, ["Perfect boiled eggs"]);
    let Overview::Ready(s) = p.overview else {
        panic!("an overview")
    };
    assert_eq!(s.text.lines().count(), 2);
    assert!(s.text.starts_with("Place the eggs in boiling water"));
    assert_eq!(s.sources.len(), 1);
    assert_eq!(s.sources[0].title, "How to boil eggs");
}

#[test]
fn a_generating_overview_is_pending_and_none_is_absent() {
    let Some(p) = page("overview-pending.html") else {
        return;
    };
    assert_eq!(p.status, Status::Ok);
    assert_eq!(p.results.len(), 2);
    assert_eq!(p.overview, Overview::Pending);
    let p = page("no-overview.html").expect("node");
    assert_eq!(p.status, Status::Ok);
    assert_eq!(p.overview, Overview::Absent);
    assert_eq!(p.results[0].site, "docs.rs");
    assert!(
        p.results[0]
            .snippet
            .starts_with("A JSON serialization file format")
    );
    assert!(
        p.results[1]
            .snippet
            .starts_with("Strongly typed JSON library"),
        "the cite (github.com › serde-rs › json) is not the snippet"
    );
}

#[test]
fn pages_that_are_not_results_say_what_they_are() {
    for (fixture, status) in [
        ("consent.html", Status::Consent),
        ("consent-inline.html", Status::Consent),
        ("captcha.html", Status::Captcha),
        ("captcha-text.html", Status::Captcha),
        ("signin.html", Status::Signin),
        ("unrecognised.html", Status::Unrecognised),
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
