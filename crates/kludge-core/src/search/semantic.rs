//! Semantic mode of the workspace search modal: vector search over the
//! shared coder index, filtered to the modal's root.
//!
//! `Index::search` embeds the query by `block_on`ing the runtime, so it
//! must run on a plain std thread — never the UI thread, and never a
//! tokio worker (a nested `block_on` panics there).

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

use super::filter::{FilterSpec, PathFilter, rel_string};

/// Hits requested from the index per query — ×4 over what's shown,
/// because hits from other indexed repos are filtered out afterwards.
pub const FETCH: usize = 120;
/// Hits shown after the root filter.
pub const SHOW: usize = 30;
/// Debounce between the last keystroke and the embedding call.
pub const DEBOUNCE: Duration = Duration::from_millis(400);
/// Shortest query worth an embedding call.
pub const MIN_CHARS: usize = 3;

/// What a semantic query came back with.
#[derive(Clone, Debug)]
pub enum SemOutcome {
    /// Hits under the root that pass the filters (possibly none).
    Hits(Vec<Hit>),
    /// Nothing indexed covers this root. Carries the message; `i` indexes.
    NoIndex(String),
    /// The embedding / vector call failed, or no embedder can run.
    Error(String),
}

/// `true` once `delay` has passed since `last_edit`.
pub fn due(now: Instant, last_edit: Instant, delay: Duration) -> bool {
    now.saturating_duration_since(last_edit) >= delay
}

/// Whether the debounced semantic query should fire now: long enough,
/// quiet long enough, and not already fired (or cached) for this key.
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

/// Keep the hits whose file is under `root` (canonical) and passes
/// `accept`, best first (the hybrid search's fused score, then the
/// cosine: a hit only the full-text side found has cosine 0 and must not
/// sink below the vector-only ones), at most `limit`. Compared by path components,
/// so a symlinked, `/private`-prefixed or trailing-slash root matches
/// the canonical `repo_root` the index stored, and a subfolder of an
/// indexed repo keeps that subfolder's hits.
pub fn filter_to_root(
    hits: Vec<Hit>,
    root: &Path,
    limit: usize,
    accept: &dyn Fn(&Hit) -> bool,
) -> Vec<Hit> {
    let mut out: Vec<Hit> = hits
        .into_iter()
        .filter(|h| is_under(&h.abs_path(), root) && accept(h))
        .collect();
    out.sort_by(|a, b| {
        b.fused
            .partial_cmp(&a.fused)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    out.truncate(limit);
    out
}

/// The degraded message for "nothing indexed here".
pub fn no_index_message(root: &Path) -> String {
    format!("no index for {} (press i to index it)", root.display())
}

/// Absolute path of a hit.
pub fn hit_path(h: &Hit) -> PathBuf {
    h.abs_path()
}

/// What a query is filtered by: the effective include filters and the
/// `[search] exclude` patterns (the root's `.kludge/search-ignore` is
/// read on the worker).
#[derive(Clone, Debug, Default)]
pub struct SemFilters {
    pub spec: FilterSpec,
    pub exclude: Vec<String>,
}

/// The hit filter for `root` (canonical): include filters on the
/// root-relative path, and the exclusions. Reads one file.
pub fn hit_filter(root: &Path, f: &SemFilters) -> Box<dyn Fn(&Hit) -> bool + Send> {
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

/// Run one semantic query for `query` on a std thread. `key` comes back
/// with the outcome (the cache key: query + form filter).
pub fn spawn_query(
    index: Arc<Index>,
    root: PathBuf,
    query: String,
    key: String,
    filters: SemFilters,
    generation: u64,
) -> Receiver<(u64, String, SemOutcome)> {
    let (tx, rx) = mpsc::channel();
    super::spawn_named("kludge-search-semantic", move || {
        let outcome = run_query(&index, &root, &query, &filters, FETCH, SHOW);
        let _ = tx.send((generation, key, outcome));
    });
    rx
}

/// Why no semantic query can run right now, as the line to show:
/// `embeddings unavailable: <reason>` (missing model files name
/// `kludge fetch-models`). `None` when the embedder can run.
pub fn unavailable(index: &Index) -> Option<String> {
    index
        .embedder()
        .unavailable_reason()
        .map(|r| embedding_error(&r))
}

/// Search + root / filter / exclusion filtering, shared by Semantic and
/// Ask retrieval. `query` is the text with filter tokens already parsed
/// out. Blocking — worker threads only.
pub fn run_query(
    index: &Index,
    root: &Path,
    query: &str,
    filters: &SemFilters,
    fetch: usize,
    show: usize,
) -> SemOutcome {
    if let Some(msg) = unavailable(index) {
        return SemOutcome::Error(msg);
    }
    let canon = canonical_root(root);
    if index.covering_root(&canon).is_none() {
        return SemOutcome::NoIndex(no_index_message(root));
    }
    let accept = hit_filter(&canon, filters);
    match index.search_where(query, show, fetch, &|h| {
        is_under(&h.abs_path(), &canon) && accept(h)
    }) {
        Ok(hits) => SemOutcome::Hits(hits),
        Err(e) => SemOutcome::Error(embedding_error(&e)),
    }
}

/// One line for an embedding failure — the raw error can be a
/// multi-line reqwest dump.
pub fn embedding_error(e: &str) -> String {
    let first = e.lines().next().unwrap_or(e);
    format!("embeddings unavailable: {first}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(root: &str, path: &str, score: f32) -> Hit {
        Hit {
            repo_root: root.into(),
            path: path.into(),
            start_line: 1,
            end_line: 2,
            score,
            snippet: String::new(),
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
        // After it, it does — once.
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

    /// Plan test 6.
    #[test]
    fn other_roots_are_dropped_and_the_list_is_capped() {
        let mut hits = Vec::new();
        for i in 0..50 {
            hits.push(hit("/r/mine", &format!("a{i}.rs"), i as f32 / 100.0));
            hits.push(hit("/r/other", &format!("b{i}.rs"), 0.99));
        }
        let all = |_: &Hit| true;
        let kept = filter_to_root(hits.clone(), Path::new("/r/mine"), SHOW, &all);
        assert_eq!(kept.len(), 30);
        assert!(kept.iter().all(|h| h.repo_root == "/r/mine"));
        // Best first.
        assert!(kept.windows(2).all(|w| w[0].score >= w[1].score));
        assert_eq!(kept[0].path, "a49.rs");
        // A trailing slash on either side doesn't matter.
        let kept = filter_to_root(
            vec![hit("/r/mine/", "x", 0.5)],
            Path::new("/r/mine"),
            SHOW,
            &all,
        );
        assert_eq!(kept.len(), 1);
        // A subfolder root keeps only its own hits, and `/r/mine` is not
        // a prefix of `/r/mine2`.
        let mixed = vec![
            hit("/r/mine", "src/a.rs", 0.5),
            hit("/r/mine", "docs/b.md", 0.6),
        ];
        let kept = filter_to_root(mixed, Path::new("/r/mine/src"), SHOW, &all);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "src/a.rs");
        let kept = filter_to_root(
            vec![hit("/r/mine2", "x", 0.5)],
            Path::new("/r/mine"),
            SHOW,
            &all,
        );
        assert!(kept.is_empty());
        // `accept` drops what the filters reject.
        let kept = filter_to_root(hits, Path::new("/r/mine"), SHOW, &|h: &Hit| {
            h.path.ends_with("7.rs")
        });
        assert!(kept.iter().all(|h| h.path.ends_with("7.rs")) && !kept.is_empty());
    }

    /// The hybrid order survives the root filter: a full-text-only hit
    /// (cosine 0) with the better fused score stays above a vector hit.
    #[test]
    fn the_root_filter_keeps_the_hybrid_order() {
        let mut text_only = hit("/r/mine", "named.rs", 0.0);
        text_only.fused = 1.02;
        let mut vector = hit("/r/mine", "near.rs", 0.9);
        vector.fused = 0.016;
        let kept = filter_to_root(vec![vector, text_only], Path::new("/r/mine"), SHOW, &|_| {
            true
        });
        assert_eq!(kept[0].path, "named.rs");
        assert_eq!(kept[1].path, "near.rs");
    }
}
