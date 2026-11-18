// File walker + fuzzy matcher.
//
// File enumeration goes through `ignore::WalkBuilder` (gitignore-aware).
// Matching uses `nucleo-matcher` — the same scoring engine Helix uses.

use std::path::{Path, PathBuf};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

pub struct Finder {
    matcher: Matcher,
    buf: Vec<char>,
}

impl Default for Finder {
    fn default() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
        }
    }
}

impl Finder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rank `items` against `pattern`. Returns indices into `items` ordered by
    /// score descending (best match first). Items that don't match are dropped.
    pub fn rank(&mut self, items: &[String], pattern: &str) -> Vec<RankedMatch> {
        if pattern.is_empty() {
            return items
                .iter()
                .enumerate()
                .take(items.len())
                .map(|(i, _)| RankedMatch { index: i, score: 0 })
                .collect();
        }
        let pat = Pattern::parse(pattern, CaseMatching::Smart, Normalization::Smart);
        let mut scored: Vec<RankedMatch> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                self.buf.clear();
                let haystack = Utf32Str::new(item, &mut self.buf);
                pat.score(haystack, &mut self.matcher)
                    .map(|s| RankedMatch { index: i, score: s })
            })
            .collect();
        scored.sort_unstable_by_key(|s| std::cmp::Reverse(s.score));
        scored
    }

    /// Like [`rank`](Self::rank), but matches that score the same keep the
    /// order `items` came in. For lists whose order means something — the
    /// history picker's newest-first, the directories' frecency — so a
    /// query narrows the list instead of shuffling it.
    pub fn rank_in_order(&mut self, items: &[String], pattern: &str) -> Vec<RankedMatch> {
        let mut ranked = self.rank(items, pattern);
        ranked.sort_unstable_by_key(|m| (std::cmp::Reverse(m.score), m.index));
        ranked
    }

    /// Like [`rank`](Self::rank) but also returns, per match, the sorted
    /// char indices in the item that the pattern matched — for highlighting.
    /// An empty pattern matches everything with no highlights.
    pub fn rank_with_indices(
        &mut self,
        items: &[String],
        pattern: &str,
    ) -> Vec<(RankedMatch, Vec<usize>)> {
        if pattern.is_empty() {
            return items
                .iter()
                .enumerate()
                .map(|(i, _)| (RankedMatch { index: i, score: 0 }, Vec::new()))
                .collect();
        }
        let pat = Pattern::parse(pattern, CaseMatching::Smart, Normalization::Smart);
        let mut idx: Vec<u32> = Vec::new();
        let mut scored: Vec<(RankedMatch, Vec<usize>)> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                self.buf.clear();
                idx.clear();
                let haystack = Utf32Str::new(item, &mut self.buf);
                let score = pat.indices(haystack, &mut self.matcher, &mut idx)?;
                idx.sort_unstable();
                idx.dedup();
                let hl = idx.iter().map(|&i| i as usize).collect();
                Some((RankedMatch { index: i, score }, hl))
            })
            .collect();
        scored.sort_by_key(|(s, _)| std::cmp::Reverse(s.score));
        scored
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RankedMatch {
    pub index: usize,
    pub score: u32,
}

/// One ripgrep-style hit.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub path: String,
    pub line: u64,
    pub content: String,
}

impl SearchHit {
    pub fn display(&self) -> String {
        format!("{}:{}: {}", self.path, self.line, self.content)
    }
}

/// Recursively grep `root` for `pattern` (a regex), honouring gitignore and
/// skipping binary files. Capped at `max_results` total hits. `cancelled`
/// is polled between files so a search the user has typed past can stop
/// early instead of burning a core to produce a result nobody wants.
pub fn search(
    root: &Path,
    pattern: &str,
    max_results: usize,
    cancelled: &dyn Fn() -> bool,
) -> Vec<SearchHit> {
    use grep::regex::RegexMatcher;
    use grep::searcher::sinks::UTF8;
    use grep::searcher::{BinaryDetection, SearcherBuilder};

    if pattern.is_empty() || max_results == 0 {
        return Vec::new();
    }
    let Ok(matcher) = RegexMatcher::new(pattern) else {
        return Vec::new();
    };
    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(b'\x00'))
        .line_number(true)
        .build();

    let mut hits = Vec::new();
    let walker = ignore::WalkBuilder::new(root).hidden(false).build();
    for entry in walker.filter_map(|e| e.ok()) {
        if hits.len() >= max_results || cancelled() {
            break;
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        let display_path = path
            .strip_prefix(root)
            .map(PathBuf::from)
            .unwrap_or_else(|_| path.to_path_buf())
            .display()
            .to_string();
        let _ = searcher.search_path(
            &matcher,
            path,
            UTF8(|lnum, line| {
                if hits.len() >= max_results {
                    return Ok(false);
                }
                let content = line.trim_end_matches(['\n', '\r']).to_string();
                hits.push(SearchHit {
                    path: display_path.clone(),
                    line: lnum,
                    content,
                });
                Ok(true)
            }),
        );
    }
    hits
}

/// Walk `root` honouring .gitignore and friends. Returns paths as strings
/// relative to `root` where possible.
///
/// Prefers the `fd` binary when it's on $PATH (much faster than driving the
/// `ignore` walker in-process on huge monorepos thanks to parallel walk)
/// and falls back to the `ignore` crate so single-binary installs of ply
/// still work. The `fd_or_fdfind()` lookup matches what fzf does in its
/// shell integration, so users get the same semantics as `fd | fzf`.
pub fn walk_files(root: &Path) -> Vec<String> {
    if let Some(bin) = fd_or_fdfind()
        && let Some(items) = walk_with_fd(bin, root)
    {
        return items;
    }
    walk_with_ignore(root)
}

fn walk_with_ignore(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(root).hidden(false).build();
    for entry in walker.filter_map(|e| e.ok()) {
        if entry.file_type().is_some_and(|t| t.is_file()) {
            let path = entry.path();
            let display = path
                .strip_prefix(root)
                .map(PathBuf::from)
                .unwrap_or_else(|_| path.to_path_buf());
            out.push(display.display().to_string());
        }
    }
    out
}

/// Locate the `fd` binary (called `fdfind` on Debian/Ubuntu). Returns the
/// resolved binary name; we leave PATH resolution to `Command`.
fn fd_or_fdfind() -> Option<&'static str> {
    for name in &["fd", "fdfind"] {
        if which_on_path(name) {
            return Some(*name);
        }
    }
    None
}

/// Is `name` an executable somewhere on `$PATH`?
pub fn which_on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(name);
        std::fs::metadata(&candidate)
            .map(|m| m.is_file())
            .unwrap_or(false)
    })
}

fn walk_with_fd(bin: &str, root: &Path) -> Option<Vec<String>> {
    // `--type f` files only, `--hidden` matches our prior behavior. We
    // intentionally don't pass `--no-ignore` so .gitignore is honoured (and
    // matches what the `ignore` crate did).
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let mut child = Command::new(bin)
        .arg("--type")
        .arg("f")
        .arg("--hidden")
        .arg("--color=never")
        .arg(".")
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let mut items = Vec::new();
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        // fd prints paths relative to cwd already; trim leading "./".
        let line = line.strip_prefix("./").unwrap_or(&line).to_string();
        items.push(line);
    }
    let _ = child.wait().ok()?;
    Some(items)
}

pub mod diff;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_returns_best_first() {
        let items: Vec<String> = ["src/main.rs", "src/lib.rs", "README.md", "Cargo.toml"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut f = Finder::new();
        let r = f.rank(&items, "lib");
        assert!(!r.is_empty(), "expected matches for 'lib'");
        assert_eq!(items[r[0].index], "src/lib.rs");
    }

    #[test]
    fn empty_pattern_keeps_order() {
        let items: Vec<String> = vec!["a".into(), "b".into(), "c".into()];
        let mut f = Finder::new();
        let r = f.rank(&items, "");
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].index, 0);
        assert_eq!(r[2].index, 2);
    }

    #[test]
    fn rank_in_order_breaks_ties_by_position() {
        let items: Vec<String> = (0..50).map(|i| format!("make test {i}")).collect();
        let mut f = Finder::new();
        let r = f.rank_in_order(&items, "make");
        assert_eq!(r.len(), 50);
        assert!(r.windows(2).all(|w| w[0].index < w[1].index), "{r:?}");
        // A better match still wins over an earlier one.
        let items: Vec<String> = vec!["xmxaxkxe".into(), "make".into()];
        assert_eq!(f.rank_in_order(&items, "make")[0].index, 1);
    }

    #[test]
    fn nonmatching_pattern_drops_items() {
        let items: Vec<String> = vec!["alpha".into(), "beta".into()];
        let mut f = Finder::new();
        let r = f.rank(&items, "zzz");
        assert!(r.is_empty());
    }

    #[test]
    fn search_finds_marker_lines() {
        let tmp = std::env::temp_dir().join(format!("ply-finder-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("notes.txt");
        std::fs::write(&file, "alpha\nbeta SEARCH_MARKER here\nclosing\n").unwrap();

        let hits = search(&tmp, "SEARCH_MARKER", 10, &|| false);
        assert!(!hits.is_empty(), "expected at least one hit");
        assert_eq!(hits[0].line, 2);
        assert!(hits[0].content.contains("SEARCH_MARKER"));
        assert!(hits[0].path.ends_with("notes.txt"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn search_caps_results() {
        let tmp = std::env::temp_dir().join(format!("ply-finder-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let mut body = String::new();
        for _ in 0..50 {
            body.push_str("HIT\n");
        }
        std::fs::write(tmp.join("dense.txt"), &body).unwrap();

        let hits = search(&tmp, "HIT", 10, &|| false);
        assert_eq!(hits.len(), 10);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
