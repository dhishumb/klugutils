//! Search results read off a page loaded out of sight (RPC `search.results`): what the
//! extractor (`ermine-app/src/js/serp.js`) answered, checked and capped (`read`), and
//! when to answer, wait or give up (`Watch`). The shell (`ermine-app/src/shell/serp.rs`)
//! owns the hidden browser and the polling; nothing here touches either.
//!
//! The extractor's answer is the page's own data: every string is trimmed, stripped of
//! control characters and cut to a length, every link must be http(s) and parse, at most
//! `MAX_RESULTS` results and `SOURCES_MAX` sources pass, and an unknown status is
//! `Unrecognised`.

use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Results answered at most.
pub const MAX_RESULTS: usize = 10;
/// An overview's sources kept at most.
pub const SOURCES_MAX: usize = 8;
const TITLE_MAX: usize = 200;
const SNIPPET_MAX: usize = 320;
const SITE_MAX: usize = 100;
const SUMMARY_MAX: usize = 4000;
const URL_MAX: usize = 2048;

/// What the hidden page turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// A results page with results.
    Ok,
    /// Not loaded yet (about:blank, a document still parsing).
    Loading,
    /// A cookie consent page ("Before you continue").
    Consent,
    /// "Unusual traffic": a CAPTCHA.
    Captcha,
    /// A sign-in page.
    Signin,
    /// A page the extractor does not know.
    Unrecognised,
    /// No answer in time.
    Timeout,
    /// The page could not be loaded or read (no browser view, DevTools refused).
    Failed,
    /// A newer search took its place.
    Cancelled,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Loading => "loading",
            Status::Consent => "consent",
            Status::Captcha => "captcha",
            Status::Signin => "signin",
            Status::Unrecognised => "unrecognised",
            Status::Timeout => "timeout",
            Status::Failed => "failed",
            Status::Cancelled => "cancelled",
        }
    }

    /// The extractor's word for it; anything else is `Unrecognised`.
    pub fn parse(s: &str) -> Status {
        match s {
            "ok" => Status::Ok,
            "loading" => Status::Loading,
            "consent" => Status::Consent,
            "captcha" => Status::Captcha,
            "signin" => Status::Signin,
            _ => Status::Unrecognised,
        }
    }
}

/// A result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub site: String,
    pub snippet: String,
}

/// A source of the overview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub title: String,
    pub url: String,
    pub site: String,
}

/// The AI Overview's text (lines joined with `\n`) and its sources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub text: String,
    pub sources: Vec<Link>,
}

/// The overview as the page shows it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overview {
    /// None on the page (yet).
    Absent,
    /// There, still being written.
    Pending,
    Ready(Summary),
}

/// One reading of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub status: Status,
    pub results: Vec<Hit>,
    pub overview: Overview,
    /// `document.readyState` is `complete`.
    pub complete: bool,
}

/// `s` trimmed, its control characters gone (a newline kept with `lines`), and cut to
/// `max` characters (an ellipsis marks a cut).
fn clean(s: &str, max: usize, lines: bool) -> String {
    let kept: String = s
        .chars()
        .map(|c| if c == '\t' || c == '\r' { ' ' } else { c })
        .filter(|c| !c.is_control() || (lines && *c == '\n'))
        .collect();
    let kept = kept.trim();
    if kept.chars().count() <= max {
        return kept.to_string();
    }
    let mut out: String = kept.chars().take(max.saturating_sub(1)).collect();
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

/// An http(s) address that parses, at most `URL_MAX` long, as the URL crate writes it.
pub fn web_url(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() || s.len() > URL_MAX {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(u.to_string())
}

fn str_at<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The site of `url` when the extractor named none: its host without `www.`.
fn site_of(url: &str, said: &str) -> String {
    let said = clean(said, SITE_MAX, false);
    if !said.is_empty() {
        return said;
    }
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .unwrap_or_default()
}

/// The extractor's answer, checked and capped. Anything that is not its shape reads as
/// an unrecognised page.
pub fn read(v: &Value) -> Page {
    let mut status = Status::parse(str_at(v, "status"));
    let mut results = Vec::new();
    for r in v
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(url) = web_url(str_at(r, "url")) else {
            continue;
        };
        let title = clean(str_at(r, "title"), TITLE_MAX, false);
        if title.is_empty() || results.iter().any(|h: &Hit| h.url == url) {
            continue;
        }
        results.push(Hit {
            site: site_of(&url, str_at(r, "site")),
            snippet: clean(str_at(r, "snippet"), SNIPPET_MAX, false),
            title,
            url,
        });
        if results.len() == MAX_RESULTS {
            break;
        }
    }
    if status == Status::Ok && results.is_empty() {
        status = Status::Unrecognised;
    }
    let overview = match v.get("summary") {
        Some(s) if s.is_object() => {
            let text = clean(str_at(s, "text"), SUMMARY_MAX, true);
            if str_at(s, "state") == "ready" && !text.is_empty() {
                let mut sources: Vec<Link> = Vec::new();
                for l in s
                    .get("sources")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let Some(url) = web_url(str_at(l, "url")) else {
                        continue;
                    };
                    if sources.iter().any(|x| x.url == url) {
                        continue;
                    }
                    let site = site_of(&url, str_at(l, "site"));
                    let title = clean(str_at(l, "title"), TITLE_MAX, false);
                    sources.push(Link {
                        title: if title.is_empty() {
                            site.clone()
                        } else {
                            title
                        },
                        url,
                        site,
                    });
                    if sources.len() == SOURCES_MAX {
                        break;
                    }
                }
                Overview::Ready(Summary { text, sources })
            } else {
                Overview::Pending
            }
        }
        _ => Overview::Absent,
    };
    Page {
        status,
        results,
        overview,
        complete: str_at(v, "ready") == "complete",
    }
}

/// How long each part may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// From the start to the results (RPC `timeout_ms`).
    pub results: Duration,
    /// From the results to the overview, at most.
    pub summary: Duration,
    /// A finished page with results but no overview (or one it does not know) gets this
    /// long for one to appear.
    pub grace: Duration,
    /// A finished page with no result the extractor knows gets this long before it is
    /// answered as unrecognised. Google's results are in the page as it arrives, so this
    /// is short: 3 s here made the first real miss take 6.3 s (3.9.0).
    pub unknown: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            results: Duration::from_secs(8),
            summary: Duration::from_secs(12),
            grace: Duration::from_secs(3),
            unknown: Duration::from_millis(1500),
        }
    }
}

impl Limits {
    /// The longest a hidden page lives, whatever it shows.
    pub fn life(&self) -> Duration {
        self.results + self.summary + Duration::from_secs(2)
    }
}

/// What to do after a reading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Read again later.
    Wait,
    /// The results are in: answer `search.results` with them; the overview follows.
    Results,
    /// Not a results page, or none in time: answer `search.results` with this status and
    /// close the page.
    Stop(Status),
    /// The overview is final (None: there is none): answer `search.summary` and close
    /// the page.
    Summary(Option<Summary>),
}

/// One hidden page's progress: the results first, then the overview once its text stops
/// changing.
#[derive(Clone, Debug)]
pub struct Watch {
    started: Instant,
    limits: Limits,
    /// When the results were answered.
    answered: Option<Instant>,
    /// When the page was first seen finished but not recognised.
    unknown_since: Option<Instant>,
    /// When it was first seen finished without an overview, after the results.
    absent_since: Option<Instant>,
    /// The overview read last, to see it stop changing.
    last: Option<Summary>,
}

impl Watch {
    pub fn new(now: Instant, limits: Limits) -> Watch {
        Watch {
            started: now,
            limits,
            answered: None,
            unknown_since: None,
            absent_since: None,
            last: None,
        }
    }

    /// Whether the results were answered.
    pub fn answered(&self) -> bool {
        self.answered.is_some()
    }

    /// Whether the page has lived `Limits::life`: it closes whatever it shows (a reading
    /// that never comes back included).
    pub fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= self.limits.life()
    }

    /// The step after reading `page` at `now` (None: the reading failed).
    pub fn step(&mut self, now: Instant, page: Option<&Page>) -> Step {
        let since = |t: Instant| now.saturating_duration_since(t);
        let Some(at) = self.answered else {
            let Some(page) = page else {
                return if since(self.started) >= self.limits.results {
                    Step::Stop(Status::Timeout)
                } else {
                    Step::Wait
                };
            };
            return match page.status {
                Status::Ok => {
                    self.answered = Some(now);
                    Step::Results
                }
                s @ (Status::Consent | Status::Captcha | Status::Signin) => Step::Stop(s),
                Status::Unrecognised if page.complete => {
                    let first = *self.unknown_since.get_or_insert(now);
                    if since(first) >= self.limits.unknown
                        || since(self.started) >= self.limits.results
                    {
                        Step::Stop(Status::Unrecognised)
                    } else {
                        Step::Wait
                    }
                }
                _ if since(self.started) >= self.limits.results => Step::Stop(Status::Timeout),
                _ => Step::Wait,
            };
        };
        let over = since(at) >= self.limits.summary || since(self.started) >= self.limits.life();
        match page.map(|p| (&p.overview, p.complete)) {
            Some((Overview::Ready(s), _)) => {
                self.absent_since = None;
                if self.last.as_ref() == Some(s) || over {
                    return Step::Summary(Some(s.clone()));
                }
                self.last = Some(s.clone());
                Step::Wait
            }
            // Not readable now: what was read last stands, once time is up.
            None if over => Step::Summary(self.last.take()),
            Some((Overview::Absent, true)) => {
                let first = *self.absent_since.get_or_insert(now);
                if since(first) >= self.limits.grace || over {
                    Step::Summary(None)
                } else {
                    Step::Wait
                }
            }
            _ if over => Step::Summary(self.last.take()),
            _ => Step::Wait,
        }
    }
}

/// A result as RPC answers it.
pub fn hit_json(h: &Hit) -> Value {
    json!({"title": h.title, "url": h.url, "site": h.site, "snippet": h.snippet})
}

/// An overview as RPC answers it (`null` for none).
pub fn summary_json(s: Option<&Summary>) -> Value {
    match s {
        None => Value::Null,
        Some(s) => json!({
            "text": s.text,
            "sources": s.sources.iter().map(|l| json!({"title": l.title, "url": l.url, "site": l.site})).collect::<Vec<_>>(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(v: Value) -> Page {
        read(&v)
    }

    #[test]
    fn read_keeps_http_results_once_capped_and_cleaned() {
        let mut results: Vec<Value> = vec![
            json!({"title": "  A\u{0007} title\t", "url": "https://a.example/x", "site": "", "snippet": "s"}),
            json!({"title": "dup", "url": "https://a.example/x", "site": "a", "snippet": ""}),
            json!({"title": "js", "url": "javascript:alert(1)", "site": "", "snippet": ""}),
            json!({"title": "file", "url": "file:///etc/passwd", "site": "", "snippet": ""}),
            json!({"title": "", "url": "https://b.example/", "site": "", "snippet": ""}),
            json!({"title": "www", "url": "http://www.c.example/", "site": "", "snippet": "x".repeat(500)}),
        ];
        for i in 0..20 {
            results.push(json!({"title": format!("r{i}"), "url": format!("https://r{i}.example/"), "site": "r", "snippet": ""}));
        }
        let p =
            page(json!({"status": "ok", "ready": "complete", "results": results, "summary": null}));
        assert_eq!(p.status, Status::Ok);
        assert_eq!(p.results.len(), MAX_RESULTS);
        assert_eq!(p.results[0].title, "A title");
        assert_eq!(p.results[0].site, "a.example");
        assert_eq!(p.results[1].title, "www");
        assert_eq!(p.results[1].site, "c.example");
        assert_eq!(p.results[1].snippet.chars().count(), SNIPPET_MAX);
        assert!(p.results[1].snippet.ends_with('…'));
        assert_eq!(p.overview, Overview::Absent);
        assert!(p.complete);
    }

    #[test]
    fn an_ok_page_without_results_and_an_odd_answer_are_unrecognised() {
        assert_eq!(
            page(json!({"status": "ok", "results": []})).status,
            Status::Unrecognised
        );
        assert_eq!(page(json!("nonsense")).status, Status::Unrecognised);
        assert_eq!(
            page(json!({"status": "weird"})).status,
            Status::Unrecognised
        );
        assert_eq!(page(json!({"status": "consent"})).status, Status::Consent);
        assert_eq!(page(json!(null)).overview, Overview::Absent);
    }

    #[test]
    fn the_overview_is_ready_with_text_else_pending() {
        let p = page(
            json!({"status": "ok", "results": [], "summary": {"state": "ready", "text": "line 1\nline\u{0001} 2", "sources": [
                {"title": "", "url": "https://src.example/a", "site": ""},
                {"title": "again", "url": "https://src.example/a", "site": ""},
                {"title": "bad", "url": "ftp://x/", "site": ""},
            ]}}),
        );
        let Overview::Ready(s) = p.overview else {
            panic!("ready")
        };
        assert_eq!(s.text, "line 1\nline 2");
        assert_eq!(s.sources.len(), 1);
        assert_eq!(
            s.sources[0].title, "src.example",
            "a source without a title is its site"
        );
        let p = page(json!({"summary": {"state": "ready", "text": "   "}}));
        assert_eq!(p.overview, Overview::Pending);
        let p = page(json!({"summary": {"state": "pending", "text": "Generating"}}));
        assert_eq!(p.overview, Overview::Pending);
    }

    fn ok(overview: Overview, complete: bool) -> Page {
        Page {
            status: Status::Ok,
            results: vec![Hit {
                title: "t".into(),
                url: "https://x.example/".into(),
                site: "x.example".into(),
                snippet: String::new(),
            }],
            overview,
            complete,
        }
    }

    fn other(status: Status, complete: bool) -> Page {
        Page {
            status,
            results: Vec::new(),
            overview: Overview::Absent,
            complete,
        }
    }

    fn summary(t: &str) -> Summary {
        Summary {
            text: t.into(),
            sources: Vec::new(),
        }
    }

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn results_are_answered_at_once_and_a_wall_stops_the_page() {
        let t0 = Instant::now();
        let mut w = Watch::new(t0, Limits::default());
        assert_eq!(w.step(t0, Some(&other(Status::Loading, false))), Step::Wait);
        assert_eq!(w.step(t0 + MS(300), None), Step::Wait);
        assert_eq!(
            w.step(t0 + MS(600), Some(&ok(Overview::Absent, false))),
            Step::Results
        );
        assert!(w.answered());
        for s in [Status::Consent, Status::Captcha, Status::Signin] {
            let mut w = Watch::new(t0, Limits::default());
            assert_eq!(w.step(t0, Some(&other(s, true))), Step::Stop(s));
        }
    }

    #[test]
    fn an_unknown_page_gets_a_short_wait_and_a_slow_one_times_out() {
        let t0 = Instant::now();
        let l = Limits::default();
        assert!(
            l.unknown <= Duration::from_secs(2),
            "a miss is answered fast"
        );
        let mut w = Watch::new(t0, l);
        // Still parsing: not judged.
        assert_eq!(
            w.step(t0, Some(&other(Status::Unrecognised, false))),
            Step::Wait
        );
        let t1 = t0 + MS(500);
        assert_eq!(
            w.step(t1, Some(&other(Status::Unrecognised, true))),
            Step::Wait
        );
        assert_eq!(
            w.step(
                t1 + l.unknown - MS(1),
                Some(&other(Status::Unrecognised, true))
            ),
            Step::Wait
        );
        assert_eq!(
            w.step(t1 + l.unknown, Some(&other(Status::Unrecognised, true))),
            Step::Stop(Status::Unrecognised)
        );
        let mut w = Watch::new(t0, l);
        assert_eq!(
            w.step(t0 + l.results - MS(1), Some(&other(Status::Loading, false))),
            Step::Wait
        );
        assert_eq!(
            w.step(t0 + l.results, Some(&other(Status::Loading, false))),
            Step::Stop(Status::Timeout)
        );
        let mut w = Watch::new(t0, l);
        assert_eq!(w.step(t0 + l.results, None), Step::Stop(Status::Timeout));
    }

    #[test]
    fn the_overview_is_final_once_it_stops_changing() {
        let t0 = Instant::now();
        let mut w = Watch::new(t0, Limits::default());
        assert_eq!(
            w.step(t0, Some(&ok(Overview::Pending, true))),
            Step::Results
        );
        assert_eq!(
            w.step(t0 + MS(250), Some(&ok(Overview::Pending, true))),
            Step::Wait
        );
        let a = Overview::Ready(summary("In Rust, a lifetime"));
        let b = Overview::Ready(summary("In Rust, a lifetime is the scope of a borrow."));
        assert_eq!(w.step(t0 + MS(500), Some(&ok(a, true))), Step::Wait);
        assert_eq!(w.step(t0 + MS(750), Some(&ok(b.clone(), true))), Step::Wait);
        assert_eq!(
            w.step(t0 + MS(1000), Some(&ok(b, true))),
            Step::Summary(Some(summary(
                "In Rust, a lifetime is the scope of a borrow."
            )))
        );
    }

    #[test]
    fn no_overview_after_the_grace_or_a_pending_one_past_the_limit_is_none() {
        let t0 = Instant::now();
        let l = Limits::default();
        let mut w = Watch::new(t0, l);
        assert_eq!(
            w.step(t0, Some(&ok(Overview::Absent, false))),
            Step::Results
        );
        // Not finished loading: the grace has not started.
        assert_eq!(
            w.step(t0 + l.grace, Some(&ok(Overview::Absent, false))),
            Step::Wait
        );
        let t1 = t0 + l.grace + MS(10);
        assert_eq!(w.step(t1, Some(&ok(Overview::Absent, true))), Step::Wait);
        assert_eq!(
            w.step(t1 + l.grace, Some(&ok(Overview::Absent, true))),
            Step::Summary(None)
        );

        let mut w = Watch::new(t0, l);
        assert_eq!(
            w.step(t0, Some(&ok(Overview::Pending, true))),
            Step::Results
        );
        assert_eq!(
            w.step(t0 + l.summary - MS(1), Some(&ok(Overview::Pending, true))),
            Step::Wait
        );
        assert_eq!(
            w.step(t0 + l.summary, Some(&ok(Overview::Pending, true))),
            Step::Summary(None)
        );
    }

    #[test]
    fn a_growing_overview_is_taken_as_it_is_when_time_is_up() {
        let t0 = Instant::now();
        let l = Limits::default();
        let mut w = Watch::new(t0, l);
        assert_eq!(
            w.step(t0, Some(&ok(Overview::Pending, true))),
            Step::Results
        );
        assert_eq!(
            w.step(t0 + MS(500), Some(&ok(Overview::Ready(summary("a")), true))),
            Step::Wait
        );
        // A failed reading at the limit: the last text read stands.
        assert_eq!(
            w.step(t0 + l.summary, None),
            Step::Summary(Some(summary("a")))
        );
        let mut w = Watch::new(t0, l);
        assert_eq!(
            w.step(t0, Some(&ok(Overview::Pending, true))),
            Step::Results
        );
        assert_eq!(
            w.step(t0 + MS(500), Some(&ok(Overview::Ready(summary("a")), true))),
            Step::Wait
        );
        assert_eq!(
            w.step(
                t0 + l.summary,
                Some(&ok(Overview::Ready(summary("ab")), true))
            ),
            Step::Summary(Some(summary("ab")))
        );
    }

    #[test]
    fn a_page_expires_after_its_life() {
        let t0 = Instant::now();
        let l = Limits::default();
        let w = Watch::new(t0, l);
        assert_eq!(l.life(), Duration::from_secs(22));
        assert!(!w.expired(t0 + l.life() - MS(1)));
        assert!(w.expired(t0 + l.life()));
    }

    #[test]
    fn web_urls_are_http_with_a_host() {
        assert_eq!(
            web_url("https://x.example").as_deref(),
            Some("https://x.example/")
        );
        assert_eq!(
            web_url(" http://x.example/a?b=c ").as_deref(),
            Some("http://x.example/a?b=c")
        );
        for bad in [
            "",
            "about:blank",
            "data:text/html,x",
            "file:///x",
            "x.example",
            "https://",
            "javascript:1",
        ] {
            assert_eq!(web_url(bad), None, "{bad}");
        }
        assert_eq!(
            web_url(&format!("https://x.example/{}", "a".repeat(URL_MAX))),
            None
        );
    }

    #[test]
    fn json_shapes() {
        let h = Hit {
            title: "t".into(),
            url: "https://x/".into(),
            site: "x".into(),
            snippet: "s".into(),
        };
        assert_eq!(
            hit_json(&h),
            json!({"title": "t", "url": "https://x/", "site": "x", "snippet": "s"})
        );
        assert_eq!(summary_json(None), Value::Null);
        let s = Summary {
            text: "a\nb".into(),
            sources: vec![Link {
                title: "T".into(),
                url: "https://y/".into(),
                site: "y".into(),
            }],
        };
        assert_eq!(
            summary_json(Some(&s)),
            json!({"text": "a\nb", "sources": [{"title": "T", "url": "https://y/", "site": "y"}]})
        );
    }
}
