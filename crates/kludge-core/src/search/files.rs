//! Files mode of the workspace search modal: a gitignore-aware walk of
//! the root, streamed in batches from a worker thread, and a nucleo
//! fuzzy ranking over the collected paths that runs per keystroke.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Most paths one walk collects. Past this the walk stops and the modal
/// says the list is truncated.
pub const MAX_PATHS: usize = 200_000;

/// Most ranked rows kept per query.
pub const TOP_N: usize = 200;

/// Paths per streamed batch.
const BATCH: usize = 2_000;

/// Streamed from the walk thread.
#[derive(Debug)]
pub enum WalkMsg {
    /// Root-relative paths (`/`-separated), in walk order.
    Batch(Vec<String>),
    /// The walk is over: how long it took and whether it hit the cap.
    Done { elapsed: Duration, capped: bool },
}

/// Walk `root` (files only, `.gitignore`-aware, hidden files included
/// like the grep backends) on a std thread, streaming batches. Skips
/// what `exclude` (`[search] exclude`) and the root's
/// `.kludge/search-ignore` exclude. Stops at `cap` paths or when the
/// receiver is dropped.
pub fn spawn_walk(root: PathBuf, cap: usize, exclude: Vec<String>) -> Receiver<WalkMsg> {
    let (tx, rx) = mpsc::channel();
    super::spawn_named("kludge-search-walk", move || {
        // Warm the `t:` type map off the UI thread (one `rg` spawn).
        super::filter::prewarm_types();
        let start = Instant::now();
        let excludes = kludge_agents::walk::Excludes::load(&root, &exclude);
        let mut batch = Vec::with_capacity(BATCH);
        let mut total = 0usize;
        let mut capped = false;
        let walker = ignore::WalkBuilder::new(&root)
            .hidden(false)
            .git_ignore(true)
            .git_exclude(true)
            // A `.git` dir is hidden-but-not-ignored; its objects are
            // never what anyone is looking for.
            .filter_entry(move |e| {
                e.file_name() != ".git"
                    && !excludes.is_excluded(e.path(), e.file_type().is_some_and(|t| t.is_dir()))
            })
            .build();
        for entry in walker.flatten() {
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            if total >= cap {
                capped = true;
                break;
            }
            batch.push(relative(&root, entry.path()));
            total += 1;
            if batch.len() >= BATCH
                && tx
                    .send(WalkMsg::Batch(std::mem::replace(
                        &mut batch,
                        Vec::with_capacity(BATCH),
                    )))
                    .is_err()
            {
                return;
            }
        }
        if !batch.is_empty() && tx.send(WalkMsg::Batch(batch)).is_err() {
            return;
        }
        let _ = tx.send(WalkMsg::Done {
            elapsed: start.elapsed(),
            capped,
        });
    });
    rx
}

fn relative(root: &Path, p: &Path) -> String {
    let rel = p.strip_prefix(root).unwrap_or(p);
    let s = rel.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '/' {
        s.into_owned()
    } else {
        s.replace(std::path::MAIN_SEPARATOR, "/")
    }
}

/// One ranked row: an index into the path list plus the matched
/// character positions (char indices into that path) for highlighting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranked {
    pub idx: usize,
    pub score: u32,
    pub indices: Vec<usize>,
}

/// Reusable ranking state. Three things keep a keystroke cheap on a
/// 100k-path workspace:
///
/// - **Narrowing.** Typing one more character can only shrink the match
///   set (every atom is a subsequence test), so only the previous
///   query's matches are rescored.
/// - **A per-query cache** for the modal's lifetime (until the path list
///   grows), so Backspace back to an earlier query is a lookup.
/// - **Parallel scoring** across a few threads, each with its own
///   matcher, when the candidate set is large — the first character of
///   a query matches nearly everything.
pub struct Ranker {
    matchers: Vec<Matcher>,
    buf: Vec<char>,
    cache: HashMap<String, Vec<Ranked>>,
    cache_len: usize,
    /// The last query ranked and every index it matched, ascending.
    prev: Option<(String, Vec<usize>)>,
}

impl Default for Ranker {
    fn default() -> Self {
        let n = thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(1, 16);
        Self {
            matchers: (0..n)
                .map(|_| Matcher::new(Config::DEFAULT.match_paths()))
                .collect(),
            buf: Vec::new(),
            cache: HashMap::new(),
            cache_len: 0,
            prev: None,
        }
    }
}

/// `(Reverse(score), path len, index)` — sorts best-first.
type Key = (std::cmp::Reverse<u32>, u32, u32);

/// Candidate sets below this are scored on the calling thread.
const PARALLEL_FROM: usize = 16_000;

/// True when `q`'s matches are a subset of `prev`'s: `q` extends `prev`
/// and neither uses nucleo's anchor / negation / exact syntax.
fn narrows(prev: &str, q: &str) -> bool {
    !prev.trim().is_empty()
        && q.len() > prev.len()
        && q.starts_with(prev)
        && !q.contains(['!', '^', '$', '\'', '\\'])
}

impl Ranker {
    /// Forget every cached ranking — the path list changed in a way its
    /// length doesn't show (a new filter over the same walk).
    pub fn reset(&mut self) {
        self.cache.clear();
        self.prev = None;
    }

    /// Fuzzy-rank `paths` against `query`, best first, at most `limit`
    /// rows, with match indices for the rows kept. An empty query
    /// returns the first `limit` paths in walk order.
    pub fn rank(&mut self, paths: &[String], query: &str, limit: usize) -> Vec<Ranked> {
        if query.trim().is_empty() {
            return (0..paths.len().min(limit))
                .map(|idx| Ranked {
                    idx,
                    score: 0,
                    indices: Vec::new(),
                })
                .collect();
        }
        if paths.len() != self.cache_len {
            self.cache.clear();
            self.prev = None;
            self.cache_len = paths.len();
        }
        if let Some(hit) = self.cache.get(query) {
            return hit.clone();
        }
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let candidates: Option<Vec<usize>> = match self.prev.take() {
            Some((p, idx)) if narrows(&p, query) => Some(idx),
            _ => None,
        };
        let mut scored = self.score(paths, candidates.as_deref(), &pattern);
        // Candidates ascend and chunks are joined in order, so the match
        // set comes out sorted.
        let all: Vec<usize> = scored.iter().map(|k| k.2 as usize).collect();
        debug_assert!(all.windows(2).all(|w| w[0] < w[1]));
        self.prev = Some((query.to_string(), all));

        // Keys order best score first; among equals the shorter path
        // (less noise), then walk order.
        if scored.len() > limit {
            scored.select_nth_unstable(limit);
            scored.truncate(limit);
        }
        scored.sort_unstable();
        let mut idx_buf: Vec<u32> = Vec::new();
        let matcher = &mut self.matchers[0];
        let out: Vec<Ranked> = scored
            .into_iter()
            .map(|(std::cmp::Reverse(score), _, i)| {
                let i = i as usize;
                idx_buf.clear();
                let hay = Utf32Str::new(&paths[i], &mut self.buf);
                pattern.indices(hay, matcher, &mut idx_buf);
                idx_buf.sort_unstable();
                idx_buf.dedup();
                Ranked {
                    idx: i,
                    score,
                    indices: idx_buf.iter().map(|&x| x as usize).collect(),
                }
            })
            .collect();
        self.cache.insert(query.to_string(), out.clone());
        out
    }

    /// Score `candidates` (or every path), returning a sort [`Key`] per
    /// match, in index order.
    fn score(
        &mut self,
        paths: &[String],
        candidates: Option<&[usize]>,
        pattern: &Pattern,
    ) -> Vec<Key> {
        let n = candidates.map_or(paths.len(), <[usize]>::len);
        let score_range = |m: &mut Matcher, buf: &mut Vec<char>, lo: usize, hi: usize| {
            let mut out = Vec::new();
            for k in lo..hi {
                let i = candidates.map_or(k, |c| c[k]);
                if let Some(s) = pattern.score(Utf32Str::new(&paths[i], buf), m) {
                    out.push((std::cmp::Reverse(s), paths[i].len() as u32, i as u32));
                }
            }
            out
        };
        if n < PARALLEL_FROM || self.matchers.len() == 1 {
            return score_range(&mut self.matchers[0], &mut self.buf, 0, n);
        }
        let workers = self.matchers.len();
        let chunk = n.div_ceil(workers);
        thread::scope(|sc| {
            let handles: Vec<_> = self
                .matchers
                .iter_mut()
                .enumerate()
                .map(|(w, m)| {
                    let (lo, hi) = ((w * chunk).min(n), ((w + 1) * chunk).min(n));
                    sc.spawn(move || score_range(m, &mut Vec::new(), lo, hi))
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        })
    }
}

/// The Files mode's keys: the footer's hints ([`footer_keys`]) and the
/// `?` modal's "Workspace search - Files" section come from this table.
pub const FILES_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "query",
        "Fuzzy-match the paths under the root (gitignore-aware); every printable key is query text",
    ),
    (
        "in: t: g: !g:",
        "narrow",
        "Filter tokens in the query: in:src/ (path prefix), t:py (file type), g:*.rs (include glob), !g:*_test.py (exclude glob); they override the F7 form",
    ),
    (
        "F6",
        "folder",
        "Search another folder: an absolute path, ~/x, or relative to the root (..); Up / Down walk the recent roots",
    ),
    (
        "F7",
        "filter",
        "Filter form: types, include globs, exclude globs, path prefix (kept for the session)",
    ),
    (
        "Up / Down",
        "select",
        "Move the selection (PgUp / PgDn by ten)",
    ),
    ("S-Up / S-Down", "scroll", "Scroll the preview"),
    ("Enter", "open", "Open the selected file in the Editor"),
    (
        "Tab",
        "mode",
        "Cycle Files | Text | Vector | RAG | Ask, keeping the query",
    ),
    ("F1", "help", "This help, on the current mode's keys"),
    ("Esc", "close", "Close the modal"),
];

/// The footer's key hints, most useful first (the line is cut from the
/// right), from [`FILES_HERE`].
pub fn footer_keys() -> String {
    super::footer_from(FILES_HERE, &["F6", "F7", "F1", "Tab", "Enter", "Esc"])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plan test 1.
    #[test]
    fn kcapp_ranks_the_kludge_core_app_first_with_its_indices() {
        let paths: Vec<String> = ["src/app.rs", "crates/kludge-core/src/app.rs", "docs/APP.md"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut r = Ranker::default();
        let out = r.rank(&paths, "kcapp", TOP_N);
        assert!(!out.is_empty());
        assert_eq!(paths[out[0].idx], "crates/kludge-core/src/app.rs");
        // The indices point at characters that spell the query.
        let chars: Vec<char> = paths[out[0].idx].chars().collect();
        let spelled: String = out[0]
            .indices
            .iter()
            .map(|&i| chars[i].to_ascii_lowercase())
            .collect();
        assert_eq!(spelled, "kcapp");
        // Ascending and in range.
        assert!(out[0].indices.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn narrowing_caching_and_parallel_scoring_agree_with_a_cold_rank() {
        // Big enough to take the parallel path.
        let paths: Vec<String> = (0..40_000)
            .map(|i| format!("crates/c{}/src/mod{}/file_{i}.rs", i % 37, i % 11))
            .collect();
        let mut warm = Ranker::default();
        for q in ["f", "fi", "fil", "file_1", "file_12", "file_1", "fi", "f"] {
            let got = warm.rank(&paths, q, TOP_N);
            let cold = Ranker::default().rank(&paths, q, TOP_N);
            assert_eq!(got, cold, "query {q:?}");
        }
        assert!(narrows("fi", "fil"));
        assert!(!narrows("fil", "fi"));
        assert!(!narrows("", "f"));
        assert!(!narrows("fi", "fi!x"));
    }

    #[test]
    #[ignore]
    fn measure_rank_breakdown() {
        let root = std::env::var("KLUDGE_BENCH_ROOT").unwrap();
        let (paths, _) = drain(spawn_walk(root.into(), MAX_PATHS, Vec::new()));
        let mut r = Ranker::default();
        eprintln!("paths={} threads={}", paths.len(), r.matchers.len());
        for q in ["a", "s", "x", "ap", "app"] {
            let pattern = Pattern::parse(q, CaseMatching::Smart, Normalization::Smart);
            let t = Instant::now();
            let n1 = {
                let m = &mut r.matchers[0];
                let mut buf = Vec::new();
                paths
                    .iter()
                    .filter(|p| pattern.score(Utf32Str::new(p, &mut buf), m).is_some())
                    .count()
            };
            let single = t.elapsed();
            let t = Instant::now();
            let n2 = r.score(&paths, None, &pattern).len();
            let par = t.elapsed();
            let t = Instant::now();
            let _ = Ranker::default().rank(&paths, q, TOP_N);
            let full = t.elapsed();
            eprintln!(
                "q={q:?} matches={n1}/{n2} single={single:?} parallel={par:?} full_rank_cold={full:?}"
            );
        }
    }

    #[test]
    fn an_empty_query_lists_paths_in_walk_order() {
        let paths: Vec<String> = (0..5).map(|i| format!("f{i}")).collect();
        let out = Ranker::default().rank(&paths, "", 3);
        assert_eq!(out.iter().map(|r| r.idx).collect::<Vec<_>>(), vec![0, 1, 2]);
    }

    #[test]
    fn ranking_keeps_at_most_the_limit() {
        let paths: Vec<String> = (0..500).map(|i| format!("dir/file{i}.rs")).collect();
        let out = Ranker::default().rank(&paths, "file", 200);
        assert_eq!(out.len(), 200);
    }

    fn drain(rx: Receiver<WalkMsg>) -> (Vec<String>, bool) {
        let mut all = Vec::new();
        loop {
            match rx
                .recv_timeout(Duration::from_secs(10))
                .expect("walk message")
            {
                WalkMsg::Batch(b) => all.extend(b),
                WalkMsg::Done { capped, .. } => return (all, capped),
            }
        }
    }

    /// Plan test 2: `.gitignore` is respected and the cap stops the walk.
    #[test]
    fn the_walk_respects_gitignore_and_stops_at_the_cap() {
        let dir = crate::search::test_dir("walk");
        // `ignore` only reads `.gitignore` inside a git repo.
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        std::fs::create_dir_all(dir.join("target/debug")).unwrap();
        std::fs::write(dir.join("target/debug/out.o"), "x").unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for i in 0..10 {
            std::fs::write(dir.join(format!("src/f{i}.rs")), "x").unwrap();
        }

        let (all, capped) = drain(spawn_walk(dir.clone(), MAX_PATHS, Vec::new()));
        assert!(!capped);
        assert!(all.iter().all(|p| !p.starts_with("target/")), "{all:?}");
        assert!(all.iter().all(|p| !p.starts_with(".git/")), "{all:?}");
        assert!(all.contains(&"src/f3.rs".to_string()), "{all:?}");
        assert_eq!(all.len(), 11, "10 sources + .gitignore: {all:?}");

        let (few, capped) = drain(spawn_walk(dir.clone(), 4, Vec::new()));
        assert!(capped);
        assert_eq!(few.len(), 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `[search] exclude` and the per-repo `.kludge/search-ignore` keep
    /// their paths out of the walk.
    #[test]
    fn the_walk_skips_configured_and_per_repo_exclusions() {
        let dir = crate::search::test_dir("walk-ex");
        for f in [
            "src/a.rs",
            "node_modules/p/i.js",
            "Cargo.lock",
            "gen/out.rs",
            ".kludge/search-ignore",
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
        }
        std::fs::write(dir.join(".kludge/search-ignore"), "gen/\n").unwrap();
        let (all, _) = drain(spawn_walk(
            dir.clone(),
            MAX_PATHS,
            vec!["node_modules/".into(), "*.lock".into()],
        ));
        assert!(all.contains(&"src/a.rs".to_string()), "{all:?}");
        for gone in ["node_modules/p/i.js", "Cargo.lock", "gen/out.rs"] {
            assert!(!all.contains(&gone.to_string()), "{gone}: {all:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
