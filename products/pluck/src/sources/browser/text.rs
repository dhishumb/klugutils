//! 3.41.0: a Google search as text. "for pluck when i do a search on
//! browser it pulls up a google page with results. can it instead show me
//! a text layout of top 10 results with an ai preview similar to what lynx
//! does or googler does and then selecting it opens things in ermine", and
//! "cant we get the ai summary too then" (the user). API keys, SearXNG,
//! scraping from Pluck and lynx were turned down: "its our browser so we
//! have some level of control". Ermine (3.9, feature `search-results`)
//! loads the results page out of sight and reads it (RPC `search.results`,
//! then `search.summary` for the AI Overview); Pluck shows what it read.
//! Pluck itself fetches nothing.
//!
//! ```text
//! typed "rust lifetimes"   Search Google: rust lifetimes    Enter: text results · …
//! typed "?why is the sky"  Ask Google: why is the sky       (a question)
//!
//! Browser › Google         (the field holds the words; typing searches again)
//!   (3.44.0: answer blocks first: a table, facts, a list, text)       │ the pane: the
//!   AI Overview     In Rust, a lifetime is the scope for which…  ⌘c   │ highlighted row
//!       The Rust Book · doc.rust-lang.org                     source  │ whole
//!   ──                                                                │
//!   Validating References with Lifetimes   Lifetimes are…  doc.rust…  │
//!   … ten at most                                                     │
//!   Open the results page: rust lifetimes                             │
//! ```
//!
//! Enter on `Search Google: …` opens the level and searches at once; text
//! typed there searches again after `PAUSE` with no typing, one search at
//! a time, a newer text stopping the one running (Repos' rule). The
//! results show as soon as Ermine has them; the overview follows (or
//! not). A result, a source and `Open the results page` open as any page:
//! Enter a new tab, Shift+Enter a pane, Ctrl+Enter private. Shift+Enter
//! and Ctrl+Enter on the search row itself open the page as before.
//! Ask (`?` first): the overview leads with more of its lines and all
//! its sources; the results follow. `Ctrl+c` in the level copies the
//! overview's text; Enter on it shows all of it (Ctrl+c there copies it
//! with its sources).
//!
//! Text results need Settings › Browser › "Searches show text results"
//! (`browser_search`: `text`, the default, or `page`), a Google engine,
//! Ermine running or its app found (below), and an Ermine that does not
//! say it lacks `search-results`. Otherwise the row is what it was, its hint saying
//! why when it is Ermine's age. A search from the row that comes back
//! without results (a consent page, a CAPTCHA, a sign-in, a page Ermine
//! cannot read, no answer, an older Ermine) opens the results page as
//! Enter did before, and Ermine's statusbar says why (`Op::Fallback`);
//! one typed in the level says why there and offers the page's row. The
//! log has counts and times, never the words or a URL.
//!
//! Ermine not running: "it opened the google page instead" (the user's
//! first try: `ermine: open exit 2 … not running`, then `ermine: started
//! on a page`). Enter on the row keeps the panel at the level, `starting
//! Ermine…`, and starts Ermine bare (`Driver::start_ermine`, as
//! `Op::Start` does: no page, so nothing opens but its window) on a
//! thread, which waits for it: a connect to its socket (`probe`), then
//! `--json version`, `START_WAIT` in all. It answers with
//! `search-results`: the search runs as above, and the panel asks for the
//! focus back when Ermine answers and when the results come (its window
//! may have taken it). It does not answer in time, or is older: the page
//! opens as before, through `ermine-cli` only (`Op::Fallback`'s
//! `started`), never a second Ermine. Esc, leaving the level or hiding the
//! panel stops the wait (Ermine goes on starting). An Ermine started
//! `START_AGAIN` ago or less is waited for, never started again.
//!
//! Ermine started without its window: "when ermine is closed search
//! launches ermine and then searches. cant it be done in a headless way? it
//! takes away from the wow factor" (the user, on the start above). Ermine
//! is now started `ermine --hidden` (`HIDDEN_FLAG`, `Driver::start_hidden`):
//! one that has the hidden start (`hidden-start` in `--json version`,
//! `"hidden": true`) comes up with no window, no Dock icon and no focus
//! change, serves the search, and shows itself only when a page is opened
//! in it (Enter on a result: `open URL`, as with Ermine running), with its
//! restored session; unused, it quits by itself after 5 minutes. The level
//! says `searching Google…` meanwhile, and the panel never asks for the
//! focus back. An older Ermine takes the flag for no URL and starts as
//! before, window and all: then the panel takes the focus back as above.
//! Asking the version decides which, so there is no probe of the app first
//! and never a second start.
//!
//! 3.44.0: "nfl games tomorrow" showed the links and the overview while
//! Google's page answered with a table of the games. Ermine 3.11
//! (`search-answers`) reads those answer blocks (`answers`: a table, a
//! list, facts, text); they lead the level (a question's overview leads
//! instead), the overview is one row, and the level is a hit list with
//! the preview pane beside it (Repos' `/word` layout, `app/preview.rs`;
//! `impl Hits for BrowserSource`), the highlighted row whole there
//! (`pane.rs`). Enter on a block opens the page it quotes, else the
//! results page; Ctrl+c on it copies it.

use super::*;
use std::sync::atomic::Ordering;

/// What `--json version` names when Ermine answers `search.results`.
pub const SEARCH_RESULTS: &str = "search-results";
/// The top's child that is a search's text results.
pub const TOP_RESULTS: usize = 2;
/// A result (its index below).
pub(super) const RESULT_ID: u64 = 1 << 49;
/// 3.44.0: an answer block (its index below; 3.41.0's card lines had this
/// bit, which the pane replaced).
pub(super) const BLOCK_ID: u64 = 1 << 48;
/// A source of the overview (its index below).
pub(super) const SOURCE_ID: u64 = 1 << 47;
/// `Open the results page: <words>`.
pub(super) const PAGE_ID: u64 = TOP_ID | 5;
/// The AI Overview's row, and the detail view of the whole answer.
pub(super) const ANSWER_ID: u64 = TOP_ID | 6;
/// A question's row: `Ask Google: …`.
pub(super) const ASK: &str = "Ask";
/// The field's hint in the level.
pub(super) const TIP: &str = "type to search again · ? first asks";
const PAGE_PRE: &str = "Open the results page: ";
/// The hint of a search row that shows text.
pub const TEXT_KEYS: &str =
    "Enter: text results · Shift+Enter: the page in a pane · Ctrl+Enter: private";
/// The same when the Ermine running said it cannot.
const NEEDS_NEWER_HINT: &str = "Enter: new tab (text results need a newer Ermine)";
/// Why a search's text did not come: an Ermine from before 3.9.
pub const NEEDS_NEWER: &str = "text results need a newer Ermine";
/// Typing in the level searches after this long without a key.
pub const PAUSE: Duration = Duration::from_millis(400);
/// What Ermine is given for the results, and how long `ermine-cli` may
/// take over them (the page's load and Ermine's own bound).
const RESULTS_MS: u64 = 8_000;
const RESULTS_TIMEOUT: Duration = Duration::from_secs(15);
/// How long Ermine is asked to wait for the overview, and the bound on
/// `ermine-cli` for it.
const SUMMARY_MS: u64 = 15_000;
const SUMMARY_TIMEOUT: Duration = Duration::from_secs(20);
/// The overview's sources listed under it (a question lists all; the pane
/// shows all).
const CARD_SOURCES: usize = 3;
/// Under a block Google's page shows more of (3.44.2: the same for a
/// table's missing rows and a day's games behind See more).
const MORE_NOTE: &str = "Google's page has more: Enter opens it";
/// Answer blocks kept at most, and a table's rows and columns, a list's
/// items and facts, a cell's or a text's characters (Ermine caps them
/// too; these hold against any answer).
const BLOCKS_MAX: usize = 6;
const BLOCK_ROWS_MAX: usize = 60;
const BLOCK_COLS_MAX: usize = 16;
const BLOCK_ITEMS_MAX: usize = 40;
const CELL_MAX: usize = 200;
const BLOCK_TEXT_MAX: usize = 4000;
/// Starts Ermine without its window (Ermine's `--hidden`); an Ermine
/// without it ignores it (an argument starting with `-` is no URL).
pub const HIDDEN_FLAG: &str = "--hidden";
/// Why: the Ermine started did not answer in time.
pub const NO_START: &str = "Ermine did not start in time";
/// How long a search waits for the Ermine it started, in all (tests: a
/// moment).
const START_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(400)
} else {
    Duration::from_secs(8)
};
/// Between two looks while it is not listening yet.
const START_POLL: Duration = Duration::from_millis(200);
/// An Ermine started this recently may still be coming up: it is waited
/// for, never started again (a second one would meet its profile lock).
const START_AGAIN: Duration = Duration::from_secs(30);

/// A result, as Ermine read it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Hit {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub snippet: String,
}

/// A source the overview cites.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Cited {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub site: String,
}

/// Google's AI Overview: its text (lines joined with `\n`) and sources.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Answer {
    pub text: String,
    #[serde(default)]
    pub sources: Vec<Cited>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Overview {
    Waiting,
    Ready(Answer),
    None,
}

/// 3.44.0: a block of the results page that answers the search (Ermine
/// 3.11's `answers`, feature `search-answers`): a schedule or a standings
/// table, the weather, a conversion, a clock, a knowledge panel's facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub title: String,
    pub body: Body,
    /// The page it quotes (a description's Wikipedia).
    pub source: Option<Cited>,
    /// 3.44.1 (Ermine 3.11.1's `more`): Google's page shows more of it than
    /// Ermine read so far (a five-row copy of a league table); the summary
    /// usually brings the rest, and the pane says so meanwhile.
    pub more: bool,
}

/// What a block holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    /// Its header (may be empty) and rows, ragged as the page has them.
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    List(Vec<String>),
    Facts(Vec<(String, String)>),
    Text(String),
}

impl Block {
    /// The word for it in the list's tag.
    fn word(&self) -> &'static str {
        match self.body {
            Body::Table { .. } => "table",
            Body::List(_) => "list",
            Body::Facts(_) => "facts",
            Body::Text(_) => "answer",
        }
    }

    /// Its row's text: its title, else what it is.
    fn label(&self) -> String {
        if !self.title.trim().is_empty() {
            return self.title.clone();
        }
        match self.body {
            Body::Table { .. } => "Table",
            Body::List(_) => "List",
            Body::Facts(_) => "Facts",
            Body::Text(_) => "Answer",
        }
        .to_string()
    }

    /// Its row's secondary text: the start of what it says.
    fn digest(&self) -> String {
        match &self.body {
            Body::Table { rows, .. } => {
                let first = rows.first().map_or(String::new(), |r| {
                    r.iter()
                        .filter(|c| !c.is_empty())
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                let n = rows.len();
                let more = if self.more { " + more" } else { "" };
                format!(
                    "{n} {}{more} · {first}",
                    if n == 1 { "row" } else { "rows" }
                )
            }
            Body::List(items) => items.join(" · "),
            Body::Facts(f) => f
                .iter()
                .map(|(l, v)| format!("{l}: {v}"))
                .collect::<Vec<_>>()
                .join(" · "),
            Body::Text(t) => t.lines().collect::<Vec<_>>().join(" · "),
        }
    }

    /// The block as text (Ctrl+c on its row): a table's cells tab-separated.
    fn as_text(&self) -> String {
        let mut out = String::new();
        if !self.title.trim().is_empty() {
            out.push_str(self.title.trim());
            out.push('\n');
        }
        match &self.body {
            Body::Table { columns, rows } => {
                for r in std::iter::once(columns)
                    .filter(|c| !c.is_empty())
                    .chain(rows)
                {
                    out.push_str(&r.join("\t"));
                    out.push('\n');
                }
            }
            Body::List(items) => {
                for i in items {
                    out.push_str(&format!("• {i}\n"));
                }
            }
            Body::Facts(f) => {
                for (l, v) in f {
                    out.push_str(&format!("{l}: {v}\n"));
                }
            }
            Body::Text(t) => {
                out.push_str(t);
                out.push('\n');
            }
        }
        if let Some(s) = &self.source {
            out.push_str(&format!("{}\n", s.url));
        }
        out
    }
}

/// `s` with control characters gone and cut to `max` characters.
fn tidy(s: &str, max: usize, lines: bool) -> String {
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
    out.push('…');
    out
}

/// The strings of a JSON array (anything else in it an empty string), at
/// most `keep`.
fn strings(v: Option<&serde_json::Value>, keep: usize) -> Vec<String> {
    v.and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .take(keep)
        .map(|s| tidy(s.as_str().unwrap_or(""), CELL_MAX, false))
        .collect()
}

/// The answer blocks of `search.results`' or `search.summary`'s answer
/// (`answers`), read defensively: an unknown kind, an empty block or a
/// value of the wrong type is left out, never an error; an Ermine before
/// 3.11 says none.
pub fn parse_answers(out: &str) -> Vec<Block> {
    use serde_json::Value;
    let Ok(v) = serde_json::from_str::<Value>(out) else {
        return Vec::new();
    };
    let mut blocks: Vec<Block> = Vec::new();
    for a in v
        .get("answers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("");
        let body = match s("kind") {
            "table" => {
                let rows: Vec<Vec<String>> = a
                    .get("rows")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|r| strings(Some(r), BLOCK_COLS_MAX))
                    .filter(|r| r.iter().any(|c| !c.is_empty()))
                    .take(BLOCK_ROWS_MAX)
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                Body::Table {
                    columns: strings(a.get("columns"), BLOCK_COLS_MAX),
                    rows,
                }
            }
            "list" => {
                let items: Vec<String> = strings(a.get("items"), BLOCK_ITEMS_MAX)
                    .into_iter()
                    .filter(|i| !i.is_empty())
                    .collect();
                if items.is_empty() {
                    continue;
                }
                Body::List(items)
            }
            "facts" => {
                let facts: Vec<(String, String)> = a
                    .get("facts")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|f| {
                        let f = strings(Some(f), 2);
                        let (l, v) = (f.first()?.clone(), f.get(1)?.clone());
                        (!v.is_empty()).then_some((l, v))
                    })
                    .take(BLOCK_ITEMS_MAX)
                    .collect();
                if facts.is_empty() {
                    continue;
                }
                Body::Facts(facts)
            }
            "text" => {
                let t = tidy(s("text"), BLOCK_TEXT_MAX, true);
                if t.is_empty() {
                    continue;
                }
                Body::Text(t)
            }
            _ => continue,
        };
        let source = a.get("source").and_then(|c| {
            let url = c.get("url")?.as_str()?.trim().to_string();
            web(&url).then(|| Cited {
                title: tidy(
                    c.get("title").and_then(Value::as_str).unwrap_or(""),
                    CELL_MAX,
                    false,
                ),
                site: tidy(
                    c.get("site").and_then(Value::as_str).unwrap_or(""),
                    CELL_MAX,
                    false,
                ),
                url,
            })
        });
        blocks.push(Block {
            title: tidy(s("title"), CELL_MAX, false),
            body,
            source,
            more: a.get("more").and_then(Value::as_bool).unwrap_or(false),
        });
        if blocks.len() == BLOCKS_MAX {
            break;
        }
    }
    blocks
}

/// One search: the field text it is for, its page, and what came back.
#[derive(Clone, Debug)]
struct Search {
    typed: String,
    url: String,
    /// Started by Enter on a search row: without results the page opens.
    entry: bool,
    /// Its Ermine was started by Pluck for it.
    started: bool,
    /// None while it runs; Err: why there are no results.
    got: Option<Result<Vec<Hit>, String>>,
    overview: Overview,
    /// 3.44.0: the page's answer blocks (none from an Ermine before 3.11).
    answers: Vec<Block>,
}

/// The Browser's text results.
#[derive(Default)]
pub(super) struct State {
    /// Config `browser_search` is `text`.
    on: bool,
    /// Characters per line of the card (from the panel's width).
    wrap: usize,
    /// The engine the level searches with.
    engine: usize,
    /// The field text, and when it last changed (None: search at once).
    typed: String,
    typed_at: Option<Instant>,
    /// The next search started is the one Enter on a search row asked.
    entry: bool,
    search: Option<Search>,
    /// The search running, and its cancel flag.
    running: Option<(String, Arc<AtomicBool>)>,
    /// A search row's search came back without results: what the panel runs.
    fallback: Option<Op>,
    /// Ermine was not running when Enter asked for text.
    start: Start,
    /// The waits started (each one's number).
    waits: u64,
    /// When a wait last started Ermine (kept across hides: Ermine goes on
    /// starting); None once it answered.
    launched: Option<Instant>,
    /// The next search runs on the Ermine a wait started.
    cold: bool,
    /// The Ermine started answered, or its first results came: the panel
    /// asks for the focus back (taken once).
    raise: bool,
    /// The Ermine started came up hidden: it took no focus, so the panel
    /// never asks for it back.
    hidden: bool,
    /// 3.44.0: changes whenever what the level shows changes (the preview
    /// pane is built again: `Hits::stamp`).
    stamp: u64,
}

/// Starting Ermine for a search row's Enter.
#[derive(Clone, Debug, Default)]
enum Start {
    #[default]
    Idle,
    /// Enter asked; the level starts it.
    Due,
    /// Its thread waits for Ermine to answer: its number, its cancel flag.
    Waiting(u64, Arc<AtomicBool>),
}

impl State {
    fn width(&self) -> usize {
        if self.wrap == 0 { 80 } else { self.wrap }
    }
}

/// A question: the text after a leading `?`, None when there is none.
pub fn question(q: &str) -> Option<&str> {
    q.trim()
        .strip_prefix('?')
        .map(str::trim)
        .filter(|r| !r.is_empty())
}

/// What is searched for: the text without a leading `?`.
pub fn words(typed: &str) -> &str {
    typed.trim().trim_start_matches('?').trim()
}

/// Whether an engine's template is Google's (the only page Ermine's
/// reader knows).
pub fn is_google(template: &str) -> bool {
    let h = host_of(template).to_ascii_lowercase();
    h == "google.com" || h.starts_with("google.") || h.contains(".google.")
}

/// Whether `id` is the overview's row.
pub(super) fn is_answer_row(id: u64) -> bool {
    id == ANSWER_ID
}

/// Whether `id` is a row of `kind` (`RESULT_ID`, `BLOCK_ID`, `SOURCE_ID`):
/// their ids have no bit from 50 up, which the dim notes (`INFO_ID`) and
/// Bookmarks' folder rows (`INFO_ID - 1`) have.
fn is_kind(id: u64, kind: u64) -> bool {
    id >> 50 == 0 && id & kind != 0
}

/// An http(s) address with nothing that is not part of one.
fn web(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Why a page was not a results page, in a few words (`search.results`'
/// `status`).
pub fn why(status: &str) -> String {
    match status {
        "consent" => "Google asked for cookie consent",
        "captcha" => "Google asked for a CAPTCHA",
        "signin" => "Google asked to sign in",
        "unrecognised" => "Ermine could not read Google's page",
        "timeout" => "Google did not answer in time",
        "cancelled" => "a newer search took its place",
        "failed" => "Ermine could not load the page",
        _ => "no results",
    }
    .to_string()
}

/// `search.results`' answer: the search's id, its results (http(s) ones),
/// and whether the overview may follow; Err why there are none.
pub fn parse_results(out: &str) -> Result<(Option<u64>, Vec<Hit>, bool), String> {
    #[derive(Deserialize)]
    struct Served {
        id: Option<u64>,
        status: String,
        #[serde(default)]
        results: Vec<Hit>,
        #[serde(default)]
        summary_pending: bool,
    }
    let s: Served =
        serde_json::from_str(out).map_err(|_| "Ermine's answer was unreadable".to_string())?;
    if s.status != "ok" {
        return Err(why(&s.status));
    }
    let hits: Vec<Hit> = s
        .results
        .into_iter()
        .filter(|h| web(&h.url) && !h.title.trim().is_empty())
        .take(10)
        .collect();
    if hits.is_empty() {
        return Err(why(""));
    }
    Ok((s.id, hits, s.summary_pending))
}

/// `search.summary`'s answer: the overview, or None (none, not yet, gone).
pub fn parse_summary(out: &str) -> Option<Answer> {
    #[derive(Deserialize)]
    struct Said {
        status: String,
        summary: Option<Answer>,
    }
    let s: Said = serde_json::from_str(out).ok()?;
    let mut a = s.summary.filter(|_| s.status == "ok")?;
    a.sources.retain(|c| web(&c.url));
    (!a.text.trim().is_empty()).then_some(a)
}

/// The search on its thread: the results, then the overview, each sent
/// as it comes; then that it ended.
fn run(
    r: Arc<dyn Runner>,
    url: String,
    typed: String,
    cancel: Arc<AtomicBool>,
    tx: Sender<Done>,
    wake: Waker,
) {
    let t = Instant::now();
    let params = serde_json::json!({"url": url, "timeout_ms": RESULTS_MS}).to_string();
    let first = call_with(
        r.as_ref(),
        &args(&["call", "search.results", &params]),
        RESULTS_TIMEOUT,
        Some(&cancel),
    );
    let stopped = || cancel.load(Ordering::Relaxed);
    if !stopped() {
        // 3.44.0: the answer blocks first, so the level never shows the
        // results without them for a frame.
        let blocks = match &first {
            Called::Ok(out) => parse_answers(out),
            _ => Vec::new(),
        };
        if !blocks.is_empty() {
            let _ = tx.send(Done::Answers(typed.clone(), blocks));
        }
        let got = match first {
            Called::Ok(out) => parse_results(&out),
            Called::Down => Err(NOT_RUNNING
                .split(" · ")
                .next()
                .unwrap_or_default()
                .to_string()),
            Called::Failed(e) if e.contains("unknown method") => Err(NEEDS_NEWER.to_string()),
            Called::Failed(e) => Err(e),
        };
        match &got {
            Ok((_, hits, _)) => say!(
                "browser: {} text results in {} ms",
                hits.len(),
                t.elapsed().as_millis()
            ),
            Err(why) => say!(
                "browser: no text results ({why}) in {} ms",
                t.elapsed().as_millis()
            ),
        }
        let next = got
            .as_ref()
            .ok()
            .and_then(|(id, _, pending)| (*pending).then_some(*id).flatten());
        let _ = tx.send(Done::Text(typed.clone(), got.map(|(_, h, _)| h)));
        wake();
        if let Some(id) = next {
            let params = serde_json::json!({"id": id, "timeout_ms": SUMMARY_MS}).to_string();
            let ask = args(&["call", "search.summary", &params]);
            let answer = match call_with(r.as_ref(), &ask, SUMMARY_TIMEOUT, Some(&cancel)) {
                Called::Ok(out) => {
                    // A block that came after the results.
                    let blocks = parse_answers(&out);
                    if !blocks.is_empty() && !stopped() {
                        let _ = tx.send(Done::Answers(typed.clone(), blocks));
                    }
                    parse_summary(&out)
                }
                _ => None,
            };
            if !stopped() {
                say!(
                    "browser: AI Overview {} in {} ms",
                    answer.as_ref().map_or("none".to_string(), |a| format!(
                        "{} characters",
                        a.text.chars().count()
                    )),
                    t.elapsed().as_millis()
                );
                let _ = tx.send(Done::Overview(typed.clone(), answer));
            }
        } else if !stopped() {
            let _ = tx.send(Done::Overview(typed.clone(), None));
        }
    }
    let _ = tx.send(Done::TextEnded(typed));
    wake();
}

/// `--json version`'s `hidden`: Ermine was started `--hidden` and has not
/// shown itself. Missing or unreadable: not hidden.
pub fn parse_hidden(out: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(out)
        .ok()
        .and_then(|v| v.get("hidden")?.as_bool())
        .unwrap_or(false)
}

/// On its thread: start Ermine hidden (unless `start` is false: one started
/// a moment ago is coming up), then wait for it to answer `--json version`,
/// `START_WAIT` in all, looking with `probe` (a connect, no process) until
/// it listens. Sends what it said (its features, whether it is hidden), or
/// why not; nothing once `cancel` is set.
#[allow(clippy::too_many_arguments)]
fn wait_for_ermine(
    r: Arc<dyn Runner>,
    d: Driver,
    start: bool,
    probe: Arc<dyn Fn() -> bool + Send + Sync>,
    cancel: Arc<AtomicBool>,
    wait: u64,
    tx: Sender<Done>,
    wake: Waker,
) {
    let t = Instant::now();
    let stopped = || cancel.load(Ordering::Relaxed);
    let started = if start {
        d.start_hidden().map(|_| ())
    } else {
        Ok(())
    };
    let got = match started {
        Err(e) => Err(e),
        Ok(()) => loop {
            if stopped() {
                say!(
                    "browser: stopped waiting for Ermine after {} ms",
                    t.elapsed().as_millis()
                );
                return;
            }
            let left = START_WAIT.saturating_sub(t.elapsed());
            if left.is_zero() {
                break Err(NO_START.to_string());
            }
            if probe()
                && let Called::Ok(out) = call_with(
                    r.as_ref(),
                    &args(&["--json", "version"]),
                    left,
                    Some(&cancel),
                )
            {
                break Ok((parse_features(&out), parse_hidden(&out)));
            }
            let pause = Instant::now();
            while pause.elapsed() < START_POLL && !stopped() {
                std::thread::sleep(Duration::from_millis(10));
            }
        },
    };
    if stopped() {
        return;
    }
    match &got {
        Ok((_, hidden)) => say!(
            "browser: Ermine answered in {} ms{}",
            t.elapsed().as_millis(),
            if *hidden { ", hidden" } else { "" }
        ),
        Err(why) => say!(
            "browser: no Ermine ({why}) after {} ms",
            t.elapsed().as_millis()
        ),
    }
    let _ = tx.send(Done::Started(wait, got));
    wake();
}

impl BrowserSource {
    /// Config `browser_search` (`text` is on) and the panel's width (the
    /// card's lines).
    pub fn set_text_results(&mut self, on: bool, panel_width: u32) {
        self.text.on = on;
        self.text.wrap = (panel_width.saturating_sub(60) / 7).clamp(30, 200) as usize;
    }

    /// Whether Enter on engine `i`'s row shows text: on, Google, Ermine
    /// running (or not running, its app found, to be started), and not an
    /// Ermine that said it cannot (one that has not said is tried; an old
    /// one's answer opens the page).
    pub(super) fn text_ready(&self, i: usize) -> bool {
        self.text_possible(i) && known(&self.features).is_none_or(|f| f.search_results())
    }

    fn text_possible(&self, i: usize) -> bool {
        self.text.on
            && self.engines.get(i).is_some_and(|e| is_google(&e.url))
            && self.installed()
            && match self.running {
                Some(true) => true,
                Some(false) => self.found.as_ref().is_some_and(|f| f.app.is_some()),
                None => false,
            }
    }

    /// A search row's hint.
    pub(super) fn engine_hint(&self, i: usize) -> &'static str {
        if self.text_ready(i) {
            TEXT_KEYS
        } else if self.text_possible(i) {
            NEEDS_NEWER_HINT
        } else {
            self.open_hint()
        }
    }

    /// Enter on engine `engine`'s row: the level searches `typed` at once,
    /// anything shown before dropped; with Ermine not running, once it
    /// started (a wait on its way goes on).
    pub fn begin_text(&mut self, engine: usize, typed: &str) {
        let typed = typed.trim().to_string();
        if let Some((q, cancel)) = &self.text.running
            && *q != typed
        {
            cancel.store(true, Ordering::Relaxed);
        }
        self.text.engine = engine;
        self.text.typed = typed;
        self.text.typed_at = None;
        self.text.entry = true;
        self.text.search = None;
        self.text.fallback = None;
        if self.down() && matches!(self.text.start, Start::Idle) {
            self.text.start = Start::Due;
        }
    }

    /// Each frame at the level: search `q` after the pause, one search at
    /// a time, a newer text stopping the one running.
    pub(super) fn drive_text(&mut self, q: &str, wake: &Waker) {
        let q = q.trim().to_string();
        let now = Instant::now();
        if q != self.text.typed {
            self.text.typed = q.clone();
            self.text.typed_at = Some(now);
            self.text.entry = false;
            if !words(&q).is_empty() {
                let wake = wake.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(PAUSE + Duration::from_millis(10));
                    wake();
                });
            }
        }
        // Ermine first, when Enter found it not running.
        match self.text.start {
            Start::Due => return self.start_waiting(wake),
            Start::Waiting(..) => return,
            Start::Idle => {}
        }
        let due = self
            .text
            .typed_at
            .is_none_or(|t| now.saturating_duration_since(t) >= PAUSE);
        let want =
            !words(&q).is_empty() && due && self.text.search.as_ref().is_none_or(|s| s.typed != q);
        if let Some((sq, cancel)) = &self.text.running {
            if *sq != q {
                cancel.store(true, Ordering::Relaxed);
            }
            return;
        }
        if want {
            self.start_text(q, wake);
        }
    }

    /// Start Ermine (unless one started a moment ago is coming up) and
    /// wait for it on a thread.
    fn start_waiting(&mut self, wake: &Waker) {
        let Some(r) = self.cli.clone() else {
            self.text.start = Start::Idle;
            return;
        };
        let start = self
            .text
            .launched
            .is_none_or(|t| t.elapsed() >= START_AGAIN);
        if start {
            self.text.launched = Some(Instant::now());
            self.text.hidden = false;
        } else {
            say!("browser: Ermine was started a moment ago; waiting for it");
        }
        self.text.waits += 1;
        let wait = self.text.waits;
        let cancel = Arc::new(AtomicBool::new(false));
        self.text.start = Start::Waiting(wait, cancel.clone());
        let (d, probe, tx, wake) = (
            self.driver(),
            self.probe.clone(),
            self.tx.clone(),
            wake.clone(),
        );
        std::thread::spawn(move || wait_for_ermine(r, d, start, probe, cancel, wait, tx, wake));
    }

    /// The wait's answer: Ermine is up and can (the search runs on the
    /// next frame), is older, or did not come (the page, as before). Up
    /// hidden, it took no focus; an Ermine without the hidden start came up
    /// with its window, so the panel asks for the focus back.
    pub(super) fn text_started(&mut self, wait: u64, r: Result<(Features, bool), String>) {
        if !matches!(&self.text.start, Start::Waiting(w, _) if *w == wait) {
            return;
        }
        self.text.start = Start::Idle;
        match r {
            Ok((f, hidden)) => {
                self.running = Some(true);
                self.text.launched = None;
                self.text.hidden = hidden;
                self.text.raise = !hidden;
                let can = f.search_results();
                remember(&self.features, f);
                self.asked = Load::Ready(());
                if can {
                    self.text.cold = true;
                } else {
                    self.text_failed(NEEDS_NEWER.to_string());
                }
            }
            Err(why) => self.text_failed(why),
        }
    }

    /// No search for the field's text: why, and (Enter's) the page.
    fn text_failed(&mut self, why: String) {
        let q = self.text.typed.clone();
        let Some(url) = self
            .engines
            .get(self.text.engine)
            .and_then(|e| search_url(&e.url, words(&q)))
        else {
            self.text.entry = false;
            return;
        };
        self.text.search = Some(Search {
            typed: q.clone(),
            url,
            entry: std::mem::take(&mut self.text.entry),
            started: true,
            got: None,
            overview: Overview::Waiting,
            answers: Vec::new(),
        });
        self.text_got(&q, Err(why));
    }

    /// Not at the level (Esc, another level, the panel hid): a wait for
    /// Ermine stops; Ermine goes on starting.
    pub fn text_leave(&mut self) {
        if let Start::Waiting(_, cancel) = &self.text.start {
            cancel.store(true, Ordering::Relaxed);
            self.text.entry = false;
            self.text.cold = false;
        }
        self.text.start = Start::Idle;
    }

    /// Whether the panel should ask for the focus back (taken once).
    pub fn take_raise(&mut self) -> bool {
        self.receive();
        std::mem::take(&mut self.text.raise)
    }

    fn start_text(&mut self, q: String, wake: &Waker) {
        let Some(r) = self.cli.clone() else {
            return;
        };
        let Some(url) = self
            .engines
            .get(self.text.engine)
            .and_then(|e| search_url(&e.url, words(&q)))
        else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.text.running = Some((q.clone(), cancel.clone()));
        self.text.search = Some(Search {
            typed: q.clone(),
            url: url.clone(),
            entry: std::mem::take(&mut self.text.entry),
            started: std::mem::take(&mut self.text.cold),
            got: None,
            overview: Overview::Waiting,
            answers: Vec::new(),
        });
        self.text.stamp += 1;
        let (tx, wake) = (self.tx.clone(), wake.clone());
        std::thread::spawn(move || run(r, url, q, cancel, tx, wake));
    }

    pub(super) fn text_got(&mut self, typed: &str, r: Result<Vec<Hit>, String>) {
        let Some(s) = self.text.search.as_mut().filter(|s| s.typed == typed) else {
            return;
        };
        self.text.stamp += 1;
        match &r {
            Err(why) => {
                s.overview = Overview::None;
                if s.entry {
                    self.text.fallback = Some(Op::Fallback {
                        url: s.url.clone(),
                        why: why.clone(),
                        started: s.started,
                    });
                }
            }
            // The Ermine started may have taken the focus meanwhile (not a
            // hidden one).
            Ok(_) if s.started && !self.text.hidden => self.text.raise = true,
            Ok(_) => {}
        }
        s.got = Some(r);
    }

    pub(super) fn text_overview(&mut self, typed: &str, a: Option<Answer>) {
        if let Some(s) = self.text.search.as_mut().filter(|s| s.typed == typed) {
            s.overview = a.map_or(Overview::None, Overview::Ready);
            self.text.stamp += 1;
        }
    }

    /// 3.44.0: the search's answer blocks (with its results, and again
    /// with its overview: a block may come after the results).
    pub(super) fn text_answers(&mut self, typed: &str, blocks: Vec<Block>) {
        if let Some(s) = self.text.search.as_mut().filter(|s| s.typed == typed)
            && !blocks.is_empty()
            && s.answers != blocks
        {
            s.answers = blocks;
            self.text.stamp += 1;
        }
    }

    pub(super) fn text_ended(&mut self, typed: &str) {
        if self.text.running.as_ref().is_some_and(|(q, _)| q == typed) {
            self.text.running = None;
        }
    }

    /// The panel hid: the search stops and what it showed goes.
    pub(super) fn text_drop(&mut self) {
        self.text_leave();
        self.text.raise = false;
        if let Some((_, cancel)) = &self.text.running {
            cancel.store(true, Ordering::Relaxed);
        }
        self.text.search = None;
        self.text.fallback = None;
        self.text.typed.clear();
        self.text.typed_at = None;
        self.text.entry = false;
        self.text.stamp += 1;
    }

    /// Ctrl+r at the level: the same words again.
    pub(super) fn text_again(&mut self) {
        self.text.search = None;
        self.text.typed_at = None;
    }

    /// A search row's search that came back without results: the page to
    /// open (taken once).
    pub fn take_fallback(&mut self) -> Option<Op> {
        self.receive();
        self.text.fallback.take()
    }

    fn shown(&self) -> Option<&Search> {
        self.text.search.as_ref()
    }

    fn answer(&self) -> Option<&Answer> {
        match &self.shown()?.overview {
            Overview::Ready(a) => Some(a),
            _ => None,
        }
    }

    /// The answer block on row `id`.
    fn block(&self, id: u64) -> Option<&Block> {
        if !is_kind(id, BLOCK_ID) {
            return None;
        }
        self.shown()?.answers.get((id & !KINDS) as usize)
    }

    /// `Ctrl+c` at the level: the overview's text, or (3.44.0) the answer
    /// block on the highlighted row `id`. The footer's line.
    pub fn copy_answer(&self, id: Option<u64>) -> String {
        if let Some(b) = id.and_then(|id| self.block(id)) {
            return match crate::paste::copy_text(&b.as_text(), true) {
                Ok(()) => format!("copied {}", b.label()),
                Err(e) => e,
            };
        }
        match self.answer() {
            Some(a) => match crate::paste::copy_text(&a.text, true) {
                Ok(()) => "copied the AI Overview".into(),
                Err(e) => e,
            },
            None => "no AI Overview to copy".into(),
        }
    }

    /// The level's crumb: `Google`, or `Ask Google` for a question.
    pub(super) fn text_crumb(&self) -> String {
        let name = self
            .engines
            .get(self.text.engine)
            .map_or("Google", |e| e.name.as_str());
        if question(&self.text.typed).is_some() {
            format!("{ASK} {name}")
        } else {
            name.to_string()
        }
    }

    /// The level for field text `q`.
    pub(super) fn text_rows(&self, q: &str) -> Vec<Row> {
        let q = q.trim();
        let name = self
            .engines
            .get(self.text.engine)
            .map_or("Google", |e| e.name.as_str());
        let searching = format!("searching {name}…");
        // Ermine first, started hidden: the search's own line (no page row:
        // it would start another Ermine).
        if !matches!(self.text.start, Start::Idle) {
            return vec![self.info(&searching)];
        }
        let mut out = Vec::new();
        match self.shown().filter(|s| s.typed == q) {
            None if words(q).is_empty() => out.push(self.info("type what to search for")),
            None => out.push(self.info(&searching)),
            Some(s) => match &s.got {
                None => out.push(self.info(&searching)),
                Some(Err(why)) => out.push(self.info(&format!("no text results: {why}"))),
                Some(Ok(hits)) => {
                    // 3.44.0: the answer blocks, then the overview (a
                    // question's overview first); each shown whole in
                    // the pane beside the list.
                    let ask = question(q).is_some();
                    let blocks: Vec<Row> = s
                        .answers
                        .iter()
                        .enumerate()
                        .map(|(i, b)| Row::Node {
                            source: SourceId::Browser,
                            text: b.label(),
                            hint: b.digest(),
                            tag: b.word().into(),
                            id: BLOCK_ID | i as u64,
                            child: None,
                            dim: false,
                        })
                        .collect();
                    let card = self.answer_rows(s, ask);
                    let had = !card.is_empty() || !blocks.is_empty();
                    if ask {
                        out.extend(card);
                        out.extend(blocks);
                    } else {
                        out.extend(blocks);
                        out.extend(card);
                    }
                    if had {
                        out.push(self.info(SEPARATOR));
                    }
                    out.extend(hits.iter().enumerate().map(|(i, h)| Row::Node {
                        source: SourceId::Browser,
                        text: h.title.clone(),
                        hint: h.snippet.clone(),
                        tag: h.site.clone(),
                        id: RESULT_ID | i as u64,
                        child: None,
                        dim: false,
                    }));
                }
            },
        }
        if !words(q).is_empty() {
            out.push(self.node(
                &format!("{PAGE_PRE}{}", words(q)),
                self.open_hint(),
                PAGE_ID,
                None,
            ));
        }
        out
    }

    /// The overview's row (its text whole in the pane; 3.41.0's card of
    /// three lines before 3.44.0), its sources (a question's: all). While
    /// it is on its way, a note; none, nothing (a question: a note).
    fn answer_rows(&self, s: &Search, ask: bool) -> Vec<Row> {
        let a = match &s.overview {
            Overview::Waiting => return vec![self.info("AI Overview: waiting for Google…")],
            Overview::None if ask => {
                return vec![self.info("no AI Overview for this; the results:")];
            }
            Overview::None => return Vec::new(),
            Overview::Ready(a) => a,
        };
        let mut out = vec![Row::Node {
            source: SourceId::Browser,
            text: "AI Overview".into(),
            hint: a.text.lines().next().unwrap_or_default().to_string(),
            tag: format!("{}c copies", crate::platform::MOD_LABEL),
            id: ANSWER_ID,
            child: None,
            dim: false,
        }];
        let n = if ask {
            a.sources.len()
        } else {
            a.sources.len().min(CARD_SOURCES)
        };
        for (i, c) in a.sources.iter().take(n).enumerate() {
            out.push(Row::Node {
                source: SourceId::Browser,
                text: format!("    {}", place(&None, &c.title, &c.url)),
                hint: String::new(),
                tag: "source".into(),
                id: SOURCE_ID | i as u64,
                child: None,
                dim: false,
            });
        }
        out
    }

    /// What Enter, Shift+Enter or Ctrl+Enter does on a row of the level
    /// (None: not one of its rows that opens a page).
    pub(super) fn text_op(&self, id: u64, text: &str, to: Where) -> Option<Op> {
        if id == INFO_ID {
            return None;
        }
        let low = (id & !KINDS) as usize;
        let open = |url: &str| {
            Some(self.page(
                to,
                Op::Page {
                    url: url.to_string(),
                    to,
                },
            ))
        };
        if is_kind(id, RESULT_ID) {
            let hits = self.shown()?.got.as_ref()?.as_ref().ok()?;
            return open(&hits.get(low)?.url);
        }
        if is_kind(id, SOURCE_ID) {
            return open(&self.answer()?.sources.get(low)?.url);
        }
        // 3.44.0: an answer block: the page it quotes, else the results
        // page, where Google shows it.
        if let Some(b) = self.block(id) {
            if let Some(c) = &b.source {
                return open(&c.url);
            }
            let url = self.shown()?.url.clone();
            return Some(self.page(to, Op::Search { url, to }));
        }
        if id == PAGE_ID {
            let w = text.strip_prefix(PAGE_PRE)?;
            let url = search_url(&self.engines.get(self.text.engine)?.url, w)?;
            return Some(self.page(to, Op::Search { url, to }));
        }
        None
    }

    /// The footer's keys for a row the text results add (None: the usual).
    pub(super) fn text_keys(&self, row: &Row) -> Option<Vec<String>> {
        let Row::Node {
            source: SourceId::Browser,
            id,
            ..
        } = row
        else {
            return None;
        };
        let id = *id;
        let copy = format!("{}c copy the answer", crate::platform::MOD_LABEL);
        if is_answer_row(id) {
            return Some(vec!["Enter the whole answer".into(), copy]);
        }
        if id != INFO_ID && id & ENGINE_ID != 0 && self.text_ready((id & !KINDS) as usize) {
            return Some(vec![
                "Enter text results".into(),
                "Shift+Enter page in a pane".into(),
                "Ctrl+Enter private".into(),
            ]);
        }
        let ours = is_kind(id, RESULT_ID | SOURCE_ID) || id == PAGE_ID;
        // 3.44.0: an answer block's row copies itself.
        if is_kind(id, BLOCK_ID) && self.installed() {
            let mut v: Vec<String> = Where::ALL
                .iter()
                .zip(["new tab", "new pane", "private"])
                .map(|(w, what)| format!("{} {what}", w.key()))
                .collect();
            v.push(format!("{}c copy it", crate::platform::MOD_LABEL));
            return Some(v);
        }
        if ours && self.answer().is_some() && self.installed() {
            let mut v: Vec<String> = Where::ALL
                .iter()
                .zip(["new tab", "new pane", "private"])
                .map(|(w, what)| format!("{} {what}", w.key()))
                .collect();
            v.push(copy);
            return Some(v);
        }
        None
    }

    /// The whole answer, its sources after it (Enter on the card).
    pub(super) fn answer_detail(&self) -> Option<super::super::Detail> {
        let s = self.shown()?;
        let a = self.answer()?;
        let mut text = a.text.clone();
        if !a.sources.is_empty() {
            text.push_str("\n\nSources\n");
            for c in &a.sources {
                text.push_str(&format!("• {}\n  {}\n", c.title.trim(), c.url));
            }
        }
        Some(super::super::Detail {
            title: format!("AI Overview · {}", words(&s.typed)),
            body: super::super::Body::Text {
                text,
                truncated: false,
            },
        })
    }
}

// ───────────────────────── the preview pane (3.44.0) ─────────────────────────

use super::pane;
use crate::sources::kludge::code::Preview;
use crate::sources::{Hits, Span};

/// A pane's preview: a header (`symbol` in the accent, `kind` dim) over
/// `lines`, all shown (`bare`: no line numbers).
fn pane_of(symbol: &str, kind: &str, lines: Vec<Vec<Span>>) -> Preview {
    Preview {
        symbol: symbol.trim().to_string(),
        kind: kind.to_string(),
        at: String::new(),
        place: String::new(),
        first: 1,
        total: lines.len(),
        lines,
        lit: None,
        bare: true,
    }
}

impl BrowserSource {
    /// What the pane shows for row `id` of the level, laid out for `cols`
    /// characters: an answer block whole, the AI Overview's text and its
    /// sources, a source, a result's title, site, snippet and address.
    /// None for any other row.
    fn text_preview(&self, id: u64, cols: usize) -> Option<Preview> {
        let s = self.shown()?;
        let hits = s.got.as_ref()?.as_ref().ok()?;
        let low = (id & !KINDS) as usize;
        let blank = || Vec::<Span>::new();
        let addr = |url: &str| vec![Span::dim(pane::cut(url, cols))];
        if let Some(b) = self.block(id) {
            let (kind, mut lines) = match &b.body {
                Body::Table { columns, rows } => (
                    format!(
                        "table · {} {}{}",
                        rows.len(),
                        if rows.len() == 1 { "row" } else { "rows" },
                        if b.more { " + more" } else { "" }
                    ),
                    pane::table(columns, rows, cols),
                ),
                Body::List(items) => ("list".to_string(), pane::list(items, cols)),
                Body::Facts(f) => ("facts".to_string(), pane::facts(f, cols)),
                Body::Text(t) => ("answer".to_string(), pane::prose(t, cols)),
            };
            // 3.44.1: a block Google shows more of: never shown as if whole.
            // 3.44.2: one wording, true whether or not the rest comes later (a
            // day's other games never do: they are behind Google's See more).
            if b.more {
                lines.push(blank());
                lines.push(vec![Span::dim(MORE_NOTE)]);
            }
            if let Some(c) = &b.source {
                lines.push(blank());
                let who = if c.site.is_empty() || c.site == c.title {
                    c.title.clone()
                } else {
                    format!("{} · {}", c.title, c.site)
                };
                lines.push(vec![Span::dim("From "), Span::plain(pane::cut(&who, cols))]);
                lines.push(addr(&c.url));
            }
            return Some(pane_of(&b.label(), &kind, lines));
        }
        if id == ANSWER_ID {
            let a = self.answer()?;
            let mut lines = pane::prose(&a.text, cols);
            if !a.sources.is_empty() {
                lines.push(blank());
                lines.push(vec![Span::dim("Sources")]);
                for c in &a.sources {
                    let who = place(&None, &c.title, &c.url);
                    let who = if c.site.is_empty() || who.contains(&c.site) {
                        who
                    } else {
                        format!("{} · {}", c.title.trim(), c.site)
                    };
                    lines.push(vec![
                        Span::dim("• "),
                        Span::plain(pane::cut(&who, cols.saturating_sub(2))),
                    ]);
                }
            }
            return Some(pane_of("AI Overview", words(&s.typed), lines));
        }
        if is_kind(id, SOURCE_ID) {
            let c = self.answer()?.sources.get(low)?;
            let lines = vec![
                vec![Span::dim("A source of the AI Overview")],
                blank(),
                addr(&c.url),
            ];
            return Some(pane_of(&c.title, &c.site, lines));
        }
        if is_kind(id, RESULT_ID) {
            let h = hits.get(low)?;
            let mut lines = pane::prose(&h.snippet, cols);
            if !lines.is_empty() {
                lines.push(blank());
            }
            lines.push(addr(&h.url));
            return Some(pane_of(&h.title, &h.site, lines));
        }
        None
    }
}

impl Hits for BrowserSource {
    fn is_hit(&self, id: u64) -> bool {
        let Some(hits) = self
            .shown()
            .and_then(|s| s.got.as_ref())
            .and_then(|g| g.as_ref().ok())
        else {
            return false;
        };
        let low = (id & !KINDS) as usize;
        if id == ANSWER_ID {
            self.answer().is_some()
        } else if is_kind(id, BLOCK_ID) {
            self.block(id).is_some()
        } else if is_kind(id, SOURCE_ID) {
            self.answer().is_some_and(|a| low < a.sources.len())
        } else {
            is_kind(id, RESULT_ID) && low < hits.len()
        }
    }

    fn hit_preview(&self, id: u64) -> Option<Preview> {
        self.text_preview(id, self.text.width())
    }

    fn hit_preview_in(&self, id: u64, cols: usize) -> Option<Preview> {
        self.text_preview(id, cols)
    }

    fn by_width(&self) -> bool {
        true
    }

    fn stamp(&self) -> u64 {
        self.text.stamp
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{FakeCli, FakeStart, fake, found};
    use super::*;
    use std::sync::Mutex;

    /// RPC `search.results`' answer as Ermine 3.9's docs/RPC.md gives it
    /// (not a live read): two results, the overview to follow.
    const RESULTS: &str = r#"{"id":7,"status":"ok","results":[
        {"title":"Validating References with Lifetimes","url":"https://doc.rust-lang.org/book/ch10-03-lifetime-syntax.html","site":"doc.rust-lang.org","snippet":"Lifetimes are another kind of generic."},
        {"title":"A bad one","url":"javascript:alert(1)","site":"x","snippet":""},
        {"title":"Lifetimes explained","url":"https://www.example.org/lifetimes","site":"example.org","snippet":"A gentle guide."}
    ],"summary":null,"summary_pending":true}"#;
    const SUMMARY: &str = r#"{"id":7,"status":"ok","summary":{"text":"In Rust, a lifetime is the scope for which a reference is valid. The borrow checker compares lifetimes to make sure no reference outlives the data it points to.\nMost lifetimes are inferred.\nThe 'static lifetime lasts for the whole program.\nA fourth line.","sources":[
        {"title":"The Rust Book","url":"https://doc.rust-lang.org/book/","site":"doc.rust-lang.org"},
        {"title":"Blog","url":"https://blog.example.net/x","site":"blog.example.net"},
        {"title":"Forum","url":"https://users.rust-lang.org/t/1","site":"users.rust-lang.org"},
        {"title":"Fourth","url":"https://four.example/","site":"four.example"}
    ]}}"#;

    /// A fake `ermine-cli` for the text calls: each answer, or exit 1
    /// with a line; every call recorded; `delay` before answering.
    struct FakeSearch {
        calls: Mutex<Vec<Vec<String>>>,
        results: Mutex<Result<String, String>>,
        summary: Mutex<Result<String, String>>,
        delay: Duration,
    }

    impl Runner for FakeSearch {
        fn run(
            &self,
            args: &[String],
            _timeout: Duration,
            cancel: Option<&AtomicBool>,
        ) -> (Option<i32>, Result<Output, Failure>) {
            self.calls.lock().unwrap().push(args.to_vec());
            let t = Instant::now();
            while t.elapsed() < self.delay {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return (None, Err(Failure::Cancelled));
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            let r = match a.as_slice() {
                ["call", "search.results", _] => self.results.lock().unwrap().clone(),
                ["call", "search.summary", _] => self.summary.lock().unwrap().clone(),
                ["--json", "version"] => {
                    Ok(r#"{"features":["private-tabs","search-results"]}"#.into())
                }
                _ => Ok(String::new()),
            };
            match r {
                Ok(text) => (
                    Some(0),
                    Ok(Output {
                        text,
                        truncated: false,
                        stderr: String::new(),
                    }),
                ),
                Err(e) => (Some(1), Err(Failure::Exit(e))),
            }
        }
    }

    fn source(results: Result<&str, &str>, delay: Duration) -> (BrowserSource, Arc<FakeSearch>) {
        let cli = Arc::new(FakeSearch {
            calls: Mutex::new(Vec::new()),
            results: Mutex::new(results.map(str::to_string).map_err(str::to_string)),
            summary: Mutex::new(Ok(SUMMARY.to_string())),
            delay,
        });
        let mut b = BrowserSource::with(
            Some(found()),
            Some(cli.clone() as Arc<dyn Runner>),
            Arc::new(FakeStart::default()),
            Arc::new(|| true),
        );
        b.set_text_results(true, 640);
        b.on_open();
        (b, cli)
    }

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Node {
                    hint, dim: true, ..
                } => format!("({hint})"),
                Row::Node { text, .. } => text.clone(),
                _ => String::new(),
            })
            .collect()
    }

    /// Visit the level with `q` until `done` holds of its rows (2 s at most).
    fn settle(b: &mut BrowserSource, q: &str, done: impl Fn(&[Row]) -> bool) -> Vec<Row> {
        let wake: Waker = Arc::new(|| {});
        let t = Instant::now();
        loop {
            b.visit(&[TOP_RESULTS], q, &wake);
            let rows = b.rows_at(&[TOP_RESULTS], 0, q);
            if done(&rows) || t.elapsed() > Duration::from_secs(2) {
                return rows;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn enter_on_a_google_row_asks_for_the_text_level_and_the_other_keys_open_the_page() {
        let (b, _) = source(Ok(RESULTS), Duration::ZERO);
        let r = b.engine_row(0, "rust lifetimes").unwrap();
        assert!(
            matches!(&r, Row::Node { text, hint, .. } if text == "Search Google: rust lifetimes" && hint == TEXT_KEYS)
        );
        assert_eq!(
            b.op(&r, Where::Tab),
            Some(Op::Results {
                engine: 0,
                typed: "rust lifetimes".into()
            })
        );
        assert!(matches!(
            b.op(&r, Where::Pane),
            Some(Op::Search {
                to: Where::Pane,
                ..
            })
        ));
        // A question: `Ask`, the `?` back in the field; the page without it.
        let a = b.engine_row(0, "? why is the sky blue").unwrap();
        assert!(matches!(&a, Row::Node { text, .. } if text == "Ask Google: why is the sky blue"));
        assert_eq!(
            b.op(&a, Where::Tab),
            Some(Op::Results {
                engine: 0,
                typed: "?why is the sky blue".into()
            })
        );
        assert_eq!(
            b.op(&a, Where::Pane),
            Some(Op::Search {
                url: "https://www.google.com/search?q=why%20is%20the%20sky%20blue".into(),
                to: Where::Pane
            })
        );
        assert_eq!(b.keys(Some(&r))[0], "Enter text results");
    }

    #[test]
    fn off_not_google_not_running_or_an_older_ermine_keep_the_page() {
        let (mut b, _) = source(Ok(RESULTS), Duration::ZERO);
        b.set_text_results(false, 640);
        let r = b.engine_row(0, "rust").unwrap();
        assert!(matches!(
            b.op(&r, Where::Tab),
            Some(Op::Search { to: Where::Tab, .. })
        ));
        // A question is words then.
        assert!(
            matches!(b.engine_row(0, "?why").unwrap(), Row::Node { text, .. } if text == "Search Google: ?why")
        );

        let (mut b, _) = source(Ok(RESULTS), Duration::ZERO);
        b.set_engines(&[crate::config::Engine {
            name: "Confluence".into(),
            url: "https://wiki.work.example/dosearchsite.action?queryString={}".into(),
        }]);
        let r = b.engine_row(0, "release").unwrap();
        assert!(matches!(b.op(&r, Where::Tab), Some(Op::Search { .. })));

        // Not running, and its app not found (nothing to start it with).
        let (mut b, _) = source(Ok(RESULTS), Duration::ZERO);
        b.running = Some(false);
        b.found = Some(Found {
            app: None,
            ..found()
        });
        let r = b.engine_row(0, "rust").unwrap();
        assert!(matches!(b.op(&r, Where::Tab), Some(Op::Search { .. })));

        let (b, _) = source(Ok(RESULTS), Duration::ZERO);
        remember(&b.features, Features(vec!["private-tabs".into()]));
        let r = b.engine_row(0, "rust").unwrap();
        assert!(matches!(&r, Row::Node { hint, .. } if hint == NEEDS_NEWER_HINT));
        assert!(matches!(b.op(&r, Where::Tab), Some(Op::Search { .. })));
        remember(&b.features, Features(vec![SEARCH_RESULTS.into()]));
        assert!(matches!(b.op(&r, Where::Tab), Some(Op::Results { .. })));
    }

    #[test]
    fn the_level_lists_the_overview_then_the_results_and_opens_each_row() {
        let (mut b, cli) = source(Ok(RESULTS), Duration::ZERO);
        b.begin_text(0, "rust lifetimes");
        let rows = settle(&mut b, "rust lifetimes", |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "AI Overview"))
        });
        let t = texts(&rows);
        // 3.44.0: one row for the overview (its first line beside it), its
        // text whole in the pane; no card lines in the list.
        assert_eq!(
            t,
            [
                "AI Overview",
                "    The Rust Book · doc.rust-lang.org",
                "    Blog · blog.example.net",
                "    Forum · users.rust-lang.org",
                &format!("({SEPARATOR})"),
                "Validating References with Lifetimes",
                "Lifetimes explained",
                "Open the results page: rust lifetimes"
            ]
        );
        assert!(
            matches!(&rows[0], Row::Node { hint, .. } if hint.starts_with("In Rust, a lifetime is the scope"))
        );
        // The result's site and snippet are its secondary text.
        assert!(
            matches!(&rows[5], Row::Node { hint, tag, .. } if hint == "Lifetimes are another kind of generic." && tag == "doc.rust-lang.org")
        );
        // One call each, the URL in the params, never on a command line.
        let calls = cli.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert_eq!(calls[0][..2], ["call", "search.results"]);
        let p: serde_json::Value = serde_json::from_str(&calls[0][2]).unwrap();
        assert_eq!(p["url"], "https://www.google.com/search?q=rust%20lifetimes");
        assert_eq!(calls[1][..2], ["call", "search.summary"]);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&calls[1][2]).unwrap()["id"],
            7
        );
        // Enter opens a result, a source and the page where the key says.
        assert_eq!(
            b.op(&rows[5], Where::Tab),
            Some(Op::Page {
                url: "https://doc.rust-lang.org/book/ch10-03-lifetime-syntax.html".into(),
                to: Where::Tab
            })
        );
        assert_eq!(
            b.op(&rows[1], Where::Pane),
            Some(Op::Page {
                url: "https://doc.rust-lang.org/book/".into(),
                to: Where::Pane
            })
        );
        assert_eq!(
            b.op(rows.last().unwrap(), Where::Tab),
            Some(Op::Search {
                url: "https://www.google.com/search?q=rust%20lifetimes".into(),
                to: Where::Tab
            })
        );
        // The overview's row opens the whole answer, sources after it.
        assert_eq!(b.activate(&rows[0]), Action::Detail(ANSWER_ID));
        let d = b.detail(ANSWER_ID).unwrap();
        assert_eq!(d.title, "AI Overview · rust lifetimes");
        let super::super::super::Body::Text { text, .. } = d.body else {
            panic!("text")
        };
        assert!(text.contains(
            "A fourth line.\n\nSources\n• The Rust Book\n  https://doc.rust-lang.org/book/\n"
        ));
        assert_eq!(
            b.keys(Some(&rows[0])),
            [
                "Enter the whole answer".to_string(),
                format!("{}c copy the answer", crate::platform::MOD_LABEL)
            ]
        );
        assert_eq!(b.crumbs(&[TOP_RESULTS]), ["Browser", "Google"]);
        // Every row but the notes is a hit with a pane; the pane holds the
        // overview whole and its sources.
        for (i, r) in rows.iter().enumerate() {
            let Row::Node { id, .. } = r else { continue };
            let want = i != 4 && i != 7;
            assert_eq!(b.is_hit(*id), want, "row {i} {t:?}");
        }
        let p = b.hit_preview_in(ANSWER_ID, 60).unwrap();
        let shown = pane::plain(&p, 40);
        println!("--- the AI Overview, 60 columns ---\n{shown}");
        assert!(shown.starts_with("AI Overview  rust lifetimes\n"));
        assert!(shown.contains("A fourth line.\n\nSources\n• The Rust Book · doc.rust-lang.org\n"));
        assert!(shown.lines().all(|l| pane::width(l) <= 60), "{shown}");
        let p = b.hit_preview_in(RESULT_ID, 60).unwrap();
        let shown = pane::plain(&p, 40);
        println!("--- a result, 60 columns ---\n{shown}");
        assert_eq!(
            shown,
            "Validating References with Lifetimes  doc.rust-lang.org\n\
             Lifetimes are another kind of generic.\n\
             \n\
             https://doc.rust-lang.org/book/ch10-03-lifetime-syntax.html\n"
        );
        let p = b.hit_preview_in(SOURCE_ID | 2, 60).unwrap();
        assert_eq!(
            pane::plain(&p, 10),
            "Forum  users.rust-lang.org\nA source of the AI Overview\n\nhttps://users.rust-lang.org/t/1\n"
        );
        // An older Ermine: no answer blocks, nothing else changes.
        assert!(b.shown().unwrap().answers.is_empty());
    }

    #[test]
    fn a_question_leads_with_its_overview_and_all_its_sources() {
        let (mut b, _) = source(Ok(&with_answers("time in tokyo")), Duration::ZERO);
        b.begin_text(0, "?rust lifetimes");
        let rows = settle(&mut b, "?rust lifetimes", |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "AI Overview"))
        });
        let t = texts(&rows);
        assert_eq!(t[0], "AI Overview", "a question's answer leads: {t:?}");
        assert!(t.contains(&"    Fourth · four.example".to_string()));
        let clock = t.iter().position(|l| l.contains("PM")).expect("the clock");
        assert_eq!(
            clock, 5,
            "the answer blocks after the overview and all its sources"
        );
        assert_eq!(t.last().unwrap(), "Open the results page: rust lifetimes");
        assert_eq!(b.crumbs(&[TOP_RESULTS]), ["Browser", "Ask Google"]);
    }

    /// The answer blocks Ermine 3.11 really returned for these searches
    /// (6 December 2026, a scratch profile, `search.results`' `answers`;
    /// the Eiffel Tower's through the final reader on its sanitised page).
    const REAL_ANSWERS: &str = include_str!("../testdata/search-answers-2026-12.json");

    /// `RESULTS` with the real answer blocks of search `q`.
    fn with_answers(q: &str) -> String {
        let all: serde_json::Value = serde_json::from_str(REAL_ANSWERS).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(RESULTS).unwrap();
        v["answers"] = all[q].clone();
        assert!(v["answers"].is_array(), "{q}");
        v.to_string()
    }

    /// The level for search `q` with Ermine's real answers, settled.
    fn level(q: &str) -> (BrowserSource, Vec<Row>) {
        let (mut b, _) = source(Ok(&with_answers(q)), Duration::ZERO);
        b.begin_text(0, q);
        let rows = settle(&mut b, q, |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "AI Overview"))
        });
        (b, rows)
    }

    #[test]
    fn answer_blocks_lead_the_level_and_the_pane_shows_each_whole() {
        let (b, rows) = level("nfl games tomorrow");
        let t = texts(&rows);
        assert_eq!(t[0], "Sports Results · Matches");
        assert_eq!(t[1], "AI Overview");
        assert!(
            matches!(&rows[0], Row::Node { hint, tag, id, .. } if hint == "6 rows · Today 1:00 PM Bengals Browns" && tag == "table" && *id == BLOCK_ID)
        );
        let p = b.hit_preview_in(BLOCK_ID, 60).unwrap();
        let shown = pane::plain(&p, 20);
        println!("--- nfl games tomorrow: the match table, 60 columns ---\n{shown}");
        assert_eq!(
            shown,
            "Sports Results · Matches  table · 6 rows\n\
             Today  1:00 PM  Bengals     Browns\n\
             Today  1:00 PM  Lions       Falcons\n\
             Today  1:00 PM  Chargers    Buccaneers\n\
             Today  1:00 PM  Packers     Saints\n\
             Today  1:00 PM  Jaguars     Bears\n\
             Today  1:00 PM  Commanders  Titans\n"
        );

        let (b, rows) = level("weather in seattle");
        let t = texts(&rows);
        assert_eq!(&t[..3], ["Weather", "Forecast", "AI Overview"]);
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID, 60).unwrap(), 20);
        println!("--- weather in seattle: facts, 60 columns ---\n{shown}");
        assert!(
            shown.starts_with(
                "Weather  facts\nTemperature:    43°F (6°C)\nConditions:     Cloudy\n"
            )
        );
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID | 1, 60).unwrap(), 20);
        println!("--- weather in seattle: the forecast, 60 columns ---\n{shown}");
        assert!(
            shown.contains("Day        Conditions     High         Low\n"),
            "{shown}"
        );
        assert!(
            shown.contains("Monday     Light rain     49°F (9°C)   46°F (8°C)\n"),
            "{shown}"
        );

        let (b, _) = level("100 usd in eur");
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID, 60).unwrap(), 20);
        println!("--- 100 usd in eur: text, 60 columns ---\n{shown}");
        assert_eq!(
            shown,
            "Currency Converter  answer\n\
             100 United States Dollar equals\n\
             92.32 Euro\n\
             Dec 6, 5:41 AM UTC · From Morningstar\n"
        );

        let (b, rows) = level("premier league table");
        assert!(matches!(&rows[1], Row::Node { text, .. } if text == "Stat Leaders · Goals"));
        let wide = pane::plain(&b.hit_preview_in(BLOCK_ID, 100).unwrap(), 8);
        println!("--- premier league table: standings, 100 columns, 8 rows of pane ---\n{wide}");
        let lines: Vec<&str> = wide.lines().collect();
        assert_eq!(lines[0], "Standings  table · 20 rows");
        assert_eq!(
            lines[1],
            "Rank  Club          MP  W  D   L  GF  GA   GD  Pts  Last 5"
        );
        assert_eq!(
            lines[3],
            "   1  Arsenal       13  9  3   1  20  10   10   30  Win · Win · Draw · Draw · Draw",
            "numbers right-aligned, the rank without its zone's name"
        );
        assert_eq!(
            lines.last().unwrap(),
            &"… 15 more lines",
            "the pane's rows, then the count"
        );
        // Narrower: the widest column gives way first (Last 5), the clubs
        // stay whole, nothing wider than the pane.
        let narrow = pane::plain(&b.hit_preview_in(BLOCK_ID, 64).unwrap(), 8);
        println!("--- premier league table: standings, 64 columns ---\n{narrow}");
        assert!(
            narrow.lines().skip(1).all(|l| pane::width(l) <= 64),
            "{narrow}"
        );
        assert!(
            narrow.contains("  Arsenal  ") && narrow.contains("Win · Win ·…"),
            "{narrow}"
        );
        // Narrower than its columns can go: cut to their least, the pane
        // clips the rest; never a panic.
        let tight = pane::plain(&b.hit_preview_in(BLOCK_ID, 44).unwrap(), 8);
        println!("--- premier league table: standings, 44 columns ---\n{tight}");
        assert!(tight.contains("   1  Ars…  13"), "{tight}");

        let (b, rows) = level("eiffel tower");
        let t = texts(&rows);
        assert_eq!(
            &t[..4],
            ["Eiffel Tower", "Eiffel Tower", "Hours", "AI Overview"]
        );
        assert!(matches!(&rows[0], Row::Node { tag, .. } if tag == "answer"));
        assert!(matches!(&rows[1], Row::Node { tag, .. } if tag == "facts"));
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID, 60).unwrap(), 20);
        println!("--- eiffel tower: the description, 60 columns ---\n{shown}");
        assert!(
            shown.contains(
                "\nFrom Wikipedia\nhttps://www.google.com/goto?url=fixture-opaque-token-14\n"
            ),
            "{shown}"
        );
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID | 1, 60).unwrap(), 20);
        println!("--- eiffel tower: facts, 60 columns ---\n{shown}");
        assert!(
            shown.contains("Height:                984′, 1,083′ to tip\n"),
            "{shown}"
        );
        let narrow = pane::plain(&b.hit_preview_in(BLOCK_ID | 1, 30).unwrap(), 30);
        println!("--- eiffel tower: facts, 30 columns ---\n{narrow}");
        assert!(
            narrow.contains("Height:\n  984′, 1,083′ to tip\n"),
            "{narrow}"
        );
    }

    #[test]
    fn an_answer_block_opens_its_source_or_the_results_page_and_copies_as_text() {
        let (b, rows) = level("eiffel tower");
        // The description quotes Wikipedia: Enter opens that link.
        assert_eq!(
            b.op(&rows[0], Where::Tab),
            Some(Op::Page {
                url: "https://www.google.com/goto?url=fixture-opaque-token-14".into(),
                to: Where::Tab
            })
        );
        // A block without a page of its own: the results page, where
        // Google shows it.
        assert_eq!(
            b.op(&rows[2], Where::Pane),
            Some(Op::Search {
                url: "https://www.google.com/search?q=eiffel%20tower".into(),
                to: Where::Pane
            })
        );
        assert_eq!(
            b.activate(&rows[2]),
            Action::Browser(Op::Search {
                url: "https://www.google.com/search?q=eiffel%20tower".into(),
                to: Where::Tab
            })
        );
        let keys = b.keys(Some(&rows[2]));
        assert_eq!(
            keys.last().unwrap(),
            &format!("{}c copy it", crate::platform::MOD_LABEL)
        );
        assert_eq!(keys.len(), 4);
        // What Ctrl+c copies (the clipboard itself is not touched here).
        let hours = b.block(BLOCK_ID | 2).unwrap();
        assert!(
            hours
                .as_text()
                .starts_with("Hours\nSunday\t9 AM–12 AM\nMonday\t")
        );
        let facts = b.block(BLOCK_ID | 1).unwrap().as_text();
        assert!(facts.contains("\nHeight: 984′, 1,083′ to tip\n"), "{facts}");
    }

    #[test]
    fn answer_blocks_are_read_defensively() {
        // Before Ermine 3.11: no key.
        assert!(parse_answers(RESULTS).is_empty());
        assert!(parse_answers("nope").is_empty());
        assert!(parse_answers(r#"{"answers": "x"}"#).is_empty());
        let a = parse_answers(
            r#"{"answers": [
                {"kind": "table", "title": 7, "columns": ["A", 2], "rows": [["1", null, "3", "4"], [], "x", [{"y": 1}]]},
                {"kind": "table", "rows": []},
                {"kind": "facts", "facts": [["L", "V"], ["only"], [1, 2], "x", ["E", ""]]},
                {"kind": "list", "items": ["", "a", 3]},
                {"kind": "text", "text": "a\u0007b", "source": {"url": "javascript:1"}},
                {"kind": "chart"},
                5
            ]}"#,
        );
        assert_eq!(a.len(), 4, "{a:#?}");
        assert_eq!(a[0].title, "", "a title that is not text is none");
        assert_eq!(
            a[0].body,
            Body::Table {
                columns: vec!["A".into(), String::new()],
                rows: vec![vec!["1".into(), String::new(), "3".into(), "4".into()]],
            },
            "a cell that is not text is empty; an empty or odd row goes"
        );
        assert_eq!(a[1].body, Body::Facts(vec![("L".into(), "V".into())]));
        assert_eq!(a[2].body, Body::List(vec!["a".into()]));
        assert_eq!(a[3].body, Body::Text("ab".into()));
        assert_eq!(a[3].source, None, "not a web link");
        // The ragged table lays out without a panic at any width.
        let (b, _) = level("premier league table");
        for cols in [0, 1, 5, 12, 300] {
            let p = b.hit_preview_in(BLOCK_ID, cols).unwrap();
            assert!(!p.lines.is_empty());
        }
    }

    /// 3.44.1: "premier league table" through Ermine 3.11.1 (live, 6 December):
    /// the results came with a five-row copy of the standings marked `more`,
    /// the summary with all 20 rows. The short one never reads as whole.
    #[test]
    fn a_short_table_says_so_until_the_summary_brings_the_rest() {
        let all: serde_json::Value = serde_json::from_str(REAL_ANSWERS).unwrap();
        let mut r: serde_json::Value = serde_json::from_str(RESULTS).unwrap();
        r["answers"] = all["premier league table, with the results"].clone();
        let pending = r#"{"id":7,"status":"pending","summary":null,"answers":[]}"#;
        let (mut b, cli) = source(Ok(&r.to_string()), Duration::ZERO);
        *cli.summary.lock().unwrap() = Ok(pending.into());
        let q = "premier league table";
        b.begin_text(0, q);
        let rows = settle(&mut b, q, |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "Standings"))
                && !r
                    .iter()
                    .any(|r| matches!(r, Row::Node { hint, .. } if hint.contains("waiting")))
        });
        assert!(
            matches!(&rows[0], Row::Node { hint, .. } if hint.starts_with("5 rows + more · 1 Arsenal")),
            "{rows:?}"
        );
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID, 100).unwrap(), 30);
        println!("--- a short table, no summary came ---\n{shown}");
        assert!(shown.starts_with("Standings  table · 5 rows + more\n"));
        assert!(shown.ends_with(&format!("\n{MORE_NOTE}\n")), "{shown}");
        // 3.44.2: the same words while the summary is on its way (it may
        // never complete it), never a promise that more is coming.
        b.text.search.as_mut().unwrap().overview = Overview::Waiting;
        let waiting = pane::plain(&b.hit_preview_in(BLOCK_ID, 100).unwrap(), 30);
        assert_eq!(waiting, shown);
        // The summary's blocks take their place: 20 rows, no note.
        let stamp = b.stamp();
        let full = parse_answers(
            &serde_json::json!({"answers": all["premier league table, with the summary"]})
                .to_string(),
        );
        b.text_answers(q, full);
        assert!(b.stamp() > stamp);
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID, 100).unwrap(), 30);
        println!("--- the summary's table ---\n{shown}");
        assert!(shown.starts_with("Standings  table · 20 rows\n"), "{shown}");
        assert!(!shown.contains(MORE_NOTE), "{shown}");
    }

    /// 3.44.2: "nba games today" through Ermine 3.11.2 (live, 6 December):
    /// the day's first six games, marked `more` with the results and with
    /// the summary (the others are behind Google's See more, never read).
    #[test]
    fn a_match_list_google_cuts_says_so_after_the_summary_too() {
        let (b, rows) = level("nba games today");
        assert!(
            matches!(&rows[0], Row::Node { hint, .. } if hint.starts_with("6 rows + more · Today 3:30 PM Suns Rockets")),
            "{rows:?}"
        );
        assert!(!matches!(b.shown().unwrap().overview, Overview::Waiting));
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID, 60).unwrap(), 20);
        println!("--- nba games today ---\n{shown}");
        assert_eq!(
            shown,
            "Sports Results · Matches  table · 6 rows + more\n\
             Today  3:30 PM  Suns      Rockets\n\
             Today  5:00 PM  Bucks     Jazz\n\
             Today  6:00 PM  Wizards   Knicks\n\
             Today  6:00 PM  Magic     Cavaliers\n\
             Today  7:00 PM  Clippers  Timberwolves\n\
             Today  7:00 PM  Lakers    Thunder\n\
             \n\
             Google's page has more: Enter opens it\n"
        );
        // Enter: the results page, where See more is.
        assert_eq!(
            b.op(&rows[0], Where::Tab),
            Some(Op::Search {
                url: "https://www.google.com/search?q=nba%20games%20today".into(),
                to: Where::Tab
            })
        );
    }

    #[test]
    fn a_single_game_is_two_facts() {
        let (b, rows) = level("nfl games tomorrow, one game");
        assert_eq!(texts(&rows)[0], "NFL");
        let shown = pane::plain(&b.hit_preview_in(BLOCK_ID, 60).unwrap(), 10);
        println!("--- nfl games tomorrow, one game ---\n{shown}");
        assert_eq!(
            shown,
            "NFL  facts\nGame:  Cowboys (5 - 7) at Seahawks (6 - 5)\nWhen:  tomorrow, 8:15 PM\n"
        );
    }

    #[test]
    fn a_block_that_comes_with_the_overview_joins_the_level() {
        let (mut b, cli) = source(Ok(RESULTS), Duration::ZERO);
        let mut s: serde_json::Value = serde_json::from_str(SUMMARY).unwrap();
        s["answers"] =
            serde_json::from_str::<serde_json::Value>(REAL_ANSWERS).unwrap()["100 usd in eur"]
                .clone();
        *cli.summary.lock().unwrap() = Ok(s.to_string());
        b.begin_text(0, "100 usd in eur");
        let stamp = b.stamp();
        let rows = settle(&mut b, "100 usd in eur", |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "Currency Converter"))
        });
        assert_eq!(texts(&rows)[..2], ["Currency Converter", "AI Overview"]);
        assert!(b.stamp() > stamp, "the pane is built again");
    }

    #[test]
    fn a_wall_from_the_row_opens_the_page_and_one_typed_here_says_why() {
        let consent =
            r#"{"id":3,"status":"consent","results":[],"summary":null,"summary_pending":false}"#;
        let (mut b, _) = source(Ok(consent), Duration::ZERO);
        b.begin_text(0, "rust");
        let rows = settle(&mut b, "rust", |r| {
            r.first()
                .is_some_and(|r| matches!(r, Row::Node { hint, .. } if hint.starts_with("no text")))
        });
        assert_eq!(
            texts(&rows),
            [
                "(no text results: Google asked for cookie consent)",
                "Open the results page: rust"
            ]
        );
        assert_eq!(
            b.take_fallback(),
            Some(Op::Fallback {
                url: "https://www.google.com/search?q=rust".into(),
                why: "Google asked for cookie consent".into(),
                started: false
            })
        );
        assert_eq!(b.take_fallback(), None, "taken once");
        // Typed at the level: said, nothing opened.
        let rows = settle(&mut b, "rust 2", |r| {
            r.first()
                .is_some_and(|r| matches!(r, Row::Node { hint, .. } if hint.starts_with("no text")))
        });
        assert_eq!(
            texts(&rows)[0],
            "(no text results: Google asked for cookie consent)"
        );
        assert_eq!(b.take_fallback(), None);
    }

    #[test]
    fn an_older_ermine_is_said_in_a_few_words() {
        let (mut b, _) = source(
            Err("ermine-cli: unknown method search.results"),
            Duration::ZERO,
        );
        b.begin_text(0, "rust");
        settle(&mut b, "rust", |r| {
            r.first()
                .is_some_and(|r| matches!(r, Row::Node { hint, .. } if hint.starts_with("no text")))
        });
        assert_eq!(
            b.take_fallback(),
            Some(Op::Fallback {
                url: "https://www.google.com/search?q=rust".into(),
                why: NEEDS_NEWER.into(),
                started: false
            })
        );
    }

    #[test]
    fn typing_searches_after_the_pause_one_at_a_time_and_newer_text_stops_the_running_one() {
        let (mut b, cli) = source(Ok(RESULTS), Duration::from_millis(300));
        let wake: Waker = Arc::new(|| {});
        b.begin_text(0, "rust");
        b.visit(&[TOP_RESULTS], "rust", &wake);
        assert!(b.text.running.is_some(), "the row's search starts at once");
        let t = Instant::now();
        while cli.calls.lock().unwrap().is_empty() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(cli.calls.lock().unwrap().len(), 1);
        // Typing: nothing new until the pause, and the running one stops.
        for q in ["rust l", "rust li", "rust lif"] {
            b.visit(&[TOP_RESULTS], q, &wake);
        }
        assert_eq!(cli.calls.lock().unwrap().len(), 1);
        let rows = settle(&mut b, "rust lif", |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "Lifetimes explained"))
        });
        assert!(texts(&rows).contains(&"Lifetimes explained".to_string()));
        let calls = cli.calls.lock().unwrap().clone();
        let searched: Vec<String> = calls
            .iter()
            .filter(|c| c[1] == "search.results")
            .map(|c| {
                serde_json::from_str::<serde_json::Value>(&c[2]).unwrap()["url"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            searched,
            [
                "https://www.google.com/search?q=rust",
                "https://www.google.com/search?q=rust%20lif"
            ],
            "the first, stopped; then only the last text"
        );
    }

    #[test]
    fn hiding_stops_the_search_and_drops_what_it_showed() {
        let (mut b, _) = source(Ok(RESULTS), Duration::from_millis(500));
        let wake: Waker = Arc::new(|| {});
        b.begin_text(0, "rust");
        b.visit(&[TOP_RESULTS], "rust", &wake);
        let cancel = b.text.running.as_ref().unwrap().1.clone();
        b.on_hide();
        assert!(cancel.load(Ordering::Relaxed));
        assert!(b.text.search.is_none());
        assert_eq!(
            texts(&b.rows_at(&[TOP_RESULTS], 0, "")),
            ["(type what to search for)"]
        );
    }

    #[test]
    fn answers_are_read_defensively() {
        assert_eq!(
            parse_results("nope"),
            Err("Ermine's answer was unreadable".into())
        );
        assert_eq!(
            parse_results(r#"{"id":1,"status":"captcha","results":[]}"#),
            Err("Google asked for a CAPTCHA".into())
        );
        assert_eq!(
            parse_results(
                r#"{"id":1,"status":"ok","results":[{"title":"x","url":"file:///etc"}]}"#
            ),
            Err("no results".into())
        );
        let (id, hits, pending) = parse_results(RESULTS).unwrap();
        assert_eq!((id, hits.len(), pending), (Some(7), 2, true));
        assert_eq!(
            parse_summary(r#"{"id":7,"status":"none","summary":null}"#),
            None
        );
        assert_eq!(
            parse_summary(r#"{"id":7,"status":"pending","summary":null}"#),
            None
        );
        assert_eq!(
            parse_summary(r#"{"id":7,"status":"ok","summary":{"text":"  "}}"#),
            None
        );
        assert_eq!(parse_summary(SUMMARY).unwrap().sources.len(), 4);
    }

    #[test]
    fn a_note_or_a_folder_row_is_never_a_text_row() {
        for id in [INFO_ID, INFO_ID - 1] {
            assert!(!is_answer_row(id));
            assert!(!is_kind(id, RESULT_ID) && !is_kind(id, SOURCE_ID));
        }
        assert!(is_kind(RESULT_ID | 9, RESULT_ID));
        assert!(is_kind(BLOCK_ID | 2, BLOCK_ID) && !is_kind(INFO_ID, BLOCK_ID));
        assert!(is_answer_row(ANSWER_ID) && !is_answer_row(BLOCK_ID | 2));
    }

    #[test]
    fn wrapping_breaks_at_spaces_and_cuts_a_long_word() {
        use super::pane::wrap;
        assert_eq!(
            wrap("a bb ccc dddd eeeee ffffff", 10),
            ["a bb ccc", "dddd eeeee", "ffffff"]
        );
        assert_eq!(wrap("short", 3), ["short"], "never under 8 a line");
        assert_eq!(wrap("one\n\ntwo", 10), ["one", "two"]);
        assert_eq!(
            wrap(&"x".repeat(25), 10),
            ["xxxxxxxxxx", "xxxxxxxxxx", "xxxxx"]
        );
        assert!(is_google("https://www.google.com/search?q={}"));
        assert!(is_google("https://www.google.co.uk/search?q={}"));
        assert!(!is_google("https://duckduckgo.com/?q={}"));
        assert!(!is_google("https://notgoogle.com/?q={}"));
        assert_eq!(question("?  why "), Some("why"));
        assert_eq!(question("?"), None);
        assert_eq!(words("?why"), "why");
    }

    // ── Ermine not running (the user's first try opened the page) ──

    /// The Browser with Ermine not running (the probe and every call say
    /// so). `comes_up`: starting it brings it up (`then`: after that
    /// long). `newer`: it is 3.9 (`search-results`, the text calls).
    fn cold(
        comes_up: Option<Duration>,
        newer: bool,
    ) -> (BrowserSource, Arc<FakeCli>, Arc<FakeStart>) {
        let (mut b, cli, start) = fake(true);
        if newer {
            *cli.search.lock().unwrap() = Some((RESULTS.to_string(), SUMMARY.to_string()));
        }
        if let Some(after) = comes_up {
            let c = cli.clone();
            *start.then.lock().unwrap() = Some(Box::new(move || {
                let c = c.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(after);
                    c.down.store(false, Ordering::Relaxed);
                });
            }));
        }
        b.set_text_results(true, 640);
        b.on_open();
        (b, cli, start)
    }

    fn calls(cli: &FakeCli) -> Vec<String> {
        cli.calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c[..2.min(c.len())].join(" "))
            .collect()
    }

    fn starts(start: &FakeStart) -> Vec<(PathBuf, Vec<String>)> {
        start.started.lock().unwrap().clone()
    }

    #[test]
    fn ermine_down_enter_starts_it_hidden_once_and_shows_text_without_taking_the_focus() {
        let (mut b, cli, start) = cold(Some(Duration::from_millis(50)), true);
        cli.hidden_start.store(true, Ordering::Relaxed);
        b.begin_text(0, "rust lifetimes");
        assert_eq!(
            texts(&b.rows_at(&[TOP_RESULTS], 0, "rust lifetimes")),
            ["(searching Google…)"],
            "the search's own line while Ermine comes up, no page row"
        );
        let rows = settle(&mut b, "rust lifetimes", |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "AI Overview"))
        });
        let t = texts(&rows);
        assert!(t.contains(&"Lifetimes explained".to_string()), "{t:?}");
        assert_eq!(
            starts(&start),
            [(found().app.unwrap(), vec![HIDDEN_FLAG.to_string()])],
            "started once, hidden: no page, no window"
        );
        assert_eq!(
            calls(&cli),
            [
                "--json version",
                "call search.results",
                "call search.summary"
            ],
            "asked once it listens; then the search; nothing opened or raised"
        );
        assert_eq!(b.running, Some(true));
        assert_eq!(b.take_fallback(), None);
        assert!(!b.take_raise(), "a hidden Ermine took no focus");
        // Enter on a result opens it as with Ermine running (`open URL`, which
        // shows the hidden Ermine with its session), never a second start.
        let i = t.iter().position(|l| l == "Lifetimes explained").unwrap();
        let op = b.op(&rows[i], Where::Tab).unwrap();
        assert_eq!(b.driver().run(&op), Ok("opened".into()));
        let c = cli.calls.lock().unwrap().clone();
        assert_eq!(
            c[3..],
            [
                vec![
                    "open".to_string(),
                    "https://www.example.org/lifetimes".to_string()
                ],
                vec!["call".to_string(), "window.raise".to_string()]
            ]
        );
        assert_eq!(starts(&start).len(), 1);
    }

    #[test]
    fn an_ermine_without_the_hidden_start_comes_up_as_before_and_the_panel_takes_the_focus_back() {
        let (mut b, cli, start) = cold(Some(Duration::from_millis(50)), true);
        assert_eq!(b.running, Some(false));
        let r = b.engine_row(0, "rust lifetimes").unwrap();
        assert!(
            matches!(&r, Row::Node { hint, .. } if hint == TEXT_KEYS),
            "Enter shows text with Ermine down too"
        );
        assert_eq!(
            b.op(&r, Where::Tab),
            Some(Op::Results {
                engine: 0,
                typed: "rust lifetimes".into()
            })
        );
        // Shift+Enter and Ctrl+Enter: as before.
        assert!(matches!(
            b.op(&r, Where::Pane),
            Some(Op::Search {
                to: Where::Pane,
                ..
            })
        ));
        assert_eq!(
            b.op(&r, Where::Private),
            Some(Op::Say(super::super::PRIVATE_DOWN.into()))
        );
        b.begin_text(0, "rust lifetimes");
        assert_eq!(
            texts(&b.rows_at(&[TOP_RESULTS], 0, "rust lifetimes")),
            ["(searching Google…)"],
            "the loading line, no page row (it would start another Ermine)"
        );
        let rows = settle(&mut b, "rust lifetimes", |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "Lifetimes explained"))
        });
        assert!(
            texts(&rows).contains(&"Lifetimes explained".to_string()),
            "{:?}",
            texts(&rows)
        );
        // Asked hidden; this Ermine (3.9) takes `--hidden` for no URL and
        // starts with its window, as before.
        assert_eq!(
            starts(&start),
            [(found().app.unwrap(), vec![HIDDEN_FLAG.to_string()])],
            "started once: no page"
        );
        assert_eq!(
            calls(&cli),
            [
                "--json version",
                "call search.results",
                "call search.summary"
            ],
            "asked once it listens; then the search; nothing opened"
        );
        assert_eq!(b.running, Some(true));
        assert_eq!(b.take_fallback(), None);
        assert!(
            b.take_raise(),
            "its window took the focus: the panel takes it back"
        );
        assert!(!b.take_raise(), "once");
    }

    #[test]
    fn the_hidden_answer_is_read_defensively() {
        assert!(parse_hidden(r#"{"ermine":"3.10.0","hidden":true}"#));
        assert!(!parse_hidden(r#"{"ermine":"3.10.0","hidden":false}"#));
        assert!(!parse_hidden(r#"{"ermine":"3.9.1"}"#), "an older Ermine");
        assert!(!parse_hidden(r#"{"hidden":"yes"}"#));
        assert!(!parse_hidden("not json"));
    }

    #[test]
    fn ermine_that_never_answers_opens_the_page_once_and_never_a_second_ermine() {
        let (mut b, cli, start) = cold(None, true);
        b.begin_text(0, "rust");
        let rows = settle(&mut b, "rust", |r| {
            r.first()
                .is_some_and(|r| matches!(r, Row::Node { hint, .. } if hint.starts_with("no text")))
        });
        assert_eq!(
            texts(&rows),
            [
                format!("(no text results: {NO_START})"),
                "Open the results page: rust".to_string()
            ]
        );
        let op = b.take_fallback();
        let url = "https://www.google.com/search?q=rust";
        assert_eq!(
            op,
            Some(Op::Fallback {
                url: url.into(),
                why: NO_START.into(),
                started: true
            })
        );
        assert_eq!(b.take_fallback(), None, "once");
        assert_eq!(starts(&start).len(), 1);
        assert!(
            calls(&cli).is_empty(),
            "a connect while it does not listen, no process: {:?}",
            calls(&cli)
        );
        // The page goes through ermine-cli only: still down, nothing is
        // started again, and why is said (the log).
        let err = b.driver().run(&op.unwrap()).unwrap_err();
        assert!(err.starts_with(NO_START), "{err}");
        assert_eq!(starts(&start).len(), 1, "never a second Ermine");
        assert_eq!(calls(&cli), [format!("open {url}")]);
    }

    #[test]
    fn an_older_ermine_after_the_start_opens_the_page_with_why() {
        let (mut b, cli, start) = cold(Some(Duration::ZERO), false);
        b.begin_text(0, "rust");
        let rows = settle(&mut b, "rust", |r| {
            r.first()
                .is_some_and(|r| matches!(r, Row::Node { hint, .. } if hint.starts_with("no text")))
        });
        assert_eq!(texts(&rows)[0], format!("(no text results: {NEEDS_NEWER})"));
        let op = b.take_fallback().expect("the page");
        assert_eq!(
            op,
            Op::Fallback {
                url: "https://www.google.com/search?q=rust".into(),
                why: NEEDS_NEWER.into(),
                started: true
            }
        );
        assert_eq!(
            calls(&cli),
            ["--json version"],
            "no search.results asked of an Ermine without it"
        );
        // Up now: the page opens in it, its statusbar says why.
        assert_eq!(b.driver().run(&op), Ok("opened".into()));
        let c = cli.calls.lock().unwrap().clone();
        assert_eq!(c[1], ["open", "https://www.google.com/search?q=rust"]);
        assert!(
            c.iter()
                .any(|c| c[0] == "message" && c[1].contains(NEEDS_NEWER))
        );
        assert_eq!(starts(&start).len(), 1);
    }

    #[test]
    fn hiding_or_leaving_while_waiting_stops_it_quietly() {
        for hide in [true, false] {
            let (mut b, cli, start) = cold(None, true);
            let wake: Waker = Arc::new(|| {});
            b.begin_text(0, "rust");
            b.visit(&[TOP_RESULTS], "rust", &wake);
            assert!(matches!(b.text.start, Start::Waiting(..)));
            if hide {
                b.on_hide();
            } else {
                b.text_leave();
            }
            // Ermine comes up afterwards: the wait has stopped.
            cli.down.store(false, Ordering::Relaxed);
            std::thread::sleep(START_WAIT + Duration::from_millis(200));
            assert_eq!(b.take_fallback(), None, "no page");
            assert!(!b.take_raise());
            assert!(
                calls(&cli).is_empty(),
                "no version, no search: {:?}",
                calls(&cli)
            );
            assert_eq!(starts(&start).len(), 1, "Ermine may stay running");
            assert_eq!(b.running, Some(false), "nothing heard");
        }
    }

    #[test]
    fn enter_again_soon_after_waits_for_the_ermine_started_never_a_second() {
        let (mut b, cli, start) = cold(None, true);
        let wake: Waker = Arc::new(|| {});
        b.begin_text(0, "rust");
        b.visit(&[TOP_RESULTS], "rust", &wake);
        b.text_leave();
        // It came up meanwhile; the panel did not hear yet.
        cli.down.store(false, Ordering::Relaxed);
        b.begin_text(0, "rust lifetimes");
        let rows = settle(&mut b, "rust lifetimes", |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "Lifetimes explained"))
        });
        assert!(texts(&rows).contains(&"Lifetimes explained".to_string()));
        assert_eq!(starts(&start).len(), 1, "waited for, not started again");
    }

    #[test]
    fn ermine_running_starts_nothing_and_asks_no_version() {
        let (mut b, cli, start) = fake(false);
        *cli.search.lock().unwrap() = Some((RESULTS.to_string(), SUMMARY.to_string()));
        b.set_text_results(true, 640);
        b.on_open();
        b.begin_text(0, "rust lifetimes");
        let rows = settle(&mut b, "rust lifetimes", |r| {
            r.iter()
                .any(|r| matches!(r, Row::Node { text, .. } if text == "Lifetimes explained"))
        });
        assert!(texts(&rows).contains(&"Lifetimes explained".to_string()));
        assert!(starts(&start).is_empty());
        assert_eq!(calls(&cli), ["call search.results", "call search.summary"]);
        assert!(!b.take_raise(), "nothing took the focus");
    }
}
