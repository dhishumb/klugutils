//! RAG mode of the workspace search modal: the code graph's
//! neighbourhood of the query (`Index::neighbourhood` - the decision
//! notes, the definitions, the repo hubs and the chunks the chat's RAG,
//! `!agent` and `kludge kg neighbourhood` retrieve through), packed to a
//! token budget on the UI side. The in-app view of what the chat sends.
//!
//! **Filtering.** When the modal's root is an indexed root, the
//! neighbourhood is built for that repo only (`NeighbourhoodOpts::repo`);
//! otherwise (a subfolder, a symlink spelling, a folder over several
//! repos) over every repo, [`FETCH_FACTOR`] times wider. Either way the root,
//! the include filters (`F7` / tokens) and the exclusions then go
//! through `Neighbourhood::retain_hits`, which drops the failing hits and
//! what only they brought (their symbols, `uses` edges, note links and
//! hubs) - `Neighbourhood::with_hits` re-derives nothing, so it is not
//! the one to filter with. The notes near the query are not narrowed by
//! path: the question found them, not the code.
//!
//! `Index::neighbourhood` embeds by `block_on`ing the runtime, so it
//! must run on a plain std thread - never the UI thread, and never a
//! tokio worker (a nested `block_on` panics there). Packing is
//! microseconds and runs on the UI side, whenever the budget or the
//! shown query changes.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

use kludge_agents::index::{Hit, Index, canonical_root, is_under};
use kludge_agents::walk::Excludes;
use kludge_kg::{Neighbourhood, NeighbourhoodOpts, Packed, Section, SectionKind};
use kludge_tab_api::HereKey;

use super::filter::{FilterSpec, PathFilter, rel_string};
use super::{AskContext, OpenTarget};

/// Hits the neighbourhood starts from once filtered.
pub const TOP_K: usize = 10;
/// How much wider the neighbourhood is built when the filter may drop
/// hits (another repo's, a subfolder's siblings, the include / exclude
/// filters).
pub const FETCH_FACTOR: usize = 4;
/// Debounce between the last keystroke and the embedding call.
pub const DEBOUNCE: Duration = Duration::from_millis(400);
/// Shortest query worth an embedding call.
pub const MIN_CHARS: usize = 3;
/// What `=` / `-` move the budget by.
pub const BUDGET_STEP: usize = 500;
/// The lowest budget `-` goes to.
pub const BUDGET_FLOOR: usize = 500;
/// Body lines a section shows under its header row (the preview pane
/// has the whole of it).
pub const BODY_LINES: usize = 6;

/// What a RAG query came back with.
#[derive(Clone, Debug)]
pub enum RagOutcome {
    /// The neighbourhood under the root, filtered (possibly empty).
    Found(Box<Neighbourhood>),
    /// Nothing indexed covers this root. Carries the message; `i` indexes.
    NoIndex(String),
    /// The embedding / vector call failed, or no embedder can run.
    Error(String),
}

/// `true` once `delay` has passed since `last_edit`.
pub fn due(now: Instant, last_edit: Instant, delay: Duration) -> bool {
    now.saturating_duration_since(last_edit) >= delay
}

/// Whether the debounced RAG query should fire now: long enough, quiet
/// long enough, and not already fired (or cached) for this key.
pub fn should_fire(
    query: &str,
    last_edit: Option<Instant>,
    now: Instant,
    fired_for: Option<&str>,
    key: &str,
) -> bool {
    let Some(last) = last_edit else { return false };
    query.trim().chars().count() >= MIN_CHARS && due(now, last, DEBOUNCE) && fired_for != Some(key)
}

/// `n` with only the hits whose file is under `root` (canonical) and
/// passes `accept`, in the neighbourhood's order, at most `limit` - and
/// without what only the dropped ones brought (`retain_hits`). Compared
/// by path components, so a symlinked, `/private`-prefixed or
/// trailing-slash root matches the canonical `repo_root` the index
/// stored, and a subfolder of an indexed repo keeps that subfolder's
/// hits.
pub fn filter_to_root(
    n: Neighbourhood,
    root: &Path,
    limit: usize,
    accept: &dyn Fn(&Hit) -> bool,
) -> Neighbourhood {
    n.retain_hits(&|h| is_under(&h.abs_path(), root) && accept(h), limit)
}

/// The degraded message for "nothing indexed here".
pub fn no_index_message(root: &Path) -> String {
    format!("no index for {} (press i to index it)", root.display())
}

/// What a query is filtered by: the effective include filters and the
/// `[search] exclude` patterns (the root's `.kludge/search-ignore` is
/// read on the worker).
#[derive(Clone, Debug, Default)]
pub struct RagFilters {
    pub spec: FilterSpec,
    pub exclude: Vec<String>,
}

/// The hit filter for `root` (canonical): include filters on the
/// root-relative path, and the exclusions. Reads one file.
pub fn hit_filter(root: &Path, f: &RagFilters) -> Box<dyn Fn(&Hit) -> bool + Send> {
    let pf = PathFilter::new(&f.spec);
    let ex = Excludes::load(root, &f.exclude);
    let root = root.to_path_buf();
    Box::new(move |h: &Hit| {
        let abs = h.abs_path();
        let Ok(rel) = abs.strip_prefix(&root) else {
            return false;
        };
        pf.matches(&rel_string(rel)) && !ex.is_excluded(&abs, false)
    })
}

/// Run one RAG query for `query` on a std thread. `key` comes back with
/// the outcome (the cache key: query + form filter).
pub fn spawn_query(
    index: Arc<Index>,
    root: PathBuf,
    query: String,
    key: String,
    filters: RagFilters,
    generation: u64,
) -> Receiver<(u64, String, RagOutcome)> {
    let (tx, rx) = mpsc::channel();
    super::spawn_named("kludge-search-rag", move || {
        let outcome = run_query(&index, &root, &query, &filters, TOP_K);
        let _ = tx.send((generation, key, outcome));
    });
    rx
}

/// Why no RAG query can run right now, as the line to show:
/// `embeddings unavailable: <reason>` (missing model files name
/// `kludge fetch-models`). `None` when the embedder can run.
pub fn unavailable(index: &Index) -> Option<String> {
    index
        .embedder()
        .unavailable_reason()
        .map(|r| embedding_error(&r))
}

/// The neighbourhood of `query` under `root`, filtered, `top_k` hits:
/// shared by RAG and Ask retrieval. `query` is the text with filter
/// tokens already parsed out. Blocking - worker threads only.
pub fn run_query(
    index: &Index,
    root: &Path,
    query: &str,
    filters: &RagFilters,
    top_k: usize,
) -> RagOutcome {
    if let Some(msg) = unavailable(index) {
        return RagOutcome::Error(msg);
    }
    let canon = canonical_root(root);
    if index.covering_root(&canon).is_none() {
        return RagOutcome::NoIndex(no_index_message(root));
    }
    let exact = index.indexed_roots().contains(&canon);
    let narrow = exact && filters.spec.is_empty() && filters.exclude.is_empty();
    let opts = NeighbourhoodOpts {
        top_k: if narrow { top_k } else { top_k * FETCH_FACTOR },
        repo: exact.then(|| canon.display().to_string()),
        ..Default::default()
    };
    let accept = hit_filter(&canon, filters);
    // What RAG shows and Ask sends: secret files out, every text masked.
    match index.neighbourhood(query, &opts).map(|n| n.for_a_model()) {
        Ok(n) => RagOutcome::Found(Box::new(filter_to_root(n, &canon, top_k, &*accept))),
        Err(e) => RagOutcome::Error(embedding_error(&e)),
    }
}

/// One line for an embedding failure - the raw error can be a
/// multi-line reqwest dump.
pub fn embedding_error(e: &str) -> String {
    let first = e.lines().next().unwrap_or(e);
    format!("embeddings unavailable: {first}")
}

// ---- rows, footer, targets -------------------------------------------

/// A section's tag in its header row: `decision`, `note`, `def`, `hub`,
/// `chunk`.
pub fn tag(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Decision => "decision",
        SectionKind::Note => "note",
        SectionKind::Signature => "def",
        SectionKind::HubLayout => "hub",
        SectionKind::Chunk => "chunk",
    }
}

/// The packed header without its `--- ` / ` ---` frame, the double
/// space collapsed: `note: Decision: X (decision, linked)`,
/// `definitions`, `repo: api`, `api/app.py:4-9 method Client.get`. What
/// Ask numbers its sources with.
pub fn title(s: &Section) -> String {
    let h = s.header.trim();
    let h = h.strip_prefix("--- ").unwrap_or(h);
    let h = h.strip_suffix(" ---").unwrap_or(h);
    h.replace("  ", " ")
}

/// What a header row says after its tag: a note's title (` (linked)`
/// when a symbol of the neighbourhood links it), a hub's repo name,
/// `definitions`, a chunk's `repo/path:start-end kind qualname`.
pub fn row_title(s: &Section) -> String {
    let t = title(s);
    match s.kind {
        SectionKind::Decision | SectionKind::Note => {
            let t = t.strip_prefix("note: ").unwrap_or(&t);
            for (suffix, keep) in [
                (" (decision, linked)", " (linked)"),
                (" (decision)", ""),
                (" (linked)", " (linked)"),
            ] {
                if let Some(base) = t.strip_suffix(suffix) {
                    return format!("{base}{keep}");
                }
            }
            t.to_string()
        }
        SectionKind::HubLayout => t.strip_prefix("repo: ").unwrap_or(&t).to_string(),
        _ => t,
    }
}

/// One row of the RAG list: a section's header (`[tag] title`) or one of
/// its body lines (indented two spaces).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RagRow {
    /// Index into `Packed::sections`.
    pub section: usize,
    pub header: bool,
    pub text: String,
}

/// The rows for `p`, in pack order: per section its header row, then
/// at most `body_lines` body lines and `  ... (N more lines)` when cut.
pub fn rows(p: &Packed, body_lines: usize) -> Vec<RagRow> {
    let mut out = Vec::new();
    for (i, s) in p.sections.iter().enumerate() {
        out.push(RagRow {
            section: i,
            header: true,
            text: format!("[{}] {}", tag(s.kind), row_title(s)),
        });
        let lines: Vec<&str> = s.body.trim_end().lines().collect();
        for l in lines.iter().take(body_lines) {
            out.push(RagRow {
                section: i,
                header: false,
                text: format!("  {l}"),
            });
        }
        if lines.len() > body_lines {
            out.push(RagRow {
                section: i,
                header: false,
                text: format!("  ... ({} more lines)", lines.len() - body_lines),
            });
        }
    }
    out
}

/// The footer's stats: `Packed::summary()` then `| ~T of B tokens, L
/// left out` (`no cap` for a zero budget).
pub fn footer(p: &Packed, budget: usize) -> String {
    let of = if budget == 0 {
        " (no cap)".to_string()
    } else {
        format!(" of {budget}")
    };
    format!(
        "{} | ~{} tokens{of}, {} left out",
        p.summary(),
        p.tokens,
        p.left_out
    )
}

/// `=`: the budget one step up (`0`, no cap, stays).
pub fn raise_budget(budget: usize) -> usize {
    if budget == 0 { 0 } else { budget + BUDGET_STEP }
}

/// `-`: one step down, not under [`BUDGET_FLOOR`]; from `0` (no cap),
/// the step below what the whole pack takes (`full_tokens`).
pub fn lower_budget(budget: usize, full_tokens: usize) -> usize {
    let from = if budget == 0 {
        full_tokens.div_ceil(BUDGET_STEP) * BUDGET_STEP
    } else {
        budget
    };
    from.saturating_sub(BUDGET_STEP).max(BUDGET_FLOOR)
}

/// Where `Enter` / the preview goes for a section, without touching the
/// disk: a chunk's hit, the first definition, a hub's manifest / first
/// entry point. `None` for a note (and a hub with neither).
pub fn target(s: &Section) -> Option<OpenTarget> {
    let a = s.anchor.as_ref()?;
    if a.path.is_empty() {
        return None;
    }
    Some(OpenTarget {
        path: Path::new(&a.repo_root).join(&a.path),
        line: Some(u32::try_from(a.line.max(1)).unwrap_or(1)),
        col: None,
    })
}

/// Manifests a hub's `Enter` opens first, in this order.
const MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "pyproject.toml",
    "package.json",
    "go.mod",
    "requirements.txt",
];

/// A hub's manifest in its root (a few `stat`s, on a key press only).
pub fn hub_manifest(s: &Section) -> Option<OpenTarget> {
    let root = Path::new(&s.anchor.as_ref()?.repo_root);
    MANIFESTS
        .iter()
        .map(|m| root.join(m))
        .find(|p| p.is_file())
        .map(|path| OpenTarget {
            path,
            line: Some(1),
            col: None,
        })
}

/// `w` on a chunk or the definitions: `!why <repo>:<path>#<qualname>`
/// (`<repo>:<path>` for a chunk without a symbol) - the string the
/// editor's `<leader> t w` posts, through the same `link_text`.
pub fn why_command(s: &Section) -> Option<String> {
    if !matches!(s.kind, SectionKind::Chunk | SectionKind::Signature) {
        return None;
    }
    let a = s.anchor.as_ref()?;
    let repo = Path::new(&a.repo_root)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(format!(
        "!why {}",
        kludge_tab_api::code_links::link_text(&repo, &a.path, &a.symbol)
    ))
}

/// `d`: `!design <query>` for a non-empty query (filter tokens out).
pub fn design_command(query: &str) -> Option<String> {
    let q = query.trim();
    (!q.is_empty()).then(|| format!("!design {q}"))
}

/// `F2`: the packed sections as context for the next chat turn, labelled
/// `RAG (<summary>)`. `None` when nothing is packed.
pub fn chat_context(p: &Packed) -> Option<AskContext> {
    if p.sections.is_empty() {
        return None;
    }
    Some(AskContext {
        label: format!("RAG ({})", p.summary()),
        body: p.text(),
    })
}

/// The RAG mode's keys: the footer's hints and the `?` modal's
/// "Workspace search - RAG" section come from this one table.
pub const RAG_HERE: &[HereKey] = &[
    (
        "Down / Up",
        "rows",
        "Move from the query into the rows (until then every printable key is query text); j / k move by section there",
    ),
    (
        "Enter",
        "open",
        "Open the selected chunk / the first definition at its line, or a hub's manifest (else its first entry point), in the Editor; a note says it opens in the Notes tab",
    ),
    (
        "w",
        "why",
        "Rows, on a chunk or the definitions: close and run !why <repo>:<path>#<symbol> in the chat (what the editor's <leader> t w runs)",
    ),
    (
        "d",
        "design",
        "Rows: close and run !design <query> in the chat",
    ),
    (
        "F2",
        "to chat",
        "Close and queue the packed sections as context for your next chat turn",
    ),
    (
        "= / -",
        "budget",
        "Rows: raise / lower the token budget by 500 (floor 500; for this open only) and re-pack",
    ),
    (
        "i",
        "index root",
        "When it says 'no index for <root>': index the root, then re-run",
    ),
    ("F6", "root", "Search another folder"),
    (
        "F7",
        "filters",
        "Filter form: types, include globs, exclude globs, path prefix (narrows the chunks)",
    ),
    (
        "Tab",
        "mode",
        "Cycle Files | Text | Vector | RAG | Ask, keeping the query",
    ),
    ("F1", "help", "This help, on the current mode's keys"),
    (
        "Esc",
        "back / close",
        "From the rows back to the query; from the query close the modal",
    ),
];

/// The footer's key hints: in the query, how to reach the rows; in the
/// rows, what acts on them. Built from [`RAG_HERE`].
pub fn footer_keys(in_rows: bool) -> String {
    let pick: &[&str] = if in_rows {
        &["= / -", "w", "F1", "d", "F2", "Enter", "Esc"]
    } else {
        &["Down / Up", "F2", "F1", "Tab", "Enter", "Esc"]
    };
    let mut out: Vec<String> = Vec::new();
    for k in pick {
        if let Some((key, short, _)) = RAG_HERE.iter().find(|(key, _, _)| key == k) {
            out.push(format!("{key} {short}"));
        }
    }
    format!("{} ", out.join(" | "))
}

/// A neighbourhood under `root` for the modal's tests and the glyph
/// guard: a linked decision note and two chunks (`Client.get` at line 40
/// of `src/client.py`, a symbol-less window of `src/util.py`).
#[cfg(test)]
pub(crate) fn sample_neighbourhood(root: &Path) -> Neighbourhood {
    let root = root.display().to_string();
    let chunk = |path: &str, start: u32, sym: Option<&str>, lines: usize| Hit {
        repo_root: root.clone(),
        path: path.into(),
        start_line: start,
        end_line: start + lines as u32 - 1,
        score: 0.8,
        fused: 0.03,
        snippet: (0..lines)
            .map(|i| format!("    step_{i}(url)"))
            .collect::<Vec<_>>()
            .join("\n"),
        symbol: sym.map(str::to_string),
        kind: sym.map(|_| "method".to_string()),
        symbol_lines: None,
    };
    Neighbourhood {
        query: "retry the client get".into(),
        hits: vec![
            chunk("src/client.py", 40, Some("Client.get"), 12),
            chunk("src/util.py", 1, None, 3),
        ],
        notes: vec![kludge_kg::NoteHit {
            id: "n1".into(),
            title: "Decision: retries are capped at 3".into(),
            snippet: "Retry a failed GET three times, never a POST.".into(),
            score: 0.9,
            decision: true,
        }],
        linked: vec![kludge_kg::NoteRef {
            id: "n1".into(),
            title: "Decision: retries are capped at 3".into(),
            line: 4,
            repo: Path::new(&root)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: "src/client.py".into(),
            symbol: "Client.get".into(),
        }],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kludge_kg::Anchor;

    fn hit(root: &str, path: &str, fused: f32) -> Hit {
        Hit {
            repo_root: root.into(),
            path: path.into(),
            start_line: 1,
            end_line: 2,
            score: fused,
            fused,
            snippet: String::new(),
            ..Default::default()
        }
    }

    fn hood(hits: Vec<Hit>) -> Neighbourhood {
        Neighbourhood {
            query: "q".into(),
            hits,
            ..Default::default()
        }
    }

    /// Plan test 5.
    #[test]
    fn debounce_waits_for_three_chars_and_the_delay_and_fires_once() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_millis(401);
        assert!(due(later, t0, DEBOUNCE));
        assert!(!due(t0 + Duration::from_millis(399), t0, DEBOUNCE));
        // Under three chars never fires.
        assert!(!should_fire("ab", Some(t0), later, None, "ab"));
        // Inside the window doesn't fire.
        assert!(!should_fire(
            "abc",
            Some(t0),
            t0 + Duration::from_millis(100),
            None,
            "abc"
        ));
        // After it, it does - once.
        assert!(should_fire("abc", Some(t0), later, None, "abc"));
        assert!(!should_fire("abc", Some(t0), later, Some("abc"), "abc"));
        // The same text under a new filter is a new key: it fires.
        assert!(should_fire(
            "abc",
            Some(t0),
            later,
            Some("abc"),
            "abc\nt:py"
        ));
        // Nothing typed yet: nothing to fire.
        assert!(!should_fire("abc", None, later, None, "abc"));
    }

    /// Plan test 6, over the neighbourhood: other roots go, the list is
    /// capped, the order it came in is kept.
    #[test]
    fn other_roots_are_dropped_and_the_list_is_capped() {
        let mut hits = Vec::new();
        for i in 0..50 {
            hits.push(hit("/r/mine", &format!("a{i}.rs"), (50 - i) as f32 / 100.0));
            hits.push(hit("/r/other", &format!("b{i}.rs"), 0.99));
        }
        let all = |_: &Hit| true;
        let kept = filter_to_root(hood(hits.clone()), Path::new("/r/mine"), TOP_K, &all).hits;
        assert_eq!(kept.len(), TOP_K);
        assert!(kept.iter().all(|h| h.repo_root == "/r/mine"));
        assert_eq!(kept[0].path, "a0.rs", "the neighbourhood's order");
        // A trailing slash on either side doesn't matter.
        let kept = filter_to_root(
            hood(vec![hit("/r/mine/", "x", 0.5)]),
            Path::new("/r/mine"),
            TOP_K,
            &all,
        );
        assert_eq!(kept.hits.len(), 1);
        // A subfolder root keeps only its own hits, and `/r/mine` is not
        // a prefix of `/r/mine2`.
        let mixed = vec![
            hit("/r/mine", "src/a.rs", 0.5),
            hit("/r/mine", "docs/b.md", 0.6),
        ];
        let kept = filter_to_root(hood(mixed), Path::new("/r/mine/src"), TOP_K, &all).hits;
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "src/a.rs");
        let kept = filter_to_root(
            hood(vec![hit("/r/mine2", "x", 0.5)]),
            Path::new("/r/mine"),
            TOP_K,
            &all,
        );
        assert!(kept.hits.is_empty());
        // `accept` drops what the filters reject.
        let kept = filter_to_root(hood(hits), Path::new("/r/mine"), TOP_K, &|h: &Hit| {
            h.path.ends_with("7.rs")
        })
        .hits;
        assert!(kept.iter().all(|h| h.path.ends_with("7.rs")) && !kept.is_empty());
    }

    /// The neighbourhood's rank (fused + the edge bonus) survives the
    /// root filter: a full-text-only hit (cosine 0) placed first stays
    /// first.
    #[test]
    fn the_root_filter_keeps_the_neighbourhood_order() {
        let mut text_only = hit("/r/mine", "named.rs", 0.0);
        text_only.fused = 1.02;
        let vector = hit("/r/mine", "near.rs", 0.9);
        let kept = filter_to_root(
            hood(vec![text_only, vector]),
            Path::new("/r/mine"),
            TOP_K,
            &|_| true,
        )
        .hits;
        assert_eq!(kept[0].path, "named.rs");
        assert_eq!(kept[1].path, "near.rs");
    }

    fn sec(kind: SectionKind, header: &str, body: &str, anchor: Option<Anchor>) -> Section {
        Section {
            kind,
            header: header.into(),
            body: body.into(),
            tokens: 10,
            anchor,
        }
    }

    fn anchor(root: &str, path: &str, line: usize, symbol: &str) -> Option<Anchor> {
        Some(Anchor {
            repo_root: root.into(),
            path: path.into(),
            line,
            symbol: symbol.into(),
        })
    }

    /// A packed neighbourhood: a linked decision, a plain note, the
    /// definitions, a hub and two chunks (one with a symbol).
    pub(crate) fn packed() -> Packed {
        Packed {
            sections: vec![
                sec(
                    SectionKind::Decision,
                    "--- note: Decision: retries are capped at 3 (decision, linked) ---",
                    "Retry a GET three times, never a POST.",
                    None,
                ),
                sec(
                    SectionKind::Note,
                    "--- note: Onboarding ---",
                    "Read the client first.",
                    None,
                ),
                sec(
                    SectionKind::Signature,
                    "--- definitions ---",
                    "def get(self, url)  api/src/client.py:40",
                    anchor("/r/api", "src/client.py", 40, "Client.get"),
                ),
                sec(
                    SectionKind::HubLayout,
                    "--- repo: api ---",
                    "package: api\nsrc/ 12 files\n",
                    anchor("/r/api", "pyproject.toml", 1, ""),
                ),
                sec(
                    SectionKind::Chunk,
                    "--- api/src/client.py:40-71  method Client.get ---",
                    &(1..=9)
                        .map(|i| format!("line {i}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    anchor("/r/api", "src/client.py", 40, "Client.get"),
                ),
                sec(
                    SectionKind::Chunk,
                    "--- api/src/util.py:1-3 ---",
                    "x = 1",
                    anchor("/r/api", "src/util.py", 1, ""),
                ),
            ],
            tokens: 1234,
            left_out: 2,
            per_repo: vec![("api".into(), 2)],
        }
    }

    #[test]
    fn rows_are_tagged_headers_with_indented_bodies_in_pack_order() {
        let p = packed();
        let r = rows(&p, BODY_LINES);
        let headers: Vec<&str> = r
            .iter()
            .filter(|r| r.header)
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(
            headers,
            [
                "[decision] Decision: retries are capped at 3 (linked)",
                "[note] Onboarding",
                "[def] definitions",
                "[hub] api",
                "[chunk] api/src/client.py:40-71 method Client.get",
                "[chunk] api/src/util.py:1-3",
            ]
        );
        // Each header is followed by its body, two spaces in; the
        // section index climbs in pack order.
        assert_eq!(r[1].text, "  Retry a GET three times, never a POST.");
        assert!(!r[1].header && r[1].section == 0);
        assert!(r.windows(2).all(|w| w[0].section <= w[1].section));
        // A long body is cut with a count.
        let chunk: Vec<&str> = r
            .iter()
            .filter(|x| x.section == 4 && !x.header)
            .map(|x| x.text.as_str())
            .collect();
        assert_eq!(chunk.len(), BODY_LINES + 1);
        assert_eq!(chunk[0], "  line 1");
        assert_eq!(*chunk.last().unwrap(), "  ... (3 more lines)");
        // An unlinked decision drops its `(decision)`.
        let mut s = p.sections[0].clone();
        s.header = "--- note: Decision: x (decision) ---".into();
        assert_eq!(row_title(&s), "Decision: x");
        assert_eq!(
            title(&p.sections[4]),
            "api/src/client.py:40-71 method Client.get"
        );
    }

    #[test]
    fn the_footer_reads_the_pack_and_the_budget_steps_by_500() {
        let p = packed();
        let f = footer(&p, 2000);
        assert!(f.starts_with(&p.summary()), "{f}");
        assert!(f.ends_with(" | ~1234 tokens of 2000, 2 left out"), "{f}");
        assert!(footer(&p, 0).contains("~1234 tokens (no cap), 2 left out"));
        assert_eq!(raise_budget(2000), 2500);
        assert_eq!(raise_budget(0), 0);
        assert_eq!(lower_budget(2000, 9999), 1500);
        assert_eq!(lower_budget(700, 9999), BUDGET_FLOOR);
        assert_eq!(lower_budget(500, 9999), BUDGET_FLOOR);
        // From no cap: the step under the whole pack.
        assert_eq!(lower_budget(0, 1626), 1500);
        assert_eq!(lower_budget(0, 100), BUDGET_FLOOR);
    }

    #[test]
    fn targets_why_and_design() {
        let p = packed();
        assert_eq!(target(&p.sections[0]), None, "a note opens in Notes");
        assert_eq!(
            target(&p.sections[4]),
            Some(OpenTarget {
                path: PathBuf::from("/r/api/src/client.py"),
                line: Some(40),
                col: None
            })
        );
        assert_eq!(
            target(&p.sections[2]).unwrap().path,
            PathBuf::from("/r/api/src/client.py")
        );
        assert_eq!(
            target(&p.sections[3]).unwrap().path,
            PathBuf::from("/r/api/pyproject.toml")
        );
        // The editor's `<leader> t w` string: `!why repo:path#qualname`,
        // the file alone without a symbol.
        assert_eq!(
            why_command(&p.sections[4]).as_deref(),
            Some("!why api:src/client.py#Client.get")
        );
        assert_eq!(
            why_command(&p.sections[2]).as_deref(),
            Some("!why api:src/client.py#Client.get")
        );
        assert_eq!(
            why_command(&p.sections[5]).as_deref(),
            Some("!why api:src/util.py")
        );
        assert_eq!(why_command(&p.sections[0]), None);
        assert_eq!(why_command(&p.sections[3]), None);
        assert_eq!(
            design_command("  retry policy "),
            Some("!design retry policy".into())
        );
        assert_eq!(design_command("  "), None);
        let c = chat_context(&p).unwrap();
        assert_eq!(c.label, format!("RAG ({})", p.summary()));
        assert_eq!(c.body, p.text());
        assert!(chat_context(&Packed::default()).is_none());
    }

    /// The Here table: distinct keys, no capital-letter binding, and the
    /// footer hints are its short forms.
    #[test]
    fn the_here_table_feeds_the_footer() {
        let keys: Vec<&str> = RAG_HERE.iter().map(|(k, _, _)| *k).collect();
        let mut dedup = keys.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(dedup.len(), keys.len());
        for k in &keys {
            for word in k.split(" / ") {
                let single = word.chars().count() == 1;
                assert!(
                    !single || !word.chars().all(|c| c.is_ascii_uppercase()),
                    "capital binding {word}"
                );
            }
        }
        for want in [
            "Enter", "w", "d", "F2", "= / -", "i", "F6", "F7", "Tab", "Esc",
        ] {
            assert!(keys.contains(&want), "{want} missing");
        }
        let rows = footer_keys(true);
        assert_eq!(
            rows,
            "= / - budget | w why | F1 help | d design | F2 to chat | Enter open | Esc back / close "
        );
        let query = footer_keys(false);
        assert!(
            query.starts_with("Down / Up rows | F2 to chat | F1 help"),
            "{query}"
        );
        let section = kludge_tab_api::here_section("Workspace search - RAG", RAG_HERE);
        assert_eq!(section.bindings.len(), RAG_HERE.len());
    }
}
