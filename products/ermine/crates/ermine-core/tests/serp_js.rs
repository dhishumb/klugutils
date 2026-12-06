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
//!
//! 3.11.0: the answer blocks, on `google-2026-12-{sports,weather,currency,clock,standings,
//! panel,population}.html`, sanitised copies of real pages a never-signed-in scratch
//! profile was shown on 6 December 2026 (saved with the debug-only
//! `ERMINE_TEST_SERP_DUMP`); the boxes keep their own words.

use ermine_core::serp::{self, Answer, Body, Overview, Page, Status};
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

// ---- 3.11.0: answer blocks, on sanitised copies of real pages (6 December 2026, a scratch
// profile never signed in; each fixture's comment says what was kept).

fn answers(fixture: &str) -> Option<Vec<Answer>> {
    let p = page(fixture)?;
    assert_eq!(p.status, Status::Ok, "{fixture}: still a results page");
    assert!(!p.results.is_empty(), "{fixture}: its results still read");
    Some(p.answers)
}

fn table(a: &Answer) -> (&[String], &[Vec<String>]) {
    match &a.body {
        Body::Table { columns, rows } => (columns, rows),
        other => panic!("a table: {other:?}"),
    }
}

#[test]
fn a_real_sports_box_is_a_table_of_its_match_cards() {
    let Some(a) = answers("google-2026-12-sports.html") else {
        return;
    };
    assert_eq!(a.len(), 1, "{a:#?}");
    assert_eq!(a[0].title, "Sports Results · Matches");
    let (columns, rows) = table(&a[0]);
    assert!(columns.is_empty(), "match cards have no header");
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0], ["Today", "1:00 PM", "Bengals", "Browns"]);
    assert_eq!(rows[5], ["Today", "1:00 PM", "Commanders", "Titans"]);
    // The team names' visual echoes and the video lengths (aria-hidden) are not cells.
    for r in rows {
        assert_eq!(r.len(), 4, "{r:?}");
        assert!(!r.iter().any(|c| c.contains('►')), "{r:?}");
    }
}

#[test]
fn a_real_weather_box_is_facts_and_a_forecast() {
    let Some(a) = answers("google-2026-12-weather.html") else {
        return;
    };
    assert_eq!(a.len(), 2, "{a:#?}");
    let Body::Facts(f) = &a[0].body else {
        panic!("facts: {:?}", a[0])
    };
    let f: Vec<(&str, &str)> = f.iter().map(|(l, v)| (l.as_str(), v.as_str())).collect();
    assert_eq!(
        f,
        [
            ("Temperature", "43°F (6°C)"),
            ("Conditions", "Cloudy"),
            ("Precipitation", "10%"),
            ("Humidity", "89%"),
            ("Wind", "2 mph (3 km/h)"),
            ("As of", "Saturday 9:00 PM"),
        ],
        "the two units told apart by their values, not by the page's style"
    );
    assert_eq!(a[1].title, "Forecast");
    let (columns, rows) = table(&a[1]);
    assert_eq!(columns, ["Day", "Conditions", "High", "Low"]);
    assert_eq!(rows.len(), 8);
    assert_eq!(
        rows[2],
        ["Monday", "Light rain", "49°F (9°C)", "46°F (8°C)"]
    );
}

#[test]
fn a_real_converter_and_a_real_clock_are_text() {
    let Some(a) = answers("google-2026-12-currency.html") else {
        return;
    };
    assert_eq!(a.len(), 1, "{a:#?}");
    assert_eq!(a[0].title, "Currency Converter");
    assert_eq!(
        a[0].body,
        Body::Text(
            "100 United States Dollar equals\n92.32 Euro\nDec 6, 5:41 AM UTC · From Morningstar"
                .into()
        ),
        "no currency menu, feedback dialog, Disclaimer or AI Mode link"
    );
    let a = answers("google-2026-12-clock.html").expect("node ran above");
    assert_eq!(a.len(), 1, "{a:#?}");
    assert_eq!(a[0].title, "2:51:45 PM");
    assert_eq!(
        a[0].body,
        Body::Text("Sunday, December 6, 2026 (GMT+9)\nTokyo, Japan".into()),
        "no Feedback"
    );
}

#[test]
fn a_real_standings_table_and_the_selected_stat_table() {
    let Some(a) = answers("google-2026-12-standings.html") else {
        return;
    };
    assert_eq!(a.len(), 2, "{a:#?}");
    assert_eq!(a[0].title, "Standings");
    let (columns, rows) = table(&a[0]);
    assert_eq!(
        columns,
        [
            "Rank", "Club", "MP", "W", "D", "L", "GF", "GA", "GD", "Pts", "Last 5"
        ],
        "the short labels the page shows; the empty edge columns gone"
    );
    assert_eq!(
        rows.len(),
        20,
        "the second copy of the first rows is not repeated"
    );
    assert_eq!(
        rows[0],
        [
            "1",
            "Arsenal",
            "13",
            "9",
            "3",
            "1",
            "20",
            "10",
            "10",
            "30",
            "Win · Win · Draw · Draw · Draw"
        ],
        "the rank without its zone's name (UEFA Champions League group stage)"
    );
    assert_eq!(rows[19][..3], ["20", "Palace", "14"]);
    assert_eq!(rows[13][8], "-11", "a negative number stays negative");
    // The side panel: the Goals tab (selected), not Assists or the cards (hidden tabs).
    assert_eq!(a[1].title, "Stat Leaders · Goals");
    let (columns, rows) = table(&a[1]);
    assert_eq!(columns, ["Rank", "Player", "Goals"]);
    assert_eq!(rows[0], ["1", "Erling Haaland · Man City", "11"]);
    assert_eq!(rows.len(), 3);
}

/// 3.11.2: a day's match list shows the first games and a scripted "See more" (no
/// address; the other games are not in the page): the table is marked `more`, nothing is
/// clicked. The AI Mode reply's own table of the games and its "Thinking a little longer"
/// block, both in this page, are the overview's, not answer blocks. (On the full saved
/// pages those two came out as blocks until 3.11.2 left out `data-subtree` `aimc`/`mfc`/
/// `mul` and `data-aim` parts; in this reduced copy the overview's block already holds
/// them, so this test does not single that rule out.)
#[test]
fn a_match_list_with_see_more_is_marked_more() {
    let Some(a) = answers("google-2026-12-games-nba.html") else {
        return;
    };
    assert_eq!(a.len(), 1, "{a:#?}");
    assert_eq!(a[0].title, "Sports Results · Matches");
    assert!(a[0].more);
    let (_, rows) = table(&a[0]);
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0], ["Today", "3:30 PM", "Suns", "Rockets"]);
    let a = answers("google-2026-12-sports.html").expect("node ran above");
    assert!(
        a[0].more,
        "Sunday's six 1 PM games, the rest behind See more"
    );
    // Tables without such a control: not marked.
    for (fixture, i) in [
        ("google-2026-12-weather.html", 1),
        ("google-2026-12-panel.html", 2),
    ] {
        let a = answers(fixture).expect("node ran above");
        assert!(!a[i].more, "{fixture}: {:?}", a[i].title);
    }
}

/// 3.11.1: later the same day the schedule was one game's card, outside any table; 3.11.0
/// read it as eight one-word lines of text ("Cowboys", "(5 - 7)", "at", …).
#[test]
fn a_real_single_game_card_is_facts() {
    let Some(a) = answers("google-2026-12-game.html") else {
        return;
    };
    assert_eq!(a.len(), 1, "{a:#?}");
    assert_eq!(a[0].title, "NFL");
    assert_eq!(
        a[0].body,
        Body::Facts(vec![
            ("Game".into(), "Cowboys (5 - 7) at Seahawks (6 - 5)".into()),
            ("When".into(), "tomorrow, 8:15 PM".into()),
        ]),
        "the two teams with what joins them; no time zone line, no echoed full names"
    );
}

/// 3.11.1: the standings box holds a five-row table and, `inert` until "More standings"
/// is pressed, the full one, which the live page loaded after the results were
/// answered: the short one is marked `more` while it is alone, and gives way to the
/// full one once it is there.
#[test]
fn a_short_copy_of_a_table_says_more_and_gives_way_to_the_full_one() {
    let Some(a) = answers("google-2026-12-standings-short.html") else {
        return;
    };
    assert_eq!(a.len(), 2, "{a:#?}");
    let (_, rows) = table(&a[0]);
    assert_eq!(rows.len(), 5);
    assert!(a[0].more, "the page shows more of it");
    assert!(!a[1].more, "the stat table has no button for more");
    let a = answers("google-2026-12-standings.html").expect("node ran above");
    let (_, rows) = table(&a[0]);
    assert_eq!(rows.len(), 20, "the full table, the short copy gone");
    assert!(
        !a[0].more,
        "the full table is whole (it sits in the inert expansion)"
    );
}

#[test]
fn a_real_knowledge_panel_is_its_description_facts_and_hours() {
    let Some(a) = answers("google-2026-12-panel.html") else {
        return;
    };
    assert_eq!(a.len(), 3, "{a:#?}");
    assert_eq!(a[0].title, "Eiffel Tower");
    let Body::Text(t) = &a[0].body else {
        panic!("the description: {:?}", a[0])
    };
    assert!(t.starts_with("The Eiffel Tower is a lattice tower"), "{t}");
    assert!(
        !t.contains("Description") && !t.ends_with("Wikipedia"),
        "{t}"
    );
    let s = a[0].source.as_ref().expect("the page it quotes");
    assert_eq!(
        (s.title.as_str(), s.site.as_str()),
        ("Wikipedia", "Wikipedia")
    );
    assert!(s.url.starts_with(GOTO), "{}", s.url);
    let Body::Facts(f) = &a[1].body else {
        panic!("facts: {:?}", a[1])
    };
    let labels: Vec<&str> = f.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Located in",
            "Address",
            "Height",
            "Floors",
            "Architects",
            "Construction started",
            "Contractor",
            "Opened",
            "Architecture firm"
        ],
        "not Hours (its value is a table), reviews or events"
    );
    assert_eq!(f[2].1, "984′, 1,083′ to tip");
    assert_eq!(a[2].title, "Hours");
    let (columns, rows) = table(&a[2]);
    assert!(columns.is_empty());
    assert_eq!(rows.len(), 7);
    assert_eq!(rows[0], ["Sunday", "9 AM–12 AM"]);
}

#[test]
fn pages_without_a_box_have_no_answer() {
    for fixture in [
        "google-2026-12-population.html",
        REAL,
        "google-2026-12-no-overview.html",
        "overview-pending.html",
    ] {
        let Some(a) = answers(fixture) else {
            return;
        };
        assert!(a.is_empty(), "{fixture}: {a:#?}");
    }
    // Not a results page: none either.
    let v = raw("google-2026-12-no-results.html", &[]).expect("node ran above");
    assert_eq!(v["answers"], serde_json::json!([]));
}

#[test]
fn while_parsing_a_box_counts_once_the_parser_is_past_it() {
    let Some(p) = raw("google-2026-12-sports.html", &["--ready=loading"]).map(|v| serp::read(&v))
    else {
        return;
    };
    assert_eq!(p.answers.len(), 1, "results follow the box");
    assert_eq!(table(&p.answers[0]).1.len(), 6);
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
