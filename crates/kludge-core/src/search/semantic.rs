//! Semantic mode of the workspace search modal: vector search over the
//! shared coder index, filtered to the modal's root.
//!
//! `Index::search` embeds the query and `block_on`s the LanceDB call on
//! the runtime, so it must run on a plain std thread — never the UI
//! thread, and never a tokio worker (a nested `block_on` panics there).

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

use kludge_agents::index::{Hit, Index};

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
    Hits(Vec<Hit>),
    /// Nothing indexed for this root (or at all). Carries the message.
    NoIndex(String),
    /// The embedding / vector call failed.
    Error(String),
}

/// `true` once `delay` has passed since `last_edit`.
pub fn due(now: Instant, last_edit: Instant, delay: Duration) -> bool {
    now.saturating_duration_since(last_edit) >= delay
}

/// Whether the debounced semantic query should fire now: long enough,
/// quiet long enough, and not already fired (or cached) for this text.
pub fn should_fire(
    query: &str,
    last_edit: Option<Instant>,
    now: Instant,
    fired_for: Option<&str>,
) -> bool {
    let Some(last) = last_edit else { return false };
    query.trim().chars().count() >= MIN_CHARS
        && due(now, last, DEBOUNCE)
        && fired_for != Some(query)
}

/// Keep the hits indexed against `root` (a canonicalized path string),
/// best first, at most `limit`.
pub fn filter_to_root(hits: Vec<Hit>, root: &str, limit: usize) -> Vec<Hit> {
    let root = root.trim_end_matches('/');
    let mut out: Vec<Hit> = hits
        .into_iter()
        .filter(|h| h.repo_root.trim_end_matches('/') == root)
        .collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(limit);
    out
}

/// The degraded message for "nothing indexed here".
pub fn no_index_message(root: &Path) -> String {
    format!("no index for {} | run !index in chat", root.display())
}

/// Canonical string form of `root`, the way `Index::index_repo` stores
/// `repo_root`. Does I/O — call it on a worker.
pub fn canonical_root(root: &Path) -> String {
    root.canonicalize()
        .unwrap_or_else(|_| root.to_path_buf())
        .display()
        .to_string()
}

/// Absolute path of a hit.
pub fn hit_path(h: &Hit) -> PathBuf {
    Path::new(&h.repo_root).join(&h.path)
}

/// Run one semantic query for `query` on a std thread.
pub fn spawn_query(
    index: Arc<Index>,
    root: PathBuf,
    query: String,
    generation: u64,
) -> Receiver<(u64, String, SemOutcome)> {
    let (tx, rx) = mpsc::channel();
    super::spawn_named("kludge-search-semantic", move || {
        let outcome = run_query(&index, &root, &query, FETCH, SHOW);
        let _ = tx.send((generation, query, outcome));
    });
    rx
}

/// Search + root filter, shared by Semantic and Ask retrieval. Blocking
/// — worker threads only.
pub fn run_query(index: &Index, root: &Path, query: &str, fetch: usize, show: usize) -> SemOutcome {
    if index.chunk_count() == 0 {
        return SemOutcome::NoIndex(no_index_message(root));
    }
    match index.search(query, fetch) {
        Ok(hits) => {
            let kept = filter_to_root(hits, &canonical_root(root), show);
            if kept.is_empty() {
                SemOutcome::NoIndex(no_index_message(root))
            } else {
                SemOutcome::Hits(kept)
            }
        }
        Err(e) => SemOutcome::Error(embedding_error(&e)),
    }
}

/// One line for an embedding failure — the raw error can be a
/// multi-line reqwest dump.
pub fn embedding_error(e: &str) -> String {
    let first = e.lines().next().unwrap_or(e);
    format!("semantic search unavailable | {first}")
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
        assert!(!should_fire("ab", Some(t0), later, None));
        // Inside the window doesn't fire.
        assert!(!should_fire(
            "abc",
            Some(t0),
            t0 + Duration::from_millis(100),
            None
        ));
        // After it, it does — once.
        assert!(should_fire("abc", Some(t0), later, None));
        assert!(!should_fire("abc", Some(t0), later, Some("abc")));
        // Nothing typed yet: nothing to fire.
        assert!(!should_fire("abc", None, later, None));
    }

    /// Plan test 6.
    #[test]
    fn other_roots_are_dropped_and_the_list_is_capped() {
        let mut hits = Vec::new();
        for i in 0..50 {
            hits.push(hit("/r/mine", &format!("a{i}.rs"), i as f32 / 100.0));
            hits.push(hit("/r/other", &format!("b{i}.rs"), 0.99));
        }
        let kept = filter_to_root(hits, "/r/mine", SHOW);
        assert_eq!(kept.len(), 30);
        assert!(kept.iter().all(|h| h.repo_root == "/r/mine"));
        // Best first.
        assert!(kept.windows(2).all(|w| w[0].score >= w[1].score));
        assert_eq!(kept[0].path, "a49.rs");
        // A trailing slash on either side doesn't matter.
        let kept = filter_to_root(vec![hit("/r/mine/", "x", 0.5)], "/r/mine", SHOW);
        assert_eq!(kept.len(), 1);
    }
}
